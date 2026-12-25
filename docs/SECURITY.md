# Security

What Mira protects, from whom, how, and what is left over. Findings from
the December 2026 review are listed with their status at the end.

## Threat model

Mira turns a phone into a remote keyboard, mouse and launcher for a PC.
Whoever controls a trusted phone link controls the PC as the logged-in user,
so the link and the admin API are the crown jewels.

**Assets**

- The PC: input injection (keys, mouse, typing), launching apps, running
  configured actions, dev tasks, media/mic/camera streams, notifications.
- The PC's identity key (`identity.json`) and the trusted-device list
  (`devices.json`).
- Secrets in the config (`config.json`: Home Assistant token/password,
  Spotify refresh token, webhook secrets, MQTT credentials) and
  `secrets.json` (Discord).
- The phone's link key pair and the PCs it trusts (app private storage).
- What the phone shows: PC notifications, clipboard history, now playing,
  AI session details.

**Attackers considered**

1. A website open in the user's browser on the PC (CSRF, DNS rebinding,
   reflected XSS against the admin panel on `127.0.0.1:7700`).
2. Another device on the same Wi-Fi/LAN: reaches `:7701` (link and
   webhooks), can sniff and actively interfere (ARP spoofing, a fake PC).
3. Another app on the phone (Android intents, broadcasts, sockets).
4. A WASM plugin the user installed (sandboxed, but not trusted).
5. Another local user account on the PC (files, loopback ports).
6. Someone with the phone in hand for a moment, or a stolen phone.

**Not in scope:** malware already running as the same PC user (it can do
everything Mira can), a compromised Android OS, physical access to an
unlocked PC.

## What is protected, and how

### Device port `:7701` (LAN)

- Only two routes: `GET /link` (WebSocket) and `POST /hooks/{name}`.
  Everything else is 404.
- `/link` refuses any request carrying an `Origin` header (browsers always
  send one on WebSockets), so a web page can't use the link.
- Every path is a Noise channel; see *Pairing and discovery*. A session
  that isn't from a trusted device key gets no capabilities.
- Frames larger than Noise's 64 KiB are chunked; reassembly is capped at
  16 MiB. The session's reorder buffer is capped by frame count, distance
  from the next expected frame and bytes (2x the send window), so a peer
  can't make the PC buffer without limit.
- Session resume tokens are random 128-bit, compared in constant time, and
  only accepted inside an authenticated path.
- `/hooks/{name}` on this port always counts as "from the LAN": only rules
  whose webhook trigger has a secret of 16+ characters fire, the secret
  (header `X-Mira-Secret` only, not the URL) is compared in constant time,
  and 10 wrong guesses a minute from one address get 429.

### Admin API `127.0.0.1:7700`

- Binds to loopback by default.
- Every request must carry `Host: 127.0.0.1:<port>`, `localhost:<port>` or
  `[::1]:<port>` (DNS rebinding).
- A request with an `Origin` header must come from the panel itself
  (`http://<one of those hosts>`), and a POST/PUT/DELETE marked
  `Sec-Fetch-Site: cross-site` or `same-site` is refused (CSRF).
  Debug builds also accept the `pnpm dev` origin (`localhost:5173`).
- `/api/*` needs the admin token (`admin.token` next to the config, 32
  random bytes, owner-only): `Authorization: Bearer` from Mira's tools, or
  the panel's HttpOnly SameSite=Strict cookie, set by `/login?c=…` (the tray,
  the Start menu entry and `mirad admin` open it; the code works once, for
  two minutes, so the link in a process list or browser history is no use). Open without it: the
  panel's static files, `/api/spotify/callback` (PKCE) and `/hooks/*`, which
  then act like LAN webhooks (only rules whose secret they carry).
- Mira's tools send a random `X-Mira-Nonce` and accept an answer only with
  `X-Mira-Proof: HMAC-SHA256(token, nonce)`: a program listening on the
  port while mirad is down can't answer Claude Code's permission hook.
- Updates: `latest.json` must carry `latest.json.sig`, an Ed25519 signature
  by Mira's release key (built in), whatever URL it comes from. Installers
  run with admin rights (Mira Setup, VB-CABLE) are opened deny-write and
  re-hashed right before launch.
