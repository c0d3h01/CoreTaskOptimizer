//! Per-thread scheduling changes that can be undone.

use std::collections::HashMap;
use std::io;

use libc::{c_int, c_long, pid_t};

use crate::cpu::{CpuSet, Online};
use crate::process::{self, Thread};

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
    /// Run at least at this speed while busy, in percent of the fastest core.
    pub min_speed: Option<u32>,
    /// Use storage only when nothing else does.
    pub idle_io: bool,
}

struct Record {
    start_time: u64,
    /// When we changed it, in the same unit.
    changed: u64,
    requested: Change,
    /// Original values of what was really changed.
    nice: Option<i32>,
    policy: Option<c_int>,
    io_priority: Option<c_int>,
    min_speed: Option<u32>,
    /// Whether we restricted the cores. Only threads that could use all are.
    restricted: bool,
    /// Whether `apply` found the thread since the last `remove_exited`.
    seen: bool,
}

impl Record {
    /// Whether `id` is still the thread we changed, because IDs are reused.
    fn is_alive(&self, id: pid_t) -> bool {
        Thread::read(id).is_some_and(|thread| thread.start_time == self.start_time)
    }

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

    /// Forgets limits that the thread has replaced with its own since we set them.
    fn keep_choices(&mut self, id: pid_t, online: &Online) {
        self.restricted = self.restricted
            && self
                .requested
                .cores
                .zip(affinity(id).ok())
                .is_some_and(|(ours, actual)| is_our_limit(ours, actual, online.get()));
    }

