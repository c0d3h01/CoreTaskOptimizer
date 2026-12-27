#!/system/bin/sh
# Removes the settings and logs, which are kept outside the module directory.

[ -x "${0%/*}/task_optimizer" ] && "${0%/*}/task_optimizer" stop
rm -rf /data/adb/task_optimizer