- Responses carry `X-Frame-Options: DENY`, `frame-ancestors 'none'`,
  `nosniff` and `no-referrer`.
- No CORS headers are ever sent; no WebSocket on this port.
- Uploads: sound clips are `application/octet-stream` only, the file name
  is reduced to a plain base name with an audio extension, and saved under
  Mira's sounds folder. The panel's static files are embedded in the binary
  (no file-system path from the URL).

### Files on the PC

- `identity.json`, `devices.json`, `secrets.json`, `config.json` and its
  backups are written `0600` on Linux/macOS (an existing world-readable
  config is tightened on the next save).
- Windows: the config folder is under `%APPDATA%`, whose inherited ACL
  gives access to the user, SYSTEM and Administrators only.
- The phone update APK fetched by "Update phones" is saved in Mira's own
  config folder, not the shared temp directory.

### Updates

- PC self-update and the phone APK come from a manifest (`latest.json`)
  with a SHA-256 per asset, signed with Mira's Ed25519 release key
  (`latest.json.sig`, checked against the key built into mirad whatever
  URL it came from; `update.rs`). Manifest and assets must be `https://` or
  `file://`; plain `http://` only to this PC (loopback), since anyone on
  the path of an http download could swap both binary and checksum.
- The phone checks the APK's SHA-256 against the offer, then that the file
  is this app (same package name) signed by the same key(s) before handing
  it to Android's installer, which asks the user and enforces the same
  signature again.

### Command execution

- No phone-controlled string reaches a shell. Phone messages name tiles,
  catalog entries, configured dev targets (checked against the phone list)
  or IDs; window IDs, workspace names and output names are validated
  before going into compositor commands (Hyprland, Sway, wmctrl, xdotool,
  AppleScript quoting); external programs get argument vectors, not shell
  strings.
- Things that do run a shell (`dev` tasks: `sh -c` / `cmd /c`, actions of
  type launch) come from the config, i.e. from the PC's user via the admin
  panel. A paired phone can add only catalog entries to the layout.

- Quick settings and dev lists: a phone sends back a row, and mirad checks
  it against what the list shows now. A paired phone can switch Wi-Fi and
  Bluetooth once those lists are on a screen (it can put them there itself),
  but can't give a Wi-Fi password. Stopping dev servers and opening projects
  are off until switched on in the admin panel; the phone never sends a
  command, a path or a process number that isn't in the list.

### AI work from the phone (`steer.rs`)

Off until the PC's user switches it on. Then every paired phone can give a
Claude Code or OpenCode session on this PC work, which can end in commands
being run: whoever holds a paired, unlocked phone has that power.

- Phones name a session or a project by id. Folders come only from the
  panel's list, and no phone message sets a folder, a flag or a permission mode.
- New Claude Code tasks start in its "manual" mode. The user's own allow rules
  still apply. OpenCode follows its own permission settings, which by default
  let it act without asking. A message to an existing session runs under that
  session's own mode, which may be one that accepts edits or everything.
