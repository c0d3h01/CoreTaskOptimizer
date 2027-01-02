//! The event loop: decides when tweaks run and makes sure they are undone.
//!
//! Each round is short and the daemon sleeps in between, until the time is up or
//! `events.rs` reports a change. It holds no wakelock, so it does not run while
//! the phone is in deep sleep.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{self, Config, DATA_DIR};
use crate::cpu::{Clusters, Online};
use crate::device::{self, Device, Pause};
use crate::events::Events;
use crate::tweaks::{self, Context, Tweak};
use crate::{control, log, sched, tunables};

/// How often to look for new threads of the app on screen, and for a change of app
/// or screen that `events.rs` missed.
const ACTIVE_INTERVAL: Duration = Duration::from_secs(3);
const IDLE_INTERVAL: Duration = Duration::from_secs(15);
const SCREEN_OFF_INTERVAL: Duration = Duration::from_secs(60);
/// How often to look for restarted services and overwritten settings.
const FULL_SCAN: Duration = Duration::from_secs(60);
const FULL_SCAN_SCREEN_OFF: Duration = Duration::from_secs(300);

pub fn run(module_dir: PathBuf) -> Result<(), String> {
    fs::create_dir_all(DATA_DIR).map_err(|error| format!("cannot create {DATA_DIR}: {error}"))?;
    // First, because a signal from `status` would end the daemon until this is done.
    let mut events = Events::new().map_err(|error| format!("cannot handle signals: {error}"))?;
    // Held until the process ends, so that only one daemon can run.
    let _lock = lock()?;

    tunables::restore_leftovers();

    let clusters = Clusters::detect();
    log!("Started version {}", env!("CARGO_PKG_VERSION"));
    log!("{}", device::describe());
    match clusters {
        Some(cores) => {
            log!("Efficiency cores: {}, performance cores: {}", cores.efficiency, cores.performance)
        }
        None => log!("All cores are about equal, so core placement stays off"),
    }
    stay_in_background(clusters);

    let mut daemon = Daemon::new(clusters);
    for path in daemon.device.backlights().iter().map(String::as_str).chain([tweaks::TOP_APP]) {
        events.watch(path);
    }
    // Without this, keep looking often, so that disabling the module still works soon.
    daemon.told_of_edits = module_dir.to_str().is_some_and(|dir| {
        events.watch_names(&[dir, DATA_DIR], &["disable", "remove", config::FILE])
    });
    let reason = loop {
        if module_is_off(&module_dir) {
            break "module disabled or removed";
        }
        let (interval, follow_apps) = daemon.round();
        match events.wait(interval, follow_apps) {
            Some(libc::SIGHUP) => daemon.reload(),
            Some(libc::SIGUSR1) => daemon.write_status(),
            Some(_) => break "asked to stop",
            None => {}
        }
    };
    daemon.revert();
    tunables::forget_notes();
    log!("Stopped and restored the original settings ({reason})");
    Ok(())
}

/// Root managers mark a module this way; without this, changes would stay until reboot.
fn module_is_off(module_dir: &Path) -> bool {
    module_dir.join("disable").exists() || module_dir.join("remove").exists()
}

struct Daemon {
    clusters: Option<Clusters>,
    device: Device,
    config: Config,
    config_problems: Vec<String>,
    config_modified: Option<std::time::SystemTime>,
    tweaks: Vec<Box<dyn Tweak>>,
    /// Why boosts were paused in the last round. `None` before the first one.
    pause: Option<Option<Pause>>,
    last_full_scan: Option<Instant>,
    /// Whether `events.rs` reports new settings and the module being disabled.
    told_of_edits: bool,
}

impl Daemon {
    fn new(clusters: Option<Clusters>) -> Self {
        // Looked up first, so that an edit in between is noticed in the next round.
        let config_modified = config::modified();
        let (config, config_problems) = load_config();
        Self {
            clusters,
            device: Device::detect(),
            config_modified,
            tweaks: tweaks::enabled(&config),
            config,
            config_problems,
            pause: None,
            last_full_scan: None,
            told_of_edits: false,
        }
    }

