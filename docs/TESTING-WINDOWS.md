# Testing Mira on Windows 11

Everything Windows-specific was only type-checked from Linux
(`cargo clippy --target x86_64-pc-windows-msvc -p mira-daemon
--no-default-features`). This is what to run on a real Windows 11 (VM or
PC) before calling a feature done. Tick the box, note the build and what
broke.

A VM is fine for almost everything. It can't test: laptop panel brightness
(no WMI backlight), DDC/CI (no real monitor), Modern Standby, and the phone
over USB unless the VM gets the USB device passed through.

## 0. Build and install

On the Windows box (Rust MSVC toolchain, Visual Studio Build Tools with
"Desktop development with C++", Node + pnpm, Git for Windows):

```powershell
git clone <repo> mira; cd mira
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
cd dist\mira-windows-*; powershell -ExecutionPolicy Bypass -File .\install.ps1
```

- [ ] Build finishes; `dist\mira-windows-<ver>.zip` has mirad.exe,
      mira_vcam.dll, install.ps1, uninstall.ps1, README.txt, SHA256SUMS
      (+ adb.exe, AdbWinApi.dll, AdbWinUsbApi.dll when adb was found).
- [ ] install.ps1 asks for UAC once; `%ProgramFiles%\Mira` holds the files.
- [ ] `Get-NetFirewallRule -DisplayName "Mira (phones over Wi-Fi)" | Get-NetFirewallPortFilter`
      shows TCP 7701; the rule's profile is Private only, and
      "Mira (not on public networks)" blocks mirad on Public ones. On a
      Public network Windows shows **no** "allow access" prompt.
- [ ] `reg query HKLM\SOFTWARE\Classes\CLSID /s /f mira_vcam.dll` finds the
      camera source registration (InprocServer32).
- [ ] `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Mira`
      shows `"…\conhost.exe" --headless "C:\Program Files\Mira\mirad.exe"`.
- [ ] Mira runs with a tray icon and **no console window**. Sign out and
      in: it starts again, still without a window (also with Windows
      Terminal set as the default terminal app).
- [ ] Double-clicking `mirad.exe` hides its console; running it from a
      terminal keeps logging there.
- [ ] Tray: Open admin panel, Start at login (toggles the Run key), Quit.
- [ ] Uninstall (`%ProgramFiles%\Mira\uninstall.ps1`) removes the Run key,
      firewall rule, camera registration and the folder; settings in
      `%APPDATA%\mira` stay.

## 1. Link

- [ ] Pair a phone over Wi-Fi (Devices → code). With the network set to
      Public it can't connect; with Private it can.
- [ ] USB with the bundled adb (USB debugging on): `adb reverse` set up,
      the phone connects over USB; unplugging moves to Wi-Fi.
- [ ] No console windows flash while adb is polled (every 3 s).

## 2. Phone camera → "Mira Phone Camera" (Windows 11)

The media source DLL (`mira_vcam.dll`, CLSID
`{5EF0CF6C-C484-469E-A12D-9C286D8797E6}`) runs inside the Frame Server
service; mirad decodes the phone's H.264 (Windows' own decoder MFT) into
NV12 1280×720 and hands frames over the shared section
`Global\MiraPhoneCamera`. No driver, no signing; one elevated `regsvr32`.

- [ ] `dumpbin /exports mira_vcam.dll` lists DllGetClassObject,
      DllCanUnloadNow, DllRegisterServer, DllUnregisterServer.
- [ ] `mirad vcam status` says it's ready (registered, Windows 11).
- [ ] Phone camera on: phone shows "Mira Phone Camera"; mirad logs the
      virtual camera registered.
- [ ] Camera app, Teams/Zoom/Discord, OBS, a browser (webcam test page):
      live, upright, portrait and landscape letterboxed, delay < ~300 ms.
- [ ] Phone camera off: picture goes black within ~2 s, device stays
      listed; on again: picture back without restarting the app. Quit
      mirad: the device goes away.
- [ ] Two apps open it at once.
- [ ] DLL unregistered (`regsvr32 /u`): the phone gets the clear
      "isn't installed" message.
- [ ] Windows 10: mirad starts; the camera says it needs Windows 11.
- [ ] `mirad vcam register` refuses a DLL under `%USERPROFILE%`.
- [ ] Unplug USB mid-stream: picture recovers at the next key frame.
- [ ] CPU of mirad and the Frame Server (svchost FrameServer) at 720p30.

## 3. Sleep with the PC (presence)

Turn "Sleep with the PC" on for the phone; watch `mirad` logs (`PC presence`).

