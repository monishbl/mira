#!/usr/bin/env bash
# Builds dist/Mira.app (unsigned) on a Mac: mirad for Apple Silicon and
# Intel joined into one universal binary, the admin panel embedded, plus the
# LaunchAgent for start at login.
#
#   scripts/build-macos.sh            # universal (arm64 + x86_64)
#   scripts/build-macos.sh --native   # this Mac's architecture only (faster)
#   scripts/build-macos.sh --adhoc    # also ad-hoc sign the bundle, so macOS
#                                     # keeps its privacy permissions across
#                                     # rebuilds of the same path
#
# Needs: Xcode command line tools (xcode-select --install), rustup with
# aarch64-apple-darwin and x86_64-apple-darwin, pnpm. Nothing is installed or
# signed with a real identity; Gatekeeper will say the app is from an
# unidentified developer (right-click → Open, once).
#
# Result:
#   dist/Mira.app/Contents/Info.plist
#   dist/Mira.app/Contents/MacOS/mirad
#   dist/Mira.app/Contents/Resources/dev.mira.mirad.plist  (LaunchAgent template)
#   dist/Mira-<version>-macos.zip
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Darwin ]; then
  echo "build-macos.sh runs on macOS (it needs the macOS SDK to link)." >&2
  exit 1
fi

NATIVE=0
ADHOC=0
for a in "$@"; do
  case "$a" in
    --native) NATIVE=1 ;;
    --adhoc) ADHOC=1 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=dist/Mira.app
mkdir -p dist

echo "==> admin panel"
(cd admin && pnpm install --frozen-lockfile >/dev/null && pnpm build >/dev/null)

# Big Sur is the oldest macOS Apple Silicon shipped with.
export MACOSX_DEPLOYMENT_TARGET=11.0

if [ "$NATIVE" = 1 ]; then
  TARGETS=("$(rustc -vV | sed -n 's/^host: //p')")
else
  TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
fi

BINS=()
for t in "${TARGETS[@]}"; do
  echo "==> mirad ($t)"
  rustup target add "$t" >/dev/null
  cargo build --release -p mira-daemon --target "$t"
  BINS+=("target/$t/release/mirad")
done

echo "==> Mira.app ($VERSION)"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ "${#BINS[@]}" -gt 1 ]; then
  lipo -create -output "$APP/Contents/MacOS/mirad" "${BINS[@]}"
else
  cp "${BINS[0]}" "$APP/Contents/MacOS/mirad"
fi
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
cp packaging/macos/dev.mira.mirad.plist "$APP/Contents/Resources/"
plutil -lint "$APP/Contents/Info.plist" >/dev/null

if [ "$ADHOC" = 1 ]; then
  echo "==> ad-hoc signature"
  codesign --force --deep --sign - "$APP"
fi

(cd dist && rm -f "Mira-$VERSION-macos.zip" && ditto -c -k --keepParent Mira.app "Mira-$VERSION-macos.zip")
lipo -info "$APP/Contents/MacOS/mirad"

cat <<EOF

Built $APP.
  Run it:            open $APP          (or $APP/Contents/MacOS/mirad for logs)
  Start at login:    $APP/Contents/MacOS/mirad autostart on
                     (writes ~/Library/LaunchAgents/dev.mira.mirad.plist; the
                     admin panel's "Start at login" does the same)
  Permissions:       see docs/TESTING-MACOS.md
EOF
