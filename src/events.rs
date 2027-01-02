//! What ends the daemon's sleep early: signals, and changes to watched files.
//!
//! Android puts an app on screen by writing to the files of a process group, and
//! turns the screen on by writing its brightness. The kernel reports such writes
//! through inotify, so the daemon can react at once without checking all the time.
//! Changes that a driver makes by itself are not reported, so the daemon also
//! has to look at regular intervals.
//!
//! The same way it notices when the user edits the settings or disables the module.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

/// Writes come in bursts, such as when the brightness fades. After reacting to the
/// first one, wait this long before the next, which then covers all the others.
const PAUSE_AFTER_WRITE: Duration = Duration::from_millis(250);

pub struct Events {
    signals: OwnedFd,
    /// `None` if the kernel doesn't support it.
    writes: Option<OwnedFd>,
    /// Like `writes`, for the files in `names`, and always followed.
    names_fd: Option<OwnedFd>,
    names: &'static [&'static str],
    woken_by_name: bool,
    woken_by_write: bool,
}

impl Events {
    /// From here on, signals only arrive through `wait`.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            signals: block_signals()?,
            writes: inotify().ok(),
            names_fd: inotify().ok(),
            names: &[],
            woken_by_name: false,
            woken_by_write: false,
        })
    }

    /// Watches a file, or the files directly inside a directory, if it exists.
    pub fn watch(&self, path: &str) {
        add_watch(&self.writes, path, libc::IN_MODIFY);
    }

    /// Watches for files with one of these names to appear or change in `dirs`.
    /// Directories, because editors often replace a file instead of writing to it.
    /// Returns whether it works for all of them.
    pub fn watch_names(&mut self, dirs: &[&str], names: &'static [&'static str]) -> bool {
        self.names = names;
        // `IN_CLOSE`, because `touch` creates a file without opening it for writing.
        // Not `IN_CREATE`, which comes before the contents.
        let mask = libc::IN_CLOSE | libc::IN_MOVED_TO | libc::IN_ATTRIB;
        dirs.iter().all(|dir| add_watch(&self.names_fd, dir, mask))
    }

    /// Sleeps until a signal arrives, a file from `watch_names` changes, the time is
    /// up or, with `follow_writes`, something writes to a file from `watch`. Returns
    /// the signal.
    pub fn wait(&mut self, timeout: Duration, follow_writes: bool) -> Option<i32> {
        if std::mem::take(&mut self.woken_by_write) {
            // Writes in the meantime stay queued and end the second sleep at once.
            let signal = self.sleep(PAUSE_AFTER_WRITE, false);
            if signal.is_some() || self.woken_by_name {
                return signal;
            }
        }
        self.sleep(timeout, follow_writes)
    }

    fn sleep(&mut self, timeout: Duration, follow_writes: bool) -> Option<i32> {
        let poll = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // The kernel skips negative descriptors.
        let writes = self.writes.as_ref().filter(|_| follow_writes).map_or(-1, |fd| fd.as_raw_fd());
        let names = self.names_fd.as_ref().map_or(-1, |fd| fd.as_raw_fd());
        let mut polls = [poll(self.signals.as_raw_fd()), poll(writes), poll(names)];
        let end = Instant::now() + timeout;
        self.woken_by_name = false;
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
            // SAFETY: the pointer and the length describe `polls`.
            if unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, left) } <= 0 {
                return None;
            }
            if polls[1].revents != 0 {
                discard_all(writes);
                self.woken_by_write = true;
            }
            self.woken_by_name = polls[2].revents != 0 && mentions(names, self.names);
            // Otherwise it was another file there, such as our own log.
            if self.woken_by_name || polls[0].revents != 0 || polls[1].revents != 0 {
                return read_signal(self.signals.as_raw_fd());
            }
        }
    }
}

fn add_watch(fd: &Option<OwnedFd>, path: &str, mask: u32) -> bool {
    let (Some(fd), Ok(path)) = (fd, CString::new(path)) else {
        return false;
    };
    // SAFETY: the path is a valid C string during the call.
    unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) >= 0 }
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

/// Empties the queue. Returns whether it has a file with one of these names.
fn mentions(fd: RawFd, names: &[&str]) -> bool {
    const HEADER: usize = size_of::<libc::inotify_event>();
    let mut found = false;
    let mut buffer = [0u8; 4096];
    loop {
        // SAFETY: the pointer and the length describe `buffer`.
        let length = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        let Some(mut events) = usize::try_from(length).ok().and_then(|length| buffer.get(..length))
        else {
            return found;
        };
        if events.is_empty() {
            return found;
        }
        // Each event is a header, which ends with the length of the name, and the
        // name, filled up with zeros.
        while let Some((header, rest)) = events.split_at_checked(HEADER) {
            let length = header.last_chunk().map_or(0, |bytes| u32::from_ne_bytes(*bytes));
            let Some((name, next)) = rest.split_at_checked(length as usize) else {
                break;
            };
            let name = name.split(|&byte| byte == 0).next().unwrap_or_default();
            found |= names.iter().any(|wanted| wanted.as_bytes() == name);
            events = next;
        }
    }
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
    use std::os::unix::fs::OpenOptionsExt;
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

    #[test]
    fn only_the_named_files_end_the_sleep() {
        let dir = std::env::temp_dir().join(format!("cto-{}-names", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut events = Events::new().unwrap();
        assert!(events.watch_names(&[dir.to_str().unwrap()], &["config.conf", "disable"]));
        let mut woken_early = || {
            let start = Instant::now();
            assert_eq!(events.wait(Duration::from_millis(600), false), None);
            start.elapsed() < Duration::from_millis(500)
        };

        fs::write(dir.join("daemon.log"), "1").unwrap();
        assert!(!woken_early());
        fs::write(dir.join("config.conf"), "1").unwrap();
        assert!(woken_early());
        fs::write(dir.join("config.tmp"), "2").unwrap();
        fs::rename(dir.join("config.tmp"), dir.join("config.conf")).unwrap();
        assert!(woken_early());
        // Like the root managers do: created, but never written to.
        fs::File::create(dir.join("disable")).unwrap();
        assert!(woken_early());
        // Like `touch` does: not even opened for writing.
        fs::remove_file(dir.join("disable")).unwrap();
        let mut touch = fs::OpenOptions::new();
        touch.read(true).custom_flags(libc::O_CREAT).open(dir.join("disable")).unwrap();
        assert!(woken_early());
        assert!(!woken_early());

        // Also right after a write, when the daemon waits for more of them.
        fs::create_dir(dir.join("group")).unwrap();
        events.watch(dir.join("group").to_str().unwrap());
        fs::write(dir.join("group/tasks"), "1").unwrap();
        events.wait(Duration::from_secs(5), true);
        fs::write(dir.join("config.conf"), "3").unwrap();
        let start = Instant::now();
        events.wait(Duration::from_secs(5), false);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!events.watch_names(&["/nonexistent"], &[]));
        fs::remove_dir_all(dir).unwrap();
    }
}
