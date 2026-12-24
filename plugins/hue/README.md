# Philips Hue (Mira plugin)

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/hue
cp mira-plugin.json ~/.config/mira/plugins/hue/
cp target/wasm32-unknown-unknown/release/mira_plugin_hue.wasm ~/.config/mira/plugins/hue/plugin.wasm
```

Then in the admin panel: Integrations → Reload plugins, type the address,
save, and allow that address.

Place the "Hue rooms" widget, press the round button on the bridge and tap
"Connect the bridge". The bridge's key is saved as a secret setting.

It uses the bridge's version 1 API over plain HTTP on the home network.
Tested against a stand-in that answers as the documentation says, not
against a real bridge.

The Hue Bridge Pro reportedly accepts only HTTPS with its own certificate,
which add-ons can't check, so it isn't supported. Use Home Assistant for it.