- Text is an argument or typed input, never a shell string. Text that starts
  with `/` or `!` (Claude Code's commands and shell mode) is refused, as is
  anything over 8000 characters. Prompts aren't logged.
- Each request id counts once and the phone drops one that couldn't be sent
  in time, so nothing runs twice or late.

### WASM plugins

- Extism with: 64 MiB memory, 10 s per call, no files (no allowed paths),
  HTTP only to the hosts in the plugin manifest, HTTP answers capped at
  8 MiB, plugin vars at 1 MiB.
- Manifest hosts that would reach this PC or the LAN are dropped with a
  warning: `localhost`, `*.localhost`, loopback/private/link-local/CGNAT
  IPs and any glob that matches one of them (`*`, `1*`, `10.*`…);
  character-class globs are refused. Otherwise a plugin could call the
  admin API on 127.0.0.1 and leave its sandbox.
- A plugin can save only settings it declared, never the address that decides
  which hosts it reaches. Pictures it names are fetched by the PC under the
  same host rules (no redirects, 2 MB, real picture formats only).
- A plugin may ask the PC to open only `http(s)` URLs, and never one on
  this PC.

### Phone (Android)

- The app never reaches the internet: the Rust link refuses every address
  that isn't this device or the LAN (and, opt-in, the user's tailnet)
  before any socket or DNS lookup; no Dart code makes HTTP requests or
  loads network images; dictation is on-device; updates come from the PC.
  With the phone's interfaces known (`NetWatch.kt`), a LAN address is
  dialled only over Wi-Fi, Ethernet or the USB tether link, never when only
  mobile data or a VPN would carry it (`mira_link::nearby::route`; a
  carrier's private 10.x link is not the LAN). Tested:
  `nearby::tests::lan_addresses_go_over_local_networks_only`,
  `client::tests::lan_addresses_follow_the_interfaces`.
- **USB tethering probe**: to find its PC on the tether link the phone
  opens a TCP connection to port 7701 on each host of that subnet (a /24
  at most, 400 ms each, all at once) and sends nothing on it. Only a host
  that answers gets the WebSocket upgrade and Noise IK's first message,
  which carries the phone's static key encrypted to the paired PC's key:
  another host can't read it, can't complete the handshake and is skipped.
  The probe never starts a pairing (no XX, no code); an unpaired PC found
  this way is only listed on the connect screen.
  `INTERNET` is only needed for LAN/loopback sockets.
- Exported components: `MainActivity` (launcher, USB accessory attach; it
  only opens an accessory Android already granted), `ScreenAdmin` (guarded
  by `BIND_DEVICE_ADMIN`), `ShareActivity` (the share sheet, see *File
  sharing*). `Updated`, the foreground service and `PhoneNotifications`
  (the notification listener; only the system binds it, guarded by
  `BIND_NOTIFICATION_LISTENER_SERVICE`) are not exported. No content
  providers, no WebView, no FileProvider.
- The USB accessory bridge listens on the abstract socket `@mira-usb` and
  accepts only connections from this app's own UID.
- The install-status receiver (dynamically registered; reachable by other
  apps before Android 13) only reacts to the install session the app
  opened, and only starts the system installer's confirm screen (never an
  intent pointing back into Mira or carrying URI grants).
- Backups are off (`allowBackup=false`, `fullBackupContent=false`, and
  `dataExtractionRules` excluding everything from cloud backup and device
  transfer): the link key never leaves the phone that way.
- The phone's X25519 private key is kept in app-private storage
  (SharedPreferences, excluded from backup), not the Android Keystore; see
  residual risks.

## File sharing

- Only trusted sessions exchange files: the PC attaches a device's
  transfer engine after `pairing::admit` (an unverified or legacy plain
  session never gets one), the phone only after a `Welcome` (sent only by a
  PC that trusts it). Revoking a device closes its sessions.
- Received names are sanitized the same way on every OS
  (`mira_xfer::name::sanitize`): last path component only, no `..`,
  control characters, `<>:"|?*`, bidi overrides (extension spoofing),
  Windows device names, leading dots; at most 200 bytes. Nothing is ever
  overwritten (hard link onto a free name). Files are written to a hidden
  temp name (0600), checked against the sender's SHA-256, then renamed
  (0644, never executable). A size limit (default 4 GiB) and a free-space
  check come first; the receiver writes only what was offered, in order.
- Nothing received is run: "Open" on the PC refuses programs, scripts,
  shortcuts and disk images (`name::risky`; they only show in their
  folder); on the phone APKs are never opened (Share only). "Open link"
  opens http(s) URLs only.
- `ShareActivity` (exported, any app may share to it) reads only content://
  URIs the sharing app granted, and refuses Mira's own authorities, so
  another app can't make Mira send its private files (link key, PC list)
  with a `file://` or self-provider URI. No storage permission: the photo
  picker, the system file picker and MediaStore inserts need none.
- Ask before accepting: off by default for paired devices on both sides
  (Admin → Files, phone: Files → Receiving).
- Admin API: `/api/files*` sits behind the same Host/Origin/Sec-Fetch guard
  (tested). `POST /api/files/send` takes paths on this PC (for `mirad
  send` and the tray): like the rest of the admin API, any local program
  can use it (see *Residual risks*).
- The phone still never reaches the internet: files only travel on the
  existing link.

## Phone Continuity

The phone's notifications, its clipboard both ways and "is the phone
here" for a desktop on the PC (`continuity.rs`, `docs/DESKTOP-API.md`).

