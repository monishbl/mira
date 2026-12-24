#!/usr/bin/env bash
# Fails when a Linux binary needs a newer glibc than the oldest distro Mira
# supports.
#
#   scripts/check-glibc.sh <binary> [floor]      # floor: 2.36 (Debian 12)
#
# mirad can't go below 2.36: crates/mira-daemon/build.rs packs its
# relocations (DT_RELR), which older glibcs refuse to load.
set -euo pipefail
BIN=${1:?usage: scripts/check-glibc.sh <binary> [floor]}
FLOOR=${2:-2.36}
[ -f "$BIN" ] || { echo "check-glibc: no such file: $BIN" >&2; exit 2; }
command -v readelf >/dev/null || { echo "check-glibc: readelf is missing (binutils)" >&2; exit 2; }

refs=$(readelf -VW "$BIN" | grep -oE 'Name: GLIBC_[A-Z0-9_.]+' | sed 's/Name: GLIBC_//' | sort -uV || true)
[ -n "$refs" ] || { echo "check-glibc: $BIN names no glibc versions (not a dynamic glibc binary?)" >&2; exit 2; }

# The one marker that isn't a number: GLIBC_ABI_DT_RELR came with 2.36.
max=$(printf '%s\n' "${refs/ABI_DT_RELR/2.36}" | grep -E '^[0-9.]+$' | sort -V | tail -1)
odd=$(grep -vE '^([0-9.]+|ABI_DT_RELR)$' <<< "$refs" || true)
[ -z "$odd" ] || { echo "check-glibc: unknown glibc markers: $odd" >&2; exit 1; }

if [ "$(printf '%s\n%s\n' "$max" "$FLOOR" | sort -V | tail -1)" != "$FLOOR" ]; then
  echo "check-glibc: $BIN needs glibc $max, newer than $FLOOR. Because of:" >&2
  readelf -W --dyn-syms "$BIN" | grep -oE "[A-Za-z0-9_]+@GLIBC_${max//./\\.}\b.*" | sort -u | head -20 | sed 's/^/  /' >&2
  echo "Build it with scripts/build-release.sh (Debian 12 container), not on a newer distro." >&2
  exit 1
fi
echo "$BIN: needs glibc $max (limit $FLOOR)"
