# Writing Mira plugins

Plugins are WebAssembly modules run by [Extism](https://extism.org), so you
can write them in Rust, Go, JavaScript, Python, C#, Zig and more. They are
sandboxed: no files, no network except the hosts you declare, 10 s per call,
64 MiB memory.

## Layout

```
~/.config/mira/plugins/<id>/
  mira-plugin.json
  plugin.wasm
```

Admin panel → Integrations → **Reload plugins** picks up new or changed ones.

## Manifest (`mira-plugin.json`)

```json
{
  "id": "github-repo",
  "name": "GitHub repo",
  "version": "0.1.0",
  "description": "…",
  "hosts": ["api.github.com"],
  "settings": [{ "key": "repo", "label": "Repository", "default": "rust-lang/rust" }],
  "widgets":  [{ "id": "stats", "name": "Repo stats", "w": 2, "h": 1, "refresh_s": 600 }],
  "actions":  [{ "id": "open", "name": "Open repo", "icon": "code" }]
}
```

Widgets and actions show up in the control gallery (phone and admin panel).
Widgets refresh only while placed on a screen.

### Keys and passwords

A setting with `"secret": true` is typed into a password field. The admin
panel never gets it back (only whether one is saved); your plugin gets it in
`settings` like any other.

### This PC and the home network

`hosts` is for the internet. For something on this PC or the home network
(Jellyfin, Pi-hole, a printer), list exact names or addresses:

```json
"local_hosts": ["localhost", "192.168.1.20", "nas.local"]
```

`"{address}"` stands for whatever the user typed in your setting `address`
(only its host is used), for devices that are somewhere else in every home.

They stay blocked until the user allows each one in the admin panel. An
allowed host is allowed on every port, so ask only for what you need, and
expect calls to fail until then.

### List widgets

`{"id": "queue", "name": "Queue", "w": 4, "h": 3, "kind": "list"}` shows rows
instead of a card.

## Exports

Both take a JSON string and return a JSON string.

### `widget`

Input: `{"widget": "stats", "settings": {"repo": "…"}}`
Output: `{"title": "…", "value": "★ 1.2k", "sub": "…"}`

A list widget returns rows; `value` is its status line:

```json
{
  "title": "Queue", "value": "2 waiting",
  "items": [{ "title": "Build", "sub": "main", "trailing": "3m", "accent": "green",
              "action": "open", "args": { "id": 7 } }]
}
```

Only `title` is needed per row. `accent` is `red`, `orange`, `green` or
`blue`. With `action`, tapping the row runs that action with `args`;
afterwards all of the add-on's placed widgets are refreshed at once, and again
after 1.5 s (from Mira 1.28.1; before, at their next refresh).

A row with `"image": "http://…"` shows that picture (a camera) instead of
text. The PC fetches it, only from hosts your plugin may reach, without
following redirects, up to 2 MB.

### `action`

Input: `{"action": "open", "args": <any>, "settings": {…}}`
Output (all optional):

```json
{ "message": "Shown as a toast on the phone", "open": "https://… (opened on the PC)",
  "settings": { "key": "saved as your own setting" } }
```

`open` only accepts `http(s)://` URLs. `settings` saves values for settings
your manifest declares, e.g. the key a device hands out when it is paired
(see `plugins/hue`); a setting that decides which host you reach, like
`address`, stays the user's to type. These three are the only things a plugin
can ask the host to do.

## Example

`plugins/github-repo/` (Rust, `extism-pdk`):

```sh
rustup target add wasm32-unknown-unknown
cd plugins/github-repo && cargo build --release --target wasm32-unknown-unknown
```
