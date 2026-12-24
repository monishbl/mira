# WLED (Mira plugin)

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/wled
cp mira-plugin.json ~/.config/mira/plugins/wled/
cp target/wasm32-unknown-unknown/release/mira_plugin_wled.wasm ~/.config/mira/plugins/wled/plugin.wasm
```

Then in the admin panel: Integrations → Reload plugins, type the address,
save, and allow that address.
