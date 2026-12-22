//! Event log with a size limit. The daemon logs changes, not every check.

use std::fs::{self, OpenOptions};
use std::io::Write;

use crate::config::DATA_DIR;

const MAX_SIZE: u64 = 256 * 1024;

pub fn write(message: &str) {
    let path = format!("{DATA_DIR}/daemon.log");
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_SIZE) {
        let _ = fs::rename(&path, format!("{path}.old"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{}] {message}", timestamp());
    }
}

/// Local time as `YYYY-MM-DD HH:MM:SS`.
fn timestamp() -> String {
    // SAFETY: localtime_r only writes to the zeroed struct we pass.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}
