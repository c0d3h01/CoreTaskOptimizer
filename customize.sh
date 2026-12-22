#!/system/bin/sh
# Sourced by Magisk, KernelSU and APatch after they extract the module.

case "$ARCH" in
  arm64) ABI_DIR=arm64-v8a ;;
  arm) ABI_DIR=armeabi-v7a ;;
  x64) ABI_DIR=x86_64 ;;
  x86) ABI_DIR=x86 ;;
  *) abort "! Unsupported architecture: $ARCH" ;;
esac

ui_print "- Installing the $ABI_DIR binary"
mv -f "$MODPATH/bin/$ABI_DIR/task_optimizer" "$MODPATH/task_optimizer" ||
  abort "! The zip has no $ABI_DIR binary"
rm -rf "${MODPATH:?}/bin" "${MODPATH:?}/LICENSE"

set_perm_recursive "$MODPATH" 0 0 0755 0644
set_perm "$MODPATH/task_optimizer" 0 0 0755

ui_print "- Runs once, about 30 seconds after each boot"
ui_print "- Log: /data/adb/modules/task_optimizer/logs/main.log"
