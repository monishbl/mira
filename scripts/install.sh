#!/bin/sh
# Installs Mira's PC side on Linux, for you only (no root):
#   ~/.local/bin/mirad, a menu entry, and (if you say yes) start at login.
# The udev rules for USB phones and for typing need root once: it asks first
# and shows the commands, or only prints them.
#
#   sh install.sh                 install, or update to the latest release
#   sh install.sh --yes           answer yes to "start at login" (never to
#                                 anything that needs root)
#   sh install.sh --uninstall     remove it (settings stay)
#   sh install.sh --from <url>    another release folder (https:// or file://)
set -eu

# All in one function, called on the last line: with `curl … | sh`, half a
# download then does nothing.
main() {
FROM=https://github.com/monishbl/mira/releases/latest/download
YES=0
UNINSTALL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --yes) YES=1 ;;
    --uninstall) UNINSTALL=1 ;;
    --from) [ $# -ge 2 ] || { echo "--from needs a URL" >&2; exit 2; }; FROM=${2%/}; shift ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown option: $1 (try --help)" >&2; exit 2 ;;
  esac
  shift
done

die() { echo "mira: $*" >&2; exit 1; }

[ "$(uname -s)" = Linux ] || die "this script is for Linux; see https://mira.monishbl.in for other systems"
[ "$(id -u)" != 0 ] || die "run it as yourself, not as root: Mira runs per user"
[ -n "${HOME:-}" ] || die "HOME isn't set"

BIN="$HOME/.local/bin/mirad"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/mirad.service"
FILES="$DATA/mira/linux"      # kept: the udev commands below point here
ENTRY="$DATA/applications/dev.mira.Mira.desktop"
ICON="$DATA/icons/hicolor/scalable/apps/dev.mira.Mira.svg"

have() { command -v "$1" >/dev/null 2>&1; }
user_systemd() { have systemctl && systemctl --user show-environment >/dev/null 2>&1; }
menu_changed() { if have update-desktop-database; then update-desktop-database -q "$DATA/applications" 2>/dev/null || :; fi; }
# Is mirad.service ours (runs $BIN), not a package's or one you wrote?
our_unit() { [ -f "$UNIT" ] && grep -qxF "ExecStart=$BIN" "$UNIT"; }
# Works with `curl … | sh` too, where stdin is the script. No terminal: no.
ask() {
  if ! (: </dev/tty) 2>/dev/null; then return 1; fi
  printf '%s [y/N] ' "$1" >/dev/tty
  read -r answer </dev/tty || return 1
  case "$answer" in [Yy]*) return 0 ;; *) return 1 ;; esac
}

if [ "$UNINSTALL" = 1 ]; then
  if our_unit; then
    if user_systemd; then systemctl --user disable --now mirad.service >/dev/null 2>&1 || :; fi
    rm -f "$UNIT"
    if user_systemd; then systemctl --user daemon-reload || :; fi
  fi
  # What self-update leaves next to it (the last version, or one that failed).
  rm -f "$BIN" "$BIN.new" "$BIN.old" "$BIN.failed" "$ENTRY" "$ICON"
  rm -rf "$FILES"
  menu_changed
  echo "Mira is removed. A mirad you started by hand runs until you quit it from the tray."
  echo "Your settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/mira."
  rules=
  for r in 51-mira-android.rules 60-mira-uinput.rules; do
    [ ! -e "/etc/udev/rules.d/$r" ] || rules="$rules /etc/udev/rules.d/$r"
  done
  [ -z "$rules" ] || printf 'The udev rules need root to remove:\n  sudo rm%s\n' "$rules"
  exit 0
fi

[ "$(uname -m)" = x86_64 ] || die "releases are x86-64 only for now (this is $(uname -m)); build from source: https://github.com/monishbl/mira"
[ ! -e /usr/bin/mirad ] || die "Mira is already installed by a package (/usr/bin/mirad): update it with your package manager, or remove the package first"
for t in curl sha256sum tar; do have "$t" || die "$t is needed: install it first"; done

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"; rm -f "$BIN.install"' EXIT
trap 'exit 1' HUP INT TERM

# https only, also after a redirect; file:// for a folder on this PC.
get() {
  curl -fL --proto '=https,file' --proto-redir '=https' --retry 2 -sS -o "$TMP/$1" "$FROM/$1" ||
    die "couldn't download $FROM/$1"
}
echo "Downloading Mira…"
for f in SHA256SUMS mirad-linux-x86_64 mira-linux-files.tar.gz; do get "$f"; done

