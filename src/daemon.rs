//! The event loop: decides when tweaks run and makes sure they are undone.
//!
//! Each round is short and the daemon sleeps in between. It holds no wakelock,
//! so it does not run while the phone is in deep sleep.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{self, Config, Mode, DATA_DIR};
use crate::cpu::{Clusters, Online};
use crate::device::Device;
use crate::tweaks::{self, Context, Tweak};
use crate::{control, log, sched};

/// How often to follow the foreground app while the screen is on.
const ACTIVE_INTERVAL: Duration = Duration::from_secs(3);
const IDLE_INTERVAL: Duration = Duration::from_secs(15);
/// How often to look for restarted services and overwritten settings.
const FULL_SCAN: Duration = Duration::from_secs(60);
const FULL_SCAN_SCREEN_OFF: Duration = Duration::from_secs(300);

pub fn run(module_dir: PathBuf) -> Result<(), String> {
    fs::create_dir_all(DATA_DIR).map_err(|error| format!("cannot create {DATA_DIR}: {error}"))?;
    // Held until the process ends, so that only one daemon can run.
    let _lock = lock()?;
    let signals = Signals::new().map_err(|error| format!("cannot handle signals: {error}"))?;

    let clusters = Clusters::detect();
    log!("Started version {}", env!("CARGO_PKG_VERSION"));
    match clusters {
        Some(cores) => {
            log!("Efficiency cores: {}, performance cores: {}", cores.efficiency, cores.performance)
        }
        None => log!("All cores are about equal, so core placement stays off"),
    }
    stay_in_background(clusters);

    let mut daemon = Daemon::new(clusters);
    let reason = loop {
        if module_is_off(&module_dir) {
            break "module disabled or removed";
        }
        let interval = daemon.round();
        match signals.wait(interval) {
            Some(libc::SIGHUP) => daemon.reload(),
            Some(libc::SIGUSR1) => daemon.write_status(),
            Some(_) => break "asked to stop",
            None => {}
        }
    };
    daemon.revert();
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
    config_modified: Option<std::time::SystemTime>,
    tweaks: Vec<Box<dyn Tweak>>,
    mode: Option<Mode>,
    last_full_scan: Option<Instant>,
}

impl Daemon {
    fn new(clusters: Option<Clusters>) -> Self {
        let config = config::load();
        Self {
            clusters,
            device: Device::detect(),
            config_modified: config::modified(),
            tweaks: tweaks::enabled(&config),
            config,
            mode: None,
            last_full_scan: None,
        }
    }

    /// Runs the tweaks that are due and returns how long to sleep.
    fn round(&mut self) -> Duration {
        if config::modified() != self.config_modified {
            self.reload();
        }
        let screen_on = self.device.screen_on();
        let mode = self.device.mode(&self.config);
        let mode_changed = self.mode.replace(mode) != Some(mode);
        if mode_changed {
            match self.device.pause() {
                Some(reason) => log!("Mode: {mode:?}, boosts paused ({reason:?})"),
                None => log!("Mode: {mode:?}"),
            }
        }

        let interval = if screen_on { FULL_SCAN } else { FULL_SCAN_SCREEN_OFF };
        let full_scan =
            mode_changed || self.last_full_scan.is_none_or(|last| last.elapsed() >= interval);
        if full_scan {
            self.last_full_scan = Some(Instant::now());
        }

        let context =
            Context { clusters: self.clusters, online: Online::default(), mode, screen_on };
        let mut follow_apps = false;
        for tweak in &mut self.tweaks {
            if full_scan || tweak.runs_every_round() {
                tweak.update(&context);
            }
            follow_apps |= tweak.needs_frequent_updates(&context);
        }
        if follow_apps {
            ACTIVE_INTERVAL
        } else {
            IDLE_INTERVAL
        }
    }

    fn reload(&mut self) {
        log!("Reloading config.conf");
        self.revert();
        self.config = config::load();
        self.config_modified = config::modified();
        self.tweaks = tweaks::enabled(&self.config);
        self.device.recheck();
        self.mode = None;
    }

    fn revert(&mut self) {
        for tweak in &mut self.tweaks {
            tweak.revert();
        }
    }

    fn write_status(&self) {
        let mut text = format!("Profile:  {:?}\n", self.config.profile);
        if let Some(reason) = self.device.pause() {
            text += &format!("Paused:   boosts are off ({reason:?})\n");
        }
        if !self.device.knows_screen() {
            text += "Screen:   state unknown, assumed on\n";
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

fn lock() -> Result<File, String> {
    let path = control::pid_file();
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    if file.try_lock().is_err() {
        return Err("the daemon is already running".to_string());
    }
    let _ = file.set_len(0);
    let _ = write!(file, "{}", std::process::id());
    Ok(file)
}

/// Keeps the daemon itself out of the way.
fn stay_in_background(clusters: Option<Clusters>) {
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

/// Receives signals as data, so that they can never interrupt a change halfway.
struct Signals(OwnedFd);

impl Signals {
    fn new() -> std::io::Result<Self> {
        // SAFETY: the set is initialized by sigemptyset before use, and the new
        // descriptor is owned by nothing else.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGUSR1] {
                libc::sigaddset(&mut set, signal);
            }
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(OwnedFd::from_raw_fd(fd)))
        }
    }

    /// Sleeps until a signal arrives or the time is up.
    fn wait(&self, timeout: Duration) -> Option<i32> {
        let mut poll = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: both structs are valid for the sizes given.
        unsafe {
            if libc::poll(&mut poll, 1, timeout.as_millis() as i32) <= 0 {
                return None;
            }
            let mut info: libc::signalfd_siginfo = std::mem::zeroed();
            let size = size_of::<libc::signalfd_siginfo>();
            let read = libc::read(poll.fd, (&raw mut info).cast(), size);
            (read == size as isize).then_some(info.ssi_signo as i32)
        }
    }
}
