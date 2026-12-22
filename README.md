# Core Task Optimizer

A root module for Android that gives key system tasks better CPU priority and core placement. It runs once after boot and exits, so nothing stays in the background.

[Download](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest) · [Changelog](CHANGELOG.md) · [Telegram](https://t.me/c0d3h01prjkts)

## What it does

About 30 seconds after boot, a small native binary finds these tasks and tunes each of their threads:

| Group | Tasks | Policy |
|---|---|---|
| High priority | `servicemanager`, `system_server`, `surfaceflinger`, `composer`, `kblockd`, `writeback` | nice -10, performance cores |
| Real-time | `kgsl_worker_thread`, `crtc_commit`, `crtc_event`, `pp_event`, `fts_wq`, `nvt_ts_work` | `SCHED_FIFO` priority 50, performance cores |
| Background | `f2fs_gc`, `wlan_logging_th` | nice 5, idle I/O, efficiency cores |

The slowest CPU cluster counts as efficiency cores and all faster ones as performance cores. If every core is the same, core placement is left alone. Tasks that your device doesn't have are skipped.

## Install

You need Magisk 20.4+, KernelSU or APatch. ARM and x86 are supported, 32-bit and 64-bit.

1. Download the zip from the [latest release](https://github.com/c0d3h01/CoreTaskOptimizer/releases/latest).
2. In your root manager, install it from storage under **Modules**.
3. Reboot.

To check that it worked, wait a minute after the reboot and run this as root:

```sh
cat /data/adb/modules/task_optimizer/logs/main.log
```

The last line sums up the run, for example `Done: 434 applied, 2 skipped, 0 failed`. Skipped threads had exited or are pinned by the kernel. The previous boot's log is `main.log.old`.

> [!WARNING]
> Real-time scheduling can make some devices unstable. Nothing on the system partition changes: to undo everything, disable or remove the module and reboot.

## Build

You need CMake 3.18+ and the Android NDK r26 or newer. Ninja is used if installed. The script finds an NDK installed by Android Studio; otherwise set `ANDROID_NDK`.

```sh
./build.sh package     # all ABIs, creates out/CoreTaskOptimizer.zip
./build.sh arm64-v8a   # one ABI, creates bin/arm64-v8a/task_optimizer
./build.sh lint        # shellcheck
./build.sh help        # all commands and settings
```

## Contribute

Open an issue before a large change, and test on a real device. The tuned tasks are in `kPolicies` in [`src/main.cpp`](src/main.cpp).

To release, set the version in `module.prop`, update `CHANGELOG.md` and push a matching `v*` tag. CI then drafts a release with the zip. After publishing it, point `update.json` at the new zip.

## License

[MIT](LICENSE)
