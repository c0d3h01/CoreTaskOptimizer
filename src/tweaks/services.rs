//! Lets drawing and touch input run before other work.
//!
//! How it works: every frame passes through a few system threads. If one of them
//! waits for a CPU, the frame is late and you see a stutter. A lower "nice"
//! value makes the kernel pick those threads first. Some display, GPU and touch
//! drivers have threads that hold up a frame directly; these become real-time,
//! which means they run ahead of all normal threads.
//!
//! In the other direction, storage cleanup and log collectors get less priority,
//! because nobody waits for them.
//!
//! Limits: Android already ranks the threads of `system_server` carefully, so
//! only the ones that handle input and windows are raised. `zygote` is never
//! touched, because every app would inherit the change.

use super::{Context, Tweak};
use crate::config::Mode;
use crate::process::{self, Thread};
use crate::sched::{Change, Threads};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// On the path of every frame or touch.
    Interactive,
    /// A driver thread that a frame waits for.
    Driver,
    Background,
}

struct Rule {
    kind: Kind,
    process: &'static str,
    /// Only threads with these names; empty means all.
    threads: &'static [&'static str],
}

const fn rule(kind: Kind, process: &'static str) -> Rule {
    Rule { kind, process, threads: &[] }
}

const RULES: &[Rule] = &[
    // Combines the windows of all apps into the final picture.
    rule(Kind::Interactive, "surfaceflinger"),
    // Hands that picture to the display.
    rule(Kind::Interactive, "composer"),
    // Connects apps with system services. Also matches the hw and vnd variants.
    rule(Kind::Interactive, "servicemanager"),
    Rule {
        kind: Kind::Interactive,
        process: "system_server",
        threads: &[
            "InputReader",
            "InputDispatcher",
            "android.ui",
            "android.display",
            "android.anim",
            "android.fg",
        ],
    },
    // Qualcomm GPU and display.
    rule(Kind::Driver, "kgsl_worker_thread"),
    rule(Kind::Driver, "crtc_commit"),
    rule(Kind::Driver, "crtc_event"),
    rule(Kind::Driver, "pp_event"),
    // FocalTech and Novatek touchscreens.
    rule(Kind::Driver, "fts_wq"),
    rule(Kind::Driver, "nvt_ts_work"),
    // Storage cleanup, Wi-Fi logs, usage statistics and tracing.
    rule(Kind::Background, "f2fs_gc"),
    rule(Kind::Background, "wlan_logging_thread"),
    rule(Kind::Background, "statsd"),
    rule(Kind::Background, "traced"),
];

#[derive(Default)]
pub struct Services {
    threads: Threads,
}

fn change_for(kind: Kind, context: &Context) -> Change {
    let clusters = context.clusters;
    // Staying on the fast cores costs battery, so only on request.
    let fast =
        clusters.filter(|_| context.mode == Mode::Performance).map(|cores| cores.performance);
    match kind {
        Kind::Interactive => Change { nice: Some(-10), cores: fast, ..Change::default() },
        // 16 is what current drivers choose for themselves, and is below the
        // kernel's own critical threads.
        Kind::Driver => Change { realtime: Some(16), cores: fast, ..Change::default() },
        Kind::Background => Change {
            nice: Some(5),
            cores: clusters.map(|cores| cores.efficiency),
            idle_io: true,
            ..Change::default()
        },
    }
}

impl Tweak for Services {
    fn name(&self) -> &'static str {
        "services"
    }

    // Repeated on every full scan, because services restart and start new threads.
    fn update(&mut self, context: &Context) {
        self.threads.remove_exited();
        // Listing every process is the most expensive thing the daemon does.
        let processes = process::list();
        for rule in RULES {
            let change = change_for(rule.kind, context);
            for process in processes.iter().filter(|process| process.matches(rule.process)) {
                for thread in process::thread_ids(process.pid).into_iter().filter_map(Thread::read)
                {
                    let wanted = rule.threads.is_empty()
                        || rule.threads.iter().any(|name| process::starts_with(&thread.name, name));
                    if wanted {
                        self.threads.apply(&thread, change);
                    }
                }
            }
        }
    }

    fn revert(&mut self) {
        self.threads.revert_all();
    }

    fn status(&self) -> String {
        format!("{} system threads managed", self.threads.len())
    }
}