    /// Runs the tweaks that are due. Returns how long to sleep, and whether a change
    /// of app or screen should end the sleep.
    fn round(&mut self) -> (Duration, bool) {
        if config::modified() != self.config_modified {
            self.reload();
        }
        let screen_on = self.device.screen_on();
        let pause = self.device.check_pause(&self.config, screen_on);
        let pause_changed = self.pause.replace(pause) != Some(pause);
        if pause_changed {
            match pause {
                Some(reason) => log!("Boosts paused ({reason:?})"),
                None => log!("Boosts on"),
            }
        }

        let interval = if screen_on { FULL_SCAN } else { FULL_SCAN_SCREEN_OFF };
        let full_scan =
            pause_changed || self.last_full_scan.is_none_or(|last| last.elapsed() >= interval);
        if full_scan {
            self.last_full_scan = Some(Instant::now());
        }

        let context = Context {
            clusters: self.clusters,
            online: Online::default(),
            saving: pause.is_some(),
            screen_on,
        };
        let mut follow_apps = false;
        for tweak in &mut self.tweaks {
            if full_scan || tweak.runs_every_round() {
                tweak.update(&context);
            }
            follow_apps |= tweak.follows_apps(&context);
        }
        let interval = match (screen_on, follow_apps) {
            (true, true) => ACTIVE_INTERVAL,
            // The screen turning on ends the sleep.
            (false, true) if self.told_of_edits => SCREEN_OFF_INTERVAL,
            _ => IDLE_INTERVAL,
        };
        (interval, follow_apps)
    }

    fn reload(&mut self) {
        log!("Reloading config.conf");
        self.revert();
        self.config_modified = config::modified();
        (self.config, self.config_problems) = load_config();
        self.tweaks = tweaks::enabled(&self.config);
        self.device.recheck();
        self.pause = None;
    }

    fn revert(&mut self) {
        for tweak in &mut self.tweaks {
            tweak.revert();
        }
    }

    fn write_status(&self) {
        let mut text = match self.device.pause() {
            Some(reason) => format!("Boosts:   paused ({reason:?})\n"),
            None => "Boosts:   on\n".to_string(),
        };
        if self.device.backlights().is_empty() {
            text += "Screen:   state unknown, assumed on\n";
        }
        for problem in &self.config_problems {
            text += &format!("Settings: {problem}\n");
        }
        text += "\n";
        for tweak in &self.tweaks {
            text += &format!("{:<17} {}\n", tweak.name(), tweak.status());
        }
        // Written elsewhere first, so that a reader never sees half of it.
        let partial = config::data_file("status.new");
        if fs::write(&partial, text).is_ok() {
            let _ = fs::rename(partial, control::status_file());
        }
    }
}

fn load_config() -> (Config, Vec<String>) {
    let (config, problems) = config::load();
    for problem in &problems {
        log!("{}: {problem}", config::FILE);
    }
    (config, problems)
}

fn lock() -> Result<File, String> {
    let path = control::pid_file();
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    // The other commands hold the lock for a moment when they look for the daemon.
    if control::wait_for(|| file.try_lock().ok()).is_none() {
        return Err("the daemon is already running".to_string());
    }
    let _ = file.set_len(0);
    let _ = write!(file, "{}", std::process::id());
    Ok(file)
}

/// Keeps the daemon itself out of the way.
fn stay_in_background(clusters: Option<Clusters>) {
    // When the Action button starts us, we are in the groups of the root manager's app,
    // and would count as part of the app on screen.
    for group in ["/dev/cpuset", "/dev/cpuctl", "/dev/stune"] {
        let _ = fs::write(format!("{group}/cgroup.procs"), std::process::id().to_string());
    }
    // SAFETY: plain values only.
    unsafe {
        // Let the kernel combine our wake-ups with others within half a second.
        libc::prctl(libc::PR_SET_TIMERSLACK, 500_000_000 as libc::c_ulong, 0, 0, 0);
        // Detach from the shell that started us.
        libc::setsid();
    }
    let _ = sched::set_nice(0, 10);
    if let Some(cores) = clusters {
        let _ = sched::set_affinity(0, cores.efficiency);
    }
}
