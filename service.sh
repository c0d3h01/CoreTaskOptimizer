#!/system/bin/sh
# Runs in the background at boot (late_start service).

MODDIR=${0%/*}

until [ "$(getprop sys.boot_completed)" = 1 ]; do
  sleep 1
done
# Let vendor services finish starting.
sleep 30

exec "$MODDIR/task_optimizer" "$MODDIR/logs"
