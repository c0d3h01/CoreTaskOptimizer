//! Keeps background work on the efficient cores.
//!
//! How it works: Android sorts processes into groups, and each group has a list
//! of cores it may use (a "cpuset"). If the background group may use the fast
//! cores, a sync or an update competes with the app on screen and wakes the
//! cores that use the most power. We remove the fast cores from that group.
//! When you open an app, Android moves it to another group, so it isn't held back.
//!
//! Limits: cores are only ever removed. If the vendor allows fewer, that stays.
//! The similar "system-background" group is left alone, because despite its name
//! it can contain the service that sends every frame to the display.

use super::{Context, Tweak};
use crate::cpu::CpuSet;
use crate::tunables::Tunables;

/// The file name has a prefix on some kernels.
const FILES: [&str; 2] = ["/dev/cpuset/background/cpus", "/dev/cpuset/background/cpuset.cpus"];

#[derive(Default)]
pub struct BackgroundCores {
    tunables: Tunables,
}

/// The new list, or `None` to leave the group alone.
fn narrowed(allowed: CpuSet, efficiency: CpuSet) -> Option<CpuSet> {
    let cores = allowed.intersect(efficiency);
    // A single core would make background work too slow.
    (cores != allowed && cores.len() >= 2).then_some(cores)
}

impl Tweak for BackgroundCores {
    fn name(&self) -> &'static str {
        "background_cores"
    }

    fn update(&mut self, context: &Context) {
        let Some(clusters) = context.topology.clusters.filter(|_| context.full_scan) else {
            return;
        };
        for path in FILES {
            let allowed = self.tunables.original(path).and_then(|list| CpuSet::parse(&list));
            let cores = allowed
                .filter(|allowed| !allowed.is_empty())
                .and_then(|allowed| narrowed(allowed, clusters.efficiency));
            if let Some(cores) = cores {
                self.tunables.set(path, &cores.to_string());
            }
        }
    }

    fn revert(&mut self) {
        self.tunables.restore_all();
    }

    fn status(&self) -> String {
        let limited = self.tunables.active() > 0;
        if limited { "background work limited" } else { "not needed" }.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_removes_cores() {
        let set = |list| CpuSet::parse(list).unwrap();
        assert_eq!(narrowed(set("0-7"), set("0-3")), Some(set("0-3")));
        assert_eq!(narrowed(set("0-1"), set("0-3")), None);
        assert_eq!(narrowed(set("0,4-7"), set("0-3")), None);
        assert_eq!(narrowed(set("4-7"), set("0-3")), None);
    }
}
