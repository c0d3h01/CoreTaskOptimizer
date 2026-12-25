//! Keeps the busiest threads of the app you're using on the fast cores.
//!
//! How it works: the scheduler moves threads between small and big cores based
//! on recent load. A game thread that rests between frames looks less busy than
//! it is, gets moved to a small core, and misses the next frame. Android lists
//! the processes of the app on screen in a "top-app" group. We read that list
//! when it changes and every few seconds, restrict the threads that matter to the fast cores, and
//! undo it as soon as the app leaves the screen.
//!
//! - Balanced: the main threads of common game engines.
//! - Performance: also each app's main and render thread.
//! - Battery, or screen off: nothing.
//!
//! Limits: needs a phone with different kinds of cores. Threads for which a game
//! picked cores itself are left alone.

use std::collections::{HashMap, HashSet};
use std::fs;

use libc::pid_t;

use super::{Context, Tweak, TOP_APP};
use crate::config::Mode;
use crate::process::{self, Thread};
use crate::sched::{Change, Threads};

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

/// Threads get their names after they start, so look at all of them again now and then.
const ROUNDS_BETWEEN_RECHECKS: u32 = 5;

#[derive(Default)]
struct App {
    seen: HashSet<pid_t>,
    threads: Threads,
    rounds: u32,
}

#[derive(Default)]
pub struct Foreground {
    /// `None` for a process in the group that isn't ours to change.
    apps: HashMap<pid_t, Option<App>>,
    mode: Option<Mode>,
}

fn wanted(pid: pid_t, thread: &Thread, mode: Mode) -> bool {
    let game = thread.is_named(GAME_THREADS);
    match mode {
        Mode::Battery => false,
        Mode::Balanced => game,
        Mode::Performance => game || thread.id == pid || thread.name.starts_with("RenderThread"),
    }
}

/// Whether there is anything to do while the screen is on.
fn is_useful(context: &Context) -> bool {
    context.mode != Mode::Battery && context.clusters.is_some()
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
        is_useful(context)
    }

    fn update(&mut self, context: &Context) {
        let cores = match context.clusters {
            Some(clusters) if context.screen_on && is_useful(context) => clusters.performance,
            _ => return self.revert(),
        };
        if self.mode != Some(context.mode) {
            self.revert();
            self.mode = Some(context.mode);
        }

        let list = fs::read_to_string(format!("{TOP_APP}/cgroup.procs")).unwrap_or_default();
        let on_screen: HashSet<pid_t> =
            list.lines().filter_map(|line| line.trim().parse().ok()).collect();

        self.apps.retain(|pid, app| {
            let stays = on_screen.contains(pid);
            if let Some(app) = app.as_mut().filter(|_| !stays) {
                app.threads.revert_all();
            }
            stays
        });

        let change = Change { cores: Some(cores), ..Change::default() };
        for pid in on_screen {
            // `system_server` is in the group too, but `services` handles it.
            let app = self.apps.entry(pid);
            let Some(app) =
                app.or_insert_with(|| (!process::is_system_server(pid)).then(App::default))
            else {
                continue;
            };
            app.rounds += 1;
            if app.rounds.is_multiple_of(ROUNDS_BETWEEN_RECHECKS) {
                app.seen.clear();
            }
            for id in process::thread_ids(pid) {
                if !app.seen.insert(id) {
                    continue;
                }
                if let Some(thread) = Thread::read(id).filter(|t| wanted(pid, t, context.mode)) {
                    app.threads.apply(&thread, change, &context.online);
                }
            }
        }
    }

    fn revert(&mut self) {
        for mut app in self.apps.drain().filter_map(|(_, app)| app) {
            app.threads.revert_all();
        }
    }

    fn status(&self) -> String {
        let count: usize = self.apps.values().flatten().map(|app| app.threads.len()).sum();
        format!("{count} app threads on the fast cores")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: pid_t, name: &str) -> Thread {
        Thread { id, name: name.to_string(), nice: 0, policy: 0, start_time: 0 }
    }

    #[test]
    fn picks_threads_by_mode() {
        let (main, render, unity) =
            (thread(1, "com.app"), thread(2, "RenderThread"), thread(3, "UnityMain"));
        let picks = |mode| [&main, &render, &unity].map(|t| wanted(1, t, mode));
        assert_eq!(picks(Mode::Battery), [false, false, false]);
        assert_eq!(picks(Mode::Balanced), [false, false, true]);
        assert_eq!(picks(Mode::Performance), [true, true, true]);
    }
}
