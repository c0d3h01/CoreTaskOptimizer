//! Per-thread scheduling changes that can be undone.

use std::collections::HashMap;
use std::io;

use libc::{c_int, c_long, pid_t};

use crate::cpu::CpuSet;
use crate::process::Thread;

/// What to change about a thread. Nothing is changed by default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    /// CPU share: -20 is the most, 19 the least. A negative value only ever
    /// raises a thread and a positive one only lowers it.
    pub nice: Option<i32>,
    /// Run ahead of all normal threads, with this `SCHED_FIFO` priority.
    pub realtime: Option<i32>,
    /// Restrict the thread to these cores.
    pub cores: Option<CpuSet>,
    /// Use storage only when nothing else does.
    pub idle_io: bool,
}

struct Record {
    start_time: u64,
    requested: Change,
    /// Original values of what was really changed.
    nice: Option<i32>,
    policy: Option<c_int>,
    affinity: Option<CpuSet>,
    io_priority: Option<c_int>,
}

impl Record {
    /// Sets the requested nice value unless the thread's own is at least as strong.
    fn adjust_nice(&mut self, thread: &Thread) {
        // Real-time threads ignore nice.
        if thread.is_realtime() {
            return;
        }
        let wanted = self.requested.nice.filter(|&nice| is_stronger(nice, thread.nice));
        if wanted.is_some_and(|nice| set_nice(thread.id, nice).is_ok()) {
            self.nice.get_or_insert(thread.nice);
        }
    }
}

/// Every thread changed by one tweak, with its original settings.
#[derive(Default)]
pub struct Threads {
    records: HashMap<pid_t, Record>,
}

impl Threads {
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Applies `change`, replacing an earlier one for the same thread. Safe to
    /// repeat, and worth repeating for `nice`: while an app calls a service,
    /// Android's binder driver lends it the app's priority and then puts back the
    /// value from before the call, which can undo ours.
    ///
    /// Failures are skipped: threads exit at any time, and the kernel pins some
    /// of its own to fixed cores.
    pub fn apply(&mut self, thread: &Thread, change: Change) {
        if let Some(record) = self.records.get_mut(&thread.id) {
            if record.start_time == thread.start_time {
                if record.requested == change {
                    record.adjust_nice(thread);
                    return;
                }
                self.revert(thread.id);
                // Compare with the restored settings, not the changed ones.
                if let Some(restored) = Thread::read(thread.id) {
                    self.apply_new(&restored, change);
                }
                return;
            }
        }
        self.apply_new(thread, change);
    }

    fn apply_new(&mut self, thread: &Thread, change: Change) {
        let id = thread.id;
        let mut record = Record {
            start_time: thread.start_time,
            requested: change,
            nice: None,
            policy: None,
            affinity: None,
            io_priority: None,
        };

        record.adjust_nice(thread);
        // Threads that are already real-time have what they need.
        if let Some(priority) = change.realtime.filter(|_| !thread.is_realtime()) {
            if set_policy(id, libc::SCHED_FIFO, priority).is_ok() {
                record.policy = Some(thread.policy);
            }
        }
        if let Some(cores) = change.cores {
            // A thread that is already restricted chose its cores for a reason.
            let current = affinity(id).ok();
            let online = CpuSet::read("/sys/devices/system/cpu/online");
            if let (Some(current), Some(online)) = (current, online) {
                if current.contains(online) && set_affinity(id, cores).is_ok() {
                    record.affinity = Some(current);
                }
            }
        }
        if change.idle_io {
            if let Ok(original) = io_priority(id) {
                if set_io_priority(id, IO_CLASS_IDLE).is_ok() {
                    record.io_priority = Some(original);
                }
            }
        }
        self.records.insert(id, record);
    }

