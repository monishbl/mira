# 3D printer (Mira plugin)

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/printer
cp mira-plugin.json ~/.config/mira/plugins/printer/
cp target/wasm32-unknown-unknown/release/mira_plugin_printer.wasm ~/.config/mira/plugins/printer/plugin.wasm
```

Then in the admin panel: Integrations → Reload plugins, type the address,
save, and allow that address.

Works with Klipper (Moonraker, through Mainsail / Fluidd or port 7125) and
OctoPrint (which needs an API key: Settings → Application Keys). There is no
cancel button on purpose: one wrong tap would end a print.

Tested against stand-ins that answer as the documentation says, not against
real printers.
