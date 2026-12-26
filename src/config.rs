//! User settings from `config.conf`. Anything missing or invalid keeps its default.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::log;

/// Outside the module directory, so that settings survive module updates.
pub const DATA_DIR: &str = "/data/adb/task_optimizer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Efficiency tweaks only, no boosts.
    Battery,
    Balanced,
    Performance,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub profile: Mode,
    pub services: bool,
    pub foreground: bool,
    pub background_cores: bool,
    pub cpu_boost: bool,
    pub memory: bool,
    /// Boosts pause at this battery temperature, in °C.
    pub hot_battery: i32,
    /// Boosts pause at this charge level unless charging, in percent.
    pub low_battery: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            profile: Mode::Balanced,
            services: true,
            foreground: true,
            background_cores: true,
            cpu_boost: true,
            memory: true,
            hot_battery: 43,
            low_battery: 15,
        }
    }
}

/// The path of a file in the data directory.
pub fn data_file(name: &str) -> PathBuf {
    PathBuf::from(DATA_DIR).join(name)
}

fn path() -> PathBuf {
    data_file("config.conf")
}

/// Changes whenever the file is edited.
pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|meta| meta.modified()).ok()
}

pub fn load() -> Config {
    let (config, problems) = parse(&std::fs::read_to_string(path()).unwrap_or_default());
    for problem in problems {
        log!("config.conf: {problem}");
    }
    config
}

fn parse(text: &str) -> (Config, Vec<String>) {
    let mut config = Config::default();
    let mut problems = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let valid = line
            .split_once('=')
            .is_some_and(|(key, value)| set(&mut config, key.trim(), value.trim()).is_some());
        if !valid {
            problems.push(format!("ignored \"{line}\""));
        }
    }
    (config, problems)
}

fn set(config: &mut Config, key: &str, value: &str) -> Option<()> {
    match key {
        "profile" => {
            config.profile = match value {
                "battery" => Mode::Battery,
                "balanced" => Mode::Balanced,
                "performance" => Mode::Performance,
                _ => return None,
            }
        }
        "services" => config.services = switch(value)?,
        "foreground" => config.foreground = switch(value)?,
        "background_cores" => config.background_cores = switch(value)?,
        "cpu_boost" => config.cpu_boost = switch(value)?,
        "memory" => config.memory = switch(value)?,
        "hot_battery" => config.hot_battery = number(value, 30..=60)?,
        "low_battery" => config.low_battery = number(value, 0..=100)?,
        _ => return None,
    }
    Some(())
}

fn switch(value: &str) -> Option<bool> {
    match value {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn number(value: &str, range: std::ops::RangeInclusive<i32>) -> Option<i32> {
    value.parse().ok().filter(|number| range.contains(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_settings_and_comments() {
        let (config, problems) =
            parse("# comment\nprofile = performance\nmemory=off # why\nhot_battery=40\n");
        assert_eq!(config.profile, Mode::Performance);
        assert!(!config.memory);
        assert_eq!(config.hot_battery, 40);
        assert!(config.services);
        assert!(problems.is_empty());
    }

    #[test]
    fn keeps_defaults_for_bad_lines() {
        let (config, problems) = parse("profile=turbo\nhot_battery=900\nnope\nfoo=on\n");
        assert_eq!(config, Config::default());
        assert_eq!(problems.len(), 4);
    }

    #[test]
    fn shipped_config_is_valid_and_matches_the_defaults() {
        let (config, problems) = parse(include_str!("../config.conf"));
        assert_eq!(config, Config::default());
        assert!(problems.is_empty(), "{problems:?}");
    }
}
