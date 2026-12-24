#!/usr/bin/env bash
# The checks CI runs (.github/workflows/ci.yml), on this PC. Parts run at the
# same time; each one's output is shown when it fails.
#
#   scripts/check.sh                 everything below but glibc
#   scripts/check.sh rust            cargo clippy and tests
#   scripts/check.sh admin           svelte-check and the panel's build
#   scripts/check.sh flutter         analyze and tests
#   scripts/check.sh scripts         shell scripts and packaging files
#   scripts/check.sh glibc [binary]  the release binary's oldest glibc
#                                    (default: dist/mirad)
#
# VERBOSE=1 prints everything as it comes (CI; use it with one part).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.local/share/flutter/bin:$HOME/.cargo/bin:$PATH"

# Every step ends in `|| return 1`: bash ignores `set -e` inside a function
# whose result is tested.
check_admin() {
  (cd admin && pnpm install --frozen-lockfile && pnpm check && pnpm build)
}

check_rust() {
  # mirad embeds admin/build, and its tests read it.
  [ -f admin/build/index.html ] || (cd admin && pnpm install --frozen-lockfile && pnpm build) || return 1
  # Only clippy's errors fail for now: about a dozen style warnings are left
  # in crates/. Add `-- -D warnings` here and in ci.yml once they're gone.
  cargo clippy --workspace --all-targets --locked || return 1
  cargo test --workspace --locked || return 1
}

check_flutter() {
  cd mobile || return 1
  flutter pub get --enforce-lockfile || return 1
  # Infos don't fail: ~100 of them are the pending material_ui migration.
  flutter analyze --no-pub --no-fatal-infos || return 1
  flutter test --no-pub || return 1
}

# Lines of a unit file that mean something.
unit_lines() { grep -E '^(\[|[A-Za-z]+=)' | sort; }

check_scripts() {
  local ok=0 f
  for f in scripts/*.sh packaging/linux/*.sh packaging/aur/*.install; do
    bash -n "$f" || ok=1
  done
  if command -v shellcheck >/dev/null; then shellcheck scripts/*.sh packaging/linux/*.sh || ok=1; else echo "(no shellcheck here)"; fi
  if command -v actionlint >/dev/null; then actionlint || ok=1; else echo "(no actionlint here)"; fi
  if command -v desktop-file-validate >/dev/null; then desktop-file-validate packaging/linux/*.desktop || ok=1; fi

  # The packaged unit is the one `mirad autostart on` writes.
  local rs
  rs=$(sed -n '/"\[Unit\]\\n\\/,/graphical-session.target\\n"$/p' crates/mira-daemon/src/autostart.rs |
    sed -E 's/^ *"?//; s/(\\n)+\\?"?$//; s#\{exe\}#/usr/bin/mirad#' | unit_lines)
  if [ -z "$rs" ]; then echo "couldn't find the unit in autostart.rs: update scripts/check.sh"; ok=1; fi
  diff <(echo "$rs") <(unit_lines < packaging/linux/mirad.service) ||
    { echo "packaging/linux/mirad.service and autostart.rs differ"; ok=1; }

  # The USB rule names the same phone makers as the daemon.
  diff <(sed -n '/ANDROID_VENDORS: /,/];/p' crates/mira-daemon/src/aoa.rs | grep -oE '0x[0-9a-f]{4}' | sed 's/0x//' | sort) \
       <(grep -v '^#' packaging/linux/51-mira-android.rules | grep -oE 'idVendor\}=="[0-9a-f]{4}' | sed 's/.*"//' | sort) ||
    { echo "51-mira-android.rules and aoa.rs list different USB vendors"; ok=1; }
  # The panel's "Get started" tells people the same uinput rule.
  local rule
  rule=$(grep '^KERNEL' packaging/linux/60-mira-uinput.rules)
  grep -qF "$rule" crates/mira-daemon/src/setup.rs ||
    { echo "60-mira-uinput.rules and setup.rs have different rules"; ok=1; }
  return $ok
}

check_glibc() { scripts/check-glibc.sh "${BINARY:-dist/mirad}"; }

PARTS=("$@")
if [ "${1:-}" = glibc ]; then BINARY=${2:-}; PARTS=(glibc); fi
[ ${#PARTS[@]} -gt 0 ] || PARTS=(admin rust flutter scripts)
for p in "${PARTS[@]}"; do
  declare -F "check_$p" >/dev/null || { echo "unknown part: $p" >&2; exit 2; }
done

LOGS=$(mktemp -d)
trap 'rm -rf "$LOGS"' EXIT
trap 'kill 0' INT TERM
declare -A PID
start() {
  if [ "${VERBOSE:-0}" = 1 ]; then (set -o pipefail; "check_$1" 2>&1 | tee "$LOGS/$1") & else ("check_$1" > "$LOGS/$1" 2>&1) & fi
  PID[$1]=$!
}
FAILED=()
finish() {
  if wait "${PID[$1]}"; then
    echo "ok      $1"
  else
    FAILED+=("$1")
    [ "${VERBOSE:-0}" = 1 ] || tail -n 200 "$LOGS/$1"
    echo "FAILED  $1"
  fi
}
has() { local x; for x in "${PARTS[@]}"; do [ "$x" = "$1" ] && return 0; done; return 1; }

for p in "${PARTS[@]}"; do [ "$p" = rust ] || start "$p"; done
# The panel's build empties admin/build, which the Rust side reads: first
# one, then the other.
if has rust; then
  if has admin; then finish admin; fi
  start rust
fi
for p in "${PARTS[@]}"; do
  if [ "$p" = admin ] && has rust; then continue; fi
  finish "$p"
done
if [ ${#FAILED[@]} -gt 0 ]; then echo "check.sh: failed: ${FAILED[*]}"; exit 1; fi
