//! Kernel settings in files, written so that they can be undone.
//!
//! Vendor services write to some of the same files. If one of them keeps
//! changing a value back, we stop and leave the file to it.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;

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

fn write(path: &str, value: &str) -> std::io::Result<()> {
    // The kernel expects the value in a single write.
    OpenOptions::new().write(true).open(path)?.write_all(value.as_bytes())
}

impl Tunables {
    /// Number of files currently holding our value.
    pub fn active(&self) -> usize {
        self.entries.values().filter(|entry| !entry.given_up).count()
    }

    /// The value this file would have without us: the one from before our change,
    /// or a newer one written by someone else.
    pub fn original(&self, path: &str) -> Option<String> {
        let current = read(path)?;
        match self.entries.get(path) {
            Some(entry) if entry.applied == current => Some(entry.original.clone()),
            _ => Some(current),
        }
    }

    /// Writes `value`, unless this kernel does not have the setting.
    pub fn set(&mut self, path: &str, value: &str) {
        let Some(current) = read(path) else {
            return;
        };
        let entry = self.entries.entry(path.to_string()).or_insert_with(|| Entry {
            original: current.clone(),
            requested: String::new(),
            applied: current.clone(),
            conflicts: 0,
            given_up: false,
        });
        if entry.given_up {
            return;
        }
        if current != entry.applied {
            // Someone else wrote a new value; that is now the one to go back to.
            entry.original = current.clone();
            entry.conflicts += 1;
            if entry.conflicts > MAX_CONFLICTS {
                entry.given_up = true;
                log!("{path}: managed by another service, leaving it at {current}");
                return;
            }
        } else if entry.requested == value {
            return;
        }

        match write(path, value) {
            Ok(()) => {
                entry.requested = value.to_string();
                entry.applied = read(path).unwrap_or_default();
                if entry.applied != current {
                    log!("{path}: {current} -> {}", entry.applied);
                }
            }
            Err(error) => {
                entry.given_up = true;
                log!("{path}: cannot write {value}: {error}");
            }
        }
    }

    /// Puts the original value back, unless someone else changed it since.
    pub fn restore(&mut self, path: &str) {
        let Some(entry) = self.entries.get_mut(path).filter(|entry| !entry.given_up) else {
            return;
        };
        let current = read(path).unwrap_or_default();
        if current != entry.applied {
            entry.original = current;
        } else if entry.applied != entry.original {
            match write(path, &entry.original) {
                Ok(()) => log!("{path}: restored {}", entry.original),
                Err(error) => log!("{path}: cannot restore {}: {error}", entry.original),
            }
        }
        // Keep the entry for its conflict count.
        entry.applied = read(path).unwrap_or_default();
        entry.requested.clear();
    }

    pub fn restore_all(&mut self) {
        for path in self.entries.keys().cloned().collect::<Vec<_>>() {
            self.restore(&path);
        }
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

    // The kernel replaces a file's value on write; a regular file keeps longer
    // leftovers, so these tests use values of equal length.
    #[test]
    fn restores_the_original() {
        let path = temp_file("restore", "60\n");
        let mut tunables = Tunables::default();
        tunables.set(&path, "99");
        assert_eq!(read(&path).unwrap(), "99");
        assert_eq!(tunables.original(&path).unwrap(), "60");
        tunables.restore_all();
        assert_eq!(read(&path).unwrap(), "60");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn gives_up_when_another_service_insists() {
        let path = temp_file("conflict", "10");
        let mut tunables = Tunables::default();
        tunables.set(&path, "50");
        for _ in 0..=MAX_CONFLICTS {
            fs::write(&path, "20").unwrap();
            tunables.set(&path, "50");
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
        tunables.set(&path, "50");
        fs::write(&path, "77").unwrap();
        assert_eq!(tunables.original(&path).unwrap(), "77");
        tunables.restore(&path);
        assert_eq!(read(&path).unwrap(), "77");
        assert_eq!(tunables.original(&path).unwrap(), "77");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn ignores_missing_files() {
        let mut tunables = Tunables::default();
        tunables.set("/nonexistent/setting", "1");
        assert_eq!(tunables.active(), 0);
    }
}
