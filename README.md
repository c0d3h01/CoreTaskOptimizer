# Core Task Optimizer

[![Release](https://img.shields.io/github/v/release/c0d3h01/CoreTaskOptimizer?label=release)](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/c0d3h01/CoreTaskOptimizer/total)](https://github.com/c0d3h01/CoreTaskOptimizer/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/c0d3h01/CoreTaskOptimizer/checks.yml?branch=main)](https://github.com/c0d3h01/CoreTaskOptimizer/actions/workflows/checks.yml)
[![License](https://img.shields.io/github/license/c0d3h01/CoreTaskOptimizer)](LICENSE)
[![Telegram](https://img.shields.io/badge/Telegram-channel-26A5E4?logo=telegram&logoColor=white)](https://t.me/c0d3h01prjkts)
[![Sponsor](https://img.shields.io/badge/Sponsor-GitHub-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/c0d3h01)

A root module for Android that keeps the app you're using smooth and moves background work out of its way.

- **Automatic.** There are no profiles to choose. It follows the app on screen, the temperature and the battery.
- **Reversible.** It saves each original value before changing it, and puts it back when you disable the module.
- **Careful.** It skips what your device doesn't support, and never touches CPU frequency limits, thermal protection, the low memory killer or SELinux.

**Contents:** [Install](#install) · [Settings](#settings) · [Troubleshooting](#troubleshooting) · [How it works](#how-it-works) · [Build](#build) · [Contribute](#contribute)

## Install

You need a rooted phone with one of these root managers. The same zip works with all of them.

| Root manager | Tested version |
|---|---|
| Magisk 20.4 or later | 31.1 |
| KernelSU | 3.3.2 |
| APatch | 11307 |

1. Download the zip from the [latest release](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest).
2. In your root manager, open **Modules** and install the zip from storage.
3. Reboot. The module starts about 30 seconds after the phone has booted.

To see what it's doing, press the module's **Action** button. That also starts it if it isn't running, for example after you turned the module off and on again. If your root manager has none, run this as root:

```sh
/data/adb/modules/task_optimizer/task_optimizer status
```

## Settings

Everything works without changing anything. To turn a part off or move a limit, edit `/data/adb/task_optimizer/config.conf`:

| Setting | Default | Meaning |
|---|---|---|
| `services` | `on` | Touch and gestures run first |
| `foreground` | `on` | Speed up the app on screen |
| `background_cores` | `on` | Keep background apps on the efficient cores |
| `cpu_boost` | `on` | Speed the CPU up sooner for the app on screen |
| `hot_battery` | `43` | Pause boosts at this battery temperature, in °C (30–60) |
| `low_battery` | `15` | Pause boosts at this charge, in percent, unless charging (0–100) |

Changes apply as soon as you save the file. Updates keep your settings.

## Troubleshooting

**Something feels wrong?** Disable the module in your root manager. It restores the original settings right away, without a reboot.

**Phone unstable?** Changing how the kernel schedules work can do that on some devices. Disable the module and reboot: no change survives that. If the kernel crashes within 5 minutes of the start twice in a row, the module turns itself off.

**Reporting a problem?** Open an [issue](https://github.com/c0d3h01/CoreTaskOptimizer/issues) and attach `/data/adb/task_optimizer/daemon.log`.

**Using AndroidTweaker too?** That's fine, the two don't change the same settings. This module follows the app on screen. [AndroidTweaker](https://github.com/c0d3h01/AndroidTweaker) covers what is set once, such as clocks, memory, charging and display.

## How it works

A small Rust daemon sleeps most of the time. It wakes when you switch apps or turn the screen on or off, and at regular intervals to catch anything it missed.

```mermaid
flowchart LR
    wake(["App or screen changes,<br/>or time is up"]) --> check{"What is the<br/>phone doing?"}
    check -- "App on screen" --> app["Speed up the threads that draw it"]
    check -- "Game on screen" --> game["Speed up its engine more,<br/>keep it on the fast cores"]
    check -- "Screen off" --> off["Leave apps alone"]
    check -- "Hot, low battery<br/>or Battery Saver" --> pause["Pause boosts, hold<br/>background work back more"]
    check -- "Module disabled" --> restore["Restore the original<br/>settings and stop"]
```

In every case but the last, touch and gestures go first and background apps stay on the efficient cores.

The work is split into four tweaks. Each source file starts with a plain explanation of how it works and where its limits are.

| Tweak | What it changes | Source |
|---|---|---|
| `services` | Gestures, the notification shade and touch input run before other work. Log collectors and storage cleanup run after it. | [services.rs](src/tweaks/services.rs) |
| `foreground` | Threads that draw the app on screen get a minimum speed. Game threads get a higher one and stay on the fast cores. | [foreground.rs](src/tweaks/foreground.rs) |
| `background_cores` | The background group loses access to the fast cores. | [background_cores.rs](src/tweaks/background_cores.rs) |
| `cpu_boost` | The CPU speeds up sooner for the app on screen, and later for background work. | [cpu_boost.rs](src/tweaks/cpu_boost.rs) |

Good to know:

- **Timing:** it reacts to a change of app or screen right away, and to the battery within about 30 seconds.
- **Vendor services:** if one keeps changing a setting back, the daemon leaves that setting alone.
- **Kernel support:** minimum speeds need Linux 5.3 or later, and `cpu_boost` needs `uclamp`. Without them, those parts are skipped.
- **Similar cores:** if all cores are about equally fast, no work is moved between them.

## Build

You need [rustup](https://rustup.rs) and the Android NDK. The script finds an NDK installed by Android Studio; otherwise set `ANDROID_NDK`.

```sh
rustup toolchain install   # once, installs what rust-toolchain.toml lists
make package               # all ABIs, creates out/CoreTaskOptimizer.zip
make check                 # lint, script tests, then unit tests on a connected device or emulator
make install               # package and install on a connected rooted device
```

Run `make` to see every command. Without `make`, `./build.sh help` lists the build commands.

The zip contains builds for 64-bit and 32-bit ARM and x86. The versions above were tested on an Android 13 emulator with 64-bit ARM.

## Contribute

Start with [`src/main.rs`](src/main.rs), which lists the source files. [`src/tweaks/mod.rs`](src/tweaks/mod.rs) explains how to add a tweak. Open an issue before a large change, and test on a real device.

## License

[MIT](LICENSE) · [Changelog](CHANGELOG.md)
