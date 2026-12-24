# Jellyfin (Mira plugin)

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/jellyfin
cp mira-plugin.json ~/.config/mira/plugins/jellyfin/
cp target/wasm32-unknown-unknown/release/mira_plugin_jellyfin.wasm ~/.config/mira/plugins/jellyfin/plugin.wasm
```

Then in the admin panel: Integrations → Reload plugins, type the address,
save, and allow that address.
