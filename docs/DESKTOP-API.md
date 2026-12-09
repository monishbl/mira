# Desktop API (phone Continuity)

What a desktop shell on the same PC (Tessera, or any local program) can
read and do with the user's paired phone through `mirad`: the phone's
notifications (calls and texts among them), its clipboard both ways,
whether it's linked, and whether it's near enough to count as "the user
is here" for a lock screen. Code: `crates/mira-daemon/src/continuity.rs`.

Everything is on mirad's admin API, `http://127.0.0.1:7700` (loopback
only), under `/v1/`. Shapes below are stable within `v1`: fields may be
added, never removed or renamed.

## Access

- **Token**: every `/v1/` request needs `Authorization: Bearer <token>`.
  The token is the content of `admin.token` next to Mira's config (64 hex
  characters, one line, trim it):
  - Linux: `$XDG_CONFIG_HOME/mira/admin.token` (default
    `~/.config/mira/admin.token`), mode `0600`, owned by the user mirad
    runs as. Created on mirad's first start.
  - macOS: `~/Library/Application Support/mira/admin.token`, Windows:
    `%APPDATA%\mira\config\admin.token` (owner-only ACL).
  - `MIRA_TOKEN_FILE` overrides the path for Mira's own tools; a desktop
    may honour it too.

  Read it at start and again after a `401` (it changes only if the file is
  deleted). No token or a wrong one: `401` with a plain-text hint.
- **Host**: send `Host: 127.0.0.1:7700` (what HTTP clients do for that
  URL). Don't send `Origin` or `Sec-Fetch-Site`: they are for browsers, and
  a cross-site one is refused (`403`).
- **Is it really mirad?** While mirad is down another program could listen
  on 7700. For anything security-relevant (always for `/v1/trust`) send a
  random `X-Mira-Nonce: <hex>` and accept the answer only if
  `X-Mira-Proof` is `hex(HMAC-SHA256(key = token, message = nonce))`
  (lowercase hex). No proof or a wrong one: treat as "mirad not running".
- Every `/v1/` answer carries `Cache-Control: no-store`. Errors are
  `{"error": "<text>"}` with a 4xx status.
- mirad not running: connection refused. Retry with backoff (mirad
  restarts within seconds under its systemd unit).

## Objects

**Phone** (one linked phone, i.e. one live trusted session):

```json
{
  "id": "5f1c…e2",            // the phone's device id: its key, 64 hex (as in /api/devices)
  "name": "Pixel 8",
  "link": "usb",              // "usb" | "tether" | "lan" | "remote" | null
  "wired": true,              // link is "usb" or "tether"
  "encrypted": true,          // always true (see Trust)
  "since": 1765280000         // linked since, Unix seconds
}
```

