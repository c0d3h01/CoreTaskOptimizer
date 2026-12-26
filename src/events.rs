//! What ends the daemon's sleep early: signals, and writes to watched files.
//!
//! Android puts an app on screen by writing to the files of a process group, and
//! turns the screen on by writing its brightness. The kernel reports such writes
//! through inotify, so the daemon can react at once without checking all the time.
//! Changes that a driver makes by itself are not reported, so the daemon also
//! has to look at regular intervals.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

/// Writes come in bursts, such as when the brightness fades. After reacting to the
/// first one, wait this long before the next, which then covers all the others.
const PAUSE_AFTER_WRITE: Duration = Duration::from_millis(250);

pub struct Events {
    signals: OwnedFd,
    /// `None` if the kernel doesn't support it.
    writes: Option<OwnedFd>,
    woken_by_write: bool,
}

impl Events {
    /// From here on, signals only arrive through `wait`.
    pub fn new() -> io::Result<Self> {
        Ok(Self { signals: block_signals()?, writes: inotify().ok(), woken_by_write: false })
    }

    /// Watches a file, or the files directly inside a directory, if it exists.
    pub fn watch(&self, path: &str) {
        if let (Some(fd), Ok(path)) = (&self.writes, CString::new(path)) {
            // SAFETY: the path is a valid C string during the call.
            unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), libc::IN_MODIFY) };
        }
    }

    /// Sleeps until a signal arrives, the time is up or, with `follow_writes`,
    /// something writes to a watched file. Returns the signal.
    pub fn wait(&mut self, timeout: Duration, follow_writes: bool) -> Option<i32> {
        if std::mem::take(&mut self.woken_by_write) {
            // Writes in the meantime stay queued and end the second sleep at once.
            let signal = self.sleep(PAUSE_AFTER_WRITE, false);
            if signal.is_some() {
                return signal;
            }
        }
        self.sleep(timeout, follow_writes)
    }

    fn sleep(&mut self, timeout: Duration, follow_writes: bool) -> Option<i32> {
        let poll = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // The kernel skips negative descriptors.
        let writes = self.writes.as_ref().filter(|_| follow_writes).map_or(-1, |fd| fd.as_raw_fd());
        let mut polls = [poll(self.signals.as_raw_fd()), poll(writes)];
        // SAFETY: the pointer and the length describe `polls`.
        if unsafe { libc::poll(polls.as_mut_ptr(), 2, timeout.as_millis() as i32) } <= 0 {
            return None;
        }
        if polls[1].revents != 0 {
            discard_all(writes);
            self.woken_by_write = true;
        }
        read_signal(self.signals.as_raw_fd())
    }
}

/// Receives signals as data, so that they can never interrupt a change halfway.
fn block_signals() -> io::Result<OwnedFd> {
    // SAFETY: the set is initialized by sigemptyset before use, and the new
    // descriptor is owned by nothing else.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGUSR1] {
            libc::sigaddset(&mut set, signal);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        owned(libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK))
    }
}

fn inotify() -> io::Result<OwnedFd> {
    // SAFETY: the new descriptor is owned by nothing else.
    unsafe { owned(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK)) }
}

/// SAFETY: a valid `fd` must not be owned by anything else.
unsafe fn owned(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Empties the queue. Which file it was doesn't matter: a round checks them all.
fn discard_all(fd: RawFd) {
    let mut buffer = [0u8; 4096];
    // SAFETY: the pointer and the length describe `buffer`. The descriptor doesn't
    // block, so this ends when the queue is empty.
    while unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
}

fn read_signal(fd: RawFd) -> Option<i32> {
    // SAFETY: the struct is plain data and valid for the size given.
    unsafe {
        let mut info: libc::signalfd_siginfo = std::mem::zeroed();
        let size = size_of::<libc::signalfd_siginfo>();
        let read = libc::read(fd, (&raw mut info).cast(), size);
        (read == size as isize).then_some(info.ssi_signo as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;

    #[test]
    fn a_write_ends_the_sleep_once() {
        let dir = std::env::temp_dir().join(format!("cto-{}-events", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tasks");
        fs::write(&file, "1").unwrap();
        let mut events = Events::new().unwrap();
        events.watch(dir.to_str().unwrap());
        events.watch("/nonexistent");
        let mut woken_early = |follow_writes| {
            let start = Instant::now();
            assert_eq!(events.wait(Duration::from_millis(600), follow_writes), None);
            start.elapsed() < Duration::from_millis(500)
        };

        fs::write(&file, "2").unwrap();
        assert!(!woken_early(false));
        // Still queued from before.
        assert!(woken_early(true));
        assert!(!woken_early(true));
        fs::remove_dir_all(dir).unwrap();
    }
}
