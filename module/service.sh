#!/system/bin/sh
# Runs in the background at boot (late_start service).

MODDIR=${0%/*}
DATA_DIR=/data/adb/task_optimizer
# Holds the number of crashes in a row. Exists until the phone ran well for a while.
TRIAL=$DATA_DIR/crash_count

until [ "$(getprop sys.boot_completed)" = 1 ]; do
  sleep 1
done
# Vendor services set their own values around now, so go after them.
sleep 30

# If the kernel crashed soon after we started, twice in a row, we may be the cause.
CRASHES=0
if [ -f "$TRIAL" ]; then
  case "$(getprop sys.boot.reason)" in
    kernel_panic* | watchdog*) CRASHES=$(($(cat "$TRIAL") + 1)) ;;
  esac
fi
if [ "$CRASHES" -ge 2 ]; then
  rm -f "$TRIAL"
  touch "$MODDIR/disable"
  echo "[$(date '+%Y-%m-%d %H:%M:%S')] The phone crashed twice soon after the start, so the module turned itself off" >>"$DATA_DIR/daemon.log"
  exit
fi
mkdir -p "$DATA_DIR"
echo "$CRASHES" >"$TRIAL"
# In a subshell of its own, so that the daemon is not its parent.
(
  {
    sleep 300
    rm -f "$TRIAL"
  } </dev/null >/dev/null 2>&1 &
)

exec "$MODDIR/task_optimizer" daemon "$MODDIR" </dev/null >/dev/null 2>&1
