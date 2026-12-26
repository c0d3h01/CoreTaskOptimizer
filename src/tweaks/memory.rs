//! Memory settings that suit compressed swap (zram).
//!
//! How it works: Android doesn't swap to storage. It compresses rarely used
//! memory and keeps it in RAM, which is much faster than reading an app's files
//! again. Three kernel defaults were chosen with disks in mind:
//! - `swappiness` decides between compressing memory and dropping cached files.
//!   A higher value keeps more files cached, so apps open faster.
//! - `page-cluster` reads several pages at once. That helps on a disk, but with
//!   zram it only decompresses memory nobody asked for.
//! - `stat_interval` is how often each core wakes up to update statistics.
//!
//! Limits: only applies if all swap is zram, and never lowers a vendor's
//! swappiness, unless you set one in `config.conf`. Android's low memory killer is
//! not touched.

use super::{Context, Tweak};
use crate::tunables::{read, Tunables};

const SWAPPINESS: &str = "/proc/sys/vm/swappiness";
const PAGE_CLUSTER: &str = "/proc/sys/vm/page-cluster";
const STAT_INTERVAL: &str = "/proc/sys/vm/stat_interval";

pub struct Memory {
    /// The user's choice, if any.
    swappiness: Option<i32>,
    tunables: Tunables,
}

/// Parses `/proc/swaps`: a header, then one line per swap area.
fn only_zram(swaps: &str) -> bool {
    let mut areas = swaps.lines().skip(1).filter(|line| !line.trim().is_empty()).peekable();
    areas.peek().is_some()
        && areas.all(|line| {
            line.split_whitespace().next().is_some_and(|device| device.contains("zram"))
        })
}

impl Memory {
    pub fn new(swappiness: Option<i32>) -> Self {
        Self { swappiness, tunables: Tunables::default() }
    }

    /// Sets `path` to `value` if its original number is `unsuitable`.
    fn replace(&mut self, path: &str, value: &str, unsuitable: fn(u32) -> bool) {
        self.tunables.adjust(path, |original| {
            original.parse().is_ok_and(unsuitable).then(|| value.to_string())
        });
    }
}

impl Tweak for Memory {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn update(&mut self, _context: &Context) {
        if let Some(value) = self.swappiness {
            self.tunables.adjust(SWAPPINESS, |_| Some(value.to_string()));
        }
        if read("/proc/swaps").is_some_and(|swaps| only_zram(&swaps)) {
            if self.swappiness.is_none() {
                self.replace(SWAPPINESS, "100", |value| value < 100);
            }
            self.replace(PAGE_CLUSTER, "0", |value| value > 0);
        }
        self.replace(STAT_INTERVAL, "10", |value| value < 10);
    }

    fn revert(&mut self) {
        self.tunables.restore_all();
    }

    fn status(&self) -> String {
        format!("{} settings managed", self.tunables.active())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_zram() {
        let header = "Filename\t\tType\t\tSize\tUsed\tPriority\n";
        let zram = "/dev/block/zram0 partition 1509136 0 -2\n";
        assert!(only_zram(&format!("{header}{zram}")));
        assert!(!only_zram(&format!("{header}{zram}/data/swapfile file 100 0 -3\n")));
        assert!(!only_zram(header));
    }
}
