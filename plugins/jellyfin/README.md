# Jellyfin (Mira plugin)

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/jellyfin
cp mira-plugin.json ~/.config/mira/plugins/jellyfin/
cp target/wasm32-unknown-unknown/release/mira_plugin_jellyfin.wasm ~/.config/mira/plugins/jellyfin/plugin.wasm
```

Then in the admin panel: Integrations → Reload plugins, type the address, your
Jellyfin user name and password (or an API key), save, and allow that address.

Lists: now playing (with back, forward, previous, next, stop and, where the
player has them, volume and mute), continue watching, next up, latest, shows
(seasons, then episodes) and "play on", which chooses the player. Without a
choice it's the one you used last; only your own players are used. Where you
are in the shows is the same on every phone.

Tried with Jellyfin 10.8.13 and 12.4.0. With a wrong password Mira stops after
one try, so the account isn't locked; correct it in the panel.
