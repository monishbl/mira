#!/bin/sh
# deb and rpm, after install or upgrade. Never fails the install.
if [ -S /run/udev/control ] && command -v udevadm >/dev/null 2>&1; then
  modprobe uinput 2>/dev/null || :
  udevadm control --reload 2>/dev/null || :
  udevadm trigger --subsystem-match=usb --subsystem-match=misc 2>/dev/null || :
fi
# First install: deb "configure" without an old version, rpm "1".
if { [ "$1" = configure ] && [ -z "$2" ]; } || [ "$1" = 1 ]; then
  echo "Mira: open it from the app menu, or start it at every login with"
  echo "  systemctl --user enable --now mirad.service"
  echo "Phone as webcam: see /usr/share/doc/mira/README.linux"
else
  echo "Mira was updated: systemctl --user restart mirad.service"
fi
exit 0
