# Mira phone app

Flutter app (Android, iOS, tablets). The link logic (session, USB↔Wi-Fi
failover, resume) is the same Rust code as the daemon (`crates/mira-link`),
called through flutter_rust_bridge (`rust/src/api/client.rs`).

## Build & run (Android)

```sh
# one-time: Flutter, Android SDK + NDK 28.2, rustup targets, codegen (see docs)
flutter_rust_bridge_codegen generate   # after changing rust/src/api
flutter run                            # phone connected with USB debugging
flutter build apk --release
```

## How it connects

1. Dials `ws://127.0.0.1:7701/link`. Over USB this reaches the PC because
   `mirad` sets up `adb reverse tcp:7701 tcp:7701` automatically.
2. The daemon's `Welcome` lists its Wi-Fi URLs (when started with `--lan`);
   the app saves them. From then on both paths stay connected, and
   unplugging USB moves traffic to Wi-Fi without reconnecting.
3. Without USB, it tries the saved Wi-Fi URLs (or one added in Settings).

iOS: the code is iOS-ready; building needs macOS + Xcode.
