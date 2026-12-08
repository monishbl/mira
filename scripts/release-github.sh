#!/usr/bin/env bash
# Publishes a release on GitHub (monishbl/mira) that every Mira updates from.
#
#   scripts/release-github.sh [windows-dir] [notes]
#
# Needs: dist/ from scripts/install-local.sh (or build-release.sh) for this
# version, and the Windows build (Mira-Setup-<v>-x64.exe, .msi, .zip) in
# windows-dir (default: dist/windows). Writes latest.json with this
# release's download links and checksums; Mira finds it through
# https://github.com/monishbl/mira/releases/latest/download/latest.json.
set -euo pipefail
cd "$(dirname "$0")/.."

REPO=monishbl/mira
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$V"
WIN=${1:-dist/windows}
NOTES=${2:-$(git log -1 --format=%s)}
OUT="dist/github-$V"
BASE="https://github.com/$REPO/releases/download/$TAG"

rm -rf "$OUT" && mkdir -p "$OUT"
need() { [ -f "$1" ] || { echo "missing $1" >&2; exit 1; }; }

# Linux: the daemon binary (it replaces itself).
need dist/mirad
cp dist/mirad "$OUT/mirad-linux-x86_64"
# Phones.
need dist/app-arm64-v8a-release.apk
cp dist/app-arm64-v8a-release.apk "$OUT/Mira-$V-arm64.apk"
[ -f dist/app-armeabi-v7a-release.apk ] && cp dist/app-armeabi-v7a-release.apk "$OUT/Mira-$V-armv7.apk"
[ -f dist/app-x86_64-release.apk ] && cp dist/app-x86_64-release.apk "$OUT/Mira-$V-x86_64.apk"
# Windows: the Setup updates in place (silent upgrade).
need "$WIN/Mira-Setup-$V-x64.exe"
cp "$WIN/Mira-Setup-$V-x64.exe" "$OUT/"
[ -f "$WIN/Mira-$V-x64.msi" ] && cp "$WIN/Mira-$V-x64.msi" "$OUT/"
[ -f "$WIN/mira-windows-$V-x64.zip" ] && cp "$WIN/mira-windows-$V-x64.zip" "$OUT/"

# The APK must be this version (an older one would be offered as "new").
aapt=$(ls "${ANDROID_HOME:-$HOME/Android/Sdk}"/build-tools/*/aapt 2>/dev/null | tail -1 || true)
if [ -n "$aapt" ]; then
  got=$("$aapt" dump badging "$OUT/Mira-$V-arm64.apk" | sed -n "s/.*versionName='\([^']*\)'.*/\1/p")
  [ "$got" = "$V" ] || { echo "APK is $got, not $V" >&2; exit 1; }
fi

sha() { sha256sum "$1" | cut -d' ' -f1; }
python3 - "$OUT" "$V" "$BASE" "$NOTES" <<'PY'
import json, sys, hashlib, os
out, v, base, notes = sys.argv[1:]
def a(name):
    h = hashlib.sha256(open(os.path.join(out, name), 'rb').read()).hexdigest()
    return {"url": f"{base}/{name}", "sha256": h}
m = {
    "version": v,
    "notes": notes,
    "assets": {
        "linux-x86_64": a("mirad-linux-x86_64"),
        "windows-x86_64-setup": a(f"Mira-Setup-{v}-x64.exe"),
    },
    "android": a(f"Mira-{v}-arm64.apk"),
}
json.dump(m, open(os.path.join(out, "latest.json"), "w"), indent=2)
PY
scripts/sign-manifest.sh "$OUT/latest.json"
(cd "$OUT" && sha256sum -- * | grep -v ' latest.json\(.sig\)\?$' > SHA256SUMS)

git push origin "HEAD:refs/heads/main"
git tag -f "$TAG" && git push -f origin "refs/tags/$TAG"
if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
  gh release upload "$TAG" -R "$REPO" --clobber "$OUT"/*
else
  gh release create "$TAG" -R "$REPO" --title "Mira $V" --notes "$NOTES" --latest "$OUT"/*
fi
echo "Released $TAG: https://github.com/$REPO/releases/tag/$TAG"
