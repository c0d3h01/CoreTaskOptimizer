//! Helps the threads that draw the app you're using.
//!
//! How it works: the scheduler picks a core and a clock speed from how busy a
//! thread was lately. A thread that draws rests between frames, so it looks less
//! busy than it is, and the next frame starts on a slow core at a low speed.
//! Android lists the processes of the app on screen in a "top-app" group. We read
//! that list when it changes and every few seconds, find the threads that draw,
//! and undo everything as soon as the app leaves the screen.
//!
//! - Every app: its main thread and the threads that render get a minimum speed.
//! - Games: the main threads of common engines get a higher one, and stay on the
//!   fast cores.
//!
//! Nothing is changed while boosts are paused or the screen is off.
//!
//! Limits: the minimum speed needs Linux 5.3 or later. Up to about 5.13, the
//! kernel gives a thread no more than its group has, which `cpu_boost` sets.
//! Threads for which a game picked cores itself keep them.

use std::collections::{HashMap, HashSet};
use std::fs;

use libc::pid_t;

use super::{Context, Tweak, TOP_APP};
use crate::cpu::{CpuSet, Online};
use crate::process::{self, Thread};
use crate::sched::{self, Change, Threads};

const GAME_THREADS: &[&str] = &[
    // Unity
    "UnityMain",
    "UnityGfxDevice",
    "UnityMultiRende", // shortened by the kernel
    // Unreal Engine; its render thread has a number, unlike Android's own
    "GameThread",
    "MainThread-UE",
    "RenderThread ",
    "RHIThread",
    // Android's helper for OpenGL games
    "GLThread",
];

/// Next to the main thread of each process.
const DRAWING_THREADS: &[&str] = &[
    "RenderThread",
    // Flutter
    "1.ui",
    "1.raster",
    // Chrome and WebView
    "VizCompositorThread",
];

/// Minimum speeds in percent. Slow cores often reach less than a third of the
/// fastest core's speed, so the kernel then prefers a faster one for games.
const GAME_SPEED: u32 = 30;
const DRAWING_SPEED: u32 = 20;

/// Threads get their names after they start, so look at all of them again now and then.
const ROUNDS_BETWEEN_RECHECKS: u32 = 5;

#[derive(Default)]
struct App {
    seen: HashSet<pid_t>,
    threads: Threads,
    rounds: u32,
}

impl App {
    fn revert(&mut self, pid: pid_t) {
        let online = Online::default();
        // Threads that ours started since the last round.
        for id in process::thread_ids(pid).into_iter().filter(|id| !self.seen.contains(id)) {
            if let Some(thread) = Thread::read(id) {
                self.threads.drop_inherited(&thread, &online);
            }
        }
        self.threads.revert_all();
    }
}

pub struct Foreground {
    /// `None` for a process in the group that isn't ours to change.
    apps: HashMap<pid_t, Option<App>>,
    has_min_speed: bool,
}

/// What to change about a thread of the process `pid`, if anything.
fn change_for(pid: pid_t, thread: &Thread, fast: Option<CpuSet>) -> Option<Change> {
    if thread.is_named(GAME_THREADS) {
        Some(Change { cores: fast, min_speed: Some(GAME_SPEED), ..Change::default() })
    } else if thread.id == pid || thread.is_named(DRAWING_THREADS) {
        Some(Change { min_speed: Some(DRAWING_SPEED), ..Change::default() })
    } else {
        None
    }
}

impl Foreground {
    pub fn new() -> Self {
        Self { apps: HashMap::new(), has_min_speed: sched::has_min_speed() }
    }

    /// Whether there is anything to do while the screen is on.
    fn is_useful(&self, context: &Context) -> bool {
        !context.saving && (self.has_min_speed || context.clusters.is_some())
    }
}

impl Tweak for Foreground {
    fn name(&self) -> &'static str {
        "foreground"
    }

    // Also when nothing is needed, to let go of threads soon after the screen turns off.
    fn runs_every_round(&self) -> bool {
        true
    }

    fn follows_apps(&self, context: &Context) -> bool {
        self.is_useful(context)
    }

    fn update(&mut self, context: &Context) {
        if !context.screen_on || !self.is_useful(context) {
            return self.revert();
        }

        let list = fs::read_to_string(format!("{TOP_APP}/cgroup.procs")).unwrap_or_default();
        let on_screen: HashSet<pid_t> =
            list.lines().filter_map(|line| line.trim().parse().ok()).collect();

        self.apps.retain(|&pid, app| {
            let stays = on_screen.contains(&pid);
            if let Some(app) = app.as_mut().filter(|_| !stays) {
                app.revert(pid);
            }
            stays
        });

        let fast = context.clusters.map(|clusters| clusters.performance);
        for pid in on_screen {
            // `system_server` is in the group too, but `services` handles it.
            let app = self.apps.entry(pid);
            let Some(app) =
                app.or_insert_with(|| (!process::is_system_server(pid)).then(App::default))
            else {
                continue;
            };
            app.rounds += 1;
            let recheck = app.rounds.is_multiple_of(ROUNDS_BETWEEN_RECHECKS);
            if recheck {
                app.seen.clear();
            }
            for id in process::thread_ids(pid) {
                if !app.seen.insert(id) {
                    continue;
                }
                let Some(thread) = Thread::read(id) else {
                    continue;
                };
                match change_for(pid, &thread, fast) {
                    Some(change) => {
                        app.threads.keep_choices(&thread, &context.online);
                        app.threads.apply(&thread, change, &context.online);
                    }
                    None => {
                        // It may have had its parent's name when we first saw it.
                        app.threads.release(&thread, &context.online);
                        app.threads.drop_inherited(&thread, &context.online);
                    }
                }
            }
            if recheck {
                app.threads.remove_exited();
            }
        }
    }

    fn revert(&mut self) {
        for (pid, app) in self.apps.drain() {
            if let Some(mut app) = app {
                app.revert(pid);
            }
        }
    }

    fn status(&self) -> String {
        let count: usize = self.apps.values().flatten().map(|app| app.threads.len()).sum();
        format!("{count} threads of the app on screen boosted")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: pid_t, name: &str) -> Thread {
        Thread { id, name: name.to_string(), nice: 0, policy: 0, start_time: 0 }
    }

    #[test]
    fn picks_threads_by_what_they_do() {
        let fast = Some(CpuSet(0xf0));
        let speed_and_cores = |id, name| {
            change_for(1, &thread(id, name), fast).map(|change| (change.min_speed, change.cores))
        };
        assert_eq!(speed_and_cores(1, "com.app"), Some((Some(DRAWING_SPEED), None)));
        assert_eq!(speed_and_cores(2, "RenderThread"), Some((Some(DRAWING_SPEED), None)));
        assert_eq!(speed_and_cores(3, "UnityMain"), Some((Some(GAME_SPEED), fast)));
        assert_eq!(speed_and_cores(4, "RenderThread 1"), Some((Some(GAME_SPEED), fast)));
        assert_eq!(speed_and_cores(5, "Binder:1_1"), None);
    }
}
