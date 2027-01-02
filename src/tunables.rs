//! Kernel settings in files, written so that they can be undone.
//!
//! Vendor services write to some of the same files. If one of them keeps
//! changing a value back, we stop and leave the file to it.
//!
//! Every change is also noted in a file. If the daemon gets killed, the next one
//! uses it to put the original values back, instead of taking ours for them.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::config::data_file;
use crate::log;

const MAX_CONFLICTS: u32 = 3;

struct Entry {
    original: String,
    requested: String,
    /// What the kernel reported after our write; it may format values differently.
    applied: String,
    conflicts: u32,
    given_up: bool,
}

#[derive(Default)]
pub struct Tunables {
    entries: BTreeMap<String, Entry>,
}

pub fn read(path: &str) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

pub fn read_number<T: FromStr>(path: &str) -> Option<T> {
    read(path)?.parse().ok()
}

fn write(path: &str, value: &str) -> std::io::Result<()> {
    // The kernel expects the value in a single write.
    OpenOptions::new().write(true).open(path)?.write_all(value.as_bytes())
}

fn notes() -> PathBuf {
    data_file("changed_files")
}

/// Different after every start of the phone, which resets all kernel settings.
fn boot_id() -> String {
    read("/proc/sys/kernel/random/boot_id").unwrap_or_default()
}

/// Adds a line to the notes: the start of the phone, the file, its original value
/// and ours.
fn note(notes: &Path, path: &str, original: &str, applied: &str) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(notes) {
        let _ = writeln!(file, "{}\t{path}\t{original}\t{applied}", boot_id());
    }
}

/// Undoes what a daemon that was killed left behind. Call it before changing anything.
pub fn restore_leftovers() {
    restore_from(&notes());
}

/// For when everything was restored.
pub fn forget_notes() {
    let _ = fs::remove_file(notes());
}

fn restore_from(notes: &Path) {
    let text = fs::read_to_string(notes).unwrap_or_default();
    let boot = boot_id();
    // Later lines replace earlier ones for the same file.
    let changes: BTreeMap<&str, (&str, &str)> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (id, path) = (fields.next()?, fields.next()?);
            let values = (fields.next()?, fields.next()?);
            (id == boot).then_some((path, values))
        })
        .collect();
    for (path, (original, applied)) in changes {
        // Someone else may have changed it since.
        if original != applied && read(path).as_deref() == Some(applied) {
            match write(path, original) {
                Ok(()) => log!("{path}: restored {original}, left over from a killed daemon"),
                Err(error) => log!("{path}: cannot restore {original}: {error}"),
            }
        }
    }
    let _ = fs::remove_file(notes);
}

impl Tunables {
    /// Number of files currently holding our value.
    pub fn active(&self) -> usize {
        self.entries.values().filter(|entry| !entry.given_up && !entry.requested.is_empty()).count()
    }

    /// Sets the file to what `decide` returns, or restores it for `None`. `decide`
    /// gets the value the file would have without us: the one from before our
    /// change, or a newer one written by someone else.
    ///
    /// Does nothing if this kernel does not have the setting.
    pub fn adjust(&mut self, path: &str, decide: impl FnOnce(&str) -> Option<String>) {
        let entry = self.entries.get_mut(path);
        if entry.as_ref().is_some_and(|entry| entry.given_up) {
            return;
        }
        let Some(current) = read(path) else {
            return;
        };
        let original = match &entry {
            Some(entry) if entry.applied == current => &entry.original,
            _ => &current,
        };
        match (decide(original), entry) {
            (Some(value), Some(entry)) => entry.set(path, current, value),
            (Some(value), None) => {
                let mut entry = Entry {
                    original: current.clone(),
                    requested: String::new(),
                    applied: current.clone(),
                    conflicts: 0,
                    given_up: false,
                };
                entry.set(path, current, value);
                self.entries.insert(path.to_string(), entry);
            }
            (None, Some(entry)) => entry.restore(path, current),
            (None, None) => {}
        }
    }

    pub fn restore_all(&mut self) {
        for (path, entry) in self.entries.iter_mut().filter(|(_, entry)| !entry.given_up) {
            entry.restore(path, read(path).unwrap_or_default());
        }
    }
}

impl Entry {
    fn set(&mut self, path: &str, current: String, value: String) {
        if current != self.applied {
            // Someone else wrote a new value; that is now the one to go back to.
            self.original = current.clone();
            self.conflicts += 1;
            if self.conflicts > MAX_CONFLICTS {
                self.given_up = true;
                log!("{path}: managed by another service, leaving it at {current}");
                return;
            }
        } else if self.requested == value {
            return;
        }

        match write(path, &value) {
            Ok(()) => {
                self.requested = value;
                self.applied = read(path).unwrap_or_default();
                if self.applied != current {
                    // Tests must not leave notes for the daemon on this device.
                    if cfg!(not(test)) {
                        note(&notes(), path, &self.original, &self.applied);
                    }
                    log!("{path}: {current} -> {}", self.applied);
                }
            }
            Err(error) => {
                log!("{path}: cannot write {value}: {error}");
                // An earlier value of ours may still be there.
                self.restore(path, current);
                self.given_up = true;
            }
        }
    }

