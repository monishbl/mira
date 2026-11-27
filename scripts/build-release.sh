#!/usr/bin/env bash
# Builds release artifacts into dist/:
#   mirad (this OS), admin panel embedded, Android APKs (per ABI).
# Android release signing uses mobile/android/key.properties if present
# (git-ignored; see docs/RELEASING.md), otherwise the debug key.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.local/share/flutter/bin:$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
mkdir -p dist

echo "==> admin panel"
(cd admin && pnpm install --frozen-lockfile >/dev/null && pnpm build >/dev/null)

echo "==> mirad"
cargo build --release -p mira-daemon
cp target/release/mirad dist/

echo "==> Android APKs"
(cd mobile && flutter build apk --release --split-per-abi)
cp mobile/build/app/outputs/flutter-apk/app-*-release.apk dist/

(cd dist && sha256sum mirad app-*-release.apk > SHA256SUMS)

# Update manifest (asset URLs are relative to latest.json; host dist/ anywhere,
# or point mirad at file:///path/to/dist/latest.json).
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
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
ls -la dist
