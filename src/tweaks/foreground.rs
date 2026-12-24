//! Keeps the busiest threads of the app you're using on the fast cores.
//!
//! How it works: the scheduler moves threads between small and big cores based
//! on recent load. A game thread that rests between frames looks less busy than
//! it is, gets moved to a small core, and misses the next frame. Android lists
//! the processes of the app on screen in a "top-app" group. We read that list
//! every few seconds, restrict the threads that matter to the fast cores, and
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

use super::{Context, Tweak};
use crate::config::Mode;
use crate::process::{self, Thread};
use crate::sched::{Change, Threads};

const TOP_APP: &str = "/dev/cpuset/top-app/cgroup.procs";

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
    changed: Vec<pid_t>,
    rounds: u32,
}

#[derive(Default)]
pub struct Foreground {
    apps: HashMap<pid_t, App>,
    threads: Threads,
    mode: Option<Mode>,
}

fn wanted(pid: pid_t, thread: &Thread, mode: Mode) -> bool {
    match mode {
        Mode::Battery => false,
        Mode::Balanced => GAME_THREADS.iter().any(|name| thread.name.starts_with(name)),
        Mode::Performance => {
            thread.id == pid
                || thread.name.starts_with("RenderThread")
                || GAME_THREADS.iter().any(|name| thread.name.starts_with(name))
        }
    }
}

fn is_useful(context: &Context) -> bool {
    context.screen_on && context.mode != Mode::Battery && context.clusters.is_some()
}

impl Tweak for Foreground {
    fn name(&self) -> &'static str {
        "foreground"
    }

    // Also when nothing is needed, to let go of threads soon after the screen turns off.
    fn runs_every_round(&self) -> bool {
        true
    }

    fn needs_frequent_updates(&self, context: &Context) -> bool {
        is_useful(context)
    }

    fn update(&mut self, context: &Context) {
        let cores = match context.clusters {
            Some(clusters) if is_useful(context) => clusters.performance,
            _ => return self.revert(),
        };
        if self.mode != Some(context.mode) {
            self.revert();
            self.mode = Some(context.mode);
        }

        let list = fs::read_to_string(TOP_APP).unwrap_or_default();
        let on_screen: HashSet<pid_t> =
            list.lines().filter_map(|line| line.trim().parse().ok()).collect();

        let left: Vec<pid_t> =
            self.apps.keys().filter(|pid| !on_screen.contains(pid)).copied().collect();
        for id in left.iter().filter_map(|pid| self.apps.remove(pid)).flat_map(|app| app.changed) {
            self.threads.revert(id);
        }

        let change = Change { cores: Some(cores), ..Change::default() };
        for pid in on_screen {
            // This is in the group too, but `services` handles it.
            if !self.apps.contains_key(&pid) && process::is_system_server(pid) {
                continue;
            }
            let app = self.apps.entry(pid).or_default();
            app.rounds += 1;
            if app.rounds.is_multiple_of(ROUNDS_BETWEEN_RECHECKS) {
                app.seen.clear();
            }
            for id in process::thread_ids(pid) {
                if !app.seen.insert(id) || app.changed.contains(&id) {
                    continue;
                }
                if let Some(thread) = Thread::read(id).filter(|t| wanted(pid, t, context.mode)) {
                    self.threads.apply(&thread, change);
                    app.changed.push(id);
                }
            }
        }
    }

    fn revert(&mut self) {
        self.apps.clear();
        self.threads.revert_all();
    }

    fn status(&self) -> String {
        format!("{} app threads on the fast cores", self.threads.len())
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
