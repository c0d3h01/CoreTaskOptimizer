//! Makes the CPU speed up sooner for the app you're using, and later for the rest.
//!
//! How it works: the kernel picks a clock speed and a core from how busy a task
//! has been. That estimate starts low, so the first moments of a scroll or an app
//! launch run slowly. We give the on-screen group a minimum, so that its tasks
//! never count as nearly idle. Background work gets a maximum instead, so that it
//! doesn't push the CPU to its highest and least efficient speeds.
//!
//! Kernels have one of two interfaces for this:
//! - `uclamp` (5.4 and later, some 4.x): minimum and maximum in percent.
//! - `schedtune` (most 4.x): only a boost in percent.
//!
//! Limits: a higher value set by the vendor stays. Many vendors change these
//! files on every touch; `tunables.rs` then leaves the file to them.

use super::{Context, Tweak};
use crate::config::Mode;
use crate::tunables::Tunables;

const UCLAMP: &str = "/dev/cpuctl";
const SCHEDTUNE: &str = "/dev/stune";

#[derive(Default)]
pub struct CpuBoost {
    tunables: Tunables,
}

/// Values such as `10.00` or `max`.
fn percent(value: &str) -> Option<f32> {
    if value == "max" {
        Some(100.0)
    } else {
        value.parse().ok()
    }
}

impl CpuBoost {
    /// Sets `path` to `wanted` if `improves(wanted, original)`, else restores it.
    fn adjust(&mut self, path: &str, wanted: Option<u32>, improves: fn(f32, f32) -> bool) {
        let original = self.tunables.original(path).and_then(|value| percent(&value));
        match (wanted, original) {
            (Some(wanted), Some(original)) if improves(wanted as f32, original) => {
                self.tunables.set(path, &wanted.to_string());
            }
            _ => self.tunables.restore(path),
        }
    }
}

impl Tweak for CpuBoost {
    fn name(&self) -> &'static str {
        "cpu_boost"
    }

    fn update(&mut self, context: &Context) {
        if !context.full_scan {
            return;
        }
        let (minimum, background_maximum) = match context.mode {
            Mode::Battery => (None, Some(40)),
            Mode::Balanced => (Some(10), Some(60)),
            Mode::Performance => (Some(25), None),
        };
        // Look for an idle core first instead of queueing behind another task.
        let prefer_idle = minimum.map(|_| 1);
        let higher = |wanted, original| wanted > original;
        let lower = |wanted, original| wanted < original;

        self.adjust(&format!("{UCLAMP}/top-app/cpu.uclamp.min"), minimum, higher);
        self.adjust(&format!("{UCLAMP}/top-app/cpu.uclamp.latency_sensitive"), prefer_idle, higher);
        self.adjust(&format!("{UCLAMP}/background/cpu.uclamp.max"), background_maximum, lower);
        self.adjust(&format!("{SCHEDTUNE}/top-app/schedtune.boost"), minimum, higher);
        self.adjust(&format!("{SCHEDTUNE}/top-app/schedtune.prefer_idle"), prefer_idle, higher);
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
    fn reads_kernel_formats() {
        assert_eq!(percent("10.00"), Some(10.0));
        assert_eq!(percent("max"), Some(100.0));
        assert_eq!(percent("?"), None);
    }
}
