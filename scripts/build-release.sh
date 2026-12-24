#!/usr/bin/env bash
# Builds release artifacts into dist/:
#   mirad (this OS), admin panel embedded, Android APKs (per ABI).
#
#   scripts/build-release.sh           # on Linux: mirad in a Debian 12
#                                      # container, so it runs on older distros
#   scripts/build-release.sh --host    # mirad with this PC's toolchain and
#                                      # glibc (can't be released)
#   scripts/build-release.sh --mirad   # only dist/mirad: no APKs, no signing
#
# The container needs podman or docker; without either it's a host build,
# with a warning. Android signing needs mobile/android/key.properties
# (git-ignored; see docs/RELEASING.md). To try a build without the release
# key: ORG_GRADLE_PROJECT_miraDebugSigning=true (can't be released).
set -euo pipefail
cd "$(dirname "$0")/.."
HOST=0
ONLY_MIRAD=0
for a in "$@"; do
  case "$a" in
    --host) HOST=1 ;;
    --mirad) ONLY_MIRAD=1 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done
export PATH="$HOME/.local/share/flutter/bin:$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
# Gradle (and the Rust build it drives) needs JDK 21; a newer default Java breaks it.
if [ -z "${JAVA_HOME:-}" ] && [ -d /usr/lib/jvm/java-21-openjdk ]; then
  export JAVA_HOME=/usr/lib/jvm/java-21-openjdk
fi
mkdir -p dist
# What dist/ is built from: release-github.sh only publishes a match. Written
# at the end, so a build that stops halfway doesn't count.
COMMIT="$(git rev-parse HEAD)$([ -z "$(git status --porcelain)" ] || echo -dirty)"
rm -f dist/BUILD_COMMIT

echo "==> admin panel"
(cd admin && pnpm install --frozen-lockfile >/dev/null && pnpm build >/dev/null)

ENGINE=$(type -P podman || type -P docker || true)
if [ "$(uname -s)" != Linux ]; then HOST=1; fi
if [ "$HOST" = 0 ] && [ -z "$ENGINE" ]; then
  echo "WARNING: no podman or docker: building mirad for this PC's glibc only" >&2
  HOST=1
fi
if [ "$HOST" = 1 ]; then
  echo "==> mirad (this PC's toolchain)"
  cargo build --release --locked -p mira-daemon
  cp target/release/mirad dist/
else
  echo "==> mirad (Debian 12 container)"
  IMAGE=mira-build-deb12
  "$ENGINE" build -q -t "$IMAGE" -f packaging/linux/build.Containerfile packaging/linux >/dev/null
  # Repo read-only; crates and the target folder in volumes, so rebuilds are
  # incremental. The binary comes out on stdout: no files owned by root.
  "$ENGINE" run --rm -v "$PWD:/src:ro" -w /src \
    -v mira-cargo-registry:/opt/cargo/registry -v mira-target-deb12:/target \
    -e CARGO_TARGET_DIR=/target "$IMAGE" \
    sh -c 'cargo build --release --locked -p mira-daemon >&2 && cat /target/release/mirad' > dist/mirad.new
  chmod 755 dist/mirad.new
  mv -f dist/mirad.new dist/mirad
  scripts/check-glibc.sh dist/mirad
fi

[ "$ONLY_MIRAD" = 0 ] || exit 0

# One version for everything: Cargo.toml's. Android's build number must only
# grow: 1.2.3 → 10203 (flutter adds 1000/2000/4000 per ABI split).
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
IFS=. read -r MA MI PA <<< "${VERSION%%-*}"
BUILD=$((MA * 10000 + MI * 100 + PA))

echo "==> Android APKs ($VERSION, build $BUILD)"
(cd mobile && flutter build apk --release --split-per-abi --build-name "$VERSION" --build-number "$BUILD")
cp mobile/build/app/outputs/flutter-apk/app-*-release.apk dist/

(cd dist && sha256sum mirad app-*-release.apk > SHA256SUMS)

# Update manifest (asset URLs are relative to latest.json; host dist/ anywhere,
# or point mirad at file:///path/to/dist/latest.json).
sum() { sha256sum "dist/$1" | cut -d' ' -f1; }
{
  echo "{"
  echo "  \"version\": \"$VERSION\","
  echo "  \"notes\": \"$(git log -1 --pretty=%s | sed 's/"/\\"/g')\","
  echo "  \"assets\": {"
  echo "    \"linux-$(uname -m)\": { \"url\": \"mirad\", \"sha256\": \"$(sum mirad)\" }"
  if [ -f dist/mirad.exe ]; then
    echo "    ,\"windows-x86_64\": { \"url\": \"mirad.exe\", \"sha256\": \"$(sum mirad.exe)\" }"
  fi
  echo "  },"
  echo "  \"android\": { \"url\": \"app-arm64-v8a-release.apk\", \"sha256\": \"$(sum app-arm64-v8a-release.apk)\" }"
  echo "}"
} > dist/latest.json
scripts/sign-manifest.sh dist/latest.json
echo "$COMMIT" > dist/BUILD_COMMIT
ls -la dist
