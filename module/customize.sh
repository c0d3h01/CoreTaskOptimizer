#!/system/bin/sh
# Sourced by Magisk, KernelSU and APatch after they extract the module.

DATA_DIR=/data/adb/task_optimizer

if [ "$APATCH" = true ]; then
  ui_print "- Root manager: APatch"
elif [ "$KSU" = true ]; then
  ui_print "- Root manager: KernelSU"
else
  ui_print "- Root manager: Magisk"
fi

case "$ARCH" in
  arm64) ABI_DIR=arm64-v8a ;;
  arm) ABI_DIR=armeabi-v7a ;;
  x64) ABI_DIR=x86_64 ;;
  x86) ABI_DIR=x86 ;;
  *) abort "! Unsupported architecture: $ARCH" ;;
esac

mv -f "$MODPATH/bin/$ABI_DIR/task_optimizer" "$MODPATH/task_optimizer" ||
  abort "! The zip has no $ABI_DIR binary"
rm -rf "${MODPATH:?}/bin" "${MODPATH:?}/LICENSE"

set_perm_recursive "$MODPATH" 0 0 0755 0644
for FILE in task_optimizer service.sh action.sh uninstall.sh; do
  set_perm "$MODPATH/$FILE" 0 0 0755
done

# Find out now rather than after a reboot. Recoveries may lack Android's libraries.
if [ "$BOOTMODE" = true ]; then
  VERSION=$("$MODPATH/task_optimizer" version 2>&1) ||
    abort "! The $ABI_DIR binary does not run on this device: $VERSION"
  ui_print "- Installed version $VERSION for $ABI_DIR"
fi

mkdir -p "$DATA_DIR" || abort "! Cannot create $DATA_DIR"
rm -f "$DATA_DIR/crash_count" # Of the version before; see service.sh
if [ -f "$DATA_DIR/config.conf" ]; then
  ui_print "- Kept your settings"
  if [ "$BOOTMODE" = true ]; then
    "$MODPATH/task_optimizer" check-config | while read -r PROBLEM; do
      ui_print "! config.conf: $PROBLEM"
    done
  fi
else
  cp "$MODPATH/config.conf" "$DATA_DIR/config.conf"
fi
rm -f "$MODPATH/config.conf"

ui_print " "
ui_print "How to use"
ui_print "- Reboot to start. Everything then works by itself."
ui_print "- See what it does: the module's Action button"
ui_print "- Change settings: $DATA_DIR/config.conf"
ui_print "- Undo everything: disable the module"
ui_print " "
ui_print "Help and support"
ui_print "- Guide:    github.com/c0d3h01/CoreTaskOptimizer"
ui_print "- Problems: open an issue there and attach"
ui_print "  $DATA_DIR/daemon.log"
ui_print "- News:     t.me/c0d3h01prjkts"
ui_print "- Sponsor:  github.com/sponsors/c0d3h01"
