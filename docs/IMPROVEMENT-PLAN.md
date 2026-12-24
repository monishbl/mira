# Mira improvement plan (24 Dec 2026, v1.27.1)

Status: **C** = I read the code path myself. **R** = reported by a reviewer with file:line, not rechecked. **I** = consequence inferred.
Nothing was reproduced on a phone, a clean Linux PC, Windows or macOS. Effort: S / M / L.
D = crates/mira-daemon/src

## State on 24 Dec 2026 (branch `improvements`, not released)

Done in code, with tests where a test can show it; **not yet tried on a real
phone, Home Assistant, OBS, Spotify, Codex, an MQTT broker, Windows or macOS**:

- Phase 1: all of it. Also found on the way: a flood of messages kept the
  link's timer from running (no acks, no pings), so a working path could be
  given up in the middle of a transfer (`crates/mira-link/src/session.rs`).
- Phase 2: all of it. CI is written (`.github/workflows/ci.yml`) but has
  never run.
- Phase 3: all of it. .deb, .rpm and AUR files are built by
  `scripts/package-linux.sh`; nothing is published.
- Phase 4: all of it.
- Phase 5: modes, lock-screen music, Quick Settings tile, timers that ring
  in the background, cached deck, Wake-on-LAN, Home Assistant discovery,
  Codex sessions, WLED, Jellyfin, Hue and 3D printer add-ons.

- AI questions on both devices for every AI app, not only Claude Code
  (ARCHITECTURE.md, "Questions from AI apps"). Run against the real Codex
  0.178, OpenCode 1.19, Gemini CLI 0.74, Copilot CLI 1.0 and Claude Code
  2.1.358 with a scripted model and a simulated phone. Built from docs only:
  Claude desktop, Cursor, VS Code, Windsurf, LM Studio, and Codex inside
  VS Code.
- AI work from the phone, "Needs you", calendar triggers, OBS stream health.
  Sending, stopping and starting ran against the real Claude Code 2.1.358 and
  OpenCode 1.19.6 with a scripted model and a simulated phone; typing into a
  terminal ran through a stand-in tmux, not a real one. OBS, Hue and both
  printer systems were only tried against stand-ins.

Left out, and why:
- Websites and phone apps (claude.ai, chatgpt.com, Gemini): they can't reach
  a program on the PC without a public server, which Mira doesn't have.
- Allowing Gemini's and Copilot's permission prompts from the phone: their
  hooks run for every call, so an "allow" would skip the user's own rules.
- Hue Bridge Pro: reportedly HTTPS only, with its own certificate, which
  add-ons can't check. Printers have no cancel button, on purpose.
- Per-device layouts: only worth it with several phones.
- Flutter material_ui migration, visualizer levels as datagrams.

## Baseline
475 Rust tests pass (13 ignored); 331 phone tests pass (62 skipped: 57 in ask_shots_test, 5 in layout_preview_test; 56 needed a rerun after fixing an incomplete test copy); admin check 0 errors.
Live daemon: 31 MB RSS, 0.3% CPU after 7h41m. No CI.

## Phase 1: trust every tap
1. Push-to-talk can leave the mic open when the link drops. C. S-M. client.rs:1181, D/hub.rs:623-637. Undo held mutes, keys and buttons when the phone's path is lost.
2. Taps in a silently dead link (up to 8 s) replay on reconnect (up to 60 s). C. M. mira-link session.rs switch_to, config.rs. Expire old input inside the link's unacked buffer (resends reuse the stored bytes, so an age stamped at send time isn't enough); keep a no-op for that sequence number; always deliver releases.
3. A swipe that starts on a button fires it. C. S-M. Trade-off: touch-down was chosen for latency. mobile/lib/tiles.dart:311. Fire plain buttons on tap-up; keep touch-down for hold types.
4. Cover downloads block the phone's session loop (5 s timeout each, up to 40 in a row). C. S. D/session.rs:1009-1049, 848; hub.rs:1053. Fetch in a task; shared cache.
5. Failed actions are only logged. C. S-M. D/hub.rs:662-674. Toast now; tile shake later.
6. Offline deck looks live. R. S. "Reconnecting" capsule, dim tiles.
7. First-screen stats off until a swipe. C, confirm on a device. S. main.dart:1239 is the only setVisiblePage caller.
8. Forgetting the only PC leaves its deck. C. S. deck_state.dart:1769, 2009.
9. PC audio (~1 s) and mic (~1.3 s) queues can stay full after a stall. C for the queues, delay calculated. S-M. MediaPlugin.kt:424, D/media.rs:176. Cap at 60-100 ms, drop oldest.

