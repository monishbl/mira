#!/usr/bin/env bash
# Linux packages, in dist/linux/, from the portable binary dist/mirad
# (scripts/build-release.sh):
#
#   mira-linux-files.tar.gz     udev rules, unit, menu entry, icon: what
#                               scripts/install.sh and the AUR package use
#   mira_<ver>-1_amd64.deb      Debian 12+, Ubuntu 24.04+
#   mira-<ver>-1.x86_64.rpm     Fedora, openSUSE Tumbleweed
#   aur/                        PKGBUILD, .SRCINFO, mirad-bin.install for the AUR
#
#   scripts/package-linux.sh [binary]
#
# Needs nfpm ($NFPM, on PATH, or else its container through podman/docker);
# .SRCINFO needs makepkg (skipped with a note elsewhere).
set -euo pipefail
cd "$(dirname "$0")/.."
export MIRAD=${1:-dist/mirad}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export VERSION
NFPM_IMAGE=ghcr.io/goreleaser/nfpm:v2.49.2
OUT=dist/linux

[ -f "$MIRAD" ] || { echo "no $MIRAD: run scripts/build-release.sh first" >&2; exit 1; }
scripts/check-glibc.sh "$MIRAD"
rm -rf "$OUT" && mkdir -p "$OUT/aur"

echo "==> mira-linux-files.tar.gz"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
F=$T/mira-linux-files
mkdir "$F"
cp -R packaging/linux/{51-mira-android.rules,60-mira-uinput.rules,mirad.service,dev.mira.Mira.desktop,README.linux,v4l2loopback} LICENSE "$F/"
cp assets/brand/mira-icon.svg "$F/dev.mira.Mira.svg"
# Same input, same bytes (its checksum goes into the PKGBUILD).
tar -C "$T" --sort=name --mtime="@$(git log -1 --format=%ct)" --owner=0 --group=0 --numeric-owner \
    --mode='u=rwX,go=rX' -cf - mira-linux-files | gzip -9n > "$OUT/mira-linux-files.tar.gz"

echo "==> .deb and .rpm"
nfpm() {
  if [ -n "${NFPM:-}" ]; then "$NFPM" "$@"; return; fi
  if type -P nfpm >/dev/null; then command nfpm "$@"; return; fi
  local c; c=$(type -P podman || type -P docker) || { echo "needs nfpm, podman or docker" >&2; return 1; }
  "$c" run --rm -v "$PWD:/w" -w /w -e VERSION -e MIRAD "$NFPM_IMAGE" "$@"
}
for p in deb rpm; do nfpm package -f packaging/linux/nfpm.yaml -p "$p" -t "$OUT/"; done

echo "==> AUR"
sha() { sha256sum "$1" | cut -d' ' -f1; }
sed -e "/^# Template:/,/^# dist/d" -e "s/@VERSION@/$VERSION/" \
    -e "s/@SHA_MIRAD@/$(sha "$MIRAD")/" -e "s/@SHA_FILES@/$(sha "$OUT/mira-linux-files.tar.gz")/" \
    packaging/aur/PKGBUILD.in > "$OUT/aur/PKGBUILD"
cp packaging/aur/mirad-bin.install "$OUT/aur/"
if command -v makepkg >/dev/null; then
  (cd "$OUT/aur" && makepkg --printsrcinfo > .SRCINFO)
else
  echo "no makepkg here: run 'makepkg --printsrcinfo > .SRCINFO' in $OUT/aur on Arch"
fi
ls -l "$OUT" "$OUT/aur"
