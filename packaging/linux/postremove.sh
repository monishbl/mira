#!/bin/sh
# deb and rpm, after removal.
if [ -S /run/udev/control ] && command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload 2>/dev/null || :
fi
exit 0
