# Releasing

1. Bump `version` in `Cargo.toml`, run `cargo update --workspace --offline`
   (it puts the version in `Cargo.lock`; builds use `--locked` and stop without
   it) and commit both.
2. `scripts/build-release.sh` (or `scripts/install-local.sh`, which also
   installs it here) builds `dist/`: `mirad`, Android APKs per ABI
   (`arm64-v8a` for almost every modern phone) and `SHA256SUMS`.
3. Build the Windows installers from the same commit into `dist/windows/`
   (below).
4. `scripts/release-github.sh [windows-dir] [notes]` checks everything, makes
   the Linux packages, signs `latest.json`, tags, pushes `main` and publishes.

Before it writes or pushes anything, step 4 stops if: there are uncommitted
changes; the version's tag is on another commit (here or on GitHub); `main` on
GitHub has commits you don't; `dist/` was built from another commit
(`dist/BUILD_COMMIT`); `mirad` needs a glibc newer than 2.36; an APK is another
version or isn't signed with the release key; `scripts/check.sh` fails. Tags
are never moved: to fix a release, bump the version. The Windows files are
only checked by the version in their names.

`scripts/check.sh` runs the same checks as GitHub Actions
(`.github/workflows/ci.yml`): clippy and tests, the admin panel, Flutter, and
the scripts and packaging files.

## Linux

`mirad` is built in a Debian 12 container (`packaging/linux/build.Containerfile`,
podman or docker), so it runs on glibc 2.36 and newer: Debian 12, Ubuntu 24.04,
Fedora 37, Arch. A build made on a newer distro needs that distro's glibc.
`scripts/check-glibc.sh <binary>` prints what a binary needs and fails above
2.36. crates and the target folder are kept in the volumes
`mira-cargo-registry` and `mira-target-deb12`; `podman volume rm` them to start
clean. `--host` skips the container (such a build can't be released), `--mirad`
builds only the daemon.

2.36 is also the lowest possible for now: `crates/mira-daemon/build.rs` packs
the binary's relocations (DT_RELR), which older glibcs can't load. Ubuntu 22.04
(2.35) would need that switched off for the release build.

`scripts/package-linux.sh` makes the rest from `dist/mirad`, in `dist/linux/`
(`release-github.sh` runs it):

| File | What |
|---|---|
| `mira-linux-files.tar.gz` | udev rules, systemd unit, menu entry, icon, v4l2loopback files. `install.sh` and the AUR package download it. |
| `mira_<ver>-1_amd64.deb`, `mira-<ver>-1.x86_64.rpm` | from `packaging/linux/nfpm.yaml`, with [nfpm](https://nfpm.goreleaser.com) (`$NFPM`, on PATH, or its container) |
| `aur/` | `PKGBUILD`, `.SRCINFO` and `mirad-bin.install` for the AUR, from `packaging/aur/` with this version's checksums |

The AUR package downloads from the GitHub release, so push `dist/linux/aur/` to
`ssh://aur@aur.archlinux.org/mirad-bin.git` after publishing.

Packages install `/usr/bin/mirad`, a user unit (the same as `mirad autostart
on` writes; `check.sh` compares them), both udev rules and the menu entry. They
don't start anything: the unit is per user. v4l2loopback and ffmpeg are
optional dependencies, and the v4l2loopback files are only examples in
`/usr/share/doc/mira`, since loading a module that isn't installed is an error
at every boot and its options would also change OBS's camera. A packaged mirad
doesn't update itself.

`install.sh` is published with each release, for people without a package:

```sh
curl -fsSL https://github.com/monishbl/mira/releases/latest/download/install.sh | sh
```

It installs to `~/.local`, checks the downloads against SHA256SUMS, asks before
starting Mira at login and before running the udev commands as root (without a
terminal it only prints them), can be run again to update, and `--uninstall`
removes everything but the settings. The URL works from the first release made
with `release-github.sh` after 1.27.1; add it to the website then.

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

Without that file a release build stops. To try one signed with the debug key
on your own phone: `ORG_GRADLE_PROJECT_miraDebugSigning=true flutter build apk
--release`. `release-github.sh` compares the APKs' certificate with the release
key's and refuses anything else.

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
for f in Mira-Setup-<ver>-x64.exe Mira-<ver>-x64.msi mira-windows-<ver>-x64.zip SHA256SUMS-windows.txt; do
  scp -i ~/VMs/mira-win11/id_ed25519 -P 2222 -o UserKnownHostsFile=$HOME/VMs/mira-win11/known_hosts \
    "mira@127.0.0.1:C:/src/mira/dist/$f" dist/windows/
done
```

Both installers: per-machine to `%ProgramFiles%\Mira` (admin, one UAC
prompt), register the camera source in HKLM, add the firewall rules (TCP
7701 allowed on Private, mirad blocked on Public), Start menu entries (Mira,
Mira admin panel, Uninstall), an Apps & features entry with the Mira icon
(`packaging\windows\mira.ico`, made from `assets/brand/mira-mark.svg`, the tray's mark),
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
