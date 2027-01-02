//! Core Task Optimizer: a root daemon that tunes how Android schedules work.
//!
//! Where to look:
//! - `tweaks/`   what gets tuned, one file per idea. Start here.
//! - `daemon.rs` when tweaks run, and how they are undone.
//! - `events.rs` what wakes the daemon early: signals, a change of app or screen.
//! - `device.rs` screen, temperature and battery, which decide when to boost.
//! - `cpu.rs`    which cores are fast and which are efficient.
//! - `sched.rs`  per-thread changes, `tunables.rs` changes to kernel files.
//!   Both remember the original value so that everything can be restored.

mod config;
mod control;
mod cpu;
mod daemon;
mod device;
mod events;
mod log;
mod process;
mod sched;
mod tunables;
mod tweaks;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: task_optimizer <command>

  daemon <module_dir>  Run until stopped, or until the module is disabled
  status               Show what the running daemon is doing
  stop                 Stop the daemon and restore the original settings
  check-config         List the lines of config.conf that are not valid
  version              Print the version";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("daemon") => match args.next() {
            Some(dir) => daemon::run(PathBuf::from(dir)),
            None => Err(format!("daemon needs the module directory\n\n{USAGE}")),
        },
        Some("status") => control::status(),
        Some("stop") => control::stop(),
        Some("check-config") => {
            config::load().1.iter().for_each(|problem| println!("{problem}"));
            Ok(())
        }
        Some("version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
