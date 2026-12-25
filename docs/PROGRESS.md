# Mira: what's been built so far

Mira turns your phone into a control deck for your PC. It has three parts:
the daemon `mirad` on the PC, an admin panel in the browser, and the phone
app. Everything is in `github.com/monishbl/mira`.

## Core

- **Connection:** the phone connects over USB and Wi‑Fi at the same time and
  switches between them without losing anything. Wi‑Fi is encrypted; pairing
  works over the cable or with a code.
- **USB without Developer mode:** the cable uses Android's accessory mode, and
  adb is only a fallback. Only Mira itself can use the cable link on the
  phone. On Linux this needs a one‑time udev rule
  (`packaging/linux/51-mira-android.rules`). On Windows the cable still
  needs USB debugging (adb); USB tethering and Wi‑Fi don't.
- **PC control:** launching apps, hotkeys and macros, volume and a per‑app
  mixer, mic mute and push‑to‑talk, now playing with player switching, audio
  output switching, lock and display off, do‑not‑disturb (Tessera focus
  mode), and system stats.
- **Quick settings:** Wi-Fi (join a known network, on/off), Bluetooth
  (connect, disconnect, on/off) and the busiest apps, as lists on the phone.
  Switching was only tried against stand-ins for NetworkManager and BlueZ,
  not on a real adapter; on Windows it is untested (no such hardware there).
- **Dev servers and projects:** see and stop what runs on which port, and
  open a project in your editor or terminal from the phone.
- **Jellyfin:** continue watching, next up, latest and every show by season,
  played on the player you choose, with back, forward, previous, next, stop,
  volume and mute; name and password or an API key (tried on 10.8 and 12.4).
- **Everyday apps** (`crates/mira-daemon/src/everyday/`), each a list that
  runs only while its card is on a connected phone's screens:
  - mail (Gmail, Outlook, iCloud, any IMAP), tasks (Todoist, Google, Microsoft;
    tick off and add), Slack (status, messages to you), what chat apps said last;
  - news, podcasts, scores, stocks, habits, notes, new downloads, files that
    OneDrive or Google Drive keep on the PC;
  - Stremio, Plex, Steam, Audiobookshelf, torrents, mpv and VLC (subtitles,
    audio track, speed), who's live on Twitch, YouTube subscriptions;
  - music library, search and "play on" for Spotify and Cider; Kasa and Govee
    lights and plugs; GitHub failed builds and notifications.
  Tried for real: mpv, VLC 3.0, Audiobookshelf, qBittorrent, Transmission,
  news, scores, stocks, files. Only against stand-ins: Kasa, Govee, Plex.
  Only the refusal of a wrong key: Slack, Todoist, Gmail, Stremio. Not yet
  with a real account: Microsoft, Google, Twitch, Spotify, Cider, Discord.
- **Phone Continuity (for the desktop):** the phone's notifications
  (calls and texts included, opt-in per app), its clipboard both ways and
  "the paired phone is here" for a lock screen, on mirad's `/v1/` API
  (`docs/DESKTOP-API.md`); the desktop can press their buttons (answer or
  decline calls, reply) and set "Clipboard to phone". Android side type-checked, not yet tried on the
  phone.
- **Phone as PC device:** the phone works as the PC's mic and webcam, and can
  play the PC's audio.
- **Integrations:**
  - weather, with sunrise and sunset;
  - calendars and world clocks (cities editable in the admin panel or on the
    phone);
  - timers and checklists;
  - Claude Code sessions and usage, across all three profiles;
  - music services with an up‑next queue;
  - OBS, Home Assistant, MQTT, GitHub, Twitch/YouTube, webhooks;
  - a rules engine for automations.

## Phone app

- **Home:** two layouts, Widget grid and Pebbles (the default).
- **Expanding views:** long‑press any card and it opens into its full view.
  The card glides to the centre, becomes the full view, and its extras
  stagger in, with natural easing in both directions.
- **Full views:**
  - **Music:** cover‑flow with glow and auto‑return, plus a combined source
    and output sheet.
  - **Clock:** four faces (digits, flip, analog, world); the one you pick is
    remembered.
  - **Also:** weather, a core grid, and calendar, AI and notification lists.