## Phase 2: safe updates and settings
10. Tray quit and update restart skip cleanup, so mute/ducking can stick. C. S. D/tray.rs:172,281,393; update.rs:375.
11. Auto-update ignores calls, media, transfers. C. S. D/update.rs auto_once.
12. No rollback if a new version crashes. C. M. D/update.rs:215-243.
13. Windows: declined update retried every 3 h; MSI installs get a Setup that refuses. C. S.
14. Broken config stops startup; backups not tried; no fsync. C. S. D/hub.rs:161, config.rs:779.
15. Stale admin saves overwrite phone edits. C (PUT), R (19 other callers). M. Revision + 409.
16. Panel has no undo; deletes screens at once; export includes secrets. C. S.
17. YouTube key can reach the phone in error text; calendar URL can reach the log. Path C, text I, calendar R. S.
18. No CI; release script runs no tests. C (no CI), R (script). M.

18a. Android release silently falls back to the debug signing key. C. S. mobile/android/app/build.gradle.kts:53. Fail the build instead.
18b. Admin token is passed in the URL given to the browser opener; other local users may see it. C, exposure I. S. main.rs:189, tray.rs:52. Use a one-time code.

## Phase 3: setup
19. Linux binary needs glibc 2.43 (log10f). C. M.
20. No uinput rule shipped. C, clean-PC failure I. S.
21. Site says USB needs no developer mode; Windows needs USB debugging. R. S for text.
22. Site's Linux commands fail as written (`mirad` isn't the file name or on PATH). C. S.
23. `mirad install`/setup, then AUR, deb, rpm. M.
24. "Get started" checklist in the panel with fix buttons. R. M.
25. Pair before asking permissions; show address entry and PC download on the waiting screen. R. M.
26. "Looking for your PC" forever after removal or version mismatch. R. M.
27. An unknown widget type from a newer PC makes an older phone drop the whole layout silently. Silent drop C, trigger R. M.

27a. Camera/mic helper exit isn't reported to the phone; it still shows streaming. C (writer just ends), R (phone side). M. D/media.rs:59.
Items 2, 5, 26, 27 and 27a may need new appended messages: design and ship them as one protocol batch, since the PC updates before phones.

## Phase 4: deeper integrations
28. Meeting card, Smart Stack page and meeting rules don't start tracking. C. S. D/meetings.rs:206.
29. Discord: the fallback to Mira's own app is deliberate, but a decline is only kept in memory, so it asks again after each restart. C. S. D/discord.rs:875,942. config.rs:235 comment is stale.
30. Home Assistant: WebSocket, attributes, sensors, sliders, visible errors. C. L. D/integrations.rs:540-662, hub.rs:1033.
31. Rules: conditions, cooldown, new triggers; ignore connect/disconnect and retained MQTT. Gaps R, OBS/MQTT false triggers C. M.
32. Plugins: feed widgets with taps; per-plugin local access approved by the user; secret settings. Local block C, rest R. M.
33. OBS: replay-buffer tile, volume, transitions, stats. R. M.
34. Calendar: Join button, event trigger. R. S.
35. Spotify: likes API changed, Premium rule for dev apps, revoked login looks connected. R (web sources by reviewer). S.

## Phase 5: new features
Modes ("Going live", "In a meeting"; needs rule conditions) M. Lock-screen controls for PC music M. Quick Settings tile S-M.
Timers with real alarms M. Cached deck when PC is off + Wake-on-LAN M. Publish Mira to HA by MQTT discovery M.
Codex/OpenCode sessions M-L. Hue, WLED, Jellyfin, printers as plugins after item 32.
Per-device layouts M-L, only if several phones are used.

## Later / housekeeping
Idle dimming with sheets open C S. Accessibility labels, reduced motion R M. Flutter material_ui migration M.
Visualizer levels to datagrams C S. Fixed ack deadline C (slowdown I) S. Second phone's mic removes the first C S.
Docs out of date (R list: SECURITY signing/webhooks, ROADMAP webcam, PROGRESS version, ARCHITECTURE timings/crate).
.claude/worktrees 174 GB, target 48 GB; 2 tracked .pyc. Check worktrees for unmerged work before removal.

## Leave alone
Multipath link, file transfer, pairing/encryption, signed updates, daemon idle use, phone rendering and burn-in work, Claude Code and Discord features. No QUIC until item 9 is done.
