#!/usr/bin/env bash
# Makes every platform's icon from the masters in assets/brand (rsvg-convert
# and ImageMagick's `magick`). Run after changing the SVGs; commit the output.
#
#   scripts/make-icons.sh
#
# mira-mark*: no background (desktops, tray, web). mira-icon*: on a plate, for
# phones: iOS allows no transparency and Android cuts the plate to shape.
set -euo pipefail
cd "$(dirname "$0")/.."
B=assets/brand
png() { rsvg-convert -w "$2" -h "$2" "$1" -o "$3"; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT

# Windows: Setup, shortcuts, uninstall entry.
for s in 16 20 24 32 40 48 64 128 256; do png $B/mira-mark.svg $s "$T/w$s.png"; done
magick "$T"/w{16,20,24,32,40,48,64,128,256}.png packaging/windows/mira.ico
cp $B/mira-mark.svg packaging/windows/mira-icon.svg

# Android: legacy icon, then the adaptive layers (108 dp) and the
# monochrome layer for themed icons.
R=mobile/android/app/src/main/res
for d in mdpi:1 hdpi:1.5 xhdpi:2 xxhdpi:3 xxxhdpi:4; do
  n=${d%%:*} k=${d##*:}
  px() { python3 -c "print(round($1*$k))"; }
  png $B/mira-icon.svg "$(px 48)" "$R/mipmap-$n/ic_launcher.png"
  png $B/mira-foreground.svg "$(px 108)" "$R/mipmap-$n/ic_launcher_foreground.png"
  png $B/mira-monochrome.svg "$(px 108)" "$R/mipmap-$n/ic_launcher_monochrome.png"
done
mkdir -p "$R/mipmap-anydpi-v26"
cat > "$R/mipmap-anydpi-v26/ic_launcher.xml" <<'X'
<?xml version="1.0" encoding="utf-8"?>
<!-- Made by scripts/make-icons.sh from assets/brand. -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background"/>
    <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>
</adaptive-icon>
X
cat > "$R/values/ic_launcher_background.xml" <<'X'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#EEF1F6</color>
</resources>
X

# iOS: square, no transparency (iOS rounds it).
I=mobile/ios/Runner/Assets.xcassets/AppIcon.appiconset
for f in "$I"/Icon-App-*.png; do
  b=$(basename "$f" .png); spec=${b#Icon-App-}; size=${spec%%x*}; scale=${spec##*@}; scale=${scale%x}
  png $B/mira-icon-square.svg "$(python3 -c "print(round($size*$scale))")" "$T/i.png"
  magick "$T/i.png" -background '#eef1f6' -alpha remove -alpha off "$f"
done

# Tray (Linux, Windows, macOS): 32×32 RGBA, embedded in mirad.
png $B/mira-mark.svg 32 "$T/t.png"
magick "$T/t.png" -depth 8 "RGBA:crates/mira-daemon/src/tray-32.rgba"

# Admin panel favicon and the website.
cp $B/mira-mark.svg admin/static/favicon.svg
mkdir -p site
cp $B/mira-mark.svg site/icon.svg
cp $B/mira-mark-dark.svg site/icon-dark.svg
png $B/mira-icon.svg 180 site/apple-touch-icon.png
png $B/mira-mark.svg 512 site/icon-512.png

# For the Discord app (Developer Portal → App Icon).
mkdir -p dist && png $B/mira-icon-square.svg 1024 dist/mira-icon-1024.png
echo "icons done"
