// Edit mode on the real deck: dropping a widget on another splits it,
// carrying one across screens (and onto a new one), tapping an empty cell,
// dropping from the picker, and the long-press menu's new entries.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/controls.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/theme.dart';
import 'package:mira/tiles.dart';

Map<String, dynamic> _t(String id, int x, int y, int w, int h, [String kind = 'Button']) =>
    {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': kind};

Map<String, dynamic> _layout(List<Map<String, dynamic>> pages) => {
  'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': pages},
};

DeckState _deck(List<String> sent, List<Map<String, dynamic>> pages, {bool editing = true}) {
  final s = DeckState()..editSink = sent.add;
  s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
  s.applyMessage(_layout(pages));
  s.editing = editing;
  return s;
}

Future<void> _pump(WidgetTester tester, DeckState s, {Widget? over}) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  final deck = DeckScreen(state: s, autoStart: false);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
    home: over == null ? deck : Stack(fit: StackFit.expand, children: [deck, over]),
  ));
  await tester.pump(const Duration(milliseconds: 100));
}

Future<void> _frames(WidgetTester tester, [int ms = 600]) async {
  for (var t = 0; t < ms; t += 50) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

/// Drags from [from] by [by] in small steps (the finger stays down).
Future<TestGesture> _drag(WidgetTester tester, Offset from, Offset by) async {
  final g = await tester.startGesture(from);
  for (var i = 0; i < 20; i++) {
    await g.moveBy(by / 20);
    await tester.pump(const Duration(milliseconds: 16));
  }
  return g;
}

/// Every edit sent, with batches opened up.
Iterable<Object?> _edits(List<String> sent) sync* {
  for (final e in sent) {
    final j = jsonDecode(e);
    if (j case {'Batch': {'edits': final List es}} || {'Join': {'edits': final List es}}) {
      yield* es;
    } else {
      yield j;
    }
  }
}

List<Map<String, dynamic>> _placed(List<String> sent, String page) => [
  for (final j in _edits(sent))
    if (j case {'Place': {'page': final String p, 'tiles': final List ts}} when p == page)
      for (final t in ts) t as Map<String, dynamic>,
];

final _red = find.byWidgetPredicate(
  (w) => w is DecoratedBox && w.decoration is BoxDecoration && (w.decoration as BoxDecoration).border?.top.color == W.red,
);

void main() {
  setUp(() => WidgetController.hitTestWarningShouldBeFatal = true);

  testWidgets('dropping on a widget splits its area in two', (tester) async {
    final sent = <String>[];
    final s = _deck(sent, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1), _t('b', 2, 0, 2, 2)]},
    ]);
    await _pump(tester, s);
    final a = tester.getRect(find.byKey(const ValueKey('a'))), b = tester.getRect(find.byKey(const ValueKey('b')));
    // Over b's right half: b is 2×2, so it splits side by side into 1×2s.
    final g = await _drag(tester, a.center, Offset(b.right - 20, b.center.dy) - a.center);
    expect(_red, findsNothing);
    await g.up();
    await _frames(tester, 400);
    final p = {for (final t in _placed(sent, 'one')) t['tile']: (t['x'], t['y'], t['w'], t['h'])};
    expect(p['a'], (3, 0, 1, 2));
    expect(p['b'], (2, 0, 1, 2));
  });

  testWidgets('a split that leaves a half too small is refused (red, snaps back)', (tester) async {
    final sent = <String>[];
    final s = _deck(sent, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1), _t('c', 4, 0, 2, 1, 'Clock')]},
    ]);
    await _pump(tester, s);
    final a = tester.getRect(find.byKey(const ValueKey('a'))), c = tester.getRect(find.byKey(const ValueKey('c')));
    final g = await _drag(tester, a.center, Offset(c.left + 20, c.center.dy) - a.center);
    expect(_red, findsOneWidget, reason: 'a clock is at least 2×1');
    await g.up();
    await _frames(tester, 400);
    expect(sent.where((e) => e.contains('Place')), isEmpty);
  });

  testWidgets('held at the edge of the last screen: a new screen, and it lands there', (tester) async {
    final sent = <String>[];
    final one = {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1), _t('b', 1, 0, 2, 1)]};
    final s = _deck(sent, [one]);
    await _pump(tester, s);
    final a = tester.getRect(find.byKey(const ValueKey('a')));
    final g = await _drag(tester, a.center, Offset(905 - a.center.dx, 0));
    await _frames(tester, 900); // held past one flip
    expect(sent, contains('{"AddPage":{"name":"Screen 2"}}'));
    expect(sent.where((e) => e.contains('AddPage')), hasLength(1), reason: 'asked once');
    // The PC made it: the deck goes there with the widget.
    s.applyMessage(_layout([one, {'id': 'two', 'name': 'Screen 2', 'tiles': []}]));
    await _frames(tester, 300);
    await g.moveBy(const Offset(-300, 40)); // off the edge, onto the new screen
    await _frames(tester, 500);
    await g.up();
    await _frames(tester, 400);
    // Making the screen and moving there are one change (one undo step).
    expect(sent, anyElement(allOf(startsWith('{"Join"'), contains('{"MoveToPage":{"tile":"a","page":"two"}}'))));
    expect(s.undoSteps, 1);
    final p = _placed(sent, 'two').single;
    expect(p['tile'], 'a');
    expect((p['w'], p['h']), (1, 1));
    expect(p['x'], inInclusiveRange(4, 6), reason: 'where the finger let go');
  });

  testWidgets('a tap on an empty cell in edit mode opens the picker', (tester) async {
    final sent = <String>[];
    final s = _deck(sent, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1)]},
    ]);
    await _pump(tester, s);
    final nav = tester.state<NavigatorState>(find.byType(Navigator).first);
    final a = tester.getRect(find.byKey(const ValueKey('a')));
    await tester.tapAt(a.center + Offset(a.width * 5, a.height * 2));
    await _frames(tester);
    expect(nav.canPop(), isTrue, reason: 'the widget picker is open');
  });

  testWidgets('a picker item dropped on the deck is added there (and turns on edit mode)', (tester) async {
    final sent = <String>[];
    final s = _deck(sent, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1)]},
    ], editing: false);
    final e = CatalogEntry('cpu', 'CPU', 'System', null, 'Stat', 2, 2);
    await _pump(
      tester,
      s,
      over: Positioned(
        left: 400,
        bottom: 0,
        child: Draggable<CatalogEntry>(
          data: e,
          feedback: const SizedBox(width: 40, height: 40, child: ColoredBox(color: Colors.white)),
          child: const SizedBox(key: ValueKey('item'), width: 30, height: 20, child: ColoredBox(color: Colors.white)),
        ),
      ),
    );
    final a = tester.getRect(find.byKey(const ValueKey('a')));
    final cell = a.size + const Offset(12, 12);
    final to = Offset(a.left + cell.width * 5.5, a.top + cell.height * 1.5); // cell (5, 1)
    final from = tester.getCenter(find.byKey(const ValueKey('item')));
    final g = await tester.startGesture(from);
    for (var i = 1; i <= 20; i++) {
      await g.moveTo(Offset.lerp(from, to, i / 20)!);
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await _frames(tester, 300);
    expect(s.editing, isTrue);
    expect(sent.first, '"BeginEdit"');
    expect(sent.last, '{"AddAt":{"page":"one","catalog":"cpu","x":5,"y":1,"w":2,"h":2}}');
  });

  testWidgets('long-press menu: move to another screen; quick toggles: choose them', (tester) async {
    final sent = <String>[];
    final s = _deck(sent, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('q', 0, 0, 4, 2, 'Controls'), _t('w', 4, 0, 2, 2, 'Clock')]},
      {'id': 'two', 'name': 'Two', 'tiles': []},
    ], editing: false);
    await _pump(tester, s);
    // Holding a toggle is the toggle's (push to talk is held): no menu.
    final q = tester.getRect(find.byKey(const ValueKey('q')));
    await tester.longPressAt(tester.getCenter(find.byType(RoundControl).first));
    await _frames(tester);
    expect(find.text('Choose toggles'), findsNothing);
    // Hold the Quick toggles widget by its rim instead.
    await tester.longPressAt(Offset(q.center.dx, q.top + 10));
    await _frames(tester);
    expect(find.text('Choose toggles'), findsOneWidget);
    await tester.tap(find.text('Choose toggles'));
    await _frames(tester);
    expect(find.text('Next track'), findsOneWidget);
    // Four chosen already: a fifth is refused; unticking one frees a slot.
    await tester.tap(find.text('Next track'));
    await _frames(tester, 100);
    expect(s.homeControls, ['mic', 'mute', 'ptt', 'pcaudio']);
    await tester.tap(find.text('Push to talk'));
    await _frames(tester, 100);
    await tester.tap(find.text('Next track'));
    await _frames(tester, 100);
    expect(s.homeControls, ['mic', 'mute', 'pcaudio', 'next']);
    Navigator.of(tester.element(find.text('Next track'))).pop();
    await _frames(tester);
    // Move to screen…
    await tester.longPressAt(Offset(q.center.dx, q.top + 10));
    await _frames(tester);
    await tester.tap(find.text('Move to screen…'));
    await _frames(tester);
    await tester.tap(find.text('Two'));
    await _frames(tester);
    expect(sent.last, '{"MoveToPage":{"tile":"q","page":"two"}}');
  });
}
