# Mira — Architecture

Mira turns a phone or tablet into a control deck + desk panel for a PC.
Everything runs locally; no account, no cloud.

```
 ┌──────────────── Phone / Tablet (Flutter) ────────────────┐
 │  UI (grid of buttons + widgets)   camera/mic capture     │
 │            │                          │ (HW H.264 / Opus)│
 │            ▼                          ▼                  │
 │        mira-link (Rust, via flutter_rust_bridge)         │
 │      one logical session over N physical paths           │
 └─────────┬─────────────────────────────┬──────────────────┘
           │ path: USB                   │ path: Wi-Fi / Tailscale
           │ (accessory / adb reverse)   │ (WebSocket)
 ┌─────────▼─────────────────────────────▼──────────────────┐
 │                  mira-daemon (Rust, native)              │
 │  session registry ─ action engine ─ rules engine         │
 │  integrations (built-in + WASM plugins)                  │
 │  platform layer: Linux │ Windows │ macOS                  │
 │  admin API + embedded Svelte admin panel (127.0.0.1)     │
 └──────────────────────────────────────────────────────────┘
```

## Crates / packages

| Path | Role |
|---|---|
| `crates/mira-link` | Transport-independent **session layer**: multipath, seq/ack, retransmit, resume, failover. Shared by daemon and phone. |
| `crates/mira-proto` | Application messages (layout, button events, state, media control). |
| `crates/mira-daemon` | Desktop binary: device server, adb watcher, admin API, actions. |
| `crates/mira-xfer` | File and text sharing engine (chunking, bulk lane, SHA-256, resume), shared by daemon, phone and sim. |
| `crates/mira-sim` | CLI fake phone, used to test failover (and file sharing: `file`, `text`) without a real device. |
| `crates/mira-platform` *(M2)* | OS traits (input, audio, media, launch, sysinfo) + per-OS impls. |
| `crates/mira-vcam` | Windows 11 camera source (`mira_vcam.dll`) behind "Mira Phone Camera". |
| `plugins/` | Example WASM plugins (their own workspace). The plugin host and its JSON interface are in the daemon (`plugins.rs`); see [PLUGINS.md](PLUGINS.md). |
| `admin/` *(M2)* | SvelteKit admin panel, built to static files and embedded in the daemon. |
| `mobile/` *(M3)* | Flutter app (Android, iOS, tablets). |

## Hot detach: how failover works

The goal is that unplugging USB is invisible to the user, including during
video and mic streaming.

1. **Session ≠ connection.** The phone opens one *session* and attaches
   several *paths* to it (USB and Wi-Fi at the same time). Both stay connected;
   the idle one carries only a ping every 10 s.
2. **Reliable channel** (control, layout, button presses): every message has a
   sequence number and is kept in a retransmit buffer until the peer acks it.
   When the active path dies, everything unacked is re-sent on the next path.
   The receiver drops duplicates and reorders by sequence number, so the app
   sees an exactly-once, in-order stream.
3. **Media channel** (video, mic): datagrams, never retransmitted. Re-sending
   stale video is worse than skipping it. On a path switch the session emits
   `ActivePathChanged`; the video sender forces a keyframe and the audio
   receiver's jitter buffer covers the gap (target: under 300 ms glitch).
4. **Detection.** USB unplug closes the adb-forwarded socket at once, which is
   the fast path. For silent drops the active path is pinged every second:
   after 2.5 s without an answer its traffic moves to the next healthy path,
   and after 8 s it's dropped. A standby path is dropped after 35 s of
   silence. These are the defaults in `mira-link/src/config.rs`, slow enough
   to let the phone's radio sleep; media uses the same ones.
5. **Path choice.** The best healthy path wins (USB > USB tethering > LAN >
   remote; `PathKind::preference`, the wire tags stay in declaration
   order). Switching back up to a cable after re-plugging waits until the
   path has been stable for 1 s, to prevent flapping.
6. **Resume.** If *all* paths drop, the session waits on the daemon for 60 s
   (configurable). The phone reconnects with `session_id + token + last_rx`
   and the backlog is replayed. No restart is needed.

## Transports

| Platform | USB | Wireless |
|---|---|---|
| Android | USB accessory (AOA, no USB debugging; `aoa.rs`), else `adb reverse tcp:7701 tcp:7701` set up by the daemon's adb watcher, else **USB tethering** (below) | WebSocket on the LAN (Wi-Fi, or Ethernet through a USB-C adapter), mDNS discovery |
| iOS | usbmuxd (libimobiledevice on Linux; Apple Mobile Device service on Windows) | same as Android |
| Remote | — | Tailscale / Cloudflare Tunnel to the same WebSocket |

### Finding the PC without typing (Android)

The phone keeps one keeper per path (`mobile/rust/src/api/client.rs`), all
attached to the same session at once, and the session picks the best:

