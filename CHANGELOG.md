# Changelog

## Unreleased

**New**
- Turning the module off and editing `config.conf` take effect at once, instead of within 15 seconds
- The Action button starts the daemon if it isn't running, so turning the module back on needs no reboot
- The module turns itself off if the kernel crashes soon after the start, twice in a row
- The status and the installer point out mistakes in `config.conf`, and on and off can also be written as true and false, yes and no, or 1 and 0
- The log names the phone, Android version, kernel and root manager

**Fixed**
- If a game picks its own cores, that is noticed within 3 seconds instead of 15
- If the daemon gets killed, the next one restores the kernel settings it left behind

**Changed**
- While the screen is off, the daemon wakes up once a minute instead of every 15 seconds, and checks the battery every 5 minutes

## 3.1.0 (2026-12-27)

**New**
- No more profiles: the daemon decides by itself when to boost. It also pauses boosts while Android's Battery Saver is on
- The threads that draw the app on screen get a minimum speed, and game threads a higher one
- The notification shade, status bar and gestures are drawn with the same priority as apps
- Reacts right after you switch apps or turn the screen on or off, instead of at the next check
- The installer shows how to use the module and where to get help

**Fixed**
- Threads that a game starts later no longer stay on the fast cores after the game leaves the screen
- On phones with two screens, boosts work whichever screen is on
- Log collectors get their original storage priority back on older kernels
- The status no longer counts settings that are back at their original value

**Changed**
- Each check makes about half as many system calls

**Removed**
- The `profile` setting, which is now ignored
- The rule for FocalTech touchscreens, which had no effect
- Everything that AndroidTweaker already does, so that the two never change the same setting: the `memory` tweak, `schedtune` boosts on older kernels, and the priority of `surfaceflinger`, the display composer and Qualcomm's GPU worker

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
