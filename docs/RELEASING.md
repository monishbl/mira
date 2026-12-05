# Releasing

`scripts/build-release.sh` builds `dist/`: `mirad`, Android APKs per ABI
(`arm64-v8a` for almost every modern phone) and `SHA256SUMS`.

## Android signing

Release APKs are signed with a key that must stay the same forever (Android
refuses updates signed with a different key).

- Keystore: `~/.config/mira-signing/mira-release.jks` (outside the repo)
- `mobile/android/key.properties` (git-ignored) points at it:

  ```
  storePassword=…
  keyPassword=…
  keyAlias=mira
  storeFile=/home/<you>/.config/mira-signing/mira-release.jks
  ```

**Back up `~/.config/mira-signing/`** somewhere safe (password manager,
encrypted drive). Losing it means users must uninstall to update.

Switching a phone from a debug build to a release build needs an uninstall
first (different signature); the app re-learns the PC over USB.

Phones update from the PC without adb: "Update phones" in the admin panel
downloads the release APK, offers it to every connected phone, and each
phone installs it after the user confirms (adb installs it silently too
when a phone has USB debugging on).

## Windows

`mirad.exe` is built on Windows (`cargo build --release -p mira-daemon`).
The downloads are made on Windows (the test VM, `~/VMs/mira-win11`, is
fine) with one command:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1 [-NoAdmin] [-NoBuild] [-Adb <dir>]
```

It runs `build-windows.ps1` (release build of mirad + mira_vcam.dll, staged
in `dist\mira-windows-<ver>-x64\`) and then writes, version from
`Cargo.toml`:

| File | What |
|---|---|
| `dist\Mira-Setup-<ver>-x64.exe` | Inno Setup 6 wizard (`packaging\windows\mira.iss`). The one to hand to people. |
| `dist\Mira-<ver>-x64.msi` | WiX v5 (`packaging\windows\mira.wxs`), for msiexec / Intune / GPO. |
| `dist\mira-windows-<ver>-x64.zip` | folder with `install.ps1` / `uninstall.ps1` (no installer framework). |
| `dist\SHA256SUMS-windows.txt` | sha256 of the three. |

Tools needed besides the Rust/VS/pnpm toolchain: Inno Setup 6 (ISCC.exe,
jrsoftware.org or github.com/jrsoftware/issrc releases) and the WiX v5 CLI
(`wix-cli-x64.msi` from github.com/wixtoolset/wix v5.0.2, or `dotnet tool
install -g wix --version 5.*`) plus
`wix extension add -g WixToolset.{Firewall,Util,UI}.wixext/5.0.2`. In the VM
they are installed, and `C:\src\platform-tools` holds Google's
platform-tools (dl.google.com/android/repository/platform-tools-latest-windows.zip)
for the bundled adb. `sync-build.sh` deletes untracked files in
`C:\src\mira`, `dist\` included: copy the artifacts out before syncing
again. Build from the host with:

```sh
cp -r ~/Projects/Personal/mira/admin/build <checkout>/admin/build   # mirad embeds it
MIRA_REPO=<checkout> ~/VMs/mira-win11/sync-build.sh --sync-only
~/VMs/mira-win11/vssh 'cd C:\src\mira; powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1 -NoAdmin -Adb C:\src\platform-tools'
scp -i ~/VMs/mira-win11/id_ed25519 -P 2222 -o UserKnownHostsFile=$HOME/VMs/mira-win11/known_hosts \
    'mira@127.0.0.1:C:/src/mira/dist/{Mira-Setup-*,Mira-*.msi,mira-windows-*-x64.zip,SHA256SUMS-windows.txt}' dist/windows/
```

Both installers: per-machine to `%ProgramFiles%\Mira` (admin, one UAC
prompt), register the camera source in HKLM, add the firewall rules (TCP
7701 allowed on Private, mirad blocked on Public), Start menu entries (Mira,
Mira admin panel, Uninstall), an Apps & features entry with the Mira icon
(`packaging\windows\mira.ico`, made from `mira-icon.svg`, the tray's mark),
upgrade in place (stop mirad, replace, relaunch), and uninstall removes all
of that but keeps `%APPDATA%\mira`. Never change the Inno `AppId` or the MSI
`UpgradeCode`: upgrades find the old copy by them. Install only one of the
two on a PC (same folder); each refuses while the other is installed.

Differences:

- **Start at sign-in** — Setup.exe: a "Start Mira when I sign in" task
  (checked) that runs `mirad autostart on` as the user who started Setup
  (Inno `runasoriginaluser`), i.e. the same HKCU Run value the tray toggles.
  MSI: `AUTOSTART=1` (default; `AUTOSTART=0` to skip) runs the same command
  from a deferred custom action that impersonates the installing user; no
  checkbox in the MSI UI. Upgrades keep the user's choice. When an MSI is
  pushed as SYSTEM (Intune/SCCM) use `AUTOSTART=0`: SYSTEM has no useful
  HKCU, and an HKLM Run value (every user) was rejected because the tray
  couldn't turn it off without admin rights. Uninstall clears the Run value
  for the user who uninstalls only.
- **Delete settings** — Setup.exe's uninstaller shows a checkbox (off), or
  `unins000.exe /VERYSILENT /PURGESETTINGS`. MSI: `msiexec /x <msi>
  PURGESETTINGS=1`.
- **Camera DLL in use** — Setup.exe renames a DLL the Frame Server still
  holds and replaces it; the MSI lets Windows Installer replace it at the
  next restart (it may ask for one).

Silent use: `Mira-Setup-<ver>-x64.exe /VERYSILENT /SUPPRESSMSGBOXES
[/TASKS="!autostart"]` (a silent upgrade restarts Mira if it was running);
`msiexec /i Mira-<ver>-x64.msi /qn [AUTOSTART=0]`.

Nothing is code-signed. Downloads get SmartScreen's "Windows protected your
PC" (More info → Run anyway) until they're signed (Authenticode, ideally an
EV or Azure Trusted Signing cert; sign mirad.exe, mira_vcam.dll and both
installers).

From Linux we only type-check it:
`~/.cargo/bin/cargo clippy --target x86_64-pc-windows-msvc -p mira-daemon --no-default-features` (plugins need MSVC to cross-check; they build normally on Windows).
