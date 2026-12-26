# Changelog

## Unreleased

- Reacts right after you switch apps or turn the screen on or off, instead of at the next check
- Works together with AndroidTweaker 3.6.0 and later: follows its profile, and each setting is managed by only one of them
- New `swappiness` setting, and a `set` command that changes settings
- Each check makes about half as many system calls

## 3.0.0 (2026-12-22)

The module is now a small background daemon, rewritten in Rust.

**New**
- Follows the app on screen and keeps game threads on the fast cores
- Keeps background apps on the efficient cores
- Speeds the CPU up sooner for the app on screen, and later for background work
- Memory settings that suit compressed swap
- Pauses boosts when the phone is hot or low on battery
- Three profiles and a switch for each tweak in `config.conf`
- An Action button that shows the daemon's status
- Restores the original settings when you disable the module, without a reboot

**Fixed**
- The binary's permissions are set at install time, and the installer checks that it runs (#4)
- Fast and efficient cores are compared with each other instead of using a 2 GHz cutoff
- Task names longer than the kernel's 15-character limit now match
- Threads that Android already ranks higher are no longer lowered, and only the important threads of `system_server` are raised
- Priorities are raised again if a service restarts or Android resets them

**Changed**
- Settings and logs moved to `/data/adb/task_optimizer`
- The zip is under 1 MB, down from 63 MB