for f in mirad-linux-x86_64 mira-linux-files.tar.gz; do
  # sha256sum's own format: 64 hex digits, two characters, the exact name.
  line=$(awk -v f="$f" 'length($1) == 64 && substr($0, 67) == f' "$TMP/SHA256SUMS")
  [ -n "$line" ] || die "$f isn't in this release's SHA256SUMS: nothing was installed"
  (cd "$TMP" && printf '%s\n' "$line" | sha256sum -c - >/dev/null 2>&1) ||
    die "the checksum of $f doesn't match: nothing was installed. Try again later"
done
tar -C "$TMP" -xzf "$TMP/mira-linux-files.tar.gz"

# Does it run here? (Too old a glibc, or a library that's missing.) Tried
# from ~/.local/bin: /tmp may be mounted noexec.
mkdir -p "$HOME/.local/bin"
cp "$TMP/mirad-linux-x86_64" "$BIN.install"
chmod 755 "$BIN.install"
if ! "$BIN.install" --help >/dev/null 2>"$TMP/err"; then
  cat "$TMP/err" >&2
  if grep -q GLIBC_ "$TMP/err"; then
    die "this system's C library is too old for Mira (it needs glibc 2.36: Debian 12, Ubuntu 24.04, Fedora 37 or newer)"
  fi
  die "mirad doesn't start here. It needs libpulse and libusb-1.0 (Debian, Ubuntu: libpulse0 libusb-1.0-0; Fedora: pulseaudio-libs libusb1; Arch: libpulse libusb)"
fi

# Rename over the old one: safe while it runs.
mv -f "$BIN.install" "$BIN"

rm -rf "$FILES"
mkdir -p "$DATA/mira" "$DATA/applications" "$DATA/icons/hicolor/scalable/apps"
cp -R "$TMP/mira-linux-files" "$FILES"
cp "$FILES/dev.mira.Mira.svg" "$ICON"
# ~/.local/bin often isn't on the desktop's PATH: name the file in full. Its
# path sits inside "…" in Exec, where these characters would need escaping.
case "$HOME" in
  *[\"\`\$\\%\'\ \#\&]*) echo "No menu entry: your home folder's name has special characters. Open the panel with: mirad admin" ;;
  *) sed "s#setsid -f mirad;#setsid -f $BIN;#; s#exec mirad admin#exec $BIN admin#" "$FILES/dev.mira.Mira.desktop" > "$ENTRY"; menu_changed ;;
esac
echo "Installed $BIN"
case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) echo "(~/.local/bin isn't on your PATH: use the full path, or the Mira menu entry.)" ;; esac

# Start at login: mirad writes its own systemd user unit.
if our_unit && user_systemd && systemctl --user is-active --quiet mirad.service; then
  systemctl --user restart mirad.service
  echo "Mira restarted into the new version."
elif ! user_systemd; then
  echo "Start it with: $BIN"
elif [ -f "$UNIT" ] && ! our_unit; then
  echo "Left your own mirad.service alone ($UNIT)."
elif curl -s -o /dev/null --max-time 2 http://127.0.0.1:7700/; then
  echo "Another Mira is running already. Quit it from the tray, then: $BIN autostart on && systemctl --user start mirad.service"
elif [ "$YES" = 1 ] || ask "Start Mira now and at every login?"; then
  "$BIN" autostart on
  systemctl --user restart mirad.service
  echo "Mira is running. Open its panel from the app menu, or with: $BIN admin"
else
  echo "Start it with: $BIN"
  echo "At every login: $BIN autostart on"
fi

# udev rules: root, so only after a yes, or by you.
same() { cmp -s "$FILES/$1" "/etc/udev/rules.d/$1" || cmp -s "$FILES/$1" "/usr/lib/udev/rules.d/$1"; }
if same 51-mira-android.rules && same 60-mira-uinput.rules; then exit 0; fi
q=$(printf '%s' "$FILES" | sed "s/'/'\\\\''/g")
COPY="install -m 644 '$q/51-mira-android.rules' '$q/60-mira-uinput.rules' /etc/udev/rules.d/"
APPLY="modprobe uinput
udevadm control --reload
udevadm trigger --subsystem-match=usb --subsystem-match=misc"
echo
echo "Two udev rules let you use a phone over USB without USB debugging, and let"
echo "Mira type and move the pointer. They need root, once:"
echo
printf '%s\n%s\n' "$COPY" "$APPLY" | sed 's/^/  sudo /'
echo
if have pkexec && ask "Run these four commands now (asks for your password)?"; then
  if pkexec /bin/sh -c "$COPY && { $APPLY; }"; then
    echo "Done. Unplug the phone and plug it in again."
  else
    echo "That didn't work. Run the commands above yourself." >&2
  fi
else
  echo "Run them when you like, then plug the phone in again."
fi
}
main "$@"