- **Screensaver** depends on what's going on: music playing gives the
  cover‑flow with a small clock; otherwise an open view dims in place;
  otherwise it's the clock face you picked.
- **Side menu:** opened by swiping, long‑pressing empty space or a two‑finger
  tap. Your Controls screen (app mixer, sliders, stats) was restored.
- **Staying on:** the screen stays on while Mira is open, and Android has been
  asked not to put it to sleep or kill it.
- **Calls:** a call pauses the mic, camera and PC audio and resumes them
  afterwards. The camera reopens on its own if another app took it.

- **Phone and PC together:** the phone's notifications on the PC, with
  replies; a shared clipboard; buttons on PC notifications (KDE,
  GNOME with the extension, mako, Tessera; dismiss elsewhere and on Windows); find my
  phone; voice typing into AI messages and any PC window; AI questions and
  notifications from all paired PCs at once.

## Updates and running permanently

- `mirad` runs as a release build from `~/.local/bin` as a systemd user
  service: it starts with the desktop and restarts if it crashes.
- The daemon and the app share one version number, **1.29.1** at the
  time of writing (25 December 2026); `Cargo.toml` has the current one.
- **Phone updates without adb:** "Update phones" in the admin panel sends the
  app over the link. The phone checks the file's hash and Android asks you to
  confirm the install. Mira reopens afterwards, or leaves a notification if
  Android doesn't allow that.
- `scripts/install-local.sh` builds, publishes the release locally and
  installs the service. `scripts/release-github.sh` publishes a release on
  GitHub, which every Mira updates from (see RELEASING.md).

## Performance work

| | Before | Now |
|---|---|---|
| Daemon memory | 240 MB | 52 MB |
| Daemon CPU at idle | ~6% | ~0.8% |
| Link wake‑ups per connection | 50/s | about one per second |
| Keep‑alive pings | 4/s on every path | 1/s on the path in use, every 10 s on the standby |

- **Biggest win, mostly for your battery:** the phone's Wi‑Fi radio can now
  sleep. A pulled cable is still noticed instantly.
- **Claude logs:** the daemon no longer re‑reads 4.8 GB of them at every start;
  old usage is cached.
- **Less traffic:** PC stats are only sampled and sent while a stats screen is
  visible, and music position updates aren't sent every second (the phone
  estimates the position itself).
- **Phone redraws:** only the progress bar redraws each second while music
  plays, and nothing redraws while paused.

## Notable fixes

- **Doubled time on the clock:** the opening animation's copy of the time
  stayed under the clock faces and showed through when swiping. The same
  leftover existed under the music cover flow. Both are now removed once the
  live view takes over.
- **Version mismatches:** messages between phone and PC were misread when they
  were a version apart. Fixed, and a test now locks the message order.
- **Release builds:** they broke when run from the script because of the wrong
  Java version; the script now sets Java 21.
- **Song progress test:** it was flaky because the progress bar moved with real
  time; it now uses the test clock.

## Testing

- On 24 December 2026 (1.27.1): 475 Rust tests and 331 phone tests passing.
  13 Rust tests are ignored (they need real devices or a live service) and 62
  phone tests skipped (they only make screenshots).
- `scripts/check.sh` runs them all, with the linters; the same checks are set
  up for GitHub Actions (`.github/workflows/ci.yml`).
- `scripts/soak.py` is a long soak test: daemon memory, CPU and restarts, the
  phone's battery and memory, and every disconnect, reconnect and warning.

## Still open

- **Windows:** mic/audio and player/output switching are written but untested
  on a Windows PC. The virtual webcam (Windows 11) works in a VM's Camera
  app; Teams, Zoom, OBS and Chrome are untested.
- **iOS:** needs a Mac to build.
- **Untested on a real call:** the call and camera hand‑off.
- **Your taps on the phone:** "Allow" on the battery prompt, and "Reopen Mira
  by itself after updating" on the update card.
- **`claude-mov` login:** only you can sign in again.
