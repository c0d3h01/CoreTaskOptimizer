//! Finding processes and threads in `/proc`.

use std::fs::{self, File};
use std::io::Read;

use libc::pid_t;

/// The kernel cuts names of user processes to 15 characters, and on older
/// kernels those of its own threads too.
const MAX_NAME: usize = 15;

pub struct Process {
    pub pid: pid_t,
    name: String,
    /// File name of a native program. Empty for apps and kernel threads.
    executable: String,
}

impl Process {
    /// Matches the start of the process name, or part of a program's file name.
    pub fn matches(&self, wanted: &str) -> bool {
        starts_with(&self.name, wanted) || self.executable.contains(wanted)
    }
}

/// Prefix match that allows for the kernel having shortened `name`.
fn starts_with(name: &str, wanted: &str) -> bool {
    name.starts_with(wanted) || (name.len() >= MAX_NAME && wanted.starts_with(name))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    pub id: pid_t,
    pub name: String,
    pub nice: i32,
    /// `SCHED_OTHER`, `SCHED_FIFO` and so on.
    pub policy: i32,
    /// Together with the ID this identifies a thread, because IDs are reused.
    pub start_time: u64,
}

impl Thread {
    pub fn read(id: pid_t) -> Option<Self> {
        // `/proc/<id>/stat` has the same fields, but the kernel adds up the CPU time
        // of every thread in the process for it, even when `id` is a single thread.
        let mut buffer = [0; 1024];
        let stat = read_start(&format!("/proc/{id}/task/{id}/stat"), &mut buffer)?;
        Self::parse(id, stat)
    }

    /// Parses a `stat` file; proc(5) describes the fields.
    fn parse(id: pid_t, stat: &[u8]) -> Option<Self> {
        // The kernel can cut a name in the middle of a character.
        let stat = String::from_utf8_lossy(stat);
        // The name is in parentheses and can itself contain any character.
        let (start, end) = (stat.find('(')?, stat.rfind(')')?);
        // proc(5) counts from 1 and the first field here is number 3. Each `nth`
        // continues after the field before it.
        let mut fields = stat.get(end + 1..)?.split_whitespace();
        let nice = fields.nth(19 - 3)?.parse().ok()?;
        let start_time = fields.nth(22 - 20)?.parse().ok()?;
        let policy = fields.nth(41 - 23)?.parse().ok()?;
        Some(Self { id, name: stat.get(start + 1..end)?.to_string(), nice, policy, start_time })
    }

    /// Whether the name starts with one of `names`.
    pub fn is_named(&self, names: &[&str]) -> bool {
        names.iter().any(|name| starts_with(&self.name, name))
    }

    pub fn is_realtime(&self) -> bool {
        self.policy == libc::SCHED_FIFO || self.policy == libc::SCHED_RR
    }
}

/// Reads the start of a small `/proc` file with a single `read`. The kernel
/// produces these files in one piece, so asking for the size and for the end of
/// the file, as `fs::read` does, would double the calls for every thread.
fn read_start<'a>(path: &str, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    let length = File::open(path).ok()?.read(buffer).ok()?;
    buffer.get(..length)
}

fn comm(pid: pid_t) -> Option<String> {
    // Names of kernel threads can be longer than `MAX_NAME`, but not than this.
    let mut buffer = [0; 128];
    let name = read_start(&format!("/proc/{pid}/comm"), &mut buffer)?;
    Some(String::from_utf8_lossy(name).trim_end().to_string())
}

/// The present in the unit of [`Thread::start_time`]: clock ticks since boot.
pub fn now() -> u64 {
    // SAFETY: clock_gettime only writes to the struct we pass.
    unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time);
        let ticks = libc::sysconf(libc::_SC_CLK_TCK) as u64;
        time.tv_sec as u64 * ticks + time.tv_nsec as u64 * ticks / 1_000_000_000
    }
}

fn numeric_entries(dir: &str) -> Vec<pid_t> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

pub fn list() -> Vec<Process> {
    numeric_entries("/proc")
        .into_iter()
        .filter_map(|pid| {
            let name = comm(pid)?;
            // Shared workers run unrelated jobs, so tuning one would have random effects.
            if name.starts_with("kworker/") {
                return None;
            }
            // Native programs have a path here, apps have a package name.
            let mut buffer = [0; 4096];
            let command =
                read_start(&format!("/proc/{pid}/cmdline"), &mut buffer).unwrap_or_default();
            let program = command.split(|&byte| byte == 0).next().unwrap_or_default();
            let program = String::from_utf8_lossy(program);
            let executable = match program.rsplit_once('/') {
                Some((_, file)) if program.starts_with('/') => file.to_string(),
                _ => String::new(),
            };
            Some(Process { pid, name, executable })
        })
        .collect()
}

pub fn thread_ids(pid: pid_t) -> Vec<pid_t> {
    numeric_entries(&format!("/proc/{pid}/task"))
}

pub fn is_system_server(pid: pid_t) -> bool {
    comm(pid).is_some_and(|name| name == "system_server")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_a_difficult_name() {
        let stat = b"42 (a) b (c) S 1 1 1 0 -1 0 0 0 0 0 1 2 3 4 10 -10 5 0 777 0 0 0 0 0 0 0 0 0 \
                    0 0 0 0 0 0 17 3 0 1 0 0 0";
        let thread = Thread::parse(42, stat).unwrap();
        assert_eq!(thread.name, "a) b (c");
        assert_eq!((thread.nice, thread.policy, thread.start_time), (-10, 1, 777));
        assert!(thread.is_realtime() == (libc::SCHED_FIFO == 1));
        assert_eq!(Thread::parse(1, b"1 (x) S 1"), None);
    }

    #[test]
    fn reads_its_own_threads() {
        let pid = std::process::id() as pid_t;
        assert!(thread_ids(pid).contains(&pid));
        assert!(Thread::read(pid).is_some());
    }

    #[test]
    fn matches_shortened_names() {
        assert!(starts_with("crtc_commit:131", "crtc_commit"));
        assert!(starts_with("kgsl_worker_thr", "kgsl_worker_thread"));
        assert!(!starts_with("kgsl", "kgsl_worker_thread"));
        assert!(!starts_with("my_crtc_commit", "crtc_commit"));
    }

    #[test]
    fn reads_names_cut_inside_a_character() {
        let mut stat = b"42 (".to_vec();
        stat.extend(&"ab\u{6e38}\u{620f}\u{7ebf}\u{7a0b}\u{6c60}".as_bytes()[..MAX_NAME]);
        stat.extend(b") S 1 1 1 0 -1 0 0 0 0 0 1 2 3 4 20 0 5 0 777 0 0 0 0 0 0 0 0 0 ");
        stat.extend(b"0 0 0 0 0 0 17 3 0 0 0 0 0");
        assert_eq!(Thread::parse(42, &stat).unwrap().start_time, 777);
    }
}
