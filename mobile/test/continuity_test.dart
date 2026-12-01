// Every frame of every open and close, one after another (16 ms apart):
// no frame may differ from the one before by more than the motion itself
// explains (a pop, a flash, a layout snapping to another step stands out
// as one big step among small ones), and what the widget and the open view
// share is never on screen twice:
//  - the sky and the vinyl zoom as one widget (one temperature, one
//    record), never two pictures cross-fading;
//  - a card's two locked layouts hand over in place: the number both show
//    sits in the same spot in both while they do.
//
// MIRA_FRAMES=<dir> also writes each motion, every frame, as a sheet.
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart' show clockNow;
import 'package:mira/expand.dart' show fullOpen;
import 'package:mira/main.dart';
import 'package:mira/tiles.dart';
import 'package:mira/wmusic_view.dart' show WVinyl;
import 'package:mira/wweather.dart' show WSky;
import 'package:mira/zoom_morph.dart' show FlightPainter;

import 'support/frames.dart';
import 'support/sample_deck.dart';

Map<String, dynamic> _t(String id, int x, int y, int w, int h, Object kind) =>
    {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id, 'icon': null, 'kind': kind};

void main() {
  setUpAll(() async {
    clockNow = () => DateTime(2026, 11, 27, 18, 14);
    await loadTestFonts();
  });

  // (kind, layout, where to tap)
  const cases = <(String, String, Offset)>[
    ('clock', 'starter', Offset(700, 100)),
    ('weather', 'starter', Offset(570, 300)),
    ('music', 'starter', Offset(200, 150)),
    ('sky', 'alt', Offset(200, 100)),
    ('vinyl', 'alt', Offset(560, 100)),
    ('stat', 'alt', Offset(780, 100)),
    ('ai', 'alt', Offset(250, 241)),
    ('stat2', 'alt', Offset(780, 260)),
  ];

  for (final (kind, layout, at) in cases) {
    testWidgets('$kind: every frame follows on from the last', (tester) async {
      tester.view.physicalSize = const Size(915, 412);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final s = sampleDeck();
      s.pressSink = (_) {};
      if (layout == 'alt') {
        s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
          {'id': 'home', 'name': 'Home', 'tiles': [
            _t('sky', 0, 0, 4, 2, {'WeatherView': {'view': 'sky'}}),
            _t('vinyl', 4, 0, 2, 2, {'MusicView': {'view': 'vinyl'}}),
            _t('ram', 6, 0, 2, 2, {'Stat': {'metric': 'mem'}}),
            _t('ai', 0, 2, 5, 2, 'AiSessions'),
            // A short one: its layout has a "short" step the open card doesn't.
            _t('cpu', 6, 2, 2, 1, {'Stat': {'metric': 'cpu'}}),
          ]},
        ]}});
      }
      await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
      for (var i = 0; i < 20; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      final film = <Frame>[];
      final steps = <double>[];
      var flights = 0;
      Future<void> frame() async {
        await tester.pump(const Duration(milliseconds: 16));
        final f = await grab(tester);
        if (film.isNotEmpty) steps.add(f.diff(film.last));
        film.add(f);
        if (sharedOnce(tester, kind)) flights++;
      }

      film.add(await grab(tester));
      await tester.tapAt(at);
      for (var i = 0; i < 45; i++) {
        await frame();
      }
      expect(fullOpen.value, 1);
      await tester.binding.handlePopRoute();
      for (var i = 0; i < 60 && fullOpen.value > 0; i++) {
        await frame();
      }
      for (var i = 0; i < 4; i++) {
        await frame();
      }
      expect(fullOpen.value, 0);
      final dir = frameDir;
      if (dir != null) {
        await tester.runAsync(() => saveSheet(film, '$dir/continuity-$kind.png', cols: 8, scale: 0.3));
      }
      // No step much larger than the motion around it: a pop shows as a
      // spike over its neighbours.
      final big = steps.reduce(math.max);
      expect(big, lessThan(30), reason: '$kind: a frame jumped (steps ${steps.map((e) => e.toStringAsFixed(1)).join(' ')})');
      for (var i = 2; i < steps.length - 2; i++) {
        final around = [steps[i - 2], steps[i - 1], steps[i + 1], steps[i + 2]].reduce(math.max);
        expect(steps[i], lessThan(math.max(around * 2.2, 1.5)), reason: '$kind: frame ${i + 1} popped (step ${steps[i].toStringAsFixed(2)}, around ${around.toStringAsFixed(2)})');
      }
      // The short stat's number sits elsewhere in the open card: it flies
      // there (drawn once) while the layouts hand over.
      if (kind == 'stat2') expect(flights, greaterThan(2));
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 6));
    });
  }
}

/// What the widget and its open view share is on screen once. True when a
/// shared part is in flight between a card's two layouts this frame.
bool sharedOnce(WidgetTester tester, String kind) {
  switch (kind) {
    case 'sky':
      // One sky, one temperature (they used to be two pictures, Home's
      // and the view's, cross-fading: two "23°" for a few frames).
      expect(find.byType(WSky).evaluate().length, 1, reason: 'two skies at once');
      expect(find.text('23°').evaluate().length, 1, reason: 'two temperatures at once');
    case 'vinyl':
      expect(find.byType(WVinyl).evaluate().length, 1, reason: 'two records at once');
    case 'stat' || 'stat2':
      // The card's two locked layouts hand over in place: the number both
      // show is in one spot (never one big and one small, apart).
      final numbers = find.descendant(
        of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded'),
        matching: find.byWidgetPredicate((w) => w is RichText && RegExp(r'^\d+%$').hasMatch(w.text.toPlainText())),
      );
      bool seen(Element e) {
        var shown = true;
        e.visitAncestorElements((a) {
          if (a.widget is Opacity && (a.widget as Opacity).opacity < 0.02) shown = false;
          return shown;
        });
        return shown;
      }

      final rects = [
        for (final e in numbers.evaluate())
          if (seen(e)) tester.getRect(find.byElementPredicate((x) => x == e)),
      ];
      if (rects.length > 1) {
        final a = rects.first;
        for (final b in rects.skip(1)) {
          expect((a.center - b.center).distance, lessThan(3), reason: 'the number shows twice, apart: $a vs $b');
          expect((a.height - b.height).abs(), lessThan(3), reason: 'the number shows twice, at two sizes: $a vs $b');
        }
      }
  }
  return find.byWidgetPredicate((w) => w is CustomPaint && w.painter is FlightPainter).evaluate().isNotEmpty;
}
