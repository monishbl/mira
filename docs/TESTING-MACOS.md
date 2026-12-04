# Testing Mira on macOS

The macOS backends (`crates/mira-platform/src/mac/`) were written and
type-checked from Linux (`cargo check --target aarch64-apple-darwin`); none
of them has run on a Mac yet. This is the list to go through on real
hardware, ideally once on Apple Silicon and once on an Intel Mac.

## Build

```sh
scripts/build-macos.sh            # universal Mira.app in dist/ (arm64 + x86_64)
scripts/build-macos.sh --native   # this Mac only, faster
scripts/build-macos.sh --adhoc    # ad-hoc sign, so permissions survive rebuilds
```

Run it with logs: `dist/Mira.app/Contents/MacOS/mirad` (add
`RUST_LOG=debug` for more). The admin panel is at http://127.0.0.1:7700.

- [ ] Builds for `aarch64-apple-darwin` and `x86_64-apple-darwin`; `lipo -info` lists both.
- [ ] Links: CoreAudio, AudioToolbox, CoreGraphics, IOKit, AppKit frameworks (link errors here are the first thing that could not be checked from Linux).
- [ ] `cargo test -p mira-platform` passes on the Mac (`mac::media` and `mac::power` parsers).

## Permissions

macOS asks for these the first time a feature needs them; grant them to
**mirad** (or Mira.app) in System Settings → Privacy & Security. A rebuilt
unsigned binary may be asked again (use `--adhoc` to avoid it).

| Permission | Needed for |
|---|---|
| Accessibility | hotkeys, typing, touchpad (CGEvent), moving / snapping / closing windows (System Events) |
| Automation → Music, Spotify | now playing and its controls |
| Automation → System Events | window control, lock fallback |
| Screen Recording | window titles of other apps (dock, meeting detection, "screens follow app" by title), screenshots |

- [ ] Each prompt appears once, and the feature works right after granting it.
- [ ] Without Screen Recording, the app dock still lists apps (by app name, no titles).

## Menu-bar icon and start at login

- [ ] The Mira icon appears in the menu bar; no Dock icon (`LSUIElement`, activation policy *Accessory*).
- [ ] Its menu: phone count and battery update within ~2 s; **Open admin panel** opens the browser; **Quit Mira** ends mirad.
- [ ] `--no-tray` runs without the icon (the daemon then stays on the main thread).
- [ ] **Start at login** (menu or admin panel) writes `~/Library/LaunchAgents/dev.mira.mirad.plist`; after logging out and in, mirad runs. Turning it off removes the file.
- [ ] `mirad autostart on|off|status` from Terminal does the same.

## Input

- [ ] Hotkeys: Copy / Paste / Undo tiles send ⌘C / ⌘V / ⌘Z (`cmd+…` on macOS); Discord mute / deafen send ⌘⇧M / ⌘⇧D; a custom `ctrl+shift+t` sends Control-Shift-T.
- [ ] Typing text (ASCII and accented / emoji), touchpad move, click, right click, scroll.
- [ ] Screenshot tile sends ⌘⇧3.

## Audio (CoreAudio)

- [ ] The mixer lists every output and input (built-in speakers, AirPods, USB interfaces, BlackHole) with the default marked.
- [ ] Volume and mute per device; a change in Control Center shows on the phone within ~1 s.
- [ ] Devices with only per-channel volume (some USB / Bluetooth) still move (left and right together).
- [ ] Mics without a mute control: muting drops the level to 0 and unmuting restores 75%.
- [ ] **Audio devices** tile: switching the default output (and input) works; alerts follow the output; plugging AirPods in updates the list at once.
- [ ] Ids are `out:<UID>` / `in:<UID>` and survive replugging (a tile bound to a device keeps working).

## Media (Music, Spotify)

- [ ] With neither app open, no `osascript` runs (check Activity Monitor).
- [ ] Spotify: title, artist, album, cover (https art), position, play/pause, next, previous, seek, shuffle, repeat on/off.
- [ ] Music: the same, with the cover from the track's artwork (written to `$TMPDIR/mira-art/`), repeat off/one/all, like (favorite) on macOS 14+ (and "love" before).
- [ ] Both open: the phone's player switcher lists both and picking one sticks.
- [ ] Neither open, a browser playing: play/pause, next, previous reach it (MediaRemote send-command). If macOS refuses, the phone shows an error rather than nothing.

