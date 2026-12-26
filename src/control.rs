//! The `status`, `set` and `stop` commands, which talk to the running daemon.

use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use crate::config::{self, data_file};
use crate::{daemon, tweaks};

/// The daemon keeps this file locked while it runs. The kernel releases the lock in
/// any case, so a leftover file never looks like a running daemon.
pub fn pid_file() -> PathBuf {
    data_file("daemon.pid")
}

pub fn status_file() -> PathBuf {
    data_file("status")
}

fn running_pid() -> Option<libc::pid_t> {
    let file = File::open(pid_file()).ok()?;
    if file.try_lock().is_ok() {
        return None;
    }
    io::read_to_string(&file).ok()?.trim().parse().ok().filter(|&pid| pid > 0)
}

fn signal(pid: libc::pid_t, signal: i32) -> Result<(), String> {
    // SAFETY: plain values only.
    if unsafe { libc::kill(pid, signal) } == 0 {
        Ok(())
    } else {
        Err(format!("cannot signal the daemon: {}", io::Error::last_os_error()))
    }
}

/// Checks every 50 ms, for up to 5 seconds.
fn wait_for<T>(mut check: impl FnMut() -> Option<T>) -> Option<T> {
    (0..100).find_map(|_| {
        sleep(Duration::from_millis(50));
        check()
    })
}

pub fn status() -> Result<(), String> {
    let pid = running_pid().ok_or("The daemon is not running")?;
    let _ = fs::remove_file(status_file());
    signal(pid, libc::SIGUSR1)?;
    let text = wait_for(|| fs::read_to_string(status_file()).ok())
        .ok_or("The daemon is running but did not answer")?;
    println!("Running, PID {pid}, version {}\n{text}", env!("CARGO_PKG_VERSION"));
    Ok(())
}

/// Changes `config.conf` and prints the names of the tweaks that are on. This is how
/// AndroidTweaker passes on its profile and learns which settings to leave to us.
pub fn set(settings: &[String]) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    if program.parent().is_some_and(daemon::module_is_off) {
        return Err("The module is disabled".to_string());
    }
    let (config, changed) = config::change(settings)?;
    // Without a running daemon, it reads the file when it starts.
    if let Some(pid) = running_pid().filter(|_| changed) {
        signal(pid, libc::SIGHUP)?;
    }
    let names: Vec<_> = tweaks::enabled(&config).iter().map(|tweak| tweak.name()).collect();
    println!("{}", names.join(" "));
    Ok(())
}

pub fn stop() -> Result<(), String> {
    let Some(pid) = running_pid() else {
        println!("The daemon is not running");
        return Ok(());
    };
    signal(pid, libc::SIGTERM)?;
    wait_for(|| running_pid().is_none().then_some(())).ok_or("The daemon did not stop")?;
    println!("Stopped");
    Ok(())
}
