#!/usr/bin/env bash
# Records Mira's transitions on the phone at 30 fps (scrcpy), one clip per
# scenario, and splits each into frames: OUT/<scenario>/NNN.png.
# Usage: device_record.sh SERIAL OUT_DIR
# Taps are in physical pixels for a 2400x1080 landscape screen (Home page 1:
# music widget left, clock top right, weather bottom middle).
set -u
SER=$1; OUT=$2; mkdir -p "$OUT"
a() { need_mira; adb -s "$SER" shell input "$@"; }

clip() { # name, then the actions as a function name
  local name=$1 fn=$2 secs=${3:-4}
  rm -rf "$OUT/$name" "$OUT/$name.mkv"; mkdir -p "$OUT/$name"
  timeout -s INT $((secs + 3)) scrcpy -s "$SER" --no-window --no-audio --no-control --max-fps=30 --max-size=1200 --record="$OUT/$name.mkv" >/dev/null 2>&1 &
  local pid=$!
  sleep 2.2   # scrcpy needs ~2 s before frames arrive
  $fn
  sleep "$secs"
  kill -INT $pid 2>/dev/null; wait $pid 2>/dev/null
  ffmpeg -v error -i "$OUT/$name.mkv" -vf fps=30 "$OUT/$name/%03d.png"
  echo "$name: $(ls "$OUT/$name" | wc -l) frames"
}

# Mira must be in front before any tap (never tap another app). Back closes
# an open view; it's only sent while Mira is in front with a view open.
front() { adb -s "$SER" shell dumpsys activity activities | grep -q "topResumedActivity=.*dev.mira.mira"; }
need_mira() { front || { echo "Mira is not in front — stopping (no taps sent)"; exit 1; }; }
home() { adb -s "$SER" shell monkey -p dev.mira.mira -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; sleep 1.5; need_mira; }

open_clock() { a tap 1800 260; }
open_weather() { a tap 1530 800; }
open_music() { a tap 700 450; }
pull() { a swipe 1200 300 1200 900 450; }
back() { a tap 1200 980; sleep 0.8; need_mira; }  # tap empty space (never the Back key: on Home it exits Mira)
menu_open() { a tap 20 540; }
menu_close() { a tap 2200 540; }
swipe_next() { a swipe 1900 600 500 600 300; }
swipe_prev() { a swipe 500 600 1900 600 300; }

home
clip clock-open open_clock; clip clock-close-tap back; sleep 0.5
open_clock; sleep 1.5; clip clock-close-pull pull; sleep 0.5
clip weather-open open_weather; clip weather-close-tap back; sleep 0.5
open_weather; sleep 1.5; clip weather-close-pull pull; sleep 0.5
clip music-open open_music; clip music-close-tap back; sleep 0.5
open_music; sleep 1.5; clip music-close-pull pull; sleep 0.5
clip menu-open menu_open 2; clip menu-close menu_close 2
clip swipe swipe_next 2; swipe_prev; sleep 1
