#!/usr/bin/env bash
# Runs the module's scripts in a temporary directory, with stand-ins for Android and
# the root manager. Usage: tests/module.sh [shell], such as `busybox sh`, which is
# what the root managers use.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
SHELL_UNDER_TEST=("${@:-sh}")
ROOT=$(mktemp -d)
trap 'rm -rf "$ROOT"' EXIT
DATA=$ROOT/adb/task_optimizer
MODULE=$ROOT/adb/modules/task_optimizer
mkdir -p "$ROOT/bin"
export PATH="$ROOT/bin:$PATH" CALLS=$ROOT/calls

fail() {
    echo "FAILED: $*" >&2
    exit 1
}

# Checks that a file has a line with this text.
has() {
    grep -qF -- "$2" "$1" || fail "no \"$2\" in: $(cat "$1")"
}

# Stands in for the daemon. Runs only after a first "daemon" call.
cat >"$ROOT/daemon" <<'STUB'
#!/bin/sh
echo "$1" >>"$CALLS"
case $1 in
    version) [ -z "${BROKEN:-}" ] && echo 9.9.9 ;;
    check-config) echo 'ignored "services = maybe"' ;;
    daemon) touch "$CALLS.running" ;;
    status) [ -f "$CALLS.running" ] && echo Running ;;
esac
STUB
cat >"$ROOT/bin/getprop" <<'STUB'
#!/bin/sh
case $1 in
    sys.boot_completed) echo 1 ;;
    sys.boot.reason) echo "$REASON" ;;
esac
STUB
chmod +x "$ROOT/bin/getprop" "$ROOT/daemon"

# What the root manager does: extract everything, then source customize.sh.
install_module() {
    rm -rf "$MODULE" "$CALLS" "$CALLS.running"
    mkdir -p "$MODULE"
    cp module/* "$MODULE/" 2>/dev/null || true # Without META-INF
    sed -i.bak "s|/data/adb|$ROOT/adb|; s/^sleep 30$/:/; s/sleep 300/sleep ${TRIAL_TIME:-60}/" "$MODULE"/*.sh
    rm "$MODULE"/*.bak
    for abi in arm64-v8a armeabi-v7a x86 x86_64; do
        mkdir -p "$MODULE/bin/$abi"
        cp "$ROOT/daemon" "$MODULE/bin/$abi/task_optimizer"
    done
    cat >"$ROOT/install.sh" <<'STUB'
ui_print() { echo "$1"; }
abort() { echo "$1"; exit 1; }
set_perm() { chmod "$4" "$1"; }
set_perm_recursive() { find "$1" -type d -exec chmod "$4" {} +; find "$1" -type f -exec chmod "$5" {} +; }
. "$MODPATH/customize.sh"
STUB
    MODPATH=$MODULE "${SHELL_UNDER_TEST[@]}" "$ROOT/install.sh" >"$ROOT/out" 2>&1
}

run() {
    "${SHELL_UNDER_TEST[@]}" "$MODULE/$1" >"$ROOT/out" 2>&1
}

export ARCH=arm64 BOOTMODE=true REASON=reboot

# First install
install_module || fail "install: $(cat "$ROOT/out")"
has "$ROOT/out" "Installed version 9.9.9 for arm64-v8a"
cmp -s module/config.conf "$DATA/config.conf" || fail "default settings not installed"
[[ -x $MODULE/task_optimizer && -x $MODULE/service.sh && ! -e $MODULE/bin ]] || fail "wrong files"

# An update keeps the settings and names mistakes in them
echo "services = maybe" >"$DATA/config.conf"
install_module || fail "update"
has "$DATA/config.conf" "services = maybe"
has "$ROOT/out" '! config.conf: ignored "services = maybe"'

# From a recovery, which can't run the daemon
BOOTMODE=false install_module || fail "install from recovery"
[[ ! -e $CALLS ]] || fail "ran the daemon in recovery"

# Devices it can't work on
if ARCH=riscv64 install_module; then fail "accepted an unknown architecture"; fi
has "$ROOT/out" "Unsupported architecture: riscv64"
if BROKEN=1 install_module; then fail "accepted a daemon that does not run"; fi
has "$ROOT/out" "does not run on this device"

# The Action button starts the daemon, unless the module is off
install_module
run action.sh || fail "action"
has "$ROOT/out" "Starting it..."
has "$ROOT/out" "Running"
run action.sh || fail "second action"
if grep -q Starting "$ROOT/out"; then fail "started twice"; fi
rm "$CALLS"
touch "$MODULE/disable"
run action.sh || fail "action while off"
[[ ! -e $CALLS ]] || fail "started while turned off"

# Two crashes soon after the start turn the module off
install_module
for reason in reboot kernel_panic,sysrq; do
    REASON=$reason run service.sh
    [[ ! -e $MODULE/disable ]] || fail "turned off too early"
done
REASON=watchdog run service.sh
[[ -e $MODULE/disable ]] || fail "not turned off after two crashes"
has "$DATA/daemon.log" "turned itself off"
[[ $(grep -c daemon "$CALLS") == 2 ]] || fail "started after two crashes"

# Crashes don't add up across normal restarts, or when the phone ran well in between
install_module
for reason in reboot kernel_panic reboot kernel_panic; do REASON=$reason run service.sh; done
[[ ! -e $MODULE/disable ]] || fail "counted crashes that were not in a row"
TRIAL_TIME=0 install_module
REASON=reboot run service.sh
for _ in {1..50}; do [[ -e $DATA/crash_count ]] && sleep 0.1; done
[[ ! -e $DATA/crash_count ]] || fail "still on trial after running well"

# Uninstalling
run uninstall.sh || fail "uninstall"
has "$CALLS" stop
[[ ! -e $DATA ]] || fail "data left after uninstalling"

echo "Module scripts work with: ${SHELL_UNDER_TEST[*]}"
