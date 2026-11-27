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

## Exports

Both take a JSON string and return a JSON string.

### `widget`

Input: `{"widget": "stats", "settings": {"repo": "…"}}`
Output: `{"title": "…", "value": "★ 1.2k", "sub": "…"}`

### `action`

Input: `{"action": "open", "args": <any>, "settings": {…}}`
Output (all optional):

```json
{ "message": "Shown as a toast on the phone", "open": "https://… (opened on the PC)" }
```

`open` only accepts `http(s)://` URLs. That and toasts are the only things a
plugin can ask the host to do.

## Example

`plugins/github-repo/` (Rust, `extism-pdk`):

```sh
rustup target add wasm32-unknown-unknown
cd plugins/github-repo && cargo build --release --target wasm32-unknown-unknown
```
