// Settings → Screensaver: brightness, pixel shift, night mode.
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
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

  // The idle music player (day screensaver) for the website. Only with
  // SITE_SHOTS=<dir>: writes <dir>/idle-music.png.
  testWidgets('site shot: idle music player', (tester) async {
    final dir = Platform.environment['SITE_SHOTS'];
    if (dir == null) return;
    clockNow = () => DateTime(2026, 11, 27, 14, 0);
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = sampleDeck();
    s.pressSink = (_) {};
    // Made-up covers: each a palette and a shape, so no real artwork is shown.
    const palettes = [
      [0xFF2B1B6E, 0xFFE2557A, 0xFFFFB86B], [0xFF0E3B43, 0xFF1FA39A, 0xFFF2E3C6], [0xFF3A1030, 0xFFB33F62, 0xFFF9DBBD],
      [0xFF101A3C, 0xFF3D63FF, 0xFF9FD3FF], [0xFF2E2A24, 0xFFD9A441, 0xFFF4EBD9], [0xFF1B2F1E, 0xFF6BAF5C, 0xFFE8F5C8],
      [0xFF2A0F45, 0xFF8A5CF6, 0xFFF0C2FF], [0xFF3B1A0B, 0xFFE0673A, 0xFFFFD6A0], [0xFF0B2430, 0xFF2E86AB, 0xFFF6F5AE],
    ];
    final covers = await tester.runAsync(() async {
      final out = <Uint8List>[];
      for (final (i, p) in palettes.indexed) {
        final rec = ui.PictureRecorder();
        final c = Canvas(rec);
        const r = Rect.fromLTWH(0, 0, 600, 600);
        c.drawRect(r, Paint()..shader = ui.Gradient.linear(Offset.zero, const Offset(600, 600), [Color(p[0]), Color(p[1])]));
        final hi = Paint()..color = Color(p[2]);
        switch ((i + 1) % 4) {
          case 0:
            c.drawCircle(const Offset(400, 220), 150, hi);
            c.drawRect(const Rect.fromLTWH(0, 390, 600, 210), Paint()..color = Color(p[0]));
          case 1:
            for (var k = 0; k < 6; k++) {
              c.drawCircle(const Offset(300, 300), 250.0 - k * 40, Paint()..color = Color(p[2]).withValues(alpha: .12 + k * .12)..style = PaintingStyle.stroke..strokeWidth = 14);
            }
          case 2:
            for (var k = 0; k < 7; k++) {
              c.drawRect(Rect.fromLTWH(0, 80.0 + k * 66, 600, 26), Paint()..color = Color(p[2]).withValues(alpha: .2 + k * .1));
            }
          case 3:
            final path = Path()..moveTo(300, 110)..lineTo(500, 470)..lineTo(100, 470)..close();
            c.drawPath(path, hi);
            c.drawCircle(const Offset(300, 350), 70, Paint()..color = Color(p[1]));
        }
        c.drawCircle(Offset(80 + 40 * math.sin(i.toDouble()), 90), 18, Paint()..color = Colors.white.withValues(alpha: .5));
        final img = await rec.endRecording().toImage(600, 600);
        out.add((await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List());
      }
      return out;
    });
    for (final (i, b) in covers!.indexed) {
      s.art['cover$i'] = b;
    }
    const tracks = [
      ('Glass Harbour', 'Lumen Fields'), ('Slow Orbit', 'Cassia Rowe'), ('Paper Lanterns', 'North of June'),
      ('Midnight City', 'M83'), ('Low Tide', 'Arden Vale'), ('Copper Sky', 'The Quiet Hours'),
      ('Afterglow', 'Lumen Fields'), ('Satellite Hearts', 'Mira Koenig'), ('Driftwood', 'Cassia Rowe'),
    ];
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': 'cover3'}});
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': [
      for (final (i, (t, a)) in tracks.indexed)
        {'title': t, 'sub': i == 3 ? 'Now playing · $a' : a, 'trailing': '', 'accent': i < 3 ? 'past' : i == 3 ? 'green' : '', 'tap': i == 3 ? null : 'q:$i', 'image': 'cover$i'},
    ]}}});
    await tester.pumpWidget(RepaintBoundary(child: MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false))));
    for (var i = 0; i < 6; i++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
      await tester.pump(const Duration(milliseconds: 100));
    }
    Future<void> shot(String name) async {
      for (var i = 0; i < 30; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 40)));
        await tester.pump(const Duration(milliseconds: 100));
      }
      final b = tester.renderObject<RenderRepaintBoundary>(find.byType(RepaintBoundary).first);
      await tester.runAsync(() async {
        final img = await b.toImage(pixelRatio: double.tryParse(Platform.environment['SHOT_SCALE'] ?? '') ?? 2.5);
        final png = await img.toByteData(format: ui.ImageByteFormat.png);
        File('$dir/$name.png').writeAsBytesSync(png!.buffer.asUint8List());
      });
    }
    await sleepNow(tester, s);
    expect(saverOn, isTrue);
    await shot('idle-music');
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });
}
