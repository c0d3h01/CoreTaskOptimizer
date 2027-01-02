//! User settings from `config.conf`. Anything missing or invalid keeps its default.

use std::path::PathBuf;
use std::time::SystemTime;

/// Outside the module directory, so that settings survive module updates.
pub const DATA_DIR: &str = "/data/adb/task_optimizer";

/// The name of the settings file.
pub const FILE: &str = "config.conf";

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub services: bool,
    pub foreground: bool,
    pub background_cores: bool,
    pub cpu_boost: bool,
    /// Boosts pause at this battery temperature, in °C.
    pub hot_battery: i32,
    /// Boosts pause at this charge level unless charging, in percent.
    pub low_battery: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            services: true,
            foreground: true,
            background_cores: true,
            cpu_boost: true,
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
    data_file(FILE)
}

/// Changes whenever the file is edited.
pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|meta| meta.modified()).ok()
}

/// The settings, and a description of each line that is not valid.
pub fn load() -> (Config, Vec<String>) {
    parse(&decode(&std::fs::read(path()).unwrap_or_default()))
}

/// Some editors save the degree sign in the comments in another encoding. That must
/// not make us ignore the settings.
fn decode(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes)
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
        "services" => config.services = switch(value)?,
        "foreground" => config.foreground = switch(value)?,
        "background_cores" => config.background_cores = switch(value)?,
        "cpu_boost" => config.cpu_boost = switch(value)?,
        "hot_battery" => config.hot_battery = number(value, 30..=60)?,
        "low_battery" => config.low_battery = number(value, 0..=100)?,
        // Settings of version 3.0.0 that updates leave in the file.
        "profile" | "memory" => {}
        _ => return None,
    }
    Some(())
}

fn switch(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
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
        let (config, problems) = parse(
            "# comment\nservices = off\ncpu_boost=off # why\nhot_battery=40\nprofile=battery\n",
        );
        assert!(!config.services);
        assert!(!config.cpu_boost);
        assert_eq!(config.hot_battery, 40);
        assert!(config.foreground);
        assert!(problems.is_empty());
    }

    #[test]
    fn accepts_other_words_for_on_and_off() {
        let (config, problems) = parse("services = Off\nforeground = FALSE\ncpu_boost = 1\n");
        assert!(!config.services && !config.foreground && config.cpu_boost);
        assert!(problems.is_empty());
    }

    #[test]
    fn keeps_defaults_for_bad_lines() {
        let (config, problems) = parse("services=maybe\nhot_battery=900\nnope\nfoo=on\n");
        assert_eq!(config, Config::default());
        assert_eq!(problems.len(), 4);
    }

    #[test]
    fn shipped_config_is_valid_and_matches_the_defaults() {
        let (config, problems) = parse(include_str!("../module/config.conf"));
        assert_eq!(config, Config::default());
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn reads_a_file_that_is_not_utf8() {
        // An editor that saves the degree sign in the shipped comments as Latin-1.
        let (config, _) = parse(&decode(b"# in \xb0C\nservices = off\n"));
        assert!(!config.services);
    }
}
