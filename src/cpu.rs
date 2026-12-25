//! CPU cores: sets of cores, and which ones are fast or efficient.

use std::cell::OnceCell;
use std::fs;

use crate::tunables::{read, read_number};

const CPU_DIR: &str = "/sys/devices/system/cpu";

/// A set of cores, stored as one bit per core. Android devices have far fewer than 64.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuSet(pub u64);

impl CpuSet {
    /// Parses the kernel's list format, such as `0-3,6`. Some files use spaces.
    pub fn parse(list: &str) -> Option<Self> {
        let mut bits = 0;
        for part in list.split([',', ' ', '\n']).filter(|part| !part.is_empty()) {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            let (first, last): (u32, u32) = (first.parse().ok()?, last.parse().ok()?);
            if first > last || last >= u64::BITS {
                return None;
            }
            for cpu in first..=last {
                bits |= 1 << cpu;
            }
        }
        Some(Self(bits))
    }

    pub fn intersect(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn len(self) -> u32 {
        self.0.count_ones()
    }

    fn cpus(self) -> impl Iterator<Item = u32> {
        (0..u64::BITS).filter(move |cpu| self.0 & (1 << cpu) != 0)
    }
}

/// Writes the kernel's list format, with one entry per core.
impl std::fmt::Display for CpuSet {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let list: Vec<String> = self.cpus().map(|cpu| cpu.to_string()).collect();
        f.write_str(&list.join(","))
    }
}

/// The cores that are running. Looked up when first needed and then kept, so use
/// a new one for each round: cores go offline and come back.
#[derive(Default)]
pub struct Online(OnceCell<Option<CpuSet>>);

impl Online {
    pub fn get(&self) -> Option<CpuSet> {
        *self.0.get_or_init(|| CpuSet::parse(&read(&format!("{CPU_DIR}/online"))?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clusters {
    pub efficiency: CpuSet,
    pub performance: CpuSet,
}

impl Clusters {
    /// `None` when all cores are about equally fast.
    pub fn detect() -> Option<Self> {
        let all = read(&format!("{CPU_DIR}/possible")).and_then(|list| CpuSet::parse(&list));
        // The scheduler's own rating is best; older kernels only have frequencies.
        split(&capacities(all.unwrap_or_default())).or_else(|| split(&max_frequencies()))
    }
}

type Speeds = Vec<(CpuSet, u64)>;

fn capacities(all: CpuSet) -> Speeds {
    let speeds: Option<Speeds> = all
        .cpus()
        .map(|cpu| {
            let speed = read_number(&format!("{CPU_DIR}/cpu{cpu}/cpu_capacity"))?;
            Some((CpuSet(1 << cpu), speed))
        })
        .collect();
    // All or nothing: a partial list could put a fast core in the wrong group.
    speeds.unwrap_or_default()
}

/// One entry per frequency policy. `related_cpus` includes cores that are offline.
fn max_frequencies() -> Speeds {
    let Ok(policies) = fs::read_dir(format!("{CPU_DIR}/cpufreq")) else {
        return Speeds::new();
    };
    policies
        .flatten()
        .filter_map(|policy| {
            let dir = policy.path().display().to_string();
            let cpus = CpuSet::parse(&read(&format!("{dir}/related_cpus"))?)?;
            Some((cpus, read_number(&format!("{dir}/cpuinfo_max_freq"))?))
        })
        .collect()
}

/// The slowest cores are "efficiency", all faster ones "performance". This is
/// relative, so it holds however fast a chip's small cores are.
fn split(speeds: &Speeds) -> Option<Clusters> {
    let slowest = speeds.iter().map(|&(_, speed)| speed).min()?;
    let fastest = speeds.iter().map(|&(_, speed)| speed).max()?;
    // Cores within 20% of each other are not worth telling apart.
    if slowest * 100 >= fastest * 80 {
        return None;
    }
    let mut clusters = Clusters { efficiency: CpuSet(0), performance: CpuSet(0) };
    for &(cpus, speed) in speeds {
        if speed == slowest {
            clusters.efficiency.0 |= cpus.0;
        } else {
            clusters.performance.0 |= cpus.0;
        }
    }
    Some(clusters)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cores(speeds: &[u64]) -> Speeds {
        speeds.iter().enumerate().map(|(cpu, &speed)| (CpuSet(1 << cpu), speed)).collect()
    }

    #[test]
    fn parses_and_prints_lists() {
        assert_eq!(CpuSet::parse("0-3,6\n"), Some(CpuSet(0b100_1111)));
        assert_eq!(CpuSet::parse("4 5 6 7\n"), Some(CpuSet(0xf0)));
        assert_eq!(CpuSet::parse(""), Some(CpuSet(0)));
        assert_eq!(CpuSet::parse("3-1"), None);
        assert_eq!(CpuSet::parse("0-64"), None);
        assert_eq!(CpuSet::parse("x"), None);
        assert_eq!(CpuSet(0b1011).to_string(), "0,1,3");
    }

    #[test]
    fn splits_three_clusters_by_the_slowest() {
        let clusters = split(&cores(&[325, 325, 325, 325, 800, 800, 800, 1024])).unwrap();
        assert_eq!(clusters.efficiency, CpuSet(0x0f));
        assert_eq!(clusters.performance, CpuSet(0xf0));
    }

    #[test]
    fn works_when_every_core_is_fast_or_slow() {
        assert!(split(&cores(&[2_270_000, 2_270_000, 3_300_000, 3_300_000])).is_some());
        assert!(split(&cores(&[1_400_000, 1_400_000, 1_900_000, 1_900_000])).is_some());
    }

    #[test]
    fn similar_or_unknown_cores_have_no_clusters() {
        assert_eq!(split(&cores(&[1024; 8])), None);
        assert_eq!(split(&cores(&[1_800_000, 2_000_000])), None);
        assert_eq!(split(&Speeds::new()), None);
    }
}