- **Only trusted sessions.** A session is registered only after
  `pairing::admit` gave `Peer::Device` (Noise IK with a key in
  `devices.json`); plain (update-only) and pending sessions never are.
- **The desktop API** is `/v1/` on the admin port, behind the same Host /
  Origin / `Sec-Fetch-Site` guard and the admin token as `/api/`
  (tested: `continuity::tests::v1_needs_the_token`). Answers are
  `no-store`. A desktop checks `X-Mira-Proof` so a program squatting the
  port while mirad is down can't answer for it.
- **Notifications** are opt-in twice on the phone (Android's Notification
  access, Mira's switch) and per app. The phone drops Mira's own, ongoing
  (except calls), silent and system ones. The PC caps sizes, strips
  control and bidi characters, keeps at most 100 per phone, rate-limits
  (20, then 2/s), and forgets them when the phone's link ends. They are
  shown to the desktop only: mirad doesn't log their text or write them
  to disk. Dismissing from the PC cancels on the phone only with the
  phone's own switch on (off by default).
- **Notification buttons** (`POST /v1/notifications/{id}/action`): a
  desktop program holding the admin token can press a forwarded
  notification's buttons on the phone: answer or decline a call, send a
  reply, mark a message read. That is the same trust as dismissing: the
  token (`admin.token`, `0600`, owner-only ACL on Windows) is the whole
  gate, and anything running as the user can read it. Unlike dismissing,
  there is no extra switch on the phone: forwarding a notification to the
  PC (Mira's switch plus the app's) allows its buttons too. Limits: only
  buttons the phone forwarded with that notification (at most 3, plain
  titles; the PC refuses any other index and text for a button that takes
  none, ≤ 1000 characters), 20 then 2/s per phone, live sessions of paired
  phones only (nothing is queued). The phone checks again before firing:
  Mira's switch on, a key it forwarded, the notification still showing and
  still forwarded, and the button at that index still titled the same (so
  an update that reorders buttons can't turn "Mark as read" into
  "Delete"). It fires the app's own PendingIntent, as tapping it would;
  Android may still demand an unlock for some. Tested:
  `continuity::tests::actions_reach_the_phone_and_are_checked`,
  `actions_are_rate_limited_per_phone`, `settings_and_actions_over_http`.
- **Settings** (`GET`/`PUT /v1/settings`): the token's holder can read the
  PC's continuity switches and change only `clipboard_to_phone`, saved
  like Admin → Files saves it.
- **Clipboard to the phone** is off by default (Admin → Files). The PC's
  clipboard is watched only while it's on and a phone is linked; copies
  marked secret by password managers are skipped; text that came from
  the phone isn't sent back; nothing queues for a phone that isn't linked.
  The phone may refuse it.

- **PC notifications from the phone** (`notifs.rs`): a paired phone can
  dismiss a notification the PC showed it, press one of its buttons or
  answer it, where the desktop allows that. Only a notification still
  showing, and only a button it has; replies ≤ 2000 characters. Turning
  off "PC notifications" turns this off too.
- **Voice typing** (`speech.rs`): the sound goes over Mira's encrypted
  link to the PC, at most 2 minutes, into a `0600` file that is deleted
  when `whisper-cli` ends. It never leaves the PC. The speech model is
  downloaded from huggingface.co only when the user clicks, and kept only
  if its SHA-256 is the one built into Mira (checked at the download).
- **Following other PCs**: the phone takes only AI questions and
  notifications from a PC that isn't on screen, and sends it only answers
  (`client.rs`: `is_watched`, `is_answer`). It never pairs there. Without a
  Hello the PC doesn't count it as the phone in `/v1/state` and `/v1/trust`,
  and sends it no files. PCs up to 1.27.1 do offer it files, which wait
  until that PC is opened on the phone.

### Trust for unlocking (`GET /v1/trust`)

`trusted: true` means: a session of a device in `devices.json`,
authenticated with its static key (Noise IK, so the link is encrypted),
has a path up now, and a frame that decrypted under that session arrived
within 15 s (the link pings every second on the path in use). Its age is
the larger of the monotonic and the wall-clock age, so a PC waking from
suspend never counts a frame from before it as fresh, and a stamp from the
future (the clock went back) counts as not heard. Revoking the phone makes
it false at once. Discovery (mDNS) and a pending pairing never make it
true. Tested: `continuity::tests::trust_needs_a_live_authenticated_paired_phone`,
`trust_freshness_uses_both_clocks`, `mira-link`'s
`last_receive_follows_heartbeats`.

The desktop may use it **only to unlock its lock screen, opt-in, never to
log in** (the session must already be unlocked once with the password),
and must fail closed. What it does and doesn't prove:

- It proves the paired phone's *app* is running with its key and reaches
  this PC: over USB, USB tethering, the LAN or, if the user turned it on,
  Tailscale. It does **not** prove the phone is in the room (Wi-Fi reaches
  through walls; Tailscale reaches anywhere) or that its owner holds it:
  Mira keeps its link while the phone is locked. A desktop wanting
  proximity should require `wired: true` (a cable) or a link kind it
  chooses.
- Someone who has the phone (unlocked or not, Mira running) and is near
  the PC can unlock it. Someone who copied the phone's key (root, a full
  device image: see *Phone key not in the Android Keystore*) can too.
  Revoke a lost phone in Admin → Devices.