    /// Puts the original value back, unless someone else changed it since. The
    /// entry stays, for its conflict count.
    fn restore(&mut self, path: &str, current: String) {
        if current != self.applied {
            self.original = current.clone();
            self.applied = current;
        } else if self.applied != self.original {
            match write(path, &self.original) {
                Ok(()) => log!("{path}: restored {}", self.original),
                Err(error) => log!("{path}: cannot restore {}: {error}", self.original),
            }
            self.applied = read(path).unwrap_or_default();
        }
        self.requested.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, value: &str) -> String {
        let path = std::env::temp_dir().join(format!("cto-{}-{name}", std::process::id()));
        fs::write(&path, value).unwrap();
        path.display().to_string()
    }

    fn set(tunables: &mut Tunables, path: &str, value: &str) {
        tunables.adjust(path, |_| Some(value.to_string()));
    }

    /// What `adjust` reports as the original. Also restores it.
    fn original(tunables: &mut Tunables, path: &str) -> String {
        let mut seen = String::new();
        tunables.adjust(path, |value| {
            seen = value.to_string();
            None
        });
        seen
    }

    // The kernel replaces a file's value on write; a regular file keeps longer
    // leftovers, so these tests use values of equal length.
    #[test]
    fn restores_the_original() {
        let path = temp_file("restore", "60\n");
        let mut tunables = Tunables::default();
        set(&mut tunables, &path, "99");
        assert_eq!(read(&path).unwrap(), "99");
        assert_eq!(tunables.active(), 1);
        assert_eq!(original(&mut tunables, &path), "60");
        assert_eq!(read(&path).unwrap(), "60");
        assert_eq!(tunables.active(), 0);
        tunables.restore_all();
        assert_eq!(read(&path).unwrap(), "60");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn gives_up_when_another_service_insists() {
        let path = temp_file("conflict", "10");
        let mut tunables = Tunables::default();
        set(&mut tunables, &path, "50");
        for _ in 0..=MAX_CONFLICTS {
            fs::write(&path, "20").unwrap();
            set(&mut tunables, &path, "50");
        }
        assert_eq!(read(&path).unwrap(), "20");
        assert_eq!(tunables.active(), 0);
        tunables.restore_all();
        assert_eq!(read(&path).unwrap(), "20");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn respects_a_newer_value_from_another_service() {
        let path = temp_file("newer", "10");
        let mut tunables = Tunables::default();
        set(&mut tunables, &path, "50");
        fs::write(&path, "77").unwrap();
        assert_eq!(original(&mut tunables, &path), "77");
        assert_eq!(read(&path).unwrap(), "77");
        tunables.restore_all();
        assert_eq!(read(&path).unwrap(), "77");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn restores_what_a_killed_daemon_left() {
        let (ours, newer) = (temp_file("left", "99"), temp_file("left-newer", "77"));
        let notes = temp_file("notes", "");
        let notes = Path::new(&notes);
        note(notes, &ours, "60", "50");
        note(notes, &ours, "60", "99");
        note(notes, &newer, "60", "99");
        note(notes, "/nonexistent/setting", "60", "99");
        restore_from(notes);
        assert_eq!(read(&ours).unwrap(), "60");
        assert_eq!(read(&newer).unwrap(), "77");
        assert!(!notes.exists());

        // From before the phone restarted.
        fs::write(notes, format!("other-boot\t{newer}\t60\t77\n")).unwrap();
        restore_from(notes);
        assert_eq!(read(&newer).unwrap(), "77");
        fs::remove_file(ours).unwrap();
        fs::remove_file(newer).unwrap();
    }

    #[test]
    fn ignores_missing_files() {
        let mut tunables = Tunables::default();
        set(&mut tunables, "/nonexistent/setting", "1");
        assert_eq!(tunables.active(), 0);
    }

    #[test]
    fn restores_after_a_later_write_fails() {
        // A real kernel file, because it has to refuse a value.
        let path = "/proc/self/oom_score_adj";
        let before = read(path).unwrap();
        let mut tunables = Tunables::default();
        set(&mut tunables, path, "500");
        assert_eq!(read(path).unwrap(), "500");
        set(&mut tunables, path, "99999");
        tunables.restore_all();
        assert_eq!(read(path).unwrap(), before);
    }
}
