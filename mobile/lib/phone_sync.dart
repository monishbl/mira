// Continuity with the PC: the phone's notifications on the PC (calls and
// texts arrive as notifications too), dismissing them from the PC, and the
// PC's clipboard on the phone.
//
// Opt-in twice: Android's "Notification access" for Mira, and Mira's own
// switch (Settings → Continuity); apps can be switched off one by one.
// The native side (PhoneNotifications.kt) filters (Mira's own, ongoing
// ones but calls, silent ones, group summaries, apps switched off) and
// rate-limits; this forwards what it hands over, and only to a PC that
// said it takes them (`Continuity` after its Welcome). Nothing is kept.

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// An app seen posting notifications, and whether the PC gets them.
class SyncApp {
  const SyncApp(this.package, this.name, this.on);
  final String package, name;
  final bool on;
}

/// Channel "mira/continuity" (PhoneNotifications.kt).
class PhoneSyncBackend {
  static const _ch = MethodChannel('mira/continuity');

  Future<Map> status() async => (await _ch.invokeMethod<Map>('status')) ?? const {};
  Future<Map> set(Map<String, Object?> args) async => (await _ch.invokeMethod<Map>('set', args)) ?? const {};
  Future<void> openAccess() => _ch.invokeMethod('openAccess');
  Future<List<Map>> active() async => ((await _ch.invokeMethod<List>('active')) ?? const []).cast<Map>();
  Future<void> dismiss(String key) => _ch.invokeMethod('dismiss', {'key': key});
  Future<bool> action(String key, int index, String title, String? text) async =>
      await _ch.invokeMethod<bool>('action', {'key': key, 'index': index, 'title': title, 'text': text}) ?? false;
  Future<bool> setClipboard(String text) async => await _ch.invokeMethod<bool>('setClipboard', {'text': text}) ?? false;

  /// posted {…} / removed key, from the listener service.
  void onEvent(void Function(String method, Object? arg) f) => _ch.setMethodCallHandler((call) async {
    f(call.method, call.arguments);
    return null;
  });
}

class PhoneSync extends ChangeNotifier {
  PhoneSync({PhoneSyncBackend? backend, required this.send}) : _b = backend;
  PhoneSyncBackend? _b;
  PhoneSyncBackend get backend => _b ??= PhoneSyncBackend();

  /// Sends a `ClientMsg` (as JSON) to the PC.
  final void Function(Map<String, Object?> msg) send;

  /// Mira's switch: notifications go to the PC.
  bool enabled = false;

  /// Android lets Mira read notifications.
  bool access = false;

  /// Apps not seen before are forwarded.
  bool newApps = true;

  /// "Dismissed on the PC" clears it on the phone too.
  bool dismiss = false;

  /// The PC's clipboard may be put on the phone's.
  bool clipboard = true;

  List<SyncApp> apps = const [];

  /// The PC (this session) takes phone notifications.
  bool pcTakes = false;

  /// Both switches on: notifications flow.
  bool get on => enabled && access;

  bool _started = false;

  Future<void> init() async {
    if (_started) return;
    _started = true;
    try {
      backend.onEvent(_native);
      await refresh();
    } catch (_) {
      // No native side (tests, desktop preview).
    }
  }

  /// Reads the switches again (after a trip to Android's settings).
  Future<void> refresh() async {
    final wasOn = on;
    try {
      _apply(await backend.status());
    } catch (_) {
      return;
    }
    if (on != wasOn) unawaited(_sendActive());
  }

  void _apply(Map m) {
    enabled = m['enabled'] == true;
    access = m['access'] == true;
    newApps = m['newApps'] != false;
    dismiss = m['dismiss'] == true;
    clipboard = m['clipboard'] != false;
    apps = [
      for (final a in (m['apps'] as List?) ?? const [])
        SyncApp('${(a as Map)['package']}', '${a['name']}', a['on'] != false),
    ];
    notifyListeners();
  }

  /// Turns notifications to the PC on or off. On without Android's access:
  /// its settings page opens (come back and it's on).
  Future<void> setEnabled(bool v) async {
    await _set({'enabled': v});
    if (v && !access) await backend.openAccess().catchError((_) {});
  }

  Future<void> openAccess() => backend.openAccess().catchError((_) {});
  Future<void> setNewApps(bool v) => _set({'newApps': v});
  Future<void> setDismiss(bool v) => _set({'dismiss': v});
  Future<void> setClipboard(bool v) => _set({'clipboard': v});
  Future<void> setApp(String package, bool v) => _set({'app': package, 'on': v});

  Future<void> _set(Map<String, Object?> args) async {
    try {
      _apply(await backend.set(args));
    } catch (_) {
      return;
    }
    // What the PC shows follows at once (an app off: its notifications go).
    unawaited(_sendActive());
  }

  /// The PC said what it takes (once per session, after its Welcome).
  void onCaps(Map body) {
    pcTakes = body['notifications'] == true;
    if (pcTakes) unawaited(_sendActive());
  }

  /// A new session: wait for the PC to say again.
  void onReset() => pcTakes = false;

  /// The PC's user dismissed one (the native side cancels it only if
  /// "dismiss" is on).
  void onDismiss(String key) {
    if (dismiss && key.isNotEmpty) unawaited(backend.dismiss(key).catchError((_) {}));
  }

  /// The PC's user pressed one of a notification's buttons (Answer,
  /// Decline, Reply…). The native side fires it only if that notification
  /// is still showing, forwarded, with that button at that index.
  void onAction(Map body) {
    final key = '${body['key'] ?? ''}';
    final index = body['index'];
    if (!on || key.isEmpty || index is! int) return;
    final text = body['text'];
    unawaited(backend.action(key, index, '${body['title'] ?? ''}', text is String ? text : null).catchError((_) => false));
  }

  /// Text copied on the PC.
  void onClipboard(String text) {
    if (clipboard && text.isNotEmpty) unawaited(backend.setClipboard(text).catchError((_) => false));
  }

  void _native(String method, Object? arg) {
    // Events only come with Android's access granted (it binds the
    // listener); Mira's switch is checked natively as well.
    if (!pcTakes || !enabled) return;
    switch (method) {
      case 'posted' when arg is Map:
        send({'PhoneNotif': {'Posted': _wire(arg)}});
      case 'removed' when arg is String:
        send({'PhoneNotif': {'Removed': {'key': arg}}});
    }
  }

  /// Everything showing now (nothing when off: the PC clears its list).
  Future<void> _sendActive() async {
    if (!pcTakes) return;
    List<Map> list = const [];
    if (on) {
      try {
        list = await backend.active();
      } catch (_) {}
    }
    send({'PhoneNotif': {'Active': [for (final m in list) _wire(m)]}});
  }

  /// A `mira_proto::PhoneNotification` as JSON.
  static Map<String, Object?> _wire(Map m) => {
    'key': '${m['key'] ?? ''}',
    'package': '${m['package'] ?? ''}',
    'app': '${m['app'] ?? ''}',
    'title': '${m['title'] ?? ''}',
    'text': '${m['text'] ?? ''}',
    'time': (m['time'] as num?)?.toInt() ?? 0,
    'category': '${m['category'] ?? ''}',
    'clearable': m['clearable'] == true,
    'actions': [
      for (final a in (m['actions'] as List?) ?? const [])
        if (a is Map && a['index'] is int)
          {'index': a['index'] as int, 'title': '${a['title'] ?? ''}', 'input': a['input'] == true},
    ],
  };
}