- Any program running as the user can read `admin.token` and call
  `/v1/trust`, but such a program can already do everything the user
  can; it gains nothing from a lock screen.

## Pairing and discovery

**Nothing pairs silently, over USB or Wi-Fi.** The phone shows a 6-digit
code; the PC's user types it on the PC. Implementation:
`mira_link::secure` (handshakes), `crates/mira-daemon/src/security.rs`
(requests, limits), `pairing.rs` (what a pending session gets, the prompt,
`/api/pair*`, CLI), `discovery.rs` (mDNS); phone: `mobile/rust/src/api/client.rs`,
`mobile/lib/pairing.dart`, `Discovery.kt`.

### Handshakes

Every path starts with `M1` + a mode byte + the first Noise message.

| Mode | Noise pattern | Used for | Result on the PC |
|---|---|---|---|
| Known (1) | `IK_25519_ChaChaPoly_BLAKE2s` | a phone that paired with this PC | `Peer::Device(key)` if the key is in `devices.json`; else the PC answers a plain `0xFF` ("unknown device", forging it only makes a phone offer to pair) and closes |
| Sas (3) | `XX_25519_ChaChaPoly_BLAKE2s` + commit/reveal | anything unknown: a new phone, a phone that lost the PC's key, a PC whose key changed, USB to another PC | always `Peer::Unverified { key, sas }` |
| Pair (2, legacy) | `XXpsk3`, psk = SHA-256 of a PC-shown code | refused (apps before 1.13 update over USB) | none |
| Plain (0, legacy) | none, loopback only | apps before 1.13 over USB | `Peer::Local`: update-only (below) |

**The code (SAS).** In Sas mode the phone (initiator) puts
`C = SHA-256("mira-sas-commit-v1" ‖ phone static key ‖ Np)` in message 1,
the PC sends its random `Npc` in message 2, and the phone reveals `Np` in
message 3 (encrypted); the PC checks `C`. Both compute
`SAS = u64(SHA-256("mira-sas-v1" ‖ handshake hash ‖ Np ‖ Npc)[..8]) mod 10^6`.
The handshake hash binds both static and ephemeral keys, so a man in the
middle terminates two handshakes and gets two unrelated codes. The
commitment stops grinding: whoever moves last can't steer the code (the
phone is bound to its key and nonce before it sees `Npc`; the PC, or a
MITM playing it, picks `Npc` before it learns `Np`), so a MITM matches the
two codes with probability 10^-6 per attempt.

### On the PC