`link`: `usb` (USB accessory or adb), `tether` (USB tethering), `lan`
(Wi-Fi or Ethernet: the PC can't tell which), `remote` (Tailscale);
`null` while the link is between paths (it may come back within a minute).

**Notification** (one of the phone's):

```json
{
  "id": "9c41d07ab2e3f6a1",   // 16 hex, URL-safe; per phone + key; use it to dismiss
  "device": "5f1c…e2",
  "device_name": "Pixel 8",
  "key": "0|com.whatsapp|1|null|10123", // Android's key (reference only)
  "package": "com.whatsapp",
  "app": "WhatsApp",
  "title": "Alex",            // ≤ 200 characters
  "text": "On my way",        // ≤ 1000 characters, may contain \n
  "time": 1765280012345,      // posted at, Unix milliseconds (phone's clock)
  "category": "msg",          // Android's category, lowercase; "" if none
  "clearable": true,          // the phone allows dismissing it
  "call": false,              // category == "call" (incoming or ongoing call)
  "message": true             // category == "msg" (texts, chats)
}
```

Strings are cleaned (no control or bidi-override characters) and capped
by mirad, but they come from other apps on the phone: render them as
text, never as markup. A phone forwards at most 100 at a time; the PC
keeps them only while that phone is linked.

## Endpoints

### `GET /v1/state`

```json
{
  "linked": true,                // a phone with a path up
  "phone": { …Phone… },          // the best-linked phone (wired first), or null
  "phones": [ { …Phone… } ],     // every live phone session (link may be null)
  "notifications": 3,            // how many are held now
  "clipboard_to_phone": false,   // PC copies go to the phone (Admin → Files)
  "clipboard_from_phone": true   // phone texts go to the PC's clipboard
}
```

### `GET /v1/notifications`

`{"notifications": [ …Notification… ]}`, oldest first.

### `POST /v1/notifications/{id}/dismiss`

No body. Removes it on the PC at once (an `notification_removed` event
with reason `"dismissed"` follows) and asks the phone to cancel it; the
phone does only if its user switched on "Dismissed on the PC, gone here
too" (off by default).

- `200 {"ok": true, "sent": true}`: `sent` false when no phone was linked
  to tell (it's still removed on the PC).
- `404` unknown id, `409` not clearable (an ongoing call).

### `POST /v1/clipboard`

Body `{"text": "…"}` (1 byte to 64 KiB, not only whitespace). Puts it on
every linked phone's clipboard now; never queued for later.

- `200 {"ok": true, "phones": 1}`
- `400` empty or too long, `409 {"error": "no phone is linked"}`.

The phone may refuse it (Settings → Continuity → "Take the PC's
clipboard"); the answer can't tell.

### `GET /v1/events` (Server-Sent Events)

`text/event-stream`. Each event's `event:` name is its `type`, and `data:`
is one JSON object that includes `type`. A comment line keeps the stream
alive every 15 s. The first event is always a `snapshot`; another
`snapshot` comes whenever the stream fell behind (more than 256 events):
replace all state with it.

```
event: snapshot
data: {"type":"snapshot","state":{…as /v1/state…},"notifications":[…]}

event: link
data: {"type":"link","up":true,"phone":{…Phone…}}

event: notification_posted
data: {"type":"notification_posted","notification":{…Notification…}}

event: notification_removed
data: {"type":"notification_removed","id":"9c41d07ab2e3f6a1","device":"5f1c…e2","reason":"phone"}

event: clipboard
data: {"type":"clipboard","text":"…","device":"5f1c…e2","device_name":"Pixel 8"}
```

- `link`: a phone linked, or its path changed (`up: true`, look at
  `phone.link`), or its session ended (`up: false`, `link` null).
- `notification_posted`: new, or an update of the same `id` (replace it).
- `notification_removed` `reason`: `"phone"` (gone on the phone: read,
  swiped, cancelled by its app), `"dismissed"` (from the PC),
  `"unlinked"` (the phone's link ended; all its notifications go).
- `clipboard`: the phone sent text to the PC (share sheet / Send). mirad
  has already put it on the PC's clipboard if `clipboard_from_phone` is
  on; it is never sent back to the phone.

Reconnect after the stream ends (mirad restarted) and start over from the
new `snapshot`.

### `GET /v1/trust`

Whether an authenticated, encrypted session with a phone the user paired
is live right now and that phone was heard on it within the window.
Optional `?within=<seconds>` (1–15) for a stricter window; default and
maximum 15 s.

```json
{
  "trusted": true,
  "reason": "",                        // why not, when false
  "device": { "id": "5f1c…e2", "name": "Pixel 8" },
  "link": "usb",
  "wired": true,
  "encrypted": true,
  "last_auth_at": 1765280123456,       // Unix ms, PC clock
  "last_auth_ago_ms": 412,
  "within_s": 15
}
```

When nothing qualifies: `"trusted": false`, `reason` ("no paired phone is
linked" / "not heard from the phone recently"), and the other fields null
or false. **Fail closed**: treat any error, timeout (use ≤ 1 s), missing
or wrong `X-Mira-Proof`, or a field you don't understand as not trusted.
Ask at the moment of unlocking, never cache the answer. What it means and
doesn't: [SECURITY.md → Phone Continuity](SECURITY.md#phone-continuity).

## Examples

```sh
T=$(cat ~/.config/mira/admin.token)
curl -s -H "Authorization: Bearer $T" http://127.0.0.1:7700/v1/state
curl -sN -H "Authorization: Bearer $T" http://127.0.0.1:7700/v1/events
curl -s -XPOST -H "Authorization: Bearer $T" -H 'content-type: application/json' \
     -d '{"text":"hello"}' http://127.0.0.1:7700/v1/clipboard
N=$(head -c16 /dev/urandom | xxd -p)
curl -si -H "Authorization: Bearer $T" -H "X-Mira-Nonce: $N" http://127.0.0.1:7700/v1/trust
# check: printf %s "$N" | openssl dgst -sha256 -hmac "$T"  ==  X-Mira-Proof
```

## The phone's side

- **Notifications**: Mira (Android) → Settings → **Continuity** → "Send
  notifications to the PC" opens Android's *Notification access* page for
  Mira (sideloaded apps on Android 13+ may first need *Allow restricted
  settings* in Mira's app info). Not forwarded: Mira's own, group
  summaries, ongoing ones (music, downloads, foreground services) and
  silent ones (importance below default), system/progress/media
  categories, empty ones, and apps switched off on that page (new apps:
  a switch, on by default). Calls are always forwarded (they're ongoing
  and come as `category: "call"`). Texts come from the messaging app's
  notification: Mira needs no SMS or phone permission. Android 15 may
  redact one-time codes in other apps' notifications before Mira sees
  them.
- The phone sends only to a PC that announced it takes them (a PC older
  than this gets nothing), at most 20 at once then 2 a second (mirad
  limits again), and its whole current list after each connect.
- **Clipboard to the phone**: Admin → Files → "Clipboard to phone" (off by
  default) sends what you copy on the PC (text up to 8 KB, not password
  managers' copies marked `x-kde-passwordManagerHint` or
  `org.nspasteboard.ConcealedType`/`TransientType`) while a phone is
  linked; the PC's clipboard is watched only then. Android 10+ stops apps
  *reading* the clipboard in the background, but *writing* it is allowed
  from the app's process (Mira's link keeps running as a foreground
  service); Android 13+ shows its own "copied" notice.