## Presence ("sleep with the PC")

- [ ] Idle: after the set idle time without input, phones with "Sleep with the PC" turn their screen off; touching the Mac wakes them.
- [ ] Lock (⌃⌘Q): phones see it within ~2 s.
- [ ] Displays off (`pmset displaysleepnow`): seen within ~2 s.
- [ ] Sleep (Apple menu → Sleep, lid close): phones hear it before the network goes (the watcher delays sleep ~1 s); after wake it clears.

## Quick actions and power

- [ ] Lock tile locks at once (SACLockScreenImmediate; if that symbol is gone, ⌃⌘Q through System Events).
- [ ] Displays off / on (`pmset displaysleepnow`, `caffeinate -u`).
- [ ] Do not disturb: create two Shortcuts named **Mira DND On** and **Mira DND Off** (Set Focus → Do Not Disturb on/off); the tiles run them. Without them, the tiles log a warning only.
- [ ] Sleep timer with "then sleep": the Mac sleeps (`pmset sleepnow`).
- [ ] Keep awake: `caffeinate -dis -w <mirad pid>` runs while on and is gone when off or when mirad quits.

## Desktop

- [ ] App dock: windows front to back, the frontmost marked, icons from each app bundle (128 px via `sips`), app names as Finder shows them. Opening / closing a window updates within ~1 s; nothing polls while no dock tile is placed.
- [ ] Tapping a window focuses and raises it (also across displays).
- [ ] Snap: left / right halves, maximize (fills the usable area, menu bar and Dock excluded), fullscreen toggle, center; close and minimize from the window sheet.
- [ ] Saved layouts: capture, then apply (windows return to their places).
- [ ] No Desktops (Spaces) tiles or display setups are offered; the admin panel's Desktop page says why.
- [ ] Screens follow the focused app (CoreGraphics, 750 ms).
- [ ] Meetings: Zoom / Teams windows detected; Meet in Chrome / Safari detected when Screen Recording is granted (titles); meeting buttons send the Mac shortcuts (Zoom ⌘⇧A / ⌘⇧V, Teams ⌘⇧M…).

## Brightness

- [ ] Built-in display (MacBook, iMac): a brightness tile in the gallery; the slider moves the panel; the brightness keys update the tile within ~3 s.
- [ ] External monitor with `m1ddc` installed (Apple Silicon): **Find displays** lists it; the slider works. Without m1ddc the Desktop page explains how to add it.
- [ ] Intel Macs: built-in brightness through DisplayServices; external monitors aren't supported (m1ddc is Apple Silicon only).

## Clipboard and screenshots

- [ ] Clipboard history: text copied on the Mac appears on the phone within ~0.5 s; copies from 1Password / other password managers (concealed / transient types) don't.
- [ ] Snippets: tap copies (`pbcopy`), long-press pastes with ⌘V.
- [ ] Screenshot tiles (screen / window / area) save PNGs to `~/Pictures/Screenshots`; "area" shows the crosshair picker.

## Phone mic and camera

- [ ] With BlackHole 2ch installed (`brew install blackhole-2ch`), the phone mic plays into it; Zoom / Discord / QuickTime recording from **BlackHole 2ch** hears the phone. Latency feels like Windows' (~60 ms queue).
- [ ] Without BlackHole: the phone shows "no output device matching “BlackHole”…" with install instructions.
- [ ] The device name field (Integrations → Phone mic and camera on macOS) picks another cable (e.g. Loopback).
- [ ] Phone camera: the phone gets a clear "needs a signed CoreMediaIO camera extension" error. (Making the phone a real webcam needs a signed, notarized camera extension in an app bundle; out of scope until Mira has a Developer ID.)
- [ ] PC audio → phone: a clear "not supported on macOS yet" error.

## Notifications

- [ ] Mira's own notifications show in Notification Center (as "Script Editor": `osascript display notification`).
- [ ] Mirroring other apps' notifications to the phone is not available (macOS has no API for it).

## Not on macOS (by design or not yet)

Per-app volume and app audio routing, soundboard into the mic, ducking,
emergency mute's per-stream part, audio levels / visualizer (all need a
virtual audio driver), notifications mirroring, Spaces, display setups,
power profiles, PC audio → phone, phone camera as a webcam.