    /// Puts the original values back. The caller knows that `id` is still this thread.
    fn restore(self, id: pid_t) {
        if let Some(policy) = self.policy {
            let _ = set_policy(id, policy, 0);
        }
        if let Some(nice) = self.nice {
            let _ = set_nice(id, nice);
        }
        if self.restricted {
            // It could use every core before. Cores that were offline then count too.
            let _ = set_affinity(id, CpuSet(u64::MAX));
        }
        if let Some(priority) = self.io_priority {
            let _ = set_io_priority(id, writable_io_priority(priority));
        }
        if let Some(speed) = self.min_speed {
            // Unless something else picked another one since.
            if min_speed(id).ok() == self.requested.min_speed.map(speed_units) {
                let _ = set_min_speed(id, speed);
            }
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
    pub fn apply(&mut self, thread: &Thread, change: Change, online: &Online) {
        let known = self.records.get_mut(&thread.id);
        match known.filter(|record| record.start_time == thread.start_time) {
            Some(record) if record.requested == change => {
                record.seen = true;
                record.adjust_nice(thread);
            }
            Some(_) => {
                self.release(thread, online);
                // Compare with the restored settings, not the changed ones.
                if let Some(restored) = Thread::read(thread.id) {
                    self.apply_new(&restored, change, online);
                }
            }
            None => {
                self.drop_inherited(thread, online);
                // Its own settings, not the inherited ones, are what we go back to.
                if let Some(thread) = Thread::read(thread.id) {
                    self.apply_new(&thread, change, online);
                }
            }
        }
    }

    /// Undoes our change to a thread, if there is one, and forgets it. Cores and a
    /// minimum speed that the app picked since then stay.
    pub fn release(&mut self, thread: &Thread, online: &Online) {
        let id = thread.id;
        let record = self.records.remove(&id);
        if let Some(mut record) = record.filter(|record| record.start_time == thread.start_time) {
            record.keep_choices(id, online);
            record.restore(id);
        }
    }

    /// Notices which threads picked their own cores after we did, so that they keep
    /// them. Call it while their group may use all cores: in another group the kernel
    /// reports fewer, which looks like a choice.
    pub fn keep_choices(&mut self, online: &Online) {
        // An ID that was reused does no harm: `restore` is never called for its record.
        for (&id, record) in self.records.iter_mut().filter(|(_, record)| record.restricted) {
            record.keep_choices(id, online);
        }
    }

    /// Lifts limits from a thread that got them only because one of ours started it:
    /// the kernel copies cores, minimum speed and priorities to new threads.
    ///
    /// Of the priorities only a lowered one is lifted. Android itself gives many
    /// threads a raised one, so that is no sign of ours.
    pub fn drop_inherited(&self, thread: &Thread, online: &Online) {
        let id = thread.id;
        let mut parents =
            self.records.values().filter(|record| record.changed <= thread.start_time).peekable();
        // A record with another start time is left from an earlier thread with this ID.
        let known = self.records.get(&id).is_some_and(|ours| ours.start_time == thread.start_time);
        if parents.peek().is_none() || known {
            return;
        }
        let (cores, speed) = (affinity(id).ok(), min_speed(id).ok());
        let (mut same_cores, mut same_speed) = (false, false);
        let (mut nice, mut io) = (None, None);
        for parent in parents {
            same_cores |= parent.restricted
                && parent.requested.cores.zip(cores).is_some_and(|(requested, actual)| {
                    is_our_limit(requested, actual, online.get())
                });
            same_speed |=
                parent.min_speed.is_some() && parent.requested.min_speed.map(speed_units) == speed;
            if parent.requested.nice.is_some_and(|nice| nice > 0 && nice == thread.nice) {
                nice = nice.or(parent.nice);
            }
            io = io.or(parent.io_priority);
        }
        if same_cores {
            let _ = set_affinity(id, CpuSet(u64::MAX));
        }
        if same_speed {
            let _ = set_min_speed(id, 0);
        }
        if let Some(nice) = nice {
            let _ = set_nice(id, nice);
        }
        if let Some(io) = io.filter(|_| io_priority(id).is_ok_and(|io| io == IO_CLASS_IDLE)) {
            let _ = set_io_priority(id, writable_io_priority(io));
        }
    }

    fn apply_new(&mut self, thread: &Thread, change: Change, online: &Online) {
        let id = thread.id;
        let mut record = Record {
            start_time: thread.start_time,
            changed: process::now(),
            requested: change,
            nice: None,
            policy: None,
            io_priority: None,
            min_speed: None,
            restricted: false,
            seen: true,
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
            if let (Some(current), Some(online)) = (current, online.get()) {
                record.restricted = current.contains(online) && set_affinity(id, cores).is_ok();
            }
        }
        if let Some(wanted) = change.min_speed.map(speed_units) {
            // The app or Android may have asked for more.
            if let Some(original) = min_speed(id).ok().filter(|&current| current < wanted) {
                if set_min_speed(id, wanted).is_ok() {
                    record.min_speed = Some(original);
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

    pub fn revert_all(&mut self) {
        for (id, record) in self.records.drain() {
            if record.is_alive(id) {
                record.restore(id);
            }
        }
    }

    /// Forgets threads that no longer exist. Call it after a pass over all threads:
    /// only those that `apply` did not see since the last call have to be checked.
    pub fn remove_exited(&mut self) {
        self.records.retain(|&id, record| std::mem::take(&mut record.seen) || record.is_alive(id));
    }
}

/// Whether a thread that may use `actual` has the limit `requested`. The kernel
/// leaves out cores that are offline when it reports `actual`.
fn is_our_limit(requested: CpuSet, actual: CpuSet, online: Option<CpuSet>) -> bool {
    actual == online.map_or(requested, |online| requested.intersect(online))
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

/// Kernels before 5.15 report a level for threads without a class, but refuse to
/// take it back.
fn writable_io_priority(priority: c_int) -> c_int {
    if priority >> 13 == 0 {
        0
    } else {
        priority
    }
}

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

/// The kernel measures speed in 1024ths.
fn speed_units(percent: u32) -> u32 {
    percent * 1024 / 100
}

/// The kernel's `sched_attr`, up to the fields for speed limits (Linux 5.3, or older
/// Android kernels that include them).
#[repr(C)]
#[derive(Default)]
struct Attributes {
    size: u32,
    policy: u32,
    flags: u64,
    nice: i32,
    priority: u32,
    runtime: u64,
    deadline: u64,
    period: u64,
    min_speed: u32,
    max_speed: u32,
}

const KEEP_POLICY: u64 = 0x08;
const KEEP_PARAMETERS: u64 = 0x10;
const SET_MIN_SPEED: u64 = 0x20;

/// Whether this kernel supports `Change::min_speed`.
pub fn has_min_speed() -> bool {
    std::path::Path::new("/proc/sys/kernel/sched_util_clamp_min").exists()
}

fn attributes(id: pid_t) -> io::Result<Attributes> {
    let mut attributes = Attributes::default();
    let size = size_of::<Attributes>();
    // SAFETY: the pointer is valid for the size we announce.
    check(unsafe { libc::syscall(libc::SYS_sched_getattr, id, &raw mut attributes, size, 0) }
        as c_long)?;
    Ok(attributes)
}

fn min_speed(id: pid_t) -> io::Result<u32> {
    attributes(id).map(|attributes| attributes.min_speed)
}

fn set_min_speed(id: pid_t, speed: u32) -> io::Result<()> {
    let attributes = Attributes {
        size: size_of::<Attributes>() as u32,
        flags: KEEP_POLICY | KEEP_PARAMETERS | SET_MIN_SPEED,
        min_speed: speed,
        ..attributes(id)?
    };
    // SAFETY: the struct has the size it announces and outlives the call.
    check(unsafe { libc::syscall(libc::SYS_sched_setattr, id, &raw const attributes, 0) } as c_long)
        .map(drop)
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
    fn recognizes_our_limit_while_cores_are_offline() {
        let (ours, without_7) = (CpuSet(0xf0), CpuSet(0x70));
        assert!(is_our_limit(ours, ours, Some(CpuSet(0xff))));
        assert!(is_our_limit(ours, without_7, Some(CpuSet(0x7f))));
        // Picked by the app itself.
        assert!(!is_our_limit(ours, without_7, Some(CpuSet(0xff))));
        assert!(!is_our_limit(ours, CpuSet(0x10), Some(CpuSet(0x7f))));
        // Without the list of online cores, only an exact match counts.
        assert!(is_our_limit(ours, ours, None));
        assert!(!is_our_limit(ours, without_7, None));
    }

    #[test]
    fn restores_a_changed_thread() {
        // Lowering our own priority needs no root.
        let id = unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
        let before = Thread::read(id).unwrap();
        let cores = affinity(id).unwrap();
        let mut threads = Threads::default();
        let one = CpuSet(1 << cores.0.trailing_zeros());
        let change = Change { cores: Some(one), ..Change::default() };
        threads.apply(&before, change, &Online::default());
        assert_eq!(affinity(id).unwrap(), one);
        // Kept while it runs, whether or not `apply` saw it since the last call.
        threads.remove_exited();
        threads.remove_exited();
        assert_eq!(threads.len(), 1);
        threads.revert_all();
        assert_eq!(affinity(id).unwrap(), cores);
        assert_eq!(threads.len(), 0);
    }

    #[test]
    fn lifts_inherited_limits_from_new_threads() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = || unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let all = affinity(id()).unwrap();
            let one = CpuSet(1 << all.0.trailing_zeros());
            let speed = has_min_speed().then_some(20);
            let mut threads = Threads::default();
            let change = Change { cores: Some(one), min_speed: speed, ..Change::default() };
            threads.apply(&Thread::read(id()).unwrap(), change, &Online::default());

            // Without root the speed can stay as it was; then there is nothing to inherit.
            let changed = min_speed(id()).unwrap_or(0);
            let child = std::thread::spawn(move || {
                assert_eq!(affinity(id()).unwrap(), one);
                assert_eq!(min_speed(id()).unwrap_or(0), changed);
                threads.drop_inherited(&Thread::read(id()).unwrap(), &Online::default());
                assert_eq!(affinity(id()).unwrap(), all);
                assert_eq!(min_speed(id()).unwrap_or(0), 0);
                threads
            });
            let mut threads = child.join().unwrap();
            assert_eq!(affinity(id()).unwrap(), one);
            threads.revert_all();
            assert_eq!(affinity(id()).unwrap(), all);
            assert_eq!(min_speed(id()).unwrap_or(0), 0);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn releases_only_the_thread_it_changed() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let thread = Thread::read(id).unwrap();
            let all = affinity(id).unwrap();
            let one = CpuSet(1 << all.0.trailing_zeros());
            let change = Change { cores: Some(one), ..Change::default() };
            let mut threads = Threads::default();

            threads.apply(&thread, change, &Online::default());
            threads.release(&thread, &Online::default());
            assert_eq!(affinity(id).unwrap(), all);
            assert_eq!(threads.len(), 0);

            // Same ID, but another thread: forget the record and change nothing.
            threads.apply(&thread, change, &Online::default());
            let other = Thread { start_time: thread.start_time + 1, ..thread.clone() };
            threads.release(&other, &Online::default());
            assert_eq!(affinity(id).unwrap(), one);
            assert_eq!(threads.len(), 0);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn release_keeps_what_the_thread_chose_since() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let thread = Thread::read(id).unwrap();
            let all = affinity(id).unwrap().0;
            let (ours, chosen) = (CpuSet(1 << all.trailing_zeros()), CpuSet(all & (all - 1)));
            let change = Change { cores: Some(ours), min_speed: Some(20), ..Change::default() };
            let mut threads = Threads::default();
            threads.apply(&thread, change, &Online::default());

            set_affinity(id, chosen).unwrap();
            // Needs root; without it the speed stays as it was.
            let _ = set_min_speed(id, 100);
            let speed = min_speed(id).ok();
            threads.release(&thread, &Online::default());
            assert_eq!(affinity(id).unwrap(), chosen);
            assert_eq!(min_speed(id).ok(), speed);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn io_priority_without_a_class_has_no_level() {
        assert_eq!(writable_io_priority(4), 0);
        assert_eq!(writable_io_priority(0), 0);
        let best_effort = (2 << 13) | 4;
        assert_eq!(writable_io_priority(best_effort), best_effort);
    }

    #[test]
    fn revert_keeps_cores_that_the_thread_chose_since() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let thread = Thread::read(id).unwrap();
            let all = affinity(id).unwrap().0;
            let (ours, chosen) = (CpuSet(1 << all.trailing_zeros()), CpuSet(all & (all - 1)));
            let change = Change { cores: Some(ours), ..Change::default() };
            let mut threads = Threads::default();
            threads.apply(&thread, change, &Online::default());

            set_affinity(id, chosen).unwrap();
            threads.keep_choices(&Online::default());
            threads.apply(&thread, change, &Online::default());
            threads.revert_all();
            assert_eq!(affinity(id).unwrap(), chosen);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn lifts_inherited_limits_when_an_id_is_reused() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = || unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let all = affinity(id()).unwrap();
            let one = CpuSet(1 << all.0.trailing_zeros());
            let change = Change { cores: Some(one), ..Change::default() };
            let mut threads = Threads::default();
            threads.apply(&Thread::read(id()).unwrap(), change, &Online::default());
            std::thread::spawn(move || {
                let thread = Thread::read(id()).unwrap();
                // Left behind by an earlier thread with the same ID.
                let earlier = Thread { start_time: 1, ..thread.clone() };
                threads.apply_new(&earlier, Change::default(), &Online::default());
                threads.apply(&thread, change, &Online::default());
                threads.revert_all();
                assert_eq!(affinity(id()).unwrap(), all);
            })
            .join()
            .unwrap();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn lifts_an_inherited_low_priority() {
        // A thread of its own, so that other tests keep theirs.
        std::thread::spawn(|| {
            let id = || unsafe { libc::syscall(libc::SYS_gettid) } as pid_t;
            let nice = move || Thread::read(id()).unwrap().nice;
            let (before, io_before) = (nice(), writable_io_priority(io_priority(id()).unwrap()));
            let change = Change { nice: Some(before + 5), idle_io: true, ..Change::default() };
            let mut threads = Threads::default();
            threads.apply(&Thread::read(id()).unwrap(), change, &Online::default());
            std::thread::spawn(move || {
                assert_eq!((nice(), io_priority(id()).unwrap()), (before + 5, IO_CLASS_IDLE));
                threads.apply(&Thread::read(id()).unwrap(), change, &Online::default());
                assert_eq!((nice(), io_priority(id()).unwrap()), (before + 5, IO_CLASS_IDLE));
                threads.revert_all();
                // Needs root, because it raises the priority.
                if unsafe { libc::geteuid() } == 0 {
                    assert_eq!(nice(), before);
                }
                assert_eq!(writable_io_priority(io_priority(id()).unwrap()), io_before);
            })
            .join()
            .unwrap();
        })
        .join()
        .unwrap();
    }
}
