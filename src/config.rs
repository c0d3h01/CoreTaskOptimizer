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
    /// For the `memory` tweak. `None` raises a low value and keeps a high one.
    pub swappiness: Option<i32>,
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
            swappiness: None,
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

/// Changes settings given as `key=value`, or none if one of them is invalid.
/// Returns the new configuration and whether the file changed.
pub fn change(settings: &[String]) -> Result<(Config, bool), String> {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    let new = edit(&text, settings)?;
    let changed = new != text;
    if changed {
        // Written elsewhere first, so that the daemon never reads half of it.
        let partial = data_file("config.new");
        std::fs::create_dir_all(DATA_DIR)
            .and_then(|()| std::fs::write(&partial, &new))
            .and_then(|()| std::fs::rename(&partial, path()))
            .map_err(|error| format!("cannot write config.conf: {error}"))?;
    }
    Ok((parse(&new).0, changed))
}

/// Replaces the values in place, so that comments and other settings stay.
fn edit(text: &str, settings: &[String]) -> Result<String, String> {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for setting in settings {
        let (key, value) = setting.split_once('=').unwrap_or((setting, ""));
        set(&mut Config::default(), key, value).ok_or(format!("invalid setting \"{setting}\""))?;
        let mut found = false;
        for line in &mut lines {
            let (code, comment) = line.split_at(line.find('#').unwrap_or(line.len()));
            if code.split_once('=').is_some_and(|(name, _)| name.trim() == key) {
                let space = if comment.is_empty() { "" } else { " " };
                *line = format!("{key} = {value}{space}{comment}");
                found = true;
            }
        }
        if !found {
            lines.push(format!("{key} = {value}"));
        }
    }
    Ok(lines.join("\n") + "\n")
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
        "swappiness" => {
            config.swappiness = if value == "auto" { None } else { Some(number(value, 0..=200)?) }
        }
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
    fn edits_only_the_given_settings() {
        let text = "# mine\nprofile=battery # why\nmemory = off\n";
        let edited = |settings: &[&str]| {
            edit(text, &settings.iter().map(|setting| setting.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            edited(&["profile=performance", "swappiness=60"]).unwrap(),
            "# mine\nprofile = performance # why\nmemory = off\nswappiness = 60\n"
        );
        assert_eq!(edited(&[]).unwrap(), text);
        assert!(edited(&["profile=battery", "swappiness=900"]).is_err());
        assert!(edited(&["profile"]).is_err());
    }

    #[test]
    fn shipped_config_is_valid_and_matches_the_defaults() {
        let (config, problems) = parse(include_str!("../config.conf"));
        assert_eq!(config, Config::default());
        assert!(problems.is_empty(), "{problems:?}");
    }
}
