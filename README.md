# Mira

Turn a phone or tablet into a control deck and desk panel for your PC:
buttons, macros, per-app audio, now playing, phone camera/mic as PC devices,
system stats and integrations. Runs locally, free and open source.

**Status:** in development; M1–M8 are done (link, desktop platform, phone app,
editor and plugins, media, security, integrations, rules). Linux is the
reference platform. Windows has been tested in a VM
([docs/TESTING-WINDOWS.md](docs/TESTING-WINDOWS.md)); macOS is only
type-checked. Per-OS coverage: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
What's next: [docs/ROADMAP.md](docs/ROADMAP.md).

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
  playing, mixer), layout (drag-and-drop screens with an action builder and
  *Edit as text* for the whole config as JSON), integrations, rules and more.
  Tray icon (open panel, start at login, quit);
  `mirad autostart on|off|status` (systemd user service / Windows Run key). API: `GET /api/status`, `GET /api/state`,
  `GET|PUT /api/config`, `POST /api/run` (test an action).

## Phone as mic / webcam (Linux)

- Mic: tap **Phone mic** on the phone; pick **Mira Phone Mic** in any app.
- Webcam: needs ffmpeg, and v4l2loopback set up once:
  ```sh
  sudo pacman -S ffmpeg v4l2loopback-dkms   # Debian, Ubuntu: sudo apt install the same two
  sudo install -m 644 packaging/linux/v4l2loopback/modules-load.conf /etc/modules-load.d/mira.conf
  sudo install -m 644 packaging/linux/v4l2loopback/modprobe.conf /etc/modprobe.d/mira-v4l2loopback.conf
  sudo modprobe v4l2loopback
  ```
  (Using v4l2loopback for OBS already? Read `modprobe.conf` first.)
  Then tap **Phone camera** and pick **Mira Phone Camera**.
- **PC audio here** plays the PC's sound on the phone.

## Linux

Get `mirad-linux-x86_64` from the
[latest release](https://github.com/monishbl/mira/releases/latest) (it needs
libpulse and libusb-1.0), then in that folder:

```sh
install -Dm755 mirad-linux-x86_64 ~/.local/bin/mirad
~/.local/bin/mirad autostart on && systemctl --user start mirad   # now and at every login
~/.local/bin/mirad admin                                          # open the panel
```

Release 1.27.1 needs glibc 2.43; builds from this tree need 2.36 (Debian 12,
Ubuntu 24.04, Fedora 37). Two things need root once: USB phones (the rule under
*Phones without developer mode*) and typing.

**Typing, hotkeys and the touchpad** go through `/dev/uinput`, which most
distros keep for root. If Mira says it has no permission for it:

```sh
sudo install -m 644 packaging/linux/60-mira-uinput.rules /etc/udev/rules.d/
sudo modprobe uinput
sudo udevadm control --reload && sudo udevadm trigger --name-match=uinput
```

It gives access to whoever is logged in at the PC, no one else. Any program
you run can then type too, which on Wayland it otherwise couldn't.

From the next release on there's also `install.sh` (does all of this, asks
before anything that needs root, `--uninstall` to undo), a .deb and an .rpm:
see [docs/RELEASING.md](docs/RELEASING.md).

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
scripts/check.sh                                # everything CI checks
curl -XPOST -H 'content-type: application/json' 127.0.0.1:7700/api/run \
     -H "Authorization: Bearer $(cat ~/.config/mira/admin.token)" \
     -d '{"type":"hotkey","keys":"ctrl+shift+t"}'  # try an action

# Windows type-check from Linux (rustup toolchain in ~/.cargo/bin):
~/.cargo/bin/cargo clippy --target x86_64-pc-windows-msvc -p mira-daemon --no-default-features
```

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

## Phones without developer mode

Nothing on the phone needs developer options or USB debugging, except the
cable to a Windows PC:

- **USB**: plug the phone in. mirad switches it to Android accessory mode and
  Mira opens (Android asks once: tick "Always" for this accessory). The cable
  pairs the phone, like before. A phone set to "File transfer" is left alone.
  On Linux, the user needs access to the phone's USB device once:

  ```sh
  sudo install -m 644 packaging/linux/51-mira-android.rules /etc/udev/rules.d/
  sudo udevadm control --reload && sudo udevadm trigger   # then re-plug
  ```

  On Windows the cable does need USB debugging (it goes through adb). USB
  tethering and Wi-Fi don't: they work on every OS.
- **Pairing**: plug the phone in, or pick the PC under *PCs on this
  network*; the phone shows a 6-digit code, type it in the prompt on the PC
  (admin panel, notification, tray *Pair a phone…*, or `mirad pair 123456`).
  `mirad devices` lists paired phones, `mirad devices revoke <name>` cuts
  one off. See `docs/SECURITY.md`.
- **Updates**: Admin → Update phones offers the app to every connected phone
  (or your own APK: `curl -H "Authorization: Bearer $(cat ~/.config/mira/admin.token)"
  --data-binary @app.apk 'localhost:7700/api/update/phone-apk?version=X'`);
  it downloads over the link and Android asks to install.
  The first time, Android asks to allow installs from Mira.
