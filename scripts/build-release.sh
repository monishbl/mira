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
ls -la dist
