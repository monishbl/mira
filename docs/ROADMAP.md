# Roadmap

Selected features (IDs from the original catalog). *Later* = after v1.

| Milestone | Scope | Feature IDs |
|---|---|---|
| **M1 — Link core** ✅ done | Session layer, multipath failover, resume, daemon WS server, adb watcher, sim client | F1, F2, F3 |
| **M2 — Desktop platform** ✅ done | `mira-platform` for Linux (Hyprland) + Windows: launch, hotkeys/macros, volume, per-app mixer, mic mute/PTT, now playing, sysinfo; Svelte admin skeleton | A2, A3, A4, B1, B2, B3, C1, D3, G1, G6 |
| **M3 — Phone app** 🚧 landscape StandBy/Control Center UI, on-phone editing, touchpad, background link done; release APK next | Flutter app (Android, iOS SDK 27.1, tablets), mira-link via flutter_rust_bridge, grid UI, sliders, touchpad/keyboard | A1, A5, A7 |
| **M4 — Editor & plugins** | Admin-panel drag-drop editor + action builder (phone editing already done in M3), profiles + auto-switching by focused app, import/export, Extism plugin host | A6, G2, G3, G4 |
| **M5 — Media** | Phone camera → virtual webcam, phone mic → virtual mic, PC audio → phone; QUIC media path; keyframe-on-switch | B4, B5, B6 |
| **M6 — Security & remote** | Noise pairing (QR + check code), Tailscale/Cloudflare docs + admin login | F4, F6 |
| **M7 — Widgets & integrations** | Weather (Open-Meteo), clocks/timers/pomodoro, notes/checklists, notification mirroring, internet radio, OBS, Home Assistant, Discord, webhooks, AI sessions gallery (running, activity, questions/waits, usage left) | D1, D2, D5, D6, C3, E1, E2, E3, E6, E7 |
| **M8 — Automation & polish** | Rules engine, auto-update, macOS best-effort pass | G5, G7 |
| *Later* | Music service adapters with play queue (Spotify, Cider, YouTube Music, Apple Music, MPD), Google/Apple/Microsoft calendars, Twitch/YouTube, GitHub, MQTT, multi-PC/multi-phone | C2, D4, E4, E5, E8, F5 |
