#!/usr/bin/env bash
# Publishes a release on GitHub (monishbl/mira) that every Mira updates from.
#
#   scripts/release-github.sh [windows-dir] [notes]
#
# Needs: dist/ from scripts/install-local.sh (or build-release.sh) for this
# very commit, and the Windows build (Mira-Setup-<v>-x64.exe, .msi, .zip) in
# windows-dir (default: dist/windows). Writes latest.json with this
# release's download links and checksums; Mira finds it through
# https://github.com/monishbl/mira/releases/latest/download/latest.json.
#
# Nothing is written or published until all of these hold: no uncommitted
# changes, the version's tag is new (or already on this commit), dist/ was
# built from this commit, mirad runs on glibc 2.36, the APKs are this version
# and signed with Mira's release key, and scripts/check.sh passes. There is
# no switch to skip them. A tag is never moved: to fix a release, bump the
# version.
set -euo pipefail
cd "$(dirname "$0")/.."

REPO=monishbl/mira
# SHA-256 of the certificate every published APK is signed with (public:
# `apksigner verify --print-certs`). Android refuses updates by another key.
APK_CERT=a30fb5d5427655f7aea0168eabc280596e121db6c99e50aa545e63a082097c6b
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$V"
WIN=${1:-dist/windows}
NOTES=${2:-$(git log -1 --format=%s)}
OUT="dist/github-$V"
BASE="https://github.com/$REPO/releases/download/$TAG"

die() { echo "release: $*" >&2; exit 1; }
need() { [ -f "$1" ] || die "missing $1"; }

# --- Checks. No side effects above the "Release" line below.

HEAD=$(git rev-parse HEAD)
dirty=$(git status --porcelain)
[ -z "$dirty" ] || die "uncommitted changes; commit or stash them first:
$dirty"

# The commit a tag points at, here and on GitHub (^{} for annotated tags).
local_tag=$(git rev-parse -q --verify "refs/tags/$TAG^{commit}" || true)
remote=$(git ls-remote origin "refs/tags/$TAG" "refs/tags/$TAG^{}") || die "can't read the tags on GitHub"
remote_tag=$(tail -n 1 <<< "$remote" | cut -f1)
for t in "$local_tag" "$remote_tag"; do
  [ -z "$t" ] || [ "$t" = "$HEAD" ] || die "$TAG exists already, on another commit ($t). Bump the version in Cargo.toml"
done
# The push below isn't forced: find out now if it would be refused.
main=$(git ls-remote origin refs/heads/main | cut -f1)
[ -z "$main" ] || git merge-base --is-ancestor "$main" "$HEAD" 2>/dev/null ||
  die "main on GitHub has commits that aren't here: fetch and merge them first"

APKS=(dist/app-arm64-v8a-release.apk)
need "${APKS[0]}"
for f in dist/app-armeabi-v7a-release.apk dist/app-x86_64-release.apk; do [ ! -f "$f" ] || APKS+=("$f"); done
need dist/mirad
need "$WIN/Mira-Setup-$V-x64.exe"
need dist/BUILD_COMMIT
built=$(cat dist/BUILD_COMMIT)
[ "$built" = "$HEAD" ] || die "dist/ was built from $built, not from $HEAD: run scripts/build-release.sh again"
scripts/check-glibc.sh dist/mirad

# The newest build-tools (aapt reads the version, apksigner the key).
tools=$(find "${ANDROID_HOME:-$HOME/Android/Sdk}/build-tools" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -1)
{ [ -x "$tools/aapt" ] && [ -x "$tools/apksigner" ]; } || die "aapt and apksigner not found: install Android build-tools (or set ANDROID_HOME)"
for f in "${APKS[@]}"; do
  got=$("$tools/aapt" dump badging "$f" | sed -n "s/.*versionName='\([^']*\)'.*/\1/p")
  [ "$got" = "$V" ] || die "$f is version $got, not $V"
  certs=$("$tools/apksigner" verify --print-certs "$f") || die "$f has no valid signature"
  if grep -q 'CN=Android Debug' <<< "$certs"; then die "$f is signed with the debug key (see docs/RELEASING.md)"; fi
  digests=$(sed -n 's/.*certificate SHA-256 digest: //p' <<< "$certs" | sort -u)
  [ "$digests" = "$APK_CERT" ] || die "$f isn't signed with Mira's release key (certificate $digests)"
done

scripts/check.sh || die "scripts/check.sh failed"
[ -z "$(git status --porcelain)" ] && [ "$(git rev-parse HEAD)" = "$HEAD" ] || die "the tree changed while the checks ran"

# --- Release.

scripts/package-linux.sh dist/mirad
rm -rf "$OUT" && mkdir -p "$OUT"

# Linux: the daemon binary (it replaces itself).
cp dist/mirad "$OUT/mirad-linux-x86_64"
# For the site, the AUR and package managers; install.sh downloads the files.
cp scripts/install.sh dist/linux/mira-linux-files.tar.gz "$OUT/"
cp dist/linux/*.deb dist/linux/*.rpm "$OUT/"
# Phones.
cp dist/app-arm64-v8a-release.apk "$OUT/Mira-$V-arm64.apk"
[ -f dist/app-armeabi-v7a-release.apk ] && cp dist/app-armeabi-v7a-release.apk "$OUT/Mira-$V-armv7.apk"
[ -f dist/app-x86_64-release.apk ] && cp dist/app-x86_64-release.apk "$OUT/Mira-$V-x86_64.apk"
# Windows: the Setup updates in place (silent upgrade).
cp "$WIN/Mira-Setup-$V-x64.exe" "$OUT/"
[ -f "$WIN/Mira-$V-x64.msi" ] && cp "$WIN/Mira-$V-x64.msi" "$OUT/"
[ -f "$WIN/mira-windows-$V-x64.zip" ] && cp "$WIN/mira-windows-$V-x64.zip" "$OUT/"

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
(cd "$OUT" && sha256sum -- * | grep -vE ' (latest\.json(\.sig)?|SHA256SUMS)$' > SHA256SUMS)

# Neither is forced: git refuses if GitHub changed since the checks.
[ -n "$local_tag" ] || git tag "$TAG" "$HEAD"
git push --atomic origin "$HEAD:refs/heads/main" "refs/tags/$TAG"
if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
  gh release upload "$TAG" -R "$REPO" --clobber "$OUT"/*
else
  gh release create "$TAG" -R "$REPO" --title "Mira $V" --notes "$NOTES" --latest "$OUT"/*
fi
echo "Released $TAG: https://github.com/$REPO/releases/tag/$TAG"
