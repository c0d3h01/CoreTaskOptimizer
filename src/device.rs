//! Screen, battery and temperature: when to boost, and when to hold back.

use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::tunables::{read, read_number};

/// Asking for battery values can wake a sensor chip and Battery Saver needs another
/// program, so do it rarely.
const BATTERY_INTERVAL: Duration = Duration::from_secs(30);
/// Nobody notices a boost while the screen is off, and asking wakes the CPU.
const BATTERY_INTERVAL_SCREEN_OFF: Duration = Duration::from_secs(300);

/// How far values must recover before boosts resume, so that they don't flicker.
const COOL_DOWN: i32 = 3;
const RECHARGE: i32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    Hot,
    LowBattery,
    BatterySaver,
}

#[derive(Clone, Copy, Debug, Default)]
struct Battery {
    celsius: Option<i32>,
    percent: Option<i32>,
    discharging: bool,
    /// Whether the user or Android turned Battery Saver on.
    saver: bool,
}

pub struct Device {
    /// Foldables have one per screen.
    backlights: Vec<String>,
    battery: Option<String>,
    checked: Option<Instant>,
    pause: Option<Pause>,
}

impl Device {
    pub fn detect() -> Self {
        Self { backlights: find_backlights(), battery: find_battery(), checked: None, pause: None }
    }

    /// Assumes the screen is on if the device doesn't tell.
    pub fn screen_on(&self) -> bool {
        any_lit(&self.backlights.iter().filter_map(|path| read(path)).collect::<Vec<_>>())
    }

    /// The files that hold the brightness of each screen. Empty if there are none.
    pub fn backlights(&self) -> &[String] {
        &self.backlights
    }

    /// Why boosts are paused, as of the last check.
    pub fn pause(&self) -> Option<Pause> {
        self.pause
    }

    /// Whether boosts have to pause. Checks the battery if the last time is long ago.
    pub fn check_pause(&mut self, config: &Config, screen_on: bool) -> Option<Pause> {
        let interval = if screen_on { BATTERY_INTERVAL } else { BATTERY_INTERVAL_SCREEN_OFF };
        if self.checked.is_none_or(|checked| checked.elapsed() >= interval) {
            self.checked = Some(Instant::now());
            self.pause = next_pause(self.read_battery(), config, self.pause);
        }
        self.pause
    }

    /// Forces a battery check, for when the limits changed. Forgets the current pause,
    /// so that boosts don't wait for a recovery beyond the new limits.
    pub fn recheck(&mut self) {
        self.checked = None;
        self.pause = None;
    }

    fn read_battery(&self) -> Battery {
        let saver = battery_saver();
        let Some(dir) = &self.battery else {
            return Battery { saver, ..Battery::default() };
        };
        let number = |file: &str| read_number::<i32>(&format!("{dir}/{file}"));
        Battery {
            // Reported in tenths of a degree. Ignore impossible values.
            celsius: number("temp").map(|temp| temp / 10).filter(|temp| (-40..=100).contains(temp)),
            percent: number("capacity"),
            discharging: read(&format!("{dir}/status")).as_deref() == Some("Discharging"),
            saver,
        }
    }
}

fn next_pause(battery: Battery, config: &Config, current: Option<Pause>) -> Option<Pause> {
    let hot_limit = config.hot_battery - if current == Some(Pause::Hot) { COOL_DOWN } else { 0 };
    let low_limit =
        config.low_battery + if current == Some(Pause::LowBattery) { RECHARGE } else { 0 };
    if battery.celsius.is_some_and(|celsius| celsius >= hot_limit) {
        Some(Pause::Hot)
    } else if battery.discharging && battery.percent.is_some_and(|percent| percent <= low_limit) {
        Some(Pause::LowBattery)
    } else if battery.saver {
        Some(Pause::BatterySaver)
    } else {
        None
    }
}

/// What a bug report needs to name: phone, Android version, kernel and root manager.
pub fn describe() -> String {
    let property = |name| {
        let value = run_briefly(&["/system/bin/getprop", name]).unwrap_or_default();
        String::from_utf8_lossy(&value).trim().to_string()
    };
    // KernelSU and APatch tell their scripts, which start the daemon.
    let set = |name| std::env::var_os(name).is_some_and(|value| value == "true");
    let root = match () {
        _ if set("APATCH") => "APatch",
        _ if set("KSU") => "KernelSU",
        _ => "Magisk or other",
    };
    format!(
        "{} {}, Android {}, kernel {}, root: {root}",
        property("ro.product.manufacturer"),
        property("ro.product.model"),
        property("ro.build.version.release"),
        read("/proc/sys/kernel/osrelease").unwrap_or_default(),
    )
}

/// Asks Android, which has no file for it.
fn battery_saver() -> bool {
    run_briefly(&["/system/bin/cmd", "settings", "get", "global", "low_power"])
        .is_some_and(|output| output.trim_ascii() == b"1")
}