- An unverified session gets **no capabilities**: no state, layout,
  notifications, media, input, actions or APK. It is sent `PairPending`
  (host name, OS, the PC key's fingerprint, path, seconds left) and
  everything it sends is dropped except its Hello (the device name for the
  prompt) and `PairCancel`; messages over 4 KiB are dropped before decoding.
  Tested: `pairing::tests::pending_session_has_no_capabilities_until_the_code`.
- A pending request appears in a desktop notification (D-Bus on Linux,
  `osascript` on macOS, a PowerShell toast on Windows; fixed text only), a
  modal on every admin page, Admin → Devices, the tray (**Pair a phone…**)
  and `mirad pair` (lists them) / `mirad pair 123456`.
- The typed code is compared in constant time. **3 wrong codes** reject the
  request (with `mirad pair` and no `--id`, a wrong code counts against
  every waiting request). Requests **expire after 2 minutes**. A source (an
  IP address, or "USB") may open **3 requests a minute**, and at most **4**
  wait at once. A device asking again replaces its own request. The admin
  panel and API never show the code, only the device's key fingerprint.
- On a match the key is trusted (`devices.json`, 0600), the session is told
  `PairResult { ok: true }` and gets everything from its next Hello on. On
  a failure it gets `PairResult { ok: false, reason }` and is closed.
- A key the PC already trusts that still comes in over Sas pairs again:
  the phone uses Sas only when it doesn't hold (or couldn't use) this PC's
  key, and it adopts a PC key only through the code.
- Link sessions remember the device key that opened them; a second path
  joins (session resume) only with the same key, so a session token alone
  can't move a session to another device or to an unauthenticated path.
- Revoking (Admin → Devices → Revoke, or `mirad devices revoke <key prefix
  | name>`) removes the key and closes its live sessions. `mirad devices`
  lists keys, fingerprints and last-seen times.

### On the phone

- The phone dials Known with the PC key it paired with; Sas when it has
  none, or over USB when that PC refused it (plugged into another PC). Over
  Wi-Fi it pairs only with a PC the user picked or typed.
- It shows the code big with the PC's name, OS, path (USB / Wi-Fi), the PC
  key's fingerprint and a countdown, with Cancel; failures show the reason
  and **Try again**. After a failure or cancel it doesn't start another
  pairing by itself.
- It remembers the PC's key (from the handshake, never from a message)
  only after `PairResult { ok: true }`. **Forget this PC** (Settings) drops
  it.

### Discovery (mDNS / DNS-SD)

- The PC advertises `_mira._tcp` on the device port, on LAN interfaces only
  (private IPv4; not loopback, VPN or container bridges: the same networks
  the device port is offered on and the Windows installer opens it on).
  Off with `--no-lan`; on by default; Admin → Devices → **Show this PC to
  phones on the network** turns it off (`"discovery": false` in
  config.json).