- [ ] Win+L → `Locked` at once (session notification); unlock → `Active`.
- [ ] Displays off (power settings "turn off screen after 1 min", or the
      phone's Display off button) → `DisplayOff`; any input → `Active`.
      Dimmed (2) must not count as off.
- [ ] Start → Sleep → the phone gets `Sleeping` before the network drops
      (the suspend is held ~1 s); after wake → `Active`.
- [ ] Input idle for the configured seconds → `Idle`.
- [ ] On a laptop with Modern Standby (S0ix): note whether `PBT_APMSUSPEND`
      arrives at all (it may not; displays-off still covers it).

## 4. Power, brightness, system actions

- [ ] Phone **Lock** → locks (LockWorkStation, no PowerShell window).
- [ ] Phone **Display off** → screens off; **Display on** wakes them.
- [ ] Laptop (real hardware): Desktop page lists "Built-in display";
      slider sets brightness (WMI); brightness keys on the laptop move the
      phone's slider within ~3 s.
- [ ] External monitor with DDC/CI on: "Detect displays" lists it by model;
      slider changes its brightness. A monitor with DDC/CI off is skipped.
- [ ] Power profile widget: shows the current Windows 11 power mode
      (Settings → System → Power → Power mode) and switches it; changing it
      in Settings updates the phone within ~5 s. On a non-Balanced classic
      plan it switches plans instead (High performance must exist).
- [ ] Focus profile with a power profile: entering sets it, leaving puts the
      previous one back.
- [ ] Keep awake: `powercfg /requests` lists mirad under DISPLAY and SYSTEM
      while on, nothing after it's off.
- [ ] Sleep timer with "suspend" → the PC sleeps at the end.
- [ ] Do not disturb: not available on Windows (no public API) — the tile
      should say so, not fail silently.

## 5. Dev tools

- [ ] Dev → Services lists Windows services (name + display name, state).
      Status of a chosen one updates within ~5 s of `net stop/start` in an
      elevated terminal.
- [ ] Start/stop from the phone: without admin rights → a clear error
      mentioning administrator; with mirad run elevated → works; restart
      waits for the stop.
- [ ] Service logs sheet shows Service Control Manager events (start/stop)
      from the System log.
- [ ] Docker Desktop running: Dev → Docker finds `\\.\pipe\docker_engine`,
      lists containers, start/stop/restart work, logs show, and starting a
      container from the CLI updates the phone at once (event stream).
      Docker Desktop stopped → "Docker isn't answering"; started again →
      recovers.
- [ ] Tasks: a project with `package.json` scripts runs via `cmd /c`
      (npm/pnpm are .cmd files); output streams; Stop kills the whole tree
      (node child gone in Task Manager).

## 6. Claude Code

Claude Code on Windows runs hooks through Git Bash.

- [ ] Admin → Claude Code → install hooks/status line: `settings.json`
      gets `"C:/Program Files/Mira/mirad.exe" hook` (forward slashes) and the
      hook runs (an ask shows on the phone).
- [ ] "Open on PC" from the phone's card brings the terminal running
      Claude Code (Windows Terminal) to the front.
- [ ] "Both" mode in Windows Terminal: phone first (no typing into the
      terminal; the status line says so). In WezTerm for Windows: the
      phone's answer is typed into Claude Code's box.

## 7. Desktop widgets

- [ ] Admin → Desktop shows "Windows" with every ability on.
- [ ] App dock: the Alt+Tab windows (Store apps under their real names)
      with icons; focus, close, minimize work; minimized show as hidden.
- [ ] The list updates within ~0.5 s when a window opens, closes, retitles
      or gains focus.
- [ ] Snap left/right/quarters/maximize/center fit the work area exactly
      at 100 %, 125 % and 150 % scaling on each monitor (no gaps from the
      invisible borders). Capture a layout, re-apply it.
- [ ] Virtual desktops: make three (Win+Ctrl+D), rename one; the feed
      shows names and the active one; tap / next / previous switch.
- [ ] A layout slot sending another app's window to a desktop says to use
      Win+Tab (public API limit).
- [ ] Display setups: capture, change resolution/rotation/position,
      apply; disable and re-enable a second monitor.
- [ ] Screenshots: whole screen across mixed-DPI monitors (full area),
      focused window; Area opens Snipping Tool and the toast explains it
      goes to the clipboard.
- [ ] Clipboard: send emoji and non-Latin text from the phone, paste on the
      PC; history updates on each copy; KeePassXC / 1Password copies are
      left out.

## 8. Phone mic, PC audio, soundboard

- [ ] No virtual cable installed: Phone mic gives the VB-CABLE /
      Virtual-Audio-Driver error; Admin → Audio shows the setup help.
- [ ] With VB-CABLE: phone mic plays into "CABLE Input"; Sound Recorder on
      "CABLE Output" hears the phone; the Audio page names the cable and the
      mic to pick. Repeat with Virtual-Audio-Driver (does its speaker feed
      its mic?).
- [ ] PC audio → phone with the default output at 44.1 kHz and at 48 kHz.
- [ ] Soundboard: upload mp3, wav, m4a (lengths show without ffmpeg); a tap
      plays on the speakers and in "CABLE Output" mixed with the real mic;
      stop cuts at once; loop and trim work; a > 65 s clip streams;
      changing the default mic moves the forward.
- [ ] Clip hotkeys (e.g. ctrl+alt+1) play; a taken combo (win+e) shows a
      conflict; quitting mirad frees them.
- [ ] App routing: Spotify + Chrome listed; move Chrome to another output,
      restart Chrome, it stays; "default" moves it back (IAudioPolicyConfig,
      undocumented — note the Windows build if it fails).
- [ ] Ducking during a Discord call; sleep timer fade → pause → volumes
      back, and suspend when asked; emergency mute and exact restore.
- [ ] Meetings: a Teams/Zoom call with the mic active shows "Mic in use".

## VM results 2026-12-05

Headless Windows 11 Enterprise eval VM (build 26100, QEMU, no GPU, no
audio device, no camera, no phone; network profile Public). The phone
was `mira-sim` over loopback (`send`/`camera` commands drive ClientMsgs
and a looped H.264 file). PASS = checked live in the VM; N/T = not
testable here.

| Area | Check | Result |
|---|---|---|
| Tests | mira-daemon / platform / proto / link / vcam / sim / rust_lib_mira | PASS (after the fixes below; 5 daemon failures before) |
| 0 Build | `build-windows.ps1 -NoAdmin` → zip with mirad, mira_vcam.dll, scripts, README, LICENSE, SHA256SUMS | PASS (no adb in the VM, so none bundled; the admin panel can't be built in the VM: no node) |
| 0 Install | one UAC prompt, files in `%ProgramFiles%\Mira` | PASS |
| 0 Install | firewall: Private TCP 7701 rule | PASS |
| 0 Install | no firewall prompt on a Public network | **FAIL → fixed** (install.ps1 now adds a Public block rule; re-verified: no prompt) |
| 0 Install | CLSID InprocServer32 → mira_vcam.dll; Run key with headless conhost | PASS |
| 0 Install | tray icon, no console window; sign out/in restarts it, no window | PASS (Windows Terminal as default terminal: N/T) |
| 0 Install | tray: Open admin panel (opens the browser), Start at login toggles the Run key, Quit | PASS (quit also removes the camera device) |
| 0 Install | uninstall removes Run key, both firewall rules, camera registration, folder; `%APPDATA%\mira` stays | PASS |
| 1 Link | Wi-Fi pairing, USB/adb, adb console flashes | N/T (no phone, no adb) |
| 2 Camera | `vcam status` ready; dumpbin exports; `vcam register` refuses a DLL under the profile | PASS |
| 2 Camera | MediaOpen → "Mira Phone Camera" appears, Camera app opens it | PASS |
| 2 Camera | H.264 frames show in the Camera app | **FAIL → fixed** (picture stayed black: mirad asked for all access to the shared section, which only grants signed-in users read/write; now opens read/write, test pattern shows live) |
| 2 Camera | Teams/Zoom/OBS/Chrome, resolution changes | N/T |
| 3 Presence | Lock, unlock, display off/on, idle → phone states | PASS |
| 3 Presence | sleep/wake, Modern Standby | N/T |
| 4 Power | Windows power mode reported on This PC | PASS; brightness/DDC, fans, temps N/T (no hardware) |
| 5 Dev tools | Claude Code statusline hook while mirad is down | **FAIL → fixed** (each call waited ~2.5 s for a refused loopback connect; now checks the listener table first) |
| 5 Dev tools | AI-session log rotation detection | **FAIL → fixed** (no file identity on Windows; now volume serial + file index) |
| 5 Dev tools | `file://C:\…` update manifests | **FAIL → fixed** |
| 7 Desktop | window feed with icons, focus, snaps (exact at 100 %), virtual desktops (feed, tap, next/prev) | PASS (focus is refused while Start is open; desktop rename N/T) |
| 7 Desktop | app launched/closed rules | **FAIL → fixed** (process list was Linux-only) |
| 7 Notifications | toast from mirad (low phone battery) | PASS (shown as "Windows PowerShell": no AUMID); mirroring PC notifications is unsupported by design |
| 7 Hotkeys | global clip hotkey fires; a hotkey Windows owns (super+e) is reported as a conflict | PASS |
| 7 Media | now playing (GSMTC) | PASS in the desktop session; from ssh/a service it fails (0x80070424), now with a clear message |
| 8 Audio | volume, mixer, default device, mic, soundboard, ducking, meetings | N/T (no audio device; without a default output the audio state used to fail every 500 ms, now app sessions are just skipped: not re-verified) |
| System | DND tile | by design: Focus assist has no public API, so the phone gets no DND state |

