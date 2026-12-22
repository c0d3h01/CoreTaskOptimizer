#!/system/bin/sh
# Runs in the background at boot (late_start service).

MODDIR=${0%/*}

until [ "$(getprop sys.boot_completed)" = 1 ]; do
  sleep 1
done
# Vendor services set their own values around now, so go after them.
sleep 30

exec "$MODDIR/task_optimizer" daemon "$MODDIR" </dev/null >/dev/null 2>&1
