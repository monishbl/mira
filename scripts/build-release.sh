#!/usr/bin/env bash
# Builds release artifacts into dist/:
#   mirad (this OS), admin panel embedded, Android APKs (per ABI).
# Android release signing uses mobile/android/key.properties if present
# (git-ignored; see docs/RELEASING.md), otherwise the debug key.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.local/share/flutter/bin:$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
# Gradle (and the Rust build it drives) needs JDK 21; a newer default Java breaks it.
if [ -z "${JAVA_HOME:-}" ] && [ -d /usr/lib/jvm/java-21-openjdk ]; then
  export JAVA_HOME=/usr/lib/jvm/java-21-openjdk
fi
mkdir -p dist

echo "==> admin panel"
(cd admin && pnpm install --frozen-lockfile >/dev/null && pnpm build >/dev/null)

echo "==> mirad"
cargo build --release -p mira-daemon
cp target/release/mirad dist/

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
ls -la dist