| Path (`PathKind`) | How the phone finds the PC |
|---|---|
| `Usb` | The accessory bridge (`unix:@mira-usb`, `UsbLink.kt`), else adb reverse on `127.0.0.1:7701`. |
| `Tether` | USB tethering (the phone shares its network to the PC over the cable: `rndis0` / `ncm0` / `usb0` on the phone, a USB network adapter such as `enp0s20f0u3` on the PC, addresses from the phone's DHCP server, a random private /24 on Android 11+). Android doesn't let apps read the tethering leases or the neighbour table, so the phone tries, in order: the address the PC answered on last time, the PC's addresses it learned (Welcome `lan_urls`, mDNS) that fall on the tether subnet, then every host of the subnet (a /24 at most, `mira_link::nearby::tether_hosts`), all at once, with a 400 ms TCP connect to port 7701 and nothing sent (`nearby::probe`). A host that answers must complete Noise IK with the paired PC's key; any other is skipped. A whole-subnet scan runs when the interfaces change and at most every 15 s otherwise. It never pairs: an unpaired PC on the tether link only shows on the connect screen ("PC on USB tethering"), to pair with a code if the user taps it. |
| `Lan` | Saved addresses (from the PC's Welcome, typed, or found with NsdManager whose fingerprint matches a paired PC), over Wi-Fi or Ethernet only. |

`NetWatch.kt` reports the phone's interfaces (name, IPv4 address, prefix,
and the transport of its network: Wi-Fi, Ethernet, cellular, VPN; USB
tethering's interface is no network of its own and is known by its name)
on every `ConnectivityManager.NetworkCallback` change (networks without
internet included) and on `TETHER_STATE_CHANGED` / `USB_STATE`. The link
then (`mira_link::nearby::route`) dials a LAN address only over Wi-Fi or
Ethernet (on-link, or routed while one is up), never over mobile data or a
VPN (a carrier's 10.x link is not the LAN), leaves addresses on the tether
link to the tether path, and rescans the tether link at once. A changed
network also runs mDNS discovery for 12 s to learn the paired PC's
address. The phone shows the active path (USB, USB tethering, Wi-Fi,
Ethernet) in the side menu and Settings → Connection; the PC shows each
device's path in Admin → Devices (`/api/devices` `via` / `paths`; "lan" is
Wi-Fi or Ethernet, the PC can't tell which).

mirad needs nothing extra for tethering: the device port listens on
0.0.0.0 and the USB network adapter is a LAN interface for discovery and
`lan_urls` (`discovery::is_lan`). Host firewalls must allow TCP 7701 on it:
Windows puts a new network (the phone's tethering adapter) in the
**Public** profile, where the installer blocks Mira; set that network to
Private (Settings → Network → the adapter → Private) to use tethering.
firewalld/ufw users: allow 7701/tcp in the zone the adapter lands in.
`PathKind::Tether` is new on the wire (tag 3): a PC older than this
refuses that path (the phone keeps USB/Wi-Fi), so update the PC first.

Media shares the WebSocket with everything else, on USB and Wi-Fi: frames
marked as datagrams are never resent, and are dropped while 32 frames already
wait on the path. There is no QUIC transport; it would only help with TCP head-of-line
blocking on bad Wi-Fi, and isn't planned until the audio queues are bounded.

## Security

- Each PC has a static X25519 identity (`~/.config/mira/identity.json`, 0600);
  trusted devices are in `devices.json`.
- **Network paths** are Noise `IK` (phone knows the PC's key; PC only accepts
  trusted device keys). Large frames are chunked under Noise's 64 KiB limit.
- **Pairing** (USB or Wi-Fi): an unknown phone runs Noise `XX` with a
  commit/reveal short code; the phone shows 6 digits, the PC's user types
  them (prompt in the admin panel, desktop notification, tray, `mirad pair`).
  Until then the session gets nothing. Nothing pairs silently; plain USB
  from apps before 1.13 only gets an update. The old PC-shown code
  (`XXpsk3`) is refused.
- **Discovery**: mDNS `_mira._tcp` on LAN interfaces (name, OS, key
  fingerprint; toggle in Devices). It never grants anything.
- Revoking a device (admin panel, `mirad devices revoke`) closes its
  sessions immediately. Details and threat model: `docs/SECURITY.md`.
- Session tokens are only accepted inside an authenticated path.
- The phone dials only USB (incl. its PC on the USB tether link), the LAN
  over Wi-Fi or Ethernet (never mobile data or a VPN) and, with **Remote over Tailscale**
  switched on (off by default), its PC's tailnet address (100.64.0.0/10,
  fd7a:115c:a1e0::/48) that the user typed or the PC advertised over USB
  (`mira_link::local`). Never a name, relay or public address.
- The admin panel binds to `127.0.0.1` only. Remote admin goes through
  Tailscale or Cloudflare Tunnel, and requires a login (M6).

## Platform matrix (target)

Status: ✅ built and verified on hardware · ☑️ built, type-checked only · — not yet

| Feature | Linux (Hyprland first) | Windows 10/11 | macOS (best effort) |
|---|---|---|---|
| Hotkeys / macros / typing | ✅ uinput (no root: `60-mira-uinput.rules`) | ☑️ SendInput (Unicode typing) | ☑️ CGEvent (Accessibility) |
| Touchpad | ✅ uinput | ☑️ SendInput | ☑️ CGEvent |
| Launch apps / URLs | ✅ exec, `.desktop`, `open` | ☑️ detached process / ShellExecute | ☑️ `open` |
| Screens follow focused app | ✅ Hyprland event socket | ☑️ foreground window (300 ms) | ☑️ CoreGraphics window list (750 ms) |
| Volume / mute | ✅ PipeWire via pactl | ☑️ WASAPI endpoints | ☑️ CoreAudio: every device, default switching |
| Per-app mixer | ✅ sink inputs | ☑️ WASAPI sessions | — |
| Now playing + art | ✅ MPRIS | ☑️ GSMTC | ☑️ Music + Spotify (AppleScript); others: media keys only (MediaRemote) |
| PC notifications → phone | ✅ D-Bus monitor | ✅ UserNotificationListener, asked every 2 s; list and dismiss only | — (no API) |
| Phone mic → PC | ✅ "Mira Phone Mic" (null sink + remap source) | ☑️ WASAPI into a virtual cable, found automatically (VB-CABLE, Virtual-Audio-Driver, VoiceMeeter…) | ☑️ AudioQueue into BlackHole |
| Phone camera → PC | ✅ v4l2loopback + ffmpeg | ☑️ Windows 11 `MFCreateVirtualCamera` + Mira's media source DLL (`crates/mira-vcam`, registered once by the installer; no driver, no signing) | — (needs a signed CoreMediaIO extension) |
| PC audio → phone | ✅ parec monitor | ☑️ WASAPI loopback | — |
| Soundboard into the mic, emergency mute, ducking, app routing, sleep timer | ✅ libpulse (see [Audio extras](#audio-extras-linux)) | ☑️ Media Foundation decode, WASAPI into the cable + real-mic forward, audio sessions, IAudioPolicyConfig routing (undocumented), RegisterHotKey | — |
| Dev tools: tasks, containers, services | ✅ sh, Docker/Podman socket, systemd D-Bus | ☑️ cmd.exe + taskkill /T, Docker Desktop named pipe, Service Control Manager (start/stop need admin) | — |
| Tray / start at login | ✅ SNI / systemd user unit | ☑️ tray-icon / Run key (headless conhost); `scripts/package-windows.ps1` → Setup.exe (Inno), .msi (WiX), zip with install.ps1 | ☑️ tray-icon menu bar / ☑️ LaunchAgent |
| System stats | ✅ sysinfo | ☑️ sysinfo | ☑️ sysinfo |
| GPUs (several, hybrid) | ✅ DRM/hwmon sysfs (amdgpu, i915/xe, nouveau, ARM devfreq) · ☑️ NVIDIA via NVML (dlopen) or nvidia-smi | ☑️ DXGI + PDH counters | — |
| Sensors, batteries | ✅ hwmon, thermal zones (ARM), power_supply (2 batteries, UPS) | ☑️ sysinfo, GetSystemPowerStatus | ☑️ sysinfo |
| Calendars, GitHub, music queue, Twitch/YouTube, MQTT | ✅ (network/local services) | ☑️ same code | ☑️ same code |
| Plugins (WASM) | ✅ | ☑️ (built natively on Windows) | ☑️ |
| App dock, desktops, window snap / saved layouts, display setups | ☑️ per desktop, see [Linux desktops](#linux-desktops) | ☑️ EnumWindows + WinEvent hooks, SetWindowPos, virtual desktops via Explorer's registry + Ctrl+Win+arrows (moving other apps' windows between desktops: no public API), ChangeDisplaySettingsEx | ☑️ CoreGraphics list + System Events (no Spaces, no display setups) |
| Brightness | ✅ backlight via logind · ☑️ DDC/CI via ddcutil (per monitor, hotplug) | ☑️ WMI (laptop panels), DDC/CI via dxva2 | ☑️ built-in (DisplayServices) · ☑️ DDC/CI via m1ddc |
| Power / focus profiles, keep awake | ✅ power-profiles-daemon / tuned-ppd, logind + ScreenSaver inhibitors | ☑️ power mode overlays (powrprof, undocumented) or classic plans, power requests; no notification hold (Focus assist has no API) | ☑️ keep awake (`caffeinate`); no profiles |
| Presence (lock, displays off, sleep, idle) | ✅ logind, ScreenSaver, DPMS, ext-idle-notify | ☑️ session lock events, GUID_CONSOLE_DISPLAY_STATE, PBT_APMSUSPEND (held ~1 s), GetLastInputInfo | ☑️ HID idle, session lock flag, display sleep, IOKit sleep notifications |
| Lock, displays off / on | ✅ loginctl, hyprctl / kscreen-doctor / xset | ☑️ LockWorkStation, SC_MONITORPOWER | ☑️ SACLockScreenImmediate, `pmset displaysleepnow`, `caffeinate -u` |
| Audio without PipeWire/Pulse | ☑️ ALSA mixer via amixer (volume / mute per card) | — | — |
| Snippets, clipboard history, screenshots | ✅ wl-clipboard (`wl-paste --watch`), grim / spectacle | ☑️ Win32 clipboard + format listener, GDI capture → PNG (WIC); area = Snipping Tool (clipboard only) | ☑️ pbcopy, NSPasteboard watch, `screencapture` |

macOS details and the manual test list: [TESTING-MACOS.md](TESTING-MACOS.md).
Windows: what to run on a real machine is in [TESTING-WINDOWS.md](TESTING-WINDOWS.md).

### Hardware anywhere

What Mira finds is on the admin panel's **This PC** page (`GET
/api/hardware`), feature by feature; gallery tiles that can't work on this
PC are hidden from the phone (`catalog::Can`).

- **GPUs** (`mira-platform/src/gpu.rs`): every card, integrated or not.
  A GPU whose PCI device is runtime-suspended (a hybrid laptop's idle
  dGPU) is reported asleep and never read: amdgpu's sysfs files, its
  hwmon and NVML would all power it up. NVML is opened with `dlopen` and
  shut down after each read (every 5 s at most), so no handle keeps the
  dGPU awake; `nvidia-smi` is the fallback. Intel's busy % comes from the
  RC6 idle residency between two reads. Phones get every GPU and power
  source in `ServerMsg::Hardware` (old apps keep `Sensors.gpu` / `.battery`:
  the busiest awake dGPU, and the batteries combined by capacity).
- **Brightness**: DRM connectors (EDID names), backlights and `ddcutil
  detect` are matched into one list of monitors (`desktop::screens`);
  each monitor is a slider in the `desktop:brightness` widget, and those
  that can't be dimmed say why. DDC calls go by I2C bus (`--bus`, no
  detection per call), time out after 10 s, and only the newest value of a
  drag is written. Kernel DRM hotplug uevents (a netlink socket, no
  polling) re-detect monitors; DDC values are re-read every minute while
  a brightness tile is placed.
- **Audio**: without a PipeWire / PulseAudio server (none installed),
  `amixer` gives one output and one input per sound card, polled every
  5 s; the per-app mixer, device switching, soundboard and routing are
  hidden. `pipewire-jack` is PipeWire; a separate `jackd` is reported.
  A Bluetooth headset's mic is marked "switches the headset to call
  quality" (Mira never changes its profile).
- **Lite mode** (`perf.rs`, config `performance`): automatic with ≤ 2 CPUs
  or ≤ 2 GB memory. One tokio worker (read at start), stats every 3 s,
  no visualizer or lyrics lookups, plugins off unless asked for, and the
  phone caps itself at 60 Hz.
- **ARM**: `aarch64-unknown-linux-gnu` needs the Rust target and a cross
  toolchain with the target's libpulse, OpenSSL and libusb (or build on the
  board). armv7: Cranelift has no 32-bit ARM backend, so build without
  plugins (`--no-default-features`).

### Linux desktops

The backend is picked once at start (`mira_platform::desktop::detect`, from
`HYPRLAND_INSTANCE_SIGNATURE`, a Sway / i3 IPC socket — `$SWAYSOCK`,
`$I3SOCK` or found in `$XDG_RUNTIME_DIR` — `XDG_CURRENT_DESKTOP`,
`KDE_SESSION_VERSION`, `WAYLAND_DISPLAY` vs `DISPLAY`) and sits behind the
same platform functions. The gallery offers only what `desktop::abilities()`
says works; the admin panel's Desktop page lists `desktop::support()`.

| | Windows / focus / workspaces | Snap, layouts | Displays | Soundboard hotkeys | Presence extras | Screenshot |
|---|---|---|---|---|---|---|
| Hyprland | IPC + event socket | dispatchers | monitor rules | runtime binds | DPMS from IPC | grim |
| Sway | IPC (`get_tree`, subscribe) | floating + resize (maximize = fullscreen) | `output` commands | runtime `bindsym` (re-added after reload; config never edited) | `power` of outputs | grim |
| i3 (X11) | IPC | same | xrandr | — | xset | maim / scrot |
| KDE Plasma 6 (and 5) | a KWin script loaded at start reports windows to Mira over D-Bus; one-shot scripts for operations; desktops over KWin D-Bus | script (KWin shortcuts as fallback) | kscreen-doctor | kglobalaccel ("Mira" component) | ScreenSaver, ext-idle-notify | spectacle / portal |
| GNOME | the optional "Mira window bridge" Shell extension (`crates/mira-platform/gnome-extension/`, installed from the admin panel on request only) | extension | read-only (DisplayConfig) | custom shortcuts via gsettings, only when switched on | org.gnome.ScreenSaver, Mutter IdleMonitor, PowerSaveMode | portal / gnome-screenshot |
| X11 (XFCE, Cinnamon, MATE…) | EWMH: wmctrl, `xprop -root -spy` (events) | wmctrl, xdotool | xrandr | — (bind `mirad sound <clip>` yourself) | xprintidle, xset | maim / scrot / import |
| other Wayland | — | — | — | — | ext-idle-notify | grim / portal |

Clipboard history: `wl-paste --watch`, or `clipnotify` + `xclip` on X11 and
GNOME (no data-control protocol there; works through XWayland). Lock and
sleep everywhere: logind `LockedHint` / `PrepareForSleep` and the session's
screensaver `ActiveChanged` (freedesktop, GNOME, Cinnamon, MATE, XFCE).

### Audio extras (Linux)

`crates/mira-daemon/src/sound.rs`, set up in the admin panel's **Audio** page
(`integrations.sound` in config.json). Everything goes through the native
libpulse connection (pipewire-pulse), with `pactl` only as its fallback.

- **Soundboard.** The first time a clip plays (or "Create the mic now" in the
  admin panel), Mira loads a null sink `mira_soundboard`, a loopback of the
  default microphone into it, and a remapped source **"Mira Mic
  (soundboard)"** on its monitor. In Discord pick it under *Settings → Voice &
  Video → Input device* (Zoom, Teams, OBS: the same in their audio settings).
  A clip then plays twice: on the default output and into the mix, so you and
  the call both hear it. Clips are decoded once by `ffmpeg` (trimmed to the
  clip's start/end, 48 kHz s16 stereo) and kept in memory (≤ ~65 s each,
  96 MB in all; longer ones stream from `ffmpeg`); they're decoded in the
  background whenever the clip list changes, so a tap only starts one
  `pw-cat` per target and writes the PCM: ~40 ms tap → first sample
  (`cargo test -p mira-daemon tap_to_sound -- --ignored`, null sink; was
  ~70 ms with an `ffmpeg` per tap). The devices are removed when the
  daemon stops (stale ones from a crash before they're made again), and the
  loopback follows the default mic when it changes. The phone's
  **Soundboard** widget is a `Feed` tile (`feed: "soundboard"`), so it needed
  no wire changes: each pad's colour, icon (emoji or icon name), length,
  loop / last-played / into-the-mic flags ride in the item's `trailing` as
  `key=value;…`. Taps: `play:<id>` (again stops), `loop:<id>`, `last`,
  `random`, `stop`. 1×1 is a "play again" pad (hold: random), larger
  sizes a pad grid with a Mic badge, and "+N" opens every clip with a
  search. Clip buttons are `Action::Sound`. A clip's PC hotkey is a
  runtime Hyprland bind running `mirad sound <clip>` (re-added after a
  Hyprland config reload; a combo already bound is left alone and the
  admin page says what it's bound to). The admin page previews a clip on
  the speakers only (`POST /api/sound/preview`).
- **Pebble feeds** (no wire changes): `sound:panic` (status `on`, an item
  per thing it muted; tap `panic`), `sound:sleep` (an item with
  `until=<unix>;secs=…;suspend=0|1`; taps `sleep:<min>[:suspend]`,
  `sleep:cancel`), `sound:duck` (status `off`/`on`/`ducking`; tap `duck`
  switches `ducking.off`, keeping its settings). Errors (missing file,
  player failed, mic unavailable, emergency mute) come back as phone toasts.
- **Emergency mute** (`Action::PanicMute`, tile bind `sound:panic`): mutes
  every output and microphone, stops the clips and deafens Discord over RPC
  when it's connected; again unmutes exactly what it muted.
- **Ducking**: while a meeting is on (meetings.rs) or someone speaks in Discord
  voice (or the whole call), other apps' streams drop to a share of their
  volume, and come back 1.5 s after. Call apps, browsers during a Meet call,
  and Mira's own streams are never ducked. Driven by the meeting/Discord/stream
  watches; nothing runs while idle.
- **App routing**: the phone's **App audio outputs** widget (`feed:
  "audio:routes"`, only computed while one is placed) lists playback streams
  with their icons (`image: icon:<app>`); tapping one opens its volume and
  mute (the mixer's `app:<name>`) and the outputs, and moves it. `Action::RouteApp` does the
  same by app name.
- **Sleep timer** (`Action::SleepTimer { minutes, suspend }`, bind
  `sound:sleep`; pressing it again cancels): fades the music streams out,
  pauses the player, restores the volumes, then optionally `systemctl
  suspend`.

### Windows virtual mic

Windows only loads Microsoft-signed audio drivers (unless test signing is
turned on, which needs Secure Boot off and breaks some anti-cheat software).

So Mira plays the phone's mic into a virtual cable the user has, through
WASAPI (`mira-platform/src/windows/pcm.rs`).

1. **Offered:** VB-CABLE (VB-Audio, donationware). Mira's Setup carries it and
   installs it when ticked; the admin panel can install it later (`vcable.rs`,
   pinned by checksum).
2. **Also detected**, in this order after VB-CABLE: Hi-Fi Cable, Virtual Audio
   Cable, [Virtual-Audio-Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver)
   (MIT, signed; whether its speaker feeds its mic is untested), VoiceMeeter.
3. **Reference only:** Microsoft's SYSVAD sample (`Windows-driver-samples/audio/sysvad`).
   Useful for a test-signed dev build, or if we ever pay for signing.
   It isn't something end users can install.

### Music services

Two layers:

| Layer | What it gives | Services |
|---|---|---|
| **OS media session** (always on) | Track, artist, art, play/pause, next/prev, seek, shuffle/repeat | Any player: Spotify (free OK), Apple Music app (Windows), Amazon Music, browsers, Cider, YouTube Music |
| **Service adapters** (opt-in) | **Play queue**, library/playlists, search, like | below |

| Service | Adapter | Queue | Notes |
|---|---|---|---|
| Spotify | Web API (OAuth PKCE, free) + desktop app | read: yes (to verify on free); add: Premium only | Playlists open via `spotify:` URIs in the desktop app, which works on free |
| Cider 2 | Local RPC API (`localhost:10767`, app token) | full: view, play next/later, reorder | Best route to an Apple Music queue |
| Apple Music | macOS: AppleScript (Music.app). Windows: media session only | none (Apple doesn't expose Up Next) | MusicKit needs a paid developer token, so it's skipped |
| YouTube Music | th-ch/youtube-music desktop app, API plugin | yes | Browser tab: media session only |
| Amazon Music | media session only | no | No public API |
| MPD / mpv | MPD protocol / JSON IPC | yes | Cheap to add later |

Nothing in Mira needs Spotify Premium for basic control. Premium-only Web API
endpoints are used only if the user has Premium.

### AI sessions gallery (E6)

A herder.dev-style overview on the phone, read-only at first: one card per
running agent session (Claude Code, Codex, OpenCode...). Each card shows the
project, model, status (working / waiting for you / idle), latest activity,
pending questions and permission prompts, tokens and cost, and plan usage
left with its reset time. Sources: local session files and hooks for each
tool, plus quota endpoints where the tool exposes them.

### Questions from AI apps (`asks.rs`, `agents.rs`, `forms.rs`, `mcp.rs`, `connect.rs`)

Every question is one card in `asks.rs`, on phones and on the panel's **AI
questions** page (`/ask`). The first answer counts; the other side closes.

| App | Its question tool | On the PC and phone | Permission prompts |
|---|---|---|---|
| Claude Code | AskUserQuestion; MCP forms (`Elicitation` hook) | card first, then the terminal; both at once in kitty, tmux, WezTerm (not forms) | phone |
| OpenCode | `question` | both at once | phone |
| Codex | `request_user_input` (Plan mode), else Mira's `ask` | card for 10 s, then its own box; `ask` shows on both at once | phone |
| Gemini CLI, Copilot CLI | `ask_user` | card for 10 s, then its own box | notice only |
| Claude desktop, Cursor, VS Code, Windsurf, LM Studio, other MCP apps | none Mira can use: Mira's `ask` | the app's form if it has forms, else `/ask` opens; the phone at the same time | no |

- `mirad agent <name>` is the hook. `agents::normal` puts each event in
  Claude Code's words, `agents::reply` puts the answer in the agent's. No
  answer, no daemon or no phone prints nothing, and the agent asks by itself.
- Codex, Gemini and Copilot hooks can't fill in an answer, so it is sent as
  the reason the tool didn't run. The model reads it; their terminal shows
  the call as blocked.
- Gemini's and Copilot's permission hooks run for every call. An "allow" from
  there would skip the user's own rules, so Mira only sends a notice.
- Codex questions marked secret, and sign-in pages (`url` forms), never leave
  the PC.
- `connect.rs` writes an app's settings only when the user presses Connect,
  after a `.mira-backup` copy, and Disconnect removes only Mira's part. A file
  that isn't plain JSON is left alone.

### AI work from the phone (`steer.rs`, `mobile/lib/steer.dart`)

`ClientMsg::AiSteer` sends to, stops or starts; `ServerMsg::AiSteering` says
which sessions can take what, and why not; `AiSteered` answers one request.

| | Send | Stop | Start |
|---|---|---|---|
| Claude Code, in the background | `claude --resume <id> --bg` | `claude stop` | `claude --bg --permission-mode manual` |
| Claude Code, open in kitty, tmux or WezTerm | typed into its empty input line | Esc; a prompt this puts back makes room for the next message | |
| OpenCode, open | through Mira's plugin (a long-lived `mirad agent opencode --listen`) | same | same; `opencode run` would refuse every permission request |

- `claude` has no command to message a session open in another terminal, so
  one Mira can't type into is shown as such.
- Under systemd, tasks start in their own scope and outlive a Mira restart.
- A background session's own box is seen by nobody, so once this is
  switched on its questions wait up to 585 s, with or without a phone, and show
  on the `/ask` page too.
- A turn of 2 minutes or more, or one given from the phone, ends in a toast
  and a "Needs you" row with the last words.

**Needs you** (`inbox.rs`, feed `inbox`) collects waiting questions, finished
AI turns and what other lists mark as needing attention. A tap is passed on
only if the list it came from still shows that row.

### Quick settings (`quick.rs`, `mira-platform/src/radios.rs`, `procs.rs`)

The lists `pc:wifi`, `pc:bluetooth` and `pc:busy` (busiest apps) are only
looked at while one of them is on a screen and a phone is connected.

- **Wi-Fi**: NetworkManager's `nmcli` on Linux, the WLAN API on Windows.
  Only networks the PC already knows can be joined. Turning Wi-Fi off or
  changing network is refused while a phone is linked over the network and
  the PC has no cable connection: it would cut that phone off.
- **Bluetooth**: BlueZ over D-Bus on Linux (on/off, connect, disconnect,
  battery). Windows lists paired devices and switches the radio; it has no
  general way to connect one.
- **macOS** has the busiest apps only.

### Dev tools (`crates/mira-daemon/src/dev/`)

Set up on the admin panel's **Dev** page; phones get list feeds
(`dev:tasks`, `dev:docker`, `dev:services`, `github:ci`) and a tile per
chosen task (`task:<id>`). Tapping a row opens a sheet with start / stop /
restart and the last 200 log lines (`ClientMsg::Logs` / `ServerMsg::Logs`,
followed live while open). Phones can only touch what the admin panel put
on them; rules and buttons can target any `task:` / `docker:` /
`service:` target through the `dev` action.

- **Tasks**: `package.json` scripts (npm/pnpm/yarn/bun by lockfile), Cargo,
  Makefile targets and `justfile` recipes in a project folder and the
  folders right below it. Each run is `sh -c` in its own process group;
  stop sends SIGTERM to the group, then SIGKILL after 5 s. When mirad gets
  SIGINT/SIGTERM it kills every group before exiting; under the systemd
  user unit the cgroup is cleaned up as well. (A SIGKILLed mirad outside
  systemd leaves dev servers running.)
- **Running dev servers** (`dev:servers`, `servers.rs`; off until switched
  on): programs of this user that listen on a port from inside a project
  folder below the home folder, and are a known runtime (node, python…) or
  the project's own build. Stop ends the server, the runners that started
  it (`pnpm dev`, `cargo run`…) and everything under them: asked first,
  killed after 4 s. Shells, editors and AI agents above it are left alone.
  Each is named by pid and start time, so a reused pid is never hit.
- **Open a project** (`projects`, `open.rs`; off until switched on): the
  projects in a folder, last worked on first. A tap runs the command from
  the admin panel with the project's folder as one word, without a shell.
- **Containers**: the Docker engine API over its unix socket (reqwest's
  unix-socket transport): `/var/run/docker.sock`, `$DOCKER_HOST`, rootless
  Docker or `podman.socket`. One long-lived `/events` request keeps the
  list live, so idle costs nothing. No socket: the feed says so.
- **systemd**: D-Bus (zbus). User units need no permission. **System units
  go through polkit**: start/stop may show a password prompt on the PC, or
  be refused when no agent answers; prefer user units. Status follows
  `PropertiesChanged` signals on just the chosen units.
- **GitHub CI**: default-branch check state of chosen repos plus PRs waiting
  for review, using the `gh` login. Polled every 3 minutes and only while a
  phone is connected. The PC goes online; the phone never does.

### Rules and webhooks

Rules are built only in the admin panel. Triggers: app focused / launched /
closed, time of day, phone (dis)connected, notifications, OBS, meetings and
Discord voice (named signals, see `rules::signal`), dev task / container /
CI state, a calendar event about to start or end, MQTT, and incoming webhooks. Actions: anything in the action
builder or the gallery, including outgoing HTTP requests from the PC, with
`{{payload}}`, `{{trigger}}`, `{{rule}}`, `{{time}}` filled into message
bodies. The last 100 runs are kept in memory (Rules page), and **Test**
runs a rule's actions now.

Incoming webhooks: `POST /hooks/<name>`, on the admin port (this PC only)
and on the device port (`:7701`, reachable on the LAN). A rule with a
secret fires only for requests carrying it (`X-Mira-Secret` header, or
`?secret=` on the admin port). From other machines a secret of at least 16
characters is always required, in the header only; the device port answers
403 when no rule takes the request, and 429 for a minute after 10 wrong
guesses from one address. The secret travels in the
clear over plain HTTP on the LAN, so treat it like a LAN password.

### File sharing (`crates/mira-xfer`, `files.rs`, `mobile/lib/files.dart`)

Photos, videos, any files, texts and links, both ways, over whatever link
is up (USB accessory, adb, tethering, Wi-Fi): no USB mode switching.

- **Engine** (`mira-xfer`, shared by the daemon, the app's Rust library
  and `mira-sim`): one per peer, outliving sessions. Protocol
  `mira_proto::FileMsg` (`ClientMsg::File` / `ServerMsg::File`): `Ready`
  both ways per session, then `Offer` → `Accept { offset }` / `Decline` →
  `Chunk`s (60 KiB) → `Done { sha256 }` → `Finished`; `Cancel` (sender)
  or `Decline` (receiver) at any time. The receiver acks every 256 KiB
  and the sender stays at most 4 MiB ahead (a slow disk never piles chunks
  up in memory). Files go one at a time, in order; texts at once.
- **Priority**: chunks and `Done` use the link's **bulk lane**
  (`SessionHandle::send_bulk`): a bulk message is sent only when no
  ordinary reliable message waits, less than 1 MiB is unacked, and the
  oldest unacked message is younger than 60 ms. Input, controls and
  datagrams (camera, audio) go first; on a slow path the file waits
  instead of queuing in front of a tap. Loopback, release build: ~60 MB/s
  each way at once with echo RTT ~7 ms average while it runs.
- **Resume**: a failover inside a session loses nothing (the link
  retransmits). If the session itself ends, both engines keep their
  state; on the next session the sender offers the same id again and the
  receiver answers `Accept { offset: <what it has> }`; the sender re-reads
  the part before it for the checksum. A half-received file the sender
  doesn't offer again within 30 s of reconnecting (it restarted) is given
  up and deleted.
- **PC** (`files.rs`): saves to Admin → Files' folder (default
  Downloads/Mira), as `.mira-<id>.part` (0600), renamed after the SHA-256
  matched under the sanitized name, never overwriting (`name (1).ext`,
  via hard link; 0644). Free space and the size limit (default 4 GiB) are
  checked first. A notification offers Open / Show in folder (buttons on
  Linux); programs and scripts only show in their folder. Texts go to the
  clipboard (setting) with "Open link" for http(s) links. Optional: ask
  before accepting (notification buttons, Admin → Files). Sending: Admin →
  Files (upload staged in Mira's config folder, 0600, deleted when the
  transfer ends), tray **Send a file to phone…** (xdg-desktop-portal,
  zenity or kdialog; the system dialog on Windows and macOS), `mirad send
  <file>… [--to <device>]`, `mirad send --text "…"`.
- **Phone**: Mira in the share sheet (`ShareActivity`), Menu → **Send**
  (photo picker, file picker, the clipboard). Received files go into
  MediaStore (Pictures/Mira, Movies/Mira, else Download/Mira; Android 7–9:
  the app's own Download/Mira), pending until verified, then published
  with a notification (Open / Share). Optional: ask before accepting files
  from the PC. Descriptors from Kotlin are handed to Rust (no copies), so
  the bytes never cross into Dart.

### Phone Continuity (`continuity.rs`, `PhoneNotifications.kt`, `mobile/lib/phone_sync.dart`)

The phone's side of the desk, for the PC's desktop shell: its
notifications (calls and texts arrive as notifications), its clipboard
both ways, and "the paired phone is here" for a lock screen. The desktop
reads it from the admin API's `/v1/` (state, SSE events, dismiss,
notification buttons, clipboard, trust, settings):
[DESKTOP-API.md](DESKTOP-API.md).

- **Phone → PC notifications**: an Android `NotificationListenerService`
  (opt-in: Android's Notification access plus Settings → Continuity,
  apps one by one) hands what it may forward to Dart, which sends
  `ClientMsg::PhoneNotif` (`Active` list after connect, `Posted`,
  `Removed`), but only after the PC said `ServerMsg::Continuity` in that
  session (older PCs never do, so they get nothing to misread). mirad
  keeps them per phone while it's linked; `PhoneNotifDismiss { key }`
  goes back when the desktop dismisses one. Each carries up to 3 buttons
  (`PhoneNotifAction`: index, title, takes text; a call's Answer /
  Decline / Hang up as 100-102); a press from the desktop goes back as
  `ServerMsg::PhoneNotifAction { key, index, title, text }`, which the
  phone fires only if that notification still has that button.
- **Clipboard**: phone → PC is file sharing's `FileMsg::Text` (to the
  PC's clipboard, a setting), now also an SSE event. PC → phone:
  `files.clipboard_to_phone` (off by default) runs the platform clipboard
  watch (`wl-paste --watch` / clipnotify / the OS's own) while a phone is
  linked and sends `ServerMsg::Clipboard` to live sessions only; the
  phone writes it with `ClipboardManager` (writes are allowed in the
  background, reads aren't, Android 10+).
- **Trust**: `mira_link::PathInfo` says when each path last received a
  frame (monotonic and wall clock); `/v1/trust` is true only for a live
  `Peer::Device` session heard within 15 s. Threat model:
  [SECURITY.md](SECURITY.md#trust-for-unlocking-get-v1trust).

### PC notifications on the phone (`notifs.rs`, `notify.rs`, `mobile/lib/notif_actions.dart`)

The bus monitor also reads the notification server's answers (their ids)
and `NotificationClosed`, so Mira knows which notifications still show.
`ServerMsg::NotifControls` lists what the phone can do with each: only
buttons this desktop lets another program press
([DESKTOP-API.md](DESKTOP-API.md#letting-the-phone-press-the-desktops-buttons)
says which do). `ClientMsg::NotifAct` presses one; the PC checks it against
that list. Windows only lets them be listed and dismissed
(`UserNotificationListener`, asked every 2 s); macOS neither.

### Find my phone (`continuity.rs`, `FindPhone.kt`)

Tray, Admin → Devices, `mirad ring` or `/v1/ring` → `ServerMsg::Ring`, only
to a phone that said `PhoneCan { ring }`. Needs a link: a phone that is off
or on another network can't be reached.

### Voice typing (`speech.rs`, `Speech.kt`, `mobile/lib/voice.dart`)

Android's on-device recogniser where there is one. Else the phone sends
16 kHz sound on `STREAM_DICTATION` and the PC runs `whisper-cli` on it
(`ServerMsg::Speech` says whether it can). The words go into a text field on
the phone; the user sends them.

### Several PCs (`client.rs` `watch_start`, `deck_state.dart`)

One PC has the deck. The others get a second, narrow link: Wi-Fi only, no
Hello (so no layout, page changes or files), and both directions are
allow-lists: AI questions and notifications in, answers out. A question
from another PC is known on the phone as `<PC key>/<id>`, so each answer goes
to the PC that asked. Works with PCs from 1.27.1 on without updating them.

## Wire format

- Link frames: `serde` + `postcard`, one frame per WebSocket binary message.
- Admin API: JSON over HTTP, OpenAPI spec generated later.
- Plugins: Extism, JSON in/out, with capability-scoped host functions.
