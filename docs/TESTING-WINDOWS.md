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
      shows TCP 7701; the rule's profile is Private only.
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

## 2. Sleep with the PC (presence)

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

## 3. Power, brightness, system actions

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

## 4. Dev tools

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

## 5. Claude Code

Claude Code on Windows runs hooks through Git Bash.

- [ ] Admin → Claude Code → install hooks/status line: `settings.json`
      gets `"C:/Program Files/Mira/mirad.exe" hook` (forward slashes) and the
      hook runs (an ask shows on the phone).
- [ ] "Open on PC" from the phone's card brings the terminal running
      Claude Code (Windows Terminal) to the front.
- [ ] "Both" mode in Windows Terminal: phone first (no typing into the
      terminal; the status line says so). In WezTerm for Windows: the
      phone's answer is typed into Claude Code's box.