/// Returns the start of what a command prints. Ends it after 2 seconds, so that we
/// never wait for a system that hangs.
fn run_briefly(command: &[&str]) -> Option<Vec<u8>> {
    // Commands inherit the signals we block, and only KILL can't be blocked.
    let mut child = Command::new("/system/bin/timeout")
        .args(["-s", "KILL", "2"])
        .args(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if !child.wait().ok()?.success() {
        return None;
    }
    // Not until the end: `cmd` shares its output with Android, which may keep it open.
    let mut buffer = [0; 64];
    let length = child.stdout?.read(&mut buffer).ok()?;
    Some(buffer[..length].to_vec())
}

fn any_lit(brightness: &[String]) -> bool {
    brightness.is_empty() || brightness.iter().any(|value| value != "0")
}

fn find_backlights() -> Vec<String> {
    let panels = fs::read_dir("/sys/class/backlight").ok().into_iter().flatten().flatten();
    let mut paths: Vec<String> =
        panels.map(|panel| format!("{}/brightness", panel.path().display())).collect();
    paths.retain(|path| read(path).is_some());
    if paths.is_empty() {
        // Older devices expose the screen as an LED.
        let led = "/sys/class/leds/lcd-backlight/brightness".to_string();
        paths.extend(read(&led).is_some().then_some(led));
    }
    paths
}

fn find_battery() -> Option<String> {
    let supplies = fs::read_dir("/sys/class/power_supply").ok()?;
    let mut batteries: Vec<String> = supplies
        .flatten()
        .map(|supply| supply.path().display().to_string())
        .filter(|dir| read(&format!("{dir}/type")).as_deref() == Some("Battery"))
        .filter(|dir| read(&format!("{dir}/capacity")).is_some())
        .collect();
    // Android's standard name first; accessories such as a stylus can have one too.
    batteries.sort_by_key(|dir| !dir.ends_with("/battery"));
    batteries.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn battery(celsius: i32, percent: i32, discharging: bool) -> Battery {
        Battery { celsius: Some(celsius), percent: Some(percent), discharging, saver: false }
    }

    #[test]
    fn pauses_when_hot_until_cooled_down() {
        let config = Config::default();
        assert_eq!(next_pause(battery(42, 80, true), &config, None), None);
        assert_eq!(next_pause(battery(43, 80, true), &config, None), Some(Pause::Hot));
        assert_eq!(next_pause(battery(41, 80, true), &config, Some(Pause::Hot)), Some(Pause::Hot));
        assert_eq!(next_pause(battery(39, 80, true), &config, Some(Pause::Hot)), None);
    }

    #[test]
    fn pauses_on_low_battery_unless_charging() {
        let config = Config::default();
        let low = Some(Pause::LowBattery);
        assert_eq!(next_pause(battery(30, 15, true), &config, None), low);
        assert_eq!(next_pause(battery(30, 15, false), &config, None), None);
        assert_eq!(next_pause(battery(30, 20, true), &config, low), low);
        assert_eq!(next_pause(battery(30, 21, true), &config, low), None);
    }

    #[test]
    fn follows_battery_saver() {
        let saver = Battery { saver: true, ..battery(30, 80, false) };
        assert_eq!(next_pause(saver, &Config::default(), None), Some(Pause::BatterySaver));
    }

    #[test]
    fn unknown_battery_never_pauses() {
        assert_eq!(next_pause(Battery::default(), &Config::default(), None), None);
    }

    #[test]
    fn one_lit_screen_is_enough() {
        let lit =
            |values: &[&str]| any_lit(&values.iter().map(|v| v.to_string()).collect::<Vec<_>>());
        assert!(lit(&["0", "120"]));
        assert!(lit(&["120", "0"]));
        assert!(!lit(&["0", "0"]));
        // Unknown counts as on.
        assert!(lit(&[]));
    }

    #[test]
    fn new_limits_apply_without_waiting_for_recovery() {
        let mut device =
            Device { backlights: vec![], battery: None, checked: None, pause: Some(Pause::Hot) };
        device.recheck();
        // 43 °C, and the user raised the limit from 43 to 45.
        let config = Config { hot_battery: 45, ..Config::default() };
        assert_eq!(next_pause(battery(43, 80, true), &config, device.pause), None);
    }

    #[cfg(target_os = "android")]
    #[test]
    fn a_hanging_command_is_ended() {
        // Blocks signals like the daemon does; commands inherit that.
        let _events = crate::events::Events::new().unwrap();
        let start = Instant::now();
        assert_eq!(run_briefly(&["/system/bin/sleep", "10"]), None);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[cfg(target_os = "android")]
    #[test]
    fn an_open_pipe_does_not_keep_us_waiting() {
        // Android's `cmd` hands its output to system_server, which can outlive it.
        let start = Instant::now();
        assert_eq!(run_briefly(&["/system/bin/sh", "-c", "setsid sleep 8 & sleep 8"]), None);
        let answer = run_briefly(&["/system/bin/sh", "-c", "setsid sleep 8 & echo 1"]);
        assert_eq!(answer.as_deref(), Some(&b"1\n"[..]));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
