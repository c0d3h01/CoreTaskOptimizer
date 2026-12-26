//! What gets tuned. Each file is one idea and starts with how it works.
//!
//! | File                  | Idea                                              |
//! |-----------------------|---------------------------------------------------|
//! | `services.rs`         | Gestures and touch input run before other work    |
//! | `foreground.rs`       | Threads that draw the app on screen run faster    |
//! | `background_cores.rs` | Background work stays on the efficient cores      |
//! | `cpu_boost.rs`        | The CPU speeds up sooner for the app you're using |
//!
//! To add one: implement [`Tweak`], then list it in [`enabled`] and `config.rs`.

mod background_cores;
mod cpu_boost;
mod foreground;
mod services;

use crate::config::Config;
use crate::cpu::{Clusters, Online};

/// The group in which Android keeps the processes of the app on screen.
pub const TOP_APP: &str = "/dev/cpuset/top-app";

/// What a tweak can base its decisions on.
pub struct Context {
    /// `None` when all cores are about equally fast.
    pub clusters: Option<Clusters>,
    pub online: Online,
    /// Whether to go without boosts: the phone is hot, nearly empty or in Battery Saver.
    pub saving: bool,
    pub screen_on: bool,
}

pub trait Tweak {
    fn name(&self) -> &'static str;

    /// Brings the system in line with `context`. Called on every full scan: at the
    /// start, when boosts pause or resume, and about once a minute, or less often while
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

pub fn enabled(config: &Config) -> Vec<Box<dyn Tweak>> {
    let mut tweaks: Vec<Box<dyn Tweak>> = Vec::new();
    if config.services {
        tweaks.push(Box::new(services::Services::default()));
    }
    if config.foreground {
        tweaks.push(Box::new(foreground::Foreground::new()));
    }
    if config.background_cores {
        tweaks.push(Box::new(background_cores::BackgroundCores::default()));
    }
    if config.cpu_boost {
        tweaks.push(Box::new(cpu_boost::CpuBoost::default()));
    }
    tweaks
}
