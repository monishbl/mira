# Mira

Turn a phone or tablet into a control deck and desk panel for your PC:
buttons, macros, per-app audio, now playing, phone camera/mic as PC devices,
system stats and integrations. Runs locally, free and open source.

**Status:** M1–M8 done. Linux is the reference platform; Windows and macOS are type-checked (see docs/ARCHITECTURE.md for per-OS coverage) (link, desktop platform, phone app, editor & plugins). See the roadmap for what is next. See [docs/ROADMAP.md](docs/ROADMAP.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## What works today

- `mira-link`: one session over USB and Wi-Fi at the same time. Unplugging USB
  moves traffic to Wi-Fi with no lost, duplicated or reordered messages.
  Re-plugging moves it back. Sessions survive a full disconnect for 60 s.
- `mirad`: daemon with the device link (`:7701/link`), Android USB without
  USB debugging (accessory mode; `adb reverse` as a fallback), and a status
  API (`127.0.0.1:7700/api/status`). See *Phones without developer mode*.
- `mira-sim`: a fake phone for testing failover without hardware.
- `mira-platform` (Linux tested, Windows type-checked):
  hotkeys/macros/typing (uinput / SendInput), launch apps/files/URLs,
  volume + mute + per-app mixer (PipeWire via pactl / WASAPI), now playing +
  controls for any player (MPRIS / Windows media session), system stats.
- Config with pages, tiles and actions at `~/.config/mira/config.json`;
  phones get layout and live state (tile states, mixer, now playing, art, stats).
- Admin panel at <http://127.0.0.1:7700> (open it from the tray or `mirad admin`: the API needs the token in `admin.token`): overview (devices, stats, now
  playing, mixer), layout (grid preview, per-tile JSON editor, test actions),
  integrations. Tray icon (open panel, start at login, quit);
  `mirad autostart on|off|status` (systemd user service / Windows Run key). API: `GET /api/status`, `GET /api/state`,
  `GET|PUT /api/config`, `POST /api/run` (test an action).

## Phone as mic / webcam (Linux)

- Mic: tap **Phone mic** on the phone; pick **Mira Phone Mic** in any app.
- Webcam: needs v4l2loopback once:
  ```sh
  sudo pacman -S v4l2loopback-dkms v4l2loopback-utils
  echo v4l2loopback | sudo tee /etc/modules-load.d/mira.conf
  echo 'options v4l2loopback exclusive_caps=1 video_nr=42 card_label="Mira Phone Camera"' | sudo tee /etc/modprobe.d/mira-v4l2loopback.conf
  sudo modprobe v4l2loopback
  ```
  then tap **Phone camera** and pick **Mira Phone Camera**.
- **PC audio here** plays the PC's sound on the phone.

## Windows

`powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` (on
Windows, with the Rust MSVC toolchain, pnpm, Inno Setup 6 and WiX v5) builds
`dist\Mira-Setup-<version>-x64.exe` (the wizard to give people),
`dist\Mira-<version>-x64.msi` and `dist\mira-windows-<version>-x64.zip`
(run its `install.ps1`). Each asks for UAC once, installs to
`%ProgramFiles%\Mira`, registers the virtual camera's media source, opens
TCP 7701 on private networks, optionally starts Mira at sign-in, and
uninstalls cleanly from Settings > Apps (see docs/RELEASING.md). Phone camera needs Windows 11; phone mic needs a virtual
audio cable (VB-CABLE or Virtual-Audio-Driver). Checklist:
[docs/TESTING-WINDOWS.md](docs/TESTING-WINDOWS.md).

## Try it

```sh
(cd admin && pnpm install && pnpm build)        # admin panel, embedded into mirad
cargo run -p mira-daemon --bin mirad            # Wi-Fi on (encrypted, paired devices only); --no-lan for USB only
cargo run -p mira-sim -- --usb ws://127.0.0.1:7701/link --lan ws://127.0.0.1:7701/link
# then type: unplug usb | plug usb | hang usb | unhang usb | stats | quit
cargo test                                      # test suite
curl -XPOST -H 'content-type: application/json' 127.0.0.1:7700/api/run \
     -H "Authorization: Bearer $(cat ~/.config/mira/admin.token)" \
     -d '{"type":"hotkey","keys":"ctrl+shift+t"}'  # try an action

# Windows type-check from Linux (rustup toolchain in ~/.cargo/bin):
~/.cargo/bin/cargo clippy --target x86_64-pc-windows-msvc -p mira-daemon --no-default-features
```

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

## Phones without developer mode

Nothing on the phone needs developer options or USB debugging:

- **USB**: plug the phone in. mirad switches it to Android accessory mode and
  Mira opens (Android asks once: tick "Always" for this accessory). The cable
  pairs the phone, like before. A phone set to "File transfer" is left alone.
  On Linux, the user needs access to the phone's USB device once:

  ```sh
  sudo install -m 644 packaging/linux/51-mira-android.rules /etc/udev/rules.d/
  sudo udevadm control --reload && sudo udevadm trigger   # then re-plug
  ```

  (Windows keeps using adb for USB; Wi-Fi works everywhere.)
- **Pairing**: plug the phone in, or pick the PC under *PCs on this
  network*; the phone shows a 6-digit code, type it in the prompt on the PC
  (admin panel, notification, tray *Pair a phone…*, or `mirad pair 123456`).
  `mirad devices` lists paired phones, `mirad devices revoke <name>` cuts
  one off. See `docs/SECURITY.md`.
- **Updates**: Admin → Update phones (or `curl --data-binary @app.apk
  'localhost:7700/api/update/phone-apk?version=X'`) offers the app to every
  connected phone; it downloads over the link and Android asks to install.
  The first time, Android asks to allow installs from Mira.