- TXT holds public values only: `v`, `proto`, `host`, `os`, `fp` (16 hex
  digits of SHA-256 of the PC's *public* key). Tested:
  `discovery::tests::txt_holds_no_secrets`.
- The phone uses Android's `NsdManager` (the system mDNS responder: no
  multicast lock, no `NEARBY_WIFI_DEVICES`, LAN only; addresses still go
  through the link's "local only" check). It lists **PCs on this network**
  with name, OS icon and status: *Paired* when the advertised fingerprint
  matches a PC it paired with; *key changed* when a PC with the same name
  advertises another fingerprint (warned, and only pairing again with a
  code makes it trusted); else *Not paired*.
- **Discovery grants nothing.** A paired PC still has to complete Noise IK
  with the key the phone remembered (an impostor advertising the right
  fingerprint can't); an unpaired one goes through the code. A malicious
  advert can at most offer a PC to pair with. Tested:
  `secure::tests::changed_pc_key_is_never_accepted_silently`,
  `test/pairing_test.dart`.

### Migration

- Devices already in `devices.json` stay trusted and keep connecting with
  Noise IK, unchanged.
- Apps before 1.13 over USB used plain loopback and registered their key:
  that no longer trusts anything. Such a session gets a Welcome, a toast
  asking to update, and the APK update if the PC offers one (so it can
  update over the cable), nothing else. Over Wi-Fi an old app that was
  paired keeps working; one that wasn't has to update first (the legacy
  PC-shown code is gone: see finding 16).
- `RegisterDevice` is refused from every session.

### Tests

`mira-link`: SAS equal on both sides, fresh per handshake, MITM gets
different codes, commitment checked, trusted key over Sas still needs the
code, unknown device told to pair, changed PC key refused, resume needs
the same key. `mira-daemon`: right code trusts and tells the session,
three wrong codes reject, expiry, rate limit and cap, closed session drops
its request, constant-time compare, pending session has no capabilities,
phone cancel, USB (plain) no longer auto-trusts, trusted devices
unaffected, TXT has no secrets, LAN-only interfaces, discovery toggle.
Phone: `test/pairing_test.dart` (code panel, failure blocks retries,
fingerprint mismatch is "changed", success remembers the PC).
`mira-sim` pairs like the app (`--identity`, prints the code).

## Findings (December 2026 review)

Severity: Critical / High / Medium / Low. Status: Fixed / Mitigated /
Accepted.

| # | Sev | Where | Finding | Status |
|---|---|---|---|---|
| 1 | High | `admin.rs` | **CSRF on body-less and raw-body endpoints.** The admin API relied on "JSON bodies force a CORS preflight", but endpoints without a JSON body accept a cross-site `fetch(..., {mode: "no-cors"})` or form post: `POST /api/claude-terminals/kitty` (turns on kitty remote control), `/api/claude-hooks` (edits Claude settings), `/api/update/apply`, `/api/update/phones`, `/api/pairing`, `/api/plugins/reload`, `/api/desktop/*`, and `POST /api/update/phone-apk` (raw body: any website could offer an APK to every phone). | Fixed: Origin / `Sec-Fetch-Site` guard on every request (`admin::guard`), tests. |
| 2 | High | `admin.rs` | **Reflected XSS in `/api/spotify/callback`.** `?error=` (and error texts) were put into HTML unescaped on the admin origin; a website could navigate the browser there and run script with full admin rights (e.g. `PUT /api/config` + `POST /api/run`). | Fixed: HTML-escaped; also `frame-ancestors`/`X-Frame-Options`. |
| 3 | High | `plugins.rs` | **Plugin sandbox escape via the admin API.** A plugin whose manifest lists `localhost`, `127.0.0.1` or `*` could POST to `127.0.0.1:7700` (no Origin, right Host) and add/run a launch action: arbitrary commands as the user. | Fixed: such hosts are dropped (see WASM plugins); plugins can't open URLs on this PC. Residual: see below. |
| 4 | High | link, `session.rs` (USB) | **USB paired silently; any local process was "the phone".** Plain loopback sessions had full capabilities and could register a key; another local user account could drive the PC through `127.0.0.1:7701`. | Fixed: SAS pairing, plain sessions are update-only (see *Pairing and discovery*); tests. |
| 5 | Medium | `config.rs` | **Secrets world-readable.** `config.json` (HA token/password, Spotify refresh token, webhook secrets) and its 30 backups were written with the default umask (often 0644). | Fixed: 0600 for config, backups and the v1 migration backup; test. |
| 6 | Medium | `update.rs` | **Updates over plain http.** An `http://` manifest URL let anyone on the network path replace the PC binary (code execution) or the APK, checksums included. | Fixed: `http://` only to loopback; test. |
| 7 | Medium | `AndroidManifest.xml` | **App data in backups.** `allowBackup` defaulted to true: the phone's link private key and trusted PCs went to cloud backup / device transfer, letting a restored device impersonate the phone. | Fixed: backups off, extraction rules exclude everything. |
| 8 | Medium | `Updater.kt` | **Intent redirection before Android 13.** The install-status receiver started whatever `EXTRA_INTENT` a broadcast carried; any app could make Mira launch its non-exported components or pass URI grants. A forged broadcast also unregistered it. | Fixed: session id check, installer-only target, no grant flags. |
| 9 | Medium | `mira-link/session.rs` | **Unbounded reorder memory.** Out-of-order frames were capped only by count (4096 × up to 16 MiB). | Fixed: byte and distance caps. |
| 10 | Low | `Updater.kt` | APK signer not checked before install (Android enforces it at install; no clear message). | Fixed: package + signer check up front. |
| 11 | Low | `update.rs` | Phone APK written to a predictable name in the shared temp dir before `adb install` (another local user could race it). | Fixed: Mira's config folder, 0600. |
| 12 | Low | `rules.rs` | Webhook secrets: already constant-time; no rate limit on `:7701/hooks`. | Fixed: secrets of 16+ characters only, and 429 after 10 wrong guesses a minute from one address; test. |
| 14 | High | `mira-proto` | **Stack overflow from nested edits.** `LayoutEdit::Batch`/`Join` nest without limit and postcard has no recursion limit: one small message (~2 bytes per level) could crash `mirad`. | Fixed: depth limit 4 while decoding; pending sessions drop messages over 4 KiB; test. |
| 15 | Medium | `main.rs` | **Handshake flood / huge messages on `:7701`.** Unlimited concurrent Noise handshakes and the WebSocket default 64 MiB message size. | Fixed: 64 handshakes at once (else 503), 128 KiB WebSocket messages, 256 connections in all and 16 per address, 5 s for request headers (`devport.rs`). |
| 16 | Medium | `secure.rs` (legacy) | **XXpsk3 with a 6-digit code is not a PAKE.** An active attacker posing as the PC to the phone can brute-force the code offline from message 3 and pair itself while the window is open. | Fixed: the PC refuses mode 2; old apps update over USB (plain loopback gets only the update). |
| 17 | Low | `mira-link/server.rs` | Session resume checked only the token, not which device key the new path authenticated. | Fixed: same key required; test. |
| 18 | Low | `main.rs` | `--admin` on a non-loopback address exposed the API to the LAN. | Fixed: refused at start. |
| 13 | Info | platform | Shell-outs reviewed (Hyprland/Sway/X11/KDE/GNOME/macOS window and workspace ops, pactl, amixer, ddcutil, PowerShell constants, dev tasks): phone input is validated or passed as argv; config-defined commands are the user's. | No change. |

## Residual risks

- **Programs running as the same user** can read `admin.token` (as they
  can read the config and secrets): the token stops other user accounts,
  plugins and websites, not malware already running as you.
- **Plugins' HTTP** checks host names, not the addresses they resolve to: a
  plugin allowed a public name that resolves to a LAN address can reach
  that device (not the admin API, which needs the token).
- **A paired phone can type**, and so can run anything the user could;
  pairing is the trust boundary.
- **The phone trusts the PC's "paired" answer.** The PC side is protected
  by the code; a MITM on the LAN that impersonates the PC to the phone can
  tell the phone "paired" without the real PC (which refuses the code).
  The phone then talks to the impostor, never to the real PC. Signs: the
  PC said "wrong code", and the fingerprint on the phone differs from
  Admin → Devices. Comparing fingerprints closes it.
- **Repeated pairing attempts**: a MITM needs the two codes to match (10^-6
  per try); per-source rate limits, the 4-request cap, 2-minute expiry and
  the phone not restarting a failed pairing by itself keep that far out of
  reach, but each attempt shows a prompt on the PC.
- **Handshake slots**: one address can hold at most 16 of the 64 slots
  (its connection cap), so filling them all takes four or more addresses on
  the LAN sending each handshake message just inside its 5-second timeout.
  New connections get "busy" meanwhile; sessions already up are unaffected.
- **mDNS is unauthenticated**: anyone on the LAN can advertise any name and
  fingerprint. That only puts an entry in the phone's list; trust still
  needs the key (IK) or the code.
- **Phone key not in the Android Keystore.** X25519 isn't available in
  the Keystore on most devices; the key is app-private and excluded from
  backups, but root or a full device image exposes it. Revoke the phone in
  the admin panel if it is lost.
- **Phone notifications on the PC** (opt-in) are as readable on the PC's
  desktop as the PC's own; anyone at the unlocked PC sees them. With
  "Clipboard to phone" on, whatever you copy on the PC (bar password
  managers that mark it) lands on the phone's clipboard, where other
  apps in the foreground can read it.
- **Unlocking with the phone** (`/v1/trust`, desktop opt-in) trades the
  password for "the paired phone's link is live": see *Trust for
  unlocking*.
- **What the phone shows** (PC notifications, clipboard history, AI
  session text) is visible to anyone holding the unlocked phone; the app
  doesn't post them as Android notifications.
- **Webhooks over plain http** on the LAN: the secret travels in clear;
  anyone sniffing the Wi-Fi can replay it.
- **The release key** signs every update. Whoever gets hold of it (it stays
  on the release PC, never in the repo or on GitHub) and of a place a PC
  updates from could push code to it. The first download from GitHub isn't
  checked against that key: `scripts/install.sh` compares it with the
  release's own SHA256SUMS, which shows a broken download, not a stolen
  GitHub account.
