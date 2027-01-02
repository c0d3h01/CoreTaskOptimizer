#!/system/bin/sh
# The Action button in the root manager: shows what the daemon is doing, and starts
# it if it isn't running.

MODDIR=${0%/*}
LOG=/data/adb/task_optimizer/daemon.log

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
  echo "The module is turned off. Turn it on in the root manager first."
elif ! "$MODDIR/task_optimizer" status 2>&1; then
  echo "Starting it..."
  "$MODDIR/task_optimizer" daemon "$MODDIR" </dev/null >/dev/null 2>&1 &
  sleep 2
  "$MODDIR/task_optimizer" status 2>&1
fi
echo
echo "Recent events:"
tail -n 15 "$LOG" 2>/dev/null || echo "none"
