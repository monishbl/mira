# Roadmap

Selected features (IDs from the original catalog). *Later* = after v1.

| Milestone | Scope | Feature IDs |
|---|---|---|
| **M1 — Link core** ✅ done | Session layer, multipath failover, resume, daemon WS server, adb watcher, sim client | F1, F2, F3 |
| **M2 — Desktop platform** ✅ done | `mira-platform` for Linux (Hyprland) + Windows: launch, hotkeys/macros, volume, per-app mixer, mic mute/PTT, now playing, sysinfo; Svelte admin skeleton | A2, A3, A4, B1, B2, B3, C1, D3, G1, G6 |
| **M3 — Phone app** ✅ done | Flutter app (Android, iOS SDK 27.1, tablets), mira-link via flutter_rust_bridge, grid UI, sliders, touchpad/keyboard | A1, A5, A7 |
| **M4 — Editor & plugins** ✅ done | Screens follow the focused app, admin drag-drop editor + action builder, import/export, sandboxed WASM plugins (Extism) | A6, G2, G3, G4 |
| **M5 — Media** ✅ Linux · ☑️ Windows (camera, VM-tested; mic, PC audio untested on a real PC) | Phone mic → "Mira Phone Mic" (PipeWire), phone camera → "Mira Phone Camera" (v4l2loopback, HW H.264), PC audio → phone; media as datagrams over the failover link, key frame on path switch. Windows: a Media Foundation virtual camera (`mira-vcam`, Windows 11) and a virtual cable for the mic (VB-CABLE, offered by the Setup) | B4, B5, B6 |
| **M6 — Security & remote** ✅ done | Noise IK on every network path, pairing by a code shown on the phone (Noise XX + SAS, USB or Wi-Fi, 1.13), mDNS discovery, device list/rename/revoke; Wi-Fi on by default. Remote: add the PC's Tailscale IP as an address on the phone | F4, F6 |
| **M7 — Widgets & integrations** ✅ done | Weather (Open-Meteo), timer/pomodoro/stopwatch, checklists, PC notifications (Linux), AI sessions gallery (Claude Code), OBS, Home Assistant, internet radio (mpv), Discord keybinds, webhooks in/out, HTTP action | D1, D2, D5, D6, C3, E1, E2, E3, E6, E7 |
| **M8 — Automation & polish** ✅ done | Rules engine, auto-update (daemon self-update from a signed manifest; phones get the app over the link), macOS best-effort pass (input, volume, focus, LaunchAgent; type-checked) | G5, G7 |
| *Later* | Music service adapters with play queue (Spotify, Cider, YouTube Music, Apple Music, MPD), Google/Apple/Microsoft calendars, Twitch/YouTube, GitHub, MQTT, multi-PC/multi-phone | C2, D4, E4, E5, E8, F5 |

## After M8 — the "later" list ✅

| Item | Status |
|---|---|
| C2 music services + play queue | ✅ Spotify (free accounts, PKCE), Cider, YouTube Music desktop, MPD |
| D4 calendars | ✅ private iCal links (Google, Apple, Outlook), recurring events, 5-min reminders |
| E4 Twitch / YouTube | ✅ anonymous Twitch chat, live status with a free app, YouTube uploads + live with an optional key |
| E5 GitHub | ✅ review requests, your PRs and CI, toast when checks finish |
| E8 MQTT | ✅ publish action, topic-bound tiles, MQTT rule trigger |
| F5 several PCs | ✅ phone remembers PCs, switches in Settings, follows the USB cable |
| Windows phone mic / PC audio | ☑️ built and type-checked; needs testing on a Windows PC |
| Windows player switching + default output/input | ☑️ built and type-checked (media sessions; IPolicyConfig); needs testing on a Windows PC |
| Phones without developer mode | ✅ USB via Android accessory mode (Linux/macOS; udev rule on Linux), in-app updates from the PC; adb stays as a fallback |
| PC do-not-disturb | ✅ Tessera focus, dunst, swaync, mako; live state on the phone. Windows: no public API |
| Audio extras | ✅ Linux: soundboard into "Mira Mic (soundboard)", emergency mute, ducking during calls, per-app output routing, sleep timer (see ARCHITECTURE.md) |
| World clock cities | ✅ saved on the PC, editable in the admin panel and on the phone |
| Sunrise / sunset | ✅ in the full weather view |
| Windows virtual webcam | ☑️ built (Windows 11, `crates/mira-vcam`): the picture shows in the Camera app in a VM; Teams, Zoom, OBS and Chrome untested (see TESTING-WINDOWS.md) |
| iOS app | — needs a Mac to build |
| Smart Stack | ✅ one slot, several widgets (swipe up/down); auto-rotates to an AI question, a meeting, failing CI, music (setting) |
| Home screen templates | ✅ Streaming, Coding, Music, Gaming from phone Settings or the admin Layout page; backup kept, undoable |
| Remote over Tailscale | ✅ opt-in on the phone (off by default); PC advertises its Tailscale IP over USB; only 100.64/10 and fd7a:115c:a1e0::/48, never the internet |
| Peripheral batteries | ✅ Linux: UPower (incl. Logitech via hidpp) + OpenRazer, event-driven. G Hub / PowerToys: Windows-only, no API |
| Hardware sensors | ✅ hwmon/DRM/nvidia-smi (existing Stat widgets). HWiNFO: Windows-only shared memory, not read |
| ETS2 / ATS telemetry | ✅ Funbit-format JSON server (local URL), 1 Hz while on screen; guided setup in admin. SCS shared memory: Windows-only |
| Minecraft server status | ✅ Server List Ping, every 10 s while on screen |
