// Settings → Display → Sleep with the PC: when the screen goes dark, when
// it comes back on by itself, and the grace for a link that's gone.
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/ask_layer.dart' show askHost;
import 'package:mira/deck_state.dart';
import 'package:mira/pc_dark.dart';
import 'package:mira/pc_sleep.dart';
import 'package:mira/src/rust/api/client.dart' as link;

void main() {
  final t0 = DateTime(2026, 12, 4, 22);
  DateTime at(int s) => t0.add(Duration(seconds: s));

  group('PcSleep', () {
    test('the PC away: dark at once; back: lit', () {
      final p = PcSleep()..link(true, t0);
      expect(p.dark(t0), isFalse);
      for (final s in ['Locked', 'DisplayOff', 'Sleeping', 'Idle']) {
        p.presence(s);
        expect(p.dark(t0), isTrue, reason: s);
        expect(p.reason(t0), s);
      }
      p.presence('Active');
      expect(p.dark(t0), isFalse);
      expect(p.reason(t0), isNull);
    });

    test('no PC: dark only after the grace (a USB↔Wi-Fi hop is shorter)', () {
      final p = PcSleep()..link(true, t0);
      p.link(false, at(0));
      expect(p.dark(at(19)), isFalse);
      expect(p.nextCheck(at(19)), at(20));
      expect(p.dark(at(20)), isTrue);
      expect(p.reason(at(20)), 'offline');
      expect(p.nextCheck(at(20)), isNull, reason: 'nothing left to wait for');
      // Back within the grace: never went dark.
      final q = PcSleep()..link(true, t0);
      q.link(false, at(0));
      q.link(true, at(8));
      expect(q.dark(at(30)), isFalse);
      // A second drop starts the grace again (not from the first one).
      q.link(false, at(40));
      expect(q.dark(at(55)), isFalse);
      expect(q.dark(at(60)), isTrue);
    });

    test('no PC since the app started (setting it up): not a reason', () {
      final p = PcSleep()..link(false, t0);
      expect(p.dark(at(600)), isFalse);
      p.link(true, at(601));
      p.link(false, at(602));
      expect(p.dark(at(622)), isTrue);
    });

    test('locked and then gone: stays dark through the grace', () {
      final p = PcSleep()..link(true, t0);
      p.presence('Locked');
      expect(p.dark(t0), isTrue);
      p.link(false, at(1)); // the PC suspends without saying so
      expect(p.dark(at(5)), isTrue, reason: 'the last word stands');
      expect(p.reason(at(25)), 'offline');
    });

    test('woken by hand: stays lit until the PC is back, then sleeps again', () {
      final p = PcSleep()..link(true, t0);
      p.presence('Idle');
      expect(p.dark(t0), isTrue);
      p.wakeByHand();
      expect(p.dark(t0), isFalse);
      p.presence('Locked'); // still away: no reason to blank it again
      expect(p.dark(t0), isFalse);
      p.presence('Active');
      expect(p.dark(t0), isFalse);
      p.presence('Idle'); // away again: dark again
      expect(p.dark(t0), isTrue);
    });

    test('setting off: never dark', () {
      final p = PcSleep()
        ..enabled = false
        ..link(true, t0)
        ..presence('Locked');
      expect(p.dark(t0), isFalse);
    });

    test('an older PC (Welcome with no Presence first) counts as active', () {
      final p = PcSleep()..link(true, t0);
      p.presence('Locked');
      p.welcomed(); // presence came first in this session: kept
      expect(p.pcState, 'Locked');
      p.newSession();
      p.welcomed(); // a new session with no presence before the Welcome
      expect(p.pcState, 'Active');
    });
  });

  group('DeckState', () {
    late List<MethodCall> calls;
    setUp(() {
      calls = [];
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('mira/native'),
        (c) async {
          calls.add(c);
          return null;
        },
      );
    });
    tearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
      askHost.value = null;
    });

    link.LinkEvent status(String? active) => link.LinkEvent.status(active: active, usb: active == 'usb', lan: active == 'lan', host: 'pc', tether: false, lanVia: active == 'lan' ? 'wifi' : '');

    DeckState deck(List<(bool, bool)> asked, DateTime Function() now) => DeckState()
      ..pressSink = (_) {}
      ..sleepClock = now
      ..onPcDark = (dark, wake) => asked.add((dark, wake));

    test('presence from the PC: dark, then lit and woken', () {
      final asked = <(bool, bool)>[];
      final s = deck(asked, () => t0);
      s.applyEvent(status('usb'));
      s.applyMessage({'Presence': {'state': 'Locked'}});
      s.applyMessage({'Welcome': {'host': 'pc', 'lan_urls': <String>[]}});
      expect(s.pcDark.value, isTrue);
      expect(s.pcAway, 'Locked');
      s.applyMessage({'Presence': {'state': 'Active'}});
      expect(s.pcDark.value, isFalse);
      expect(asked, [(true, false), (false, true)], reason: 'the PC is back: the phone wakes its screen');
      expect(s.wantedLocks.cpu, isFalse);
    });

    test('while dark the link keeps the CPU awake; a tap lights it without waking', () {
      final asked = <(bool, bool)>[];
      final s = deck(asked, () => t0);
      s.applyEvent(status('lan'));
      s.applyMessage({'Presence': {'state': 'Idle'}});
      expect(s.pcDark.value, isTrue);
      expect(s.wantedLocks.cpu, isTrue);
      s.wakeByHand();
      expect(s.pcDark.value, isFalse);
      expect(asked.last, (false, false), reason: 'already lit by the tap');
      s.applyMessage({'Presence': {'state': 'Active'}});
      s.applyMessage({'Presence': {'state': 'DisplayOff'}});
      expect(s.pcDark.value, isTrue);
    });

    test('the link gone: dark after 20 s, lit when the PC is back', () {
      final asked = <(bool, bool)>[];
      var now = t0;
      final s = deck(asked, () => now);
      s.applyEvent(status('usb'));
      s.applyEvent(status(null));
      now = at(10);
      s.applyEvent(status('lan')); // USB out, Wi-Fi in
      s.applyEvent(status(null));
      now = at(29);
      s.applyEvent(status(null));
      expect(s.pcDark.value, isFalse);
      now = at(31);
      s.applyEvent(status(null));
      expect(s.pcDark.value, isTrue);
      expect(s.pcAway, 'offline');
      // The PC is back: a new session says Active before its Welcome.
      s.applyEvent(const link.LinkEvent.reset());
      s.applyEvent(status('usb'));
      s.applyMessage({'Presence': {'state': 'Active'}});
      s.applyMessage({'Welcome': {'host': 'pc', 'lan_urls': <String>[]}});
      expect(s.pcDark.value, isFalse);
      expect(asked, [(true, false), (false, true)]);
    });

    testWidgets('the grace runs out on its own (a timer, no event)', (tester) async {
      final asked = <(bool, bool)>[];
      var now = t0;
      final s = deck(asked, () => now);
      s.applyEvent(status('usb'));
      s.applyEvent(status(null));
      now = at(21);
      await tester.pump(const Duration(seconds: 21));
      expect(s.pcDark.value, isTrue);
    });

    test('setting off, or no link with the screen off: never dark', () async {
      final asked = <(bool, bool)>[];
      final s = deck(asked, () => t0);
      await s.setSleepWithPc(false);
      s.applyEvent(status('usb'));
      s.applyMessage({'Presence': {'state': 'Locked'}});
      expect(s.pcDark.value, isFalse);
      await s.setSleepWithPc(true);
      expect(s.pcDark.value, isTrue);
      s.stayConnected = false;
      await s.setSleepWithPc(true);
      expect(s.pcDark.value, isFalse, reason: 'it could never hear the PC come back');
    });

    test('the screensaver keeps the backlight at 0 while dark', () async {
      final s = DeckState()..sleepClock = () => t0;
      s.pcDark.value = true;
      s.saverBacklight(true);
      await Future<void>.delayed(Duration.zero);
      expect([for (final c in calls) if (c.method == 'brightness') (c.arguments as Map)['level']], [0.0]);
    });

    testWidgets('black over everything, and a tap lights Mira', (tester) async {
      final asked = <(bool, bool)>[];
      final s = deck(asked, () => t0);
      askHost.value = s;
      await tester.pumpWidget(const MaterialApp(home: Stack(children: [Positioned.fill(child: PcDarkLayer())])));
      expect(find.byKey(const ValueKey('pc-dark')), findsNothing);
      s.applyEvent(status('usb'));
      s.applyMessage({'Presence': {'state': 'Locked'}});
      await tester.pump();
      expect(find.byKey(const ValueKey('pc-dark')), findsOneWidget);
      expect(find.textContaining('Your PC is locked'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('pc-dark')));
      await tester.pump();
      expect(find.byKey(const ValueKey('pc-dark')), findsNothing);
      expect(s.pcDark.value, isFalse);
    });
  });
}
