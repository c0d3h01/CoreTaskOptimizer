#!/system/bin/sh
# The Action button in the root manager: shows what the daemon is doing.

MODDIR=${0%/*}

"$MODDIR/task_optimizer" status 2>&1
echo
echo "Recent events:"
tail -n 15 /data/adb/task_optimizer/daemon.log 2>/dev/null