    pub fn revert(&mut self, id: pid_t) {
        let Some(record) = self.records.remove(&id) else {
            return;
        };
        // The ID may belong to a new thread by now.
        if Thread::read(id).map(|thread| thread.start_time) != Some(record.start_time) {
            return;
        }
        if let Some(policy) = record.policy {
            let _ = set_policy(id, policy, 0);
        }
        if let Some(nice) = record.nice {
            let _ = set_nice(id, nice);
        }
        if record.affinity.is_some() {
            // It could use every core before. Cores that were offline then count too.
            let _ = set_affinity(id, CpuSet(u64::MAX));
        }
        if let Some(priority) = record.io_priority {
            let _ = set_io_priority(id, priority);
        }
    }

    pub fn revert_all(&mut self) {
        for id in self.records.keys().copied().collect::<Vec<_>>() {
            self.revert(id);
        }
    }

    /// Forgets threads that no longer exist.
    pub fn remove_exited(&mut self) {
        self.records.retain(|&id, record| {
            Thread::read(id).is_some_and(|thread| thread.start_time == record.start_time)
        });
    }
}

fn is_stronger(wanted: i32, current: i32) -> bool {
    if wanted < 0 {
        wanted < current
    } else {
        wanted > current
    }
}

const IO_WHO_PROCESS: c_int = 1;
const IO_CLASS_IDLE: c_int = 3 << 13;

fn check(result: c_long) -> io::Result<c_long> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

pub fn set_nice(id: pid_t, nice: i32) -> io::Result<()> {
    // SAFETY: plain values only.
    check(unsafe { libc::setpriority(libc::PRIO_PROCESS as _, id as _, nice) }.into()).map(drop)
}

fn set_policy(id: pid_t, policy: c_int, priority: c_int) -> io::Result<()> {
    // SAFETY: the struct is plain data and outlives the call.
    unsafe {
        let mut param: libc::sched_param = std::mem::zeroed();
        param.sched_priority = priority;
        check(libc::sched_setscheduler(id, policy, &param).into()).map(drop)
    }
}

// Raw calls, because `cpu_set_t` holds only 32 cores in 32-bit Android programs.
pub fn set_affinity(id: pid_t, cores: CpuSet) -> io::Result<()> {
    // SAFETY: the pointer is valid for the 8 bytes we announce.
    check(unsafe {
        libc::syscall(libc::SYS_sched_setaffinity, id, size_of::<u64>(), &cores.0 as *const u64)
    } as c_long)
    .map(drop)
}

fn affinity(id: pid_t) -> io::Result<CpuSet> {
    let mut bits = 0u64;
    // SAFETY: the pointer is valid for the 8 bytes we announce.
    check(unsafe {
        libc::syscall(libc::SYS_sched_getaffinity, id, size_of::<u64>(), &mut bits as *mut u64)
    } as c_long)?;
    Ok(CpuSet(bits))
}

fn io_priority(id: pid_t) -> io::Result<c_int> {
    // SAFETY: plain values only.
    let value = unsafe { libc::syscall(libc::SYS_ioprio_get, IO_WHO_PROCESS, id) };
    check(value as c_long).map(|value| value as c_int)
}

fn set_io_priority(id: pid_t, priority: c_int) -> io::Result<()> {
    // SAFETY: plain values only.
    let result = unsafe { libc::syscall(libc::SYS_ioprio_set, IO_WHO_PROCESS, id, priority) };
    check(result as c_long).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_weakens_a_priority() {
        assert!(is_stronger(-10, 0));
        assert!(!is_stronger(-10, -16));
        assert!(is_stronger(5, 0));
        assert!(!is_stronger(5, 10));
    }

    #[test]
    fn restores_a_changed_thread() {
        // Lowering our own priority needs no root.
        let id = unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
        let before = Thread::read(id).unwrap();
        let cores = affinity(id).unwrap();
        let mut threads = Threads::default();
        let one = CpuSet(1 << cores.0.trailing_zeros());
        threads.apply(&before, Change { cores: Some(one), ..Change::default() });
        assert_eq!(affinity(id).unwrap(), one);
        threads.revert_all();
        assert_eq!(affinity(id).unwrap(), cores);
        assert_eq!(threads.len(), 0);
    }
}
