//! Finding processes and threads in `/proc`.

use std::fs;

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
pub fn starts_with(name: &str, wanted: &str) -> bool {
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
        Self::parse(id, &fs::read_to_string(format!("/proc/{id}/task/{id}/stat")).ok()?)
    }

    /// Parses a `stat` file; proc(5) describes the fields.
    fn parse(id: pid_t, stat: &str) -> Option<Self> {
        // The name is in parentheses and can itself contain any character.
        let (start, end) = (stat.find('(')?, stat.rfind(')')?);
        let fields: Vec<&str> = stat.get(end + 1..)?.split_whitespace().collect();
        // proc(5) counts from 1 and the first field here is number 3.
        let field = |number: usize| fields.get(number - 3);
        Some(Self {
            id,
            name: stat.get(start + 1..end)?.to_string(),
            nice: field(19)?.parse().ok()?,
            policy: field(41)?.parse().ok()?,
            start_time: field(22)?.parse().ok()?,
        })
    }

    pub fn is_realtime(&self) -> bool {
        self.policy == libc::SCHED_FIFO || self.policy == libc::SCHED_RR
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
            let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim_end().to_string();
            // Shared workers run unrelated jobs, so tuning one would have random effects.
            if name.starts_with("kworker/") {
                return None;
            }
            // Native programs have a path here, apps have a package name.
            let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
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
    fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|name| name.trim() == "system_server")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_a_difficult_name() {
        let stat = "42 (a) b (c) S 1 1 1 0 -1 0 0 0 0 0 1 2 3 4 10 -10 5 0 777 0 0 0 0 0 0 0 0 0 \
                    0 0 0 0 0 0 17 3 0 1 0 0 0";
        let thread = Thread::parse(42, stat).unwrap();
        assert_eq!(thread.name, "a) b (c");
        assert_eq!((thread.nice, thread.policy, thread.start_time), (-10, 1, 777));
        assert!(thread.is_realtime() == (libc::SCHED_FIFO == 1));
        assert_eq!(Thread::parse(1, "1 (x) S 1"), None);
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
}
