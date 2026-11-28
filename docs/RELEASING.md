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
From Linux we only type-check it:
`~/.cargo/bin/cargo clippy --target x86_64-pc-windows-msvc -p mira-daemon --no-default-features` (plugins need MSVC to cross-check; they build normally on Windows).
