//! Lets drawing and touch input run before other work.
//!
//! How it works: every frame passes through a few system threads. If one of them
//! waits for a CPU, the frame is late and you see a stutter. A lower "nice"
//! value makes the kernel pick those threads first. Some display and touch
//! drivers have threads that hold up a frame directly; these become real-time,
//! which means they run ahead of all normal threads.
//!
//! AndroidTweaker already sets the priority of `surfaceflinger`, the display
//! composer and Qualcomm's GPU worker, so they are not listed here.
//!
//! In the other direction, storage cleanup and log collectors get less priority,
//! because nobody waits for them.
//!
//! Limits: Android already ranks the threads of `system_server` carefully, so
//! only the ones that handle input and windows are raised. `zygote` is never
//! touched, because every app would inherit the change.

use super::{Context, Tweak};
use crate::cpu::Online;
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
    // Notification shade, status bar and gestures. Android ranks its drawing below
    // that of apps, although it animates on top of them.
    Rule {
        kind: Kind::Interactive,
        process: "ndroid.systemui", // the last 15 characters
        threads: &["ndroid.systemui", "RenderThread"],
    },
    // Qualcomm display.
    rule(Kind::Driver, "crtc_commit"),
    rule(Kind::Driver, "crtc_event"),
    rule(Kind::Driver, "pp_event"),
    // Novatek touchscreens.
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
    match kind {
        Kind::Interactive => Change { nice: Some(-10), ..Change::default() },
        // 16 is what current drivers choose for themselves, and is below the
        // kernel's own critical threads.
        Kind::Driver => Change { realtime: Some(16), ..Change::default() },
        Kind::Background => Change {
            nice: Some(5),
            cores: context.clusters.map(|cores| cores.efficiency),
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
        // Listing every process is the most expensive thing the daemon does.
        let processes = process::list();
        for rule in RULES {
            let change = change_for(rule.kind, context);
            for process in processes.iter().filter(|process| process.matches(rule.process)) {
                let threads = process::thread_ids(process.pid).into_iter().filter_map(Thread::read);
                for thread in
                    threads.filter(|t| rule.threads.is_empty() || t.is_named(rule.threads))
                {
                    self.threads.apply(&thread, change, &context.online);
                }
            }
        }
        self.threads.remove_exited();
    }

    fn revert(&mut self) {
        if self.threads.len() > 0 {
            // Threads that ours started since the last scan.
            let (processes, online) = (process::list(), Online::default());
            for rule in RULES.iter().filter(|rule| rule.kind == Kind::Background) {
                for process in processes.iter().filter(|process| process.matches(rule.process)) {
                    for thread in
                        process::thread_ids(process.pid).into_iter().filter_map(Thread::read)
                    {
                        self.threads.drop_inherited(&thread, &online);
                    }
                }
            }
        }
        self.threads.revert_all();
    }

    fn status(&self) -> String {
        format!("{} system threads managed", self.threads.len())
    }
}
