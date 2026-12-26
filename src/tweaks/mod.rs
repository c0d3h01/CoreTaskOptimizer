//! What gets tuned. Each file is one idea and starts with how it works.
//!
//! | File                  | Idea                                              |
//! |-----------------------|---------------------------------------------------|
//! | `services.rs`         | Drawing and touch input run before other work     |
//! | `foreground.rs`       | Game and render threads stay on the fast cores    |
//! | `background_cores.rs` | Background work stays on the efficient cores      |
//! | `cpu_boost.rs`        | The CPU speeds up sooner for the app you're using |
//! | `memory.rs`           | Memory settings that suit compressed swap         |
//!
//! To add one: implement [`Tweak`], then list it in [`enabled`] and `config.rs`.

mod background_cores;
mod cpu_boost;
mod foreground;
mod memory;
mod services;

use crate::config::{Config, Mode};
use crate::cpu::{Clusters, Online};

/// The group in which Android keeps the processes of the app on screen.
pub const TOP_APP: &str = "/dev/cpuset/top-app";

/// What a tweak can base its decisions on.
pub struct Context {
    /// `None` when all cores are about equally fast.
    pub clusters: Option<Clusters>,
    pub online: Online,
    /// The profile in effect; `Battery` while the phone is hot or nearly empty.
    pub mode: Mode,
    pub screen_on: bool,
}

pub trait Tweak {
    fn name(&self) -> &'static str;

    /// Brings the system in line with `context`. Called on every full scan: at the
    /// start, after a mode change, and about once a minute, or less often while
    /// the screen is off.
    fn update(&mut self, context: &Context);

    /// Restores everything this tweak changed.
    fn revert(&mut self);

    /// One line for `task_optimizer status`.
    fn status(&self) -> String;

    /// Whether to call `update` in the short rounds between full scans too.
    fn runs_every_round(&self) -> bool {
        false
    }

    /// Whether to run soon after the app on screen changes or the screen turns on
    /// or off, and every few seconds while it is on. Needs `runs_every_round`.
    fn follows_apps(&self, _context: &Context) -> bool {
        false
    }
}

/// The tweaks that are switched on. Their names are also what `task_optimizer set`
/// prints, so that AndroidTweaker can leave those settings to us.
pub fn enabled(config: &Config) -> Vec<Box<dyn Tweak>> {
    let mut tweaks: Vec<Box<dyn Tweak>> = Vec::new();
    if config.services {
        tweaks.push(Box::new(services::Services::default()));
    }
    if config.foreground {
        tweaks.push(Box::new(foreground::Foreground::default()));
    }
    if config.background_cores {
        tweaks.push(Box::new(background_cores::BackgroundCores::default()));
    }
    if config.cpu_boost {
        tweaks.push(Box::new(cpu_boost::CpuBoost::default()));
    }
    if config.memory {
        tweaks.push(Box::new(memory::Memory::new(config.swappiness)));
    }
    tweaks
}
