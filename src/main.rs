//! Core Task Optimizer: a root daemon that tunes how Android schedules work.

use std::process::ExitCode;

const USAGE: &str = "\
Usage: task_optimizer <command>

  version              Print the version";

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}
