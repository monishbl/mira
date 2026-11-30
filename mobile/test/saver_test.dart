// Settings → Screensaver: brightness, pixel shift, night mode.
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart';
import 'package:mira/main.dart';

import 'support/sample_deck.dart';

void main() {
  late List<MethodCall> calls;
  double? lux;
  bool sensor = false;
  setUpAll(() async {
    await loadTestFonts();
  });
  setUp(() {
    calls = [];
    lux = null;
    sensor = false;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (c) async {
      calls.add(c);
      return switch (c.method) {
        'lightSensor' => sensor,
        'lux' => lux,
        _ => null,
      };
    });
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
    clockNow = DateTime.now;
  });

  List<double> levels() => [for (final c in calls) if (c.method == 'brightness') ((c.arguments as Map)['level'] as num).toDouble()];

  group('night mode', () {
    test('by the hours, across midnight', () {
      final s = DeckState()
        ..nightFrom = 22
        ..nightTo = 7;
      expect(s.nightAt(DateTime(2026, 1, 1, 23)), isTrue);
      expect(s.nightAt(DateTime(2026, 1, 1, 3)), isTrue);
      expect(s.nightAt(DateTime(2026, 1, 1, 7)), isFalse);
      expect(s.nightAt(DateTime(2026, 1, 1, 12)), isFalse);
      s.nightFrom = 0;
      s.nightTo = 6;
      expect(s.nightAt(DateTime(2026, 1, 1, 23)), isFalse);
      expect(s.nightAt(DateTime(2026, 1, 1, 1)), isTrue);
      s.saverNight = 'off';
      expect(s.nightAt(DateTime(2026, 1, 1, 1)), isFalse);
    });

    test('a dark room, with a light sensor; the hours without one', () {
      final s = DeckState()..saverNight = 'dark';
      final noon = DateTime(2026, 1, 1, 12), late = DateTime(2026, 1, 1, 23);
      s.hasLightSensor = true;
      expect(s.nightAt(noon, lux: 1), isTrue, reason: 'lights off at noon: night');
      expect(s.nightAt(late, lux: 200), isFalse, reason: 'lights on at 23:00: not night');
      expect(s.nightAt(late), isTrue, reason: 'no reading yet: by the hours');
      s.hasLightSensor = false;
      expect(s.nightAt(noon, lux: 1), isFalse);
      expect(s.nightAt(late), isTrue);
    });

    test('the backlight: your level, a third of it at night', () {
      final s = DeckState()..saverBrightness = 0.12;
      expect(s.saverLevel(), 0.12);
      expect(s.saverLevel(night: true), closeTo(0.04, 1e-9));
      s.saverBrightness = 0.5;
      expect(s.saverLevel(night: true), 0.05, reason: 'never brighter than 5 % at night');
      s.saverBrightness = 0.02;
      expect(s.saverLevel(night: true), 0.01, reason: 'never quite off');
    });
  });

  Future<DeckState> deck(WidgetTester tester, {required DateTime at}) async {
    clockNow = () => at;
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = sampleDeck();
    s.pressSink = (_) {};
    // Music is playing: by day the screensaver is the cover-flow.
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 300));
    return s;
  }

  Future<void> sleepNow(WidgetTester tester, DeckState s) async {
    final kind = saverKind(s);
    final anchor = widgetAnchors[kind];
    if (anchor == null || !openSaverFrom(anchor)) {
      expand(tester.element(find.byType(DeckScreen)), s, kind, saver: true);
    }
    for (var i = 0; i < 80; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
  }

  Future<void> wake(WidgetTester tester) async {
    await tester.tapAt(const Offset(457, 200));
    for (var i = 0; i < 80; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
  }

  testWidgets('by day: your brightness, the cover-flow while music plays', (tester) async {
    final s = await deck(tester, at: DateTime(2026, 11, 27, 14, 0));
    s.saverBrightness = 0.25;
    expect(saverKind(s), 'music');
    await sleepNow(tester, s);
    expect(saverOn, isTrue);
    expect(saverNight.value, isFalse);
    expect(levels().last, 0.25);
    await wake(tester);
    expect(saverOn, isFalse);
    expect(levels().last, -1, reason: 'back to the system brightness');
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  testWidgets('at night: dimmer, red, the clock only', (tester) async {
    final s = await deck(tester, at: DateTime(2026, 11, 27, 23, 30));
    s.saverBrightness = 0.12;
    expect(saverKind(s), 'clock', reason: 'music plays, but night shows the clock');
    await sleepNow(tester, s);
    expect(saverOn, isTrue);
    expect(saverNight.value, isTrue);
    expect(levels().last, closeTo(0.04, 1e-9));
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/saver-night.png'));
    await wake(tester);
    expect(saverNight.value, isFalse);
    expect(levels().last, -1);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  testWidgets('night starting while it shows turns it into the clock', (tester) async {
    var now = DateTime(2026, 11, 27, 21, 59, 30);
    final s = await deck(tester, at: now);
    clockNow = () => now;
    expect(saverKind(s), 'music');
    await sleepNow(tester, s);
    expect(saverNight.value, isFalse);
    now = DateTime(2026, 11, 27, 22, 0, 31);
    await tester.pump(const Duration(minutes: 1));
    for (var i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(saverNight.value, isTrue);
    expect(levels().last, closeTo(0.04, 1e-9));
    expect(find.byWidgetPredicate((w) => w is MorphView && w.kind == 'clock'), findsWidgets);
    await wake(tester);
    expect(saverOn, isFalse);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  testWidgets('a dark room (light sensor) is night at any hour', (tester) async {
    sensor = true;
    lux = 1.5;
    final s = await deck(tester, at: DateTime(2026, 11, 27, 15, 0));
    s.saverNight = 'dark';
    await s.checkLightSensor();
    await s.readRoomLight();
    expect(s.roomLux, 1.5);
    expect(saverKind(s), 'clock');
    await sleepNow(tester, s);
    expect(saverNight.value, isTrue);
    // The lights come on: a minute later it's day again.
    lux = 300;
    await tester.pump(const Duration(minutes: 1));
    await tester.pump(const Duration(milliseconds: 16));
    expect(saverNight.value, isFalse);
    expect(levels().last, s.saverBrightness);
    await wake(tester);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  Offset shiftNow(WidgetTester tester) {
    final t = find.descendant(
      of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded'),
      matching: find.byWidgetPredicate((w) => w is Transform && w.transform.getTranslation().x != 0),
    );
    if (t.evaluate().isEmpty) return Offset.zero;
    final v = (t.evaluate().first.widget as Transform).transform.getTranslation();
    return Offset(v.x, v.y);
  }

  for (final on in [true, false]) {
    testWidgets('pixel shift ${on ? 'on' : 'off'}: it ${on ? 'moves a few pixels' : 'stays put'} each minute', (tester) async {
      final s = await deck(tester, at: DateTime(2026, 11, 27, 14, 0));
      s.saverShift = on;
      s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': false, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
      await sleepNow(tester, s);
      expect(shiftNow(tester), Offset.zero);
      final seen = <Offset>{};
      for (var m = 0; m < 3; m++) {
        await tester.pump(const Duration(minutes: 1));
        await tester.pump(const Duration(milliseconds: 16));
        seen.add(shiftNow(tester));
      }
      if (on) {
        expect(seen.length, 3, reason: 'a new place each minute');
        for (final o in seen) {
          expect(o.distance, inInclusiveRange(1, 8), reason: 'a few pixels');
        }
      } else {
        expect(seen, {Offset.zero});
      }
      await wake(tester);
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 6));
    });
  }

  testWidgets('Settings → Screensaver shows the options', (tester) async {
    sensor = true;
    final s = await deck(tester, at: DateTime(2026, 11, 27, 14, 0));
    await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 20));
    }
    await tester.tap(find.text('Settings'));
    for (var i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 20));
    }
    await tester.tap(find.text('Screensaver').first);
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 20));
    }
    for (final t in ['Brightness', 'Pixel shift', 'Night mode', 'From', 'Until', 'Dark room']) {
      expect(find.text(t), findsWidgets, reason: t);
    }
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/settings-saver.png'));
    await tester.tap(find.text('Dim'));
    await tester.pump(const Duration(milliseconds: 100));
    expect(s.saverBrightness, 0.08);
    await tester.ensureVisible(find.text('Night mode'));
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.text('Off').last);
    await tester.pump(const Duration(milliseconds: 100));
    expect(s.saverNight, 'off');
    expect(find.text('From'), findsNothing, reason: 'no hours when night mode is off');
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });
}
