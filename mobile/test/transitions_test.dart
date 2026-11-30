// Every widget kind opening into its full view and closing back, filmed:
// one continuous morph each way. Goldens of the start, middle and end of
// each (test/goldens/transition-<kind>-<phase>.png), and the frames around
// the hand-offs must not jump: the first frame after the tap matches the
// widget as it was under the finger, and the frame the widget is handed
// back to Home matches the last frame of the close.
//
// MIRA_FRAMES=<dir> also writes a contact sheet of each motion there.
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart' show clockNow;
import 'package:mira/expand.dart' show MorphView, fullOpen;
import 'package:mira/main.dart';
import 'package:mira/tiles.dart';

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
    ('sky', 'alt', Offset(200, 100)), // a look of its own: zooms
    ('vinyl', 'alt', Offset(560, 100)),
    ('stat', 'alt', Offset(780, 100)), // opens as a card
    ('ai', 'alt', Offset(250, 241)),
  ];

  for (final (kind, layout, at) in cases) {
    testWidgets('$kind opens and closes in one continuous morph', (tester) async {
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
          ]},
        ]}});
      }
      await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
      for (var i = 0; i < 20; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      final film = <Frame>[];
      Future<Frame> shot() async {
        final f = await grab(tester);
        film.add(f);
        return f;
      }

      Future<void> golden(String phase) => expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/transition-$kind-$phase.png'));

      // A real tap: the widget dips under the finger (the view must grow
      // from exactly that, and land back on the widget at full size).
      final g = await tester.startGesture(at);
      await tester.pump(const Duration(milliseconds: 80));
      await tester.pump(const Duration(milliseconds: 80));
      final down = await shot();
      await g.up();
      await tester.pump(const Duration(milliseconds: 16));
      final first = await shot();
      expect(first.diff(down), lessThan(4), reason: '$kind: the first frame of opening is the widget as it was');
      await golden('open-start');
      // Middle of the opening, then fully open.
      for (var i = 0; i < 9; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        if (i.isOdd) await shot();
      }
      await golden('open-mid');
      for (var i = 0; i < 40; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        if (i.isOdd) await shot();
      }
      expect(fullOpen.value, 1);
      await golden('open-end');

      await tester.binding.handlePopRoute();
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        if (i.isOdd) await shot();
      }
      await golden('close-mid');
      // To the end of the collapse, frame by frame: the step where the
      // widget is handed back to Home must be as small as the steps
      // before it (it used to land 3 % small, dipped, then pop to size).
      var last = await shot();
      var steps = <double>[];
      for (var i = 0; i < 50 && fullOpen.value > 0; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        final f = await shot();
        steps.add(f.diff(last));
        last = f;
      }
      for (var i = 0; i < 6; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        final f = await shot();
        steps.add(f.diff(last));
        last = f;
      }
      final dir = frameDir;
      if (dir != null) {
        await tester.runAsync(() => saveSheet(film, '$dir/transition-$kind.png', cols: 6, scale: 0.4));
      }
      expect(fullOpen.value, 0);
      // The tail of the close: no single step stands out.
      final tail = steps.sublist(steps.length - 12);
      // (A card is the widget itself laid out at each size: its last few
      // pixels of growth re-fit a line or two of text, ~1.5.)
      expect(tail.reduce((a, b) => a > b ? a : b), lessThan(kind == 'ai' ? 2.0 : 1.0), reason: '$kind: the hand-back jumped (tail steps $tail)');
      await golden('close-end');
      expect(tester.takeException(), isNull);

      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 6));
    });
  }

  // Closing after the widget's slot moved (Home re-laid out while open,
  // e.g. a layout change from the PC): it lands where the widget is now.
  testWidgets('a view closes onto where its widget is now', (tester) async {
    tester.view.physicalSize = const Size(915, 412);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final s = sampleDeck();
    s.pressSink = (_) {};
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 300));
    await tester.tap(find.text('23°').first);
    for (var i = 0; i < 50; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(fullOpen.value, 1);
    // The PC moves the weather widget to the right edge meanwhile (it
    // swaps places with the two toggles).
    final home = (starterLayout()['pages'] as List).first as Map<String, dynamic>;
    for (final t in home['tiles'] as List) {
      if (t['id'] == 'weather-1') t['x'] = 6;
      if (t['id'] == 'home-mic') t['x'] = 4;
      if (t['id'] == 'home-speaker') t['x'] = 5;
    }
    s.applyMessage({'Layout': {...starterLayout(), 'pages': [home, ...(starterLayout()['pages'] as List).skip(1)]}});
    await tester.pump(const Duration(milliseconds: 16));
    await tester.binding.handlePopRoute();
    // The collapsing view's rect, frame by frame, until it is handed back.
    Rect? lastCard;
    for (var i = 0; i < 60 && fullOpen.value > 0; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      final morph = find.descendant(
        of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded'),
        matching: find.byWidgetPredicate((w) => w is MorphView && w.kind == 'weather'),
      );
      if (morph.evaluate().isNotEmpty) lastCard = tester.getRect(morph.first);
    }
    final slot = tester.getRect(find.byWidgetPredicate((w) => w is MorphView && w.kind == 'weather').first);
    expect(slot.left, greaterThan(650), reason: 'the widget moved to the right edge');
    expect(lastCard, isNotNull);
    expect((lastCard!.left - slot.left).abs(), lessThan(2), reason: 'landed on the new slot, not the old one ($lastCard vs $slot)');
    expect((lastCard.width - slot.width).abs(), lessThan(2));
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  }, skip: Platform.environment.containsKey('SKIP_SLOW'));
}
