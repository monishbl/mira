// Settings → Screen & power → Sleep with the PC → Turn the screen off
// after: which screen timeout Mira asks the phone for while dark, and that
// lit always asks for the user's own back.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/screen_timeout.dart';
import 'package:mira/src/rust/api/client.dart' as link;

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  group('darkTimeout', () {
    test('shorter than the user’s: that one', () {
      expect(darkTimeout(chosenMs: 60000, userMs: 600000, canWrite: true), 60000);
      expect(darkTimeout(chosenMs: 300000, userMs: 1800000, canWrite: true), 300000);
    });

    test('the user’s is as short or shorter: left alone (never lengthened)', () {
      expect(darkTimeout(chosenMs: 300000, userMs: 300000, canWrite: true), isNull);
      expect(darkTimeout(chosenMs: 300000, userMs: 30000, canWrite: true), isNull);
    });

    test('“never” (stored as a negative or huge number) counts as longer', () {
      expect(darkTimeout(chosenMs: 60000, userMs: -1, canWrite: true), 60000);
      expect(darkTimeout(chosenMs: 60000, userMs: 0x7fffffff, canWrite: true), 60000);
    });

    test('Android’s own chosen, no permission, or unknown: left alone', () {
      expect(darkTimeout(chosenMs: androidTimeout, userMs: 600000, canWrite: true), isNull);
      expect(darkTimeout(chosenMs: 60000, userMs: 600000, canWrite: false), isNull);
      expect(darkTimeout(chosenMs: 60000, userMs: null, canWrite: true), isNull);
    });

    test('a saved choice that isn’t offered falls back to 5 min', () {
      expect(screenOffChoice(null), defaultScreenOff);
      expect(screenOffChoice(45000), defaultScreenOff);
      expect(screenOffChoice(60000), 60000);
      expect(screenOffChoice(androidTimeout), androidTimeout);
      expect(defaultScreenOff, 5 * 60 * 1000);
    });

    test('the “allow Modify system settings” hint only when it matters', () {
      expect(needsWriteSettings(sleepWithPc: true, chosenMs: 60000, canWrite: false), isTrue);
      expect(needsWriteSettings(sleepWithPc: true, chosenMs: 60000, canWrite: true), isFalse);
      expect(needsWriteSettings(sleepWithPc: false, chosenMs: 60000, canWrite: false), isFalse);
      expect(needsWriteSettings(sleepWithPc: true, chosenMs: androidTimeout, canWrite: false), isFalse);
    });
  });

  group('DeckState → phone', () {
    late List<MethodCall> calls;
    var user = 600000;
    var canWrite = true;
    setUp(() {
      calls = [];
      user = 600000;
      canWrite = true;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (c) async {
        calls.add(c);
        if (c.method == 'screenTimeout') return {'user': user, 'canWrite': canWrite};
        return null;
      });
    });
    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
    });

    final t0 = DateTime(2026, 12, 5, 22);
    DeckState deck() => DeckState()
      ..pressSink = (_) {}
      ..sleepToPhone = true
      ..sleepClock = () => t0;
    List<Map> sleeps() => [for (final c in calls) if (c.method == 'pcSleep') Map.of(c.arguments as Map)];
    link.LinkEvent usb() => link.LinkEvent.status(active: 'usb', usb: true, lan: false, host: 'pc', tether: false, lanVia: '');

    test('dark: the chosen timeout; lit: back (the phone restores the user’s)', () async {
      final s = deck();
      await s.setScreenOffAfter(60000);
      s.applyEvent(usb());
      s.applyMessage({'Presence': {'state': 'Locked'}});
      await s.sleepSent;
      expect(sleeps(), [
        {'on': true, 'timeoutMs': 60000, 'wake': false},
      ]);
      s.applyMessage({'Presence': {'state': 'Active'}});
      await s.sleepSent;
      expect(sleeps().last, {'on': false, 'timeoutMs': 0, 'wake': true});
    });

    test('no permission or “Android’s own”: dark without touching the timeout', () async {
      canWrite = false;
      final s = deck();
      s.applyEvent(usb());
      s.applyMessage({'Presence': {'state': 'Idle'}});
      await s.sleepSent;
      expect(sleeps().single['timeoutMs'], 0);
      calls.clear();
      canWrite = true;
      await s.setScreenOffAfter(androidTimeout);
      await s.sleepSent;
      expect(sleeps().single, {'on': true, 'timeoutMs': 0, 'wake': false}, reason: 'changed while dark: applied at once');
      expect(calls.where((c) => c.method == 'screenTimeout'), isEmpty, reason: 'no need to ask');
    });

    test('changing the choice while dark applies it; the setting off lights (and restores)', () async {
      final s = deck();
      s.applyEvent(usb());
      s.applyMessage({'Presence': {'state': 'Locked'}});
      await s.sleepSent;
      expect(sleeps().last['timeoutMs'], defaultScreenOff);
      await s.setScreenOffAfter(30000);
      await s.sleepSent;
      expect(sleeps().last, {'on': true, 'timeoutMs': 30000, 'wake': false});
      await s.setSleepWithPc(false);
      await s.sleepSent;
      expect(sleeps().last['on'], isFalse);
    });

    test('a lit right after a dark keeps its order', () async {
      final s = deck();
      s.applyEvent(usb());
      s.applyMessage({'Presence': {'state': 'Locked'}});
      s.applyMessage({'Presence': {'state': 'Active'}}); // before the timeout answer
      await s.sleepSent;
      expect([for (final m in sleeps()) m['on']], [true, false]);
    });
  });
}
