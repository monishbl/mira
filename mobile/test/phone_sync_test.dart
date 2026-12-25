// Phone notifications to the PC and the PC's clipboard here
// (phone_sync.dart), with the native side faked: nothing goes before the
// PC says it takes them, switching off clears the PC's list, the PC's
// dismiss and clipboard follow the user's switches.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/phone_sync.dart';

class FakeBackend extends PhoneSyncBackend {
  Map<String, Object?> state = {'enabled': false, 'access': true, 'newApps': true, 'dismiss': false, 'clipboard': true, 'apps': []};
  List<Map> showing = [];
  final dismissed = <String>[];
  final pressed = <List<Object?>>[];
  final clips = <String>[];
  void Function(String, Object?)? native;

  @override
  Future<Map> status() async => state;
  @override
  Future<Map> set(Map<String, Object?> args) async {
    for (final e in args.entries) {
      if (e.key != 'app' && e.key != 'on') state[e.key] = e.value;
    }
    return state;
  }

  @override
  Future<void> openAccess() async {}
  @override
  Future<List<Map>> active() async => showing;
  @override
  Future<void> dismiss(String key) async => dismissed.add(key);
  @override
  Future<bool> action(String key, int index, String title, String? text) async {
    pressed.add([key, index, title, text]);
    return true;
  }

  @override
  Future<bool> setClipboard(String text) async {
    clips.add(text);
    return true;
  }

  @override
  void onEvent(void Function(String, Object?) f) => native = f;
}

Map<String, Object?> call(String key) => {
  'key': key,
  'package': 'com.android.dialer',
  'app': 'Phone',
  'title': 'Incoming call',
  'text': 'Alex',
  'time': 1765000000000,
  'category': 'call',
  'clearable': false,
  'actions': [
    {'index': 100, 'title': 'Answer', 'input': false},
    {'index': 101, 'title': 'Decline', 'input': false},
  ],
};

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('forwards only to a PC that takes them, and only while on', () async {
    final b = FakeBackend();
    final sent = <Map<String, Object?>>[];
    final p = PhoneSync(backend: b, send: sent.add);
    await p.init();
    b.showing = [call('k1')];

    // Off: nothing, even when the PC asks.
    p.onCaps({'notifications': true});
    await pumpEventQueue();
    expect(sent.single, {'PhoneNotif': {'Active': []}}, reason: 'off: the PC gets an empty list');
    sent.clear();
    b.native!('posted', call('k2'));
    expect(sent, isEmpty);

    // On: the current list goes, then each new one.
    await p.setEnabled(true);
    await pumpEventQueue();
    expect((sent.single['PhoneNotif'] as Map)['Active'], [call('k1')]);
    sent.clear();
    b.native!('posted', call('k2'));
    b.native!('removed', 'k2');
    expect(sent, [
      {'PhoneNotif': {'Posted': call('k2')}},
      {'PhoneNotif': {'Removed': {'key': 'k2'}}},
    ]);

    // A new session: nothing until the PC says it again.
    sent.clear();
    p.onReset();
    b.native!('posted', call('k3'));
    expect(sent, isEmpty);
    // An older PC never says it.
    p.onCaps({'notifications': false});
    await pumpEventQueue();
    b.native!('posted', call('k3'));
    expect(sent, isEmpty);

    // Switched off with the PC listening: its list is cleared.
    p.onCaps({'notifications': true});
    await pumpEventQueue();
    sent.clear();
    await p.setEnabled(false);
    await pumpEventQueue();
    expect(sent.single, {'PhoneNotif': {'Active': []}});
  });

  test('dismiss and clipboard follow the switches', () async {
    final b = FakeBackend();
    final p = PhoneSync(backend: b, send: (_) {});
    await p.init();
    p.onDismiss('0|a|1|null|2');
    expect(b.dismissed, isEmpty, reason: 'off by default');
    await p.setDismiss(true);
    p.onDismiss('0|a|1|null|2');
    expect(b.dismissed, ['0|a|1|null|2']);
    p.onClipboard('from the PC');
    expect(b.clips, ['from the PC']);
    await p.setClipboard(false);
    p.onClipboard('again');
    expect(b.clips, ['from the PC']);
  });

  test("the PC's button presses reach the native side only while on", () async {
    final b = FakeBackend();
    final sent = <Map<String, Object?>>[];
    final p = PhoneSync(backend: b, send: sent.add);
    await p.init();
    p.onAction({'key': 'k1', 'index': 100, 'title': 'Answer', 'text': null});
    expect(b.pressed, isEmpty, reason: 'off');
    await p.setEnabled(true);
    p.onAction({'key': 'k1', 'index': 100, 'title': 'Answer', 'text': null});
    p.onAction({'key': 'k2', 'index': 2, 'title': 'Reply', 'text': 'on my way'});
    p.onAction({'key': '', 'index': 0, 'title': 'x'});
    p.onAction({'key': 'k3', 'index': '0', 'title': 'x'});
    await pumpEventQueue();
    expect(b.pressed, [
      ['k1', 100, 'Answer', null],
      ['k2', 2, 'Reply', 'on my way'],
    ]);
    // Buttons go to the PC as mira_proto::PhoneNotifAction (bad ones dropped).
    p.onCaps({'notifications': true});
    await pumpEventQueue();
    sent.clear();
    b.native!('posted', {...call('k4'), 'actions': [{'index': 0, 'title': 'Reply', 'input': true}, {'title': 'no index'}]});
    final posted = (sent.single['PhoneNotif'] as Map)['Posted'] as Map;
    expect(posted['actions'], [
      {'index': 0, 'title': 'Reply', 'input': true},
    ]);
  });

  test('no native side: stays off quietly', () async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/continuity'), null);
    final p = PhoneSync(send: (_) => fail('nothing to send'));
    await p.init();
    expect(p.on, isFalse);
  });
}
