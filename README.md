# Core Task Optimizer

A root module for Android that keeps the app you're using smooth and moves background work out of its way. A small Rust daemon does the work, and puts everything back when you disable the module.

[Download](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest) · [Changelog](CHANGELOG.md) · [Telegram](https://t.me/c0d3h01prjkts)

## What it does

| Tweak | Effect | Source |
|---|---|---|
| `services` | Drawing and touch input run before other work; log collectors and storage cleanup run after it | [services.rs](src/tweaks/services.rs) |
| `foreground` | Game threads of the app on screen stay on the fast cores, starting right after you switch to it | [foreground.rs](src/tweaks/foreground.rs) |
| `background_cores` | Background apps stay on the efficient cores | [background_cores.rs](src/tweaks/background_cores.rs) |
| `cpu_boost` | The CPU speeds up sooner for the app on screen, and later for background work | [cpu_boost.rs](src/tweaks/cpu_boost.rs) |
| `memory` | Memory settings that suit compressed swap | [memory.rs](src/tweaks/memory.rs) |

Each source file starts with a plain explanation of how the tweak works and where its limits are.

The daemon checks what your device supports and skips the rest. It saves each original value before changing it, and if a vendor service keeps changing a setting back, it leaves that setting alone. It doesn't touch CPU frequency limits, thermal protection, the low memory killer or SELinux.

## Install

The same zip works with every supported root manager:

| Root manager | Tested with |
|---|---|
| Magisk 20.4+ | 31.1 |
| KernelSU | 3.3.2 |
| APatch | 11307 |

These tests ran on an Android 13 emulator (64-bit ARM). The zip also contains builds for 32-bit ARM and x86.

1. Download the zip from the [latest release](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest).
2. In your root manager, install it from storage under **Modules**.
3. Reboot. The daemon starts about 30 seconds after the phone has booted.

To see what it's doing, press the module's **Action** button. If your root manager has none, run this as root:

```sh
/data/adb/modules/task_optimizer/task_optimizer status
```

## Settings

Edit `/data/adb/task_optimizer/config.conf`. Changes apply within about 15 seconds, and updates keep your settings.

| Profile | Use it for |
|---|---|
| `battery` | No boosts, only the tweaks that hold background work back |
| `balanced` | The default: a small boost, and fast cores for games |
| `performance` | A larger boost, and fast cores for every app on screen and for drawing. Uses more battery |

You can also turn single tweaks off, and choose at which temperature and charge level boosts pause.

## With AndroidTweaker

[AndroidTweaker](https://github.com/c0d3h01/AndroidTweaker) covers what this module doesn't: CPU and GPU clocks, charging, display and battery stats. From version 3.6.0 on, with root, the two work as one:

- Applying a profile in the app, by hand or with Smart switching, also sets it here at once. The app's swappiness setting carries over too.
- The app leaves the settings of every tweak that is `on` here to the daemon, so they don't overwrite each other.
- Boosts still pause here when the phone is hot or low on battery, whichever profile the app picks.

There is nothing to set up. Turn a tweak off in `config.conf` to give its settings back to the app from the next time you apply a profile.

Other tools can do the same with `task_optimizer set profile=performance`.

## If something goes wrong

Disable the module in your root manager. The daemon notices within about 15 seconds and restores the original settings. The log is `/data/adb/task_optimizer/daemon.log`; please attach it when you open an issue.

> [!WARNING]
> Changing how the kernel schedules work can make some devices unstable. All changes are gone after a reboot with the module disabled.

## Build

You need [rustup](https://rustup.rs) and the Android NDK. The script finds an NDK installed by Android Studio; otherwise set `ANDROID_NDK`.

```sh
rustup toolchain install   # once, installs what rust-toolchain.toml lists
./build.sh package         # all ABIs, creates out/CoreTaskOptimizer.zip
./build.sh lint            # formatting, Clippy and shellcheck
./build.sh test            # unit tests on a connected device or emulator
```

[`src/main.rs`](src/main.rs) lists the source files and [`src/tweaks/mod.rs`](src/tweaks/mod.rs) explains how to add a tweak. Open an issue before a large change, and test on a real device.

To release, set the same version in `Cargo.toml` and `module.prop`, raise `versionCode`, update `CHANGELOG.md` and push a matching `v*` tag. CI then drafts a release with the zip. After publishing it, point `update.json` at the new zip.

## License

[MIT](LICENSE)
