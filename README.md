# Mira

Turn a phone or tablet into a control deck and desk panel for your PC:
buttons, macros, per-app audio, now playing, phone camera/mic as PC devices,
system stats and integrations. Runs locally, free and open source.

**Status:** M1 (link core). See [docs/ROADMAP.md](docs/ROADMAP.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## What works today

- `mira-link`: one session over USB and Wi-Fi at the same time. Unplugging USB
  moves traffic to Wi-Fi with no lost, duplicated or reordered messages.
  Re-plugging moves it back. Sessions survive a full disconnect for 60 s.
- `mirad`: daemon with the device link (`:7701/link`), automatic
  `adb reverse` for Android USB, and a status API (`127.0.0.1:7700/api/status`).
- `mira-sim`: a fake phone for testing failover without hardware.

## Try it

```sh
cargo run -p mira-daemon --bin mirad            # add --lan to allow Wi-Fi (no pairing yet!)
cargo run -p mira-sim -- --usb ws://127.0.0.1:7701/link --lan ws://127.0.0.1:7701/link
# then type: unplug usb | plug usb | hang usb | unhang usb | stats | quit
cargo test                                      # failover test suite
```

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
