//! The `status` and `stop` commands, which talk to the running daemon.

use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use crate::config::data_file;

pub fn pid_file() -> PathBuf {
    data_file("daemon.pid")
}

pub fn status_file() -> PathBuf {
    data_file("status")
}

/// The daemon holds this lock while it runs. The kernel releases it in any case,
/// so a leftover file never looks like a running daemon.
pub fn try_lock(file: &File) -> bool {
    // SAFETY: the descriptor is valid while `file` is borrowed.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn running_pid() -> Option<libc::pid_t> {
    let file = File::open(pid_file()).ok()?;
    if try_lock(&file) {
        return None;
    }
    fs::read_to_string(pid_file()).ok()?.trim().parse().ok().filter(|&pid| pid > 0)
}

fn signal(pid: libc::pid_t, signal: i32) -> Result<(), String> {
    // SAFETY: plain values only.
    if unsafe { libc::kill(pid, signal) } == 0 {
        Ok(())
    } else {
        Err(format!("cannot signal the daemon: {}", std::io::Error::last_os_error()))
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
