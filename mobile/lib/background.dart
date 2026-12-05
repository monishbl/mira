import 'dart:io';

import 'package:flutter_foreground_task/flutter_foreground_task.dart';

/// Android foreground service that keeps the process (and the Rust link
/// inside it) running while the screen is off. Android 14 otherwise
/// freezes backgrounded apps and the PC sees the phone vanish.
class Background {
  static bool _inited = false;

  static void _init() {
    if (_inited) return;
    _inited = true;
    FlutterForegroundTask.init(
      androidNotificationOptions: AndroidNotificationOptions(
        channelId: 'mira_link',
        channelName: 'PC connection',
        channelDescription: 'Keeps Mira connected to your PC while the screen is off',
        onlyAlertOnce: true,
      ),
      iosNotificationOptions: const IOSNotificationOptions(showNotification: false),
      foregroundTaskOptions: ForegroundTaskOptions(
        eventAction: ForegroundTaskEventAction.nothing(),
        // No locks held for the service's whole life (a CPU wake lock all
        // the time was ~1.5 % background CPU). The service keeps the
        // process alive and unfrozen; Locks.kt holds the CPU and Wi-Fi only
        // while something needs them (streaming, an AI ask, Wi-Fi carrying
        // the link). See DeckState.wantedLocks.
        allowWakeLock: false,
        allowWifiLock: false,
        stopWithTask: true,
      ),
    );
  }

  static Future<void> start(String text) async {
    if (!Platform.isAndroid) return;
    _init();
    // The notification permission is asked in the setup (and Settings →
    // Permissions), not here: no system prompt over the setup. Without it
    // the service still runs; its notice just doesn't show.
    if (await FlutterForegroundTask.isRunningService) {
      await FlutterForegroundTask.updateService(notificationTitle: 'Mira', notificationText: text);
      return;
    }
    await FlutterForegroundTask.startService(
      serviceId: 7701,
      serviceTypes: [ForegroundServiceTypes.connectedDevice],
      notificationTitle: 'Mira',
      notificationText: text,
      callback: startCallback,
    );
  }

  static Future<void> update(String text) async {
    if (!Platform.isAndroid || !_inited) return;
    if (await FlutterForegroundTask.isRunningService) {
      await FlutterForegroundTask.updateService(notificationTitle: 'Mira', notificationText: text);
    }
  }

  static Future<void> stop() async {
    if (!Platform.isAndroid) return;
    if (await FlutterForegroundTask.isRunningService) await FlutterForegroundTask.stopService();
  }
}

/// The service needs an entry point; the link itself runs in Rust, so the
/// handler has nothing to do.
@pragma('vm:entry-point')
void startCallback() => FlutterForegroundTask.setTaskHandler(_Idle());

class _Idle extends TaskHandler {
  @override
  Future<void> onStart(DateTime timestamp, TaskStarter starter) async {}
  @override
  void onRepeatEvent(DateTime timestamp) {}
  @override
  Future<void> onDestroy(DateTime timestamp, bool isTimeout) async {}
}
