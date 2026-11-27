// Edit mode gestures on the real deck widget: drag, resize, tap-to-edit,
// remove + undo. Edits are captured instead of sent to a PC.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/tiles.dart';

DeckState _deck(List<String> sent) {
  final s = DeckState()..editSink = sent.add;
  s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
  Map<String, dynamic> t(String id, int x, int y, int w, int h) =>
      {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': 'Button'};
  s.applyMessage({
    'Layout': {
      'form': 'phone', 'cols': 8, 'rows': 4,
      'pages': [
        {'id': 'one', 'name': 'One', 'tiles': [t('a', 0, 0, 1, 1), t('b', 1, 0, 2, 1), t('big', 0, 1, 4, 3)]},
        {'id': 'two', 'name': 'Two', 'tiles': []},
      ],
    }
  });
  s.editing = true;
  return s;
}

Future<void> _pump(WidgetTester tester, DeckState s) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
    home: DeckScreen(state: s, autoStart: false),
  ));
  await tester.pump(const Duration(milliseconds: 100));
}

/// Animations (sheets, snackbars) need frames, not one big jump.
Future<void> _frames(WidgetTester tester, [int ms = 600]) async {
  for (var t = 0; t < ms; t += 50) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

Map<String, dynamic> _place(List<String> sent) =>
    (jsonDecode(sent.lastWhere((e) => e.contains('Place'))) as Map)['Place'] as Map<String, dynamic>;

void main() {
  setUp(() => WidgetController.hitTestWarningShouldBeFatal = true);

  testWidgets('dragging a tile moves it (and does not swipe the page)', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final from = tester.getCenter(find.byKey(const ValueKey('a')));
    final cell = tester.getTopLeft(find.byKey(const ValueKey('b'))).dx - tester.getTopLeft(find.byKey(const ValueKey('a'))).dx; // one column
    final g = await tester.startGesture(from);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(Offset(cell * 4 / 20, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await tester.pump(const Duration(milliseconds: 400));
    final p = _place(sent);
    final a = (p['tiles'] as List).firstWhere((t) => t['tile'] == 'a');
    expect(a['x'], greaterThanOrEqualTo(3));
    expect(p['page'], 'one', reason: 'still on the first screen');
  });

  testWidgets('resize handle grows a tile and the drag finishes', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final handles = find.byIcon(Icons.open_in_full_rounded);
    expect(handles, findsNWidgets(3));
    // The big tile's handle is the lowest one.
    final h = handles.evaluate().map((e) => tester.getCenter(find.byWidget(e.widget))).reduce((a, b) => a.dy > b.dy ? a : b);
    final g = await tester.startGesture(h);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(const Offset(12, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await tester.pump(const Duration(milliseconds: 400));
    final big = (_place(sent)['tiles'] as List).firstWhere((t) => t['tile'] == 'big');
    expect(big['w'], greaterThan(4));
    // Not stuck: all badges are back.
    expect(find.byIcon(Icons.remove_rounded), findsNWidgets(3));
  });

  testWidgets('tap opens the tile sheet; size chip resizes; rename sends', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byKey(const ValueKey('a')));
    await _frames(tester);
    expect(find.textContaining('SIZE'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'Lights');
    await tester.tap(find.text('2×2'));
    await _frames(tester);
    expect(sent.where((e) => !e.contains('Place')).toList(), contains(contains('Lights')));
    final a = (_place(sent)['tiles'] as List).firstWhere((t) => t['tile'] == 'a');
    expect((a['w'], a['h']), (2, 2));
  });

  testWidgets('move to another screen from the sheet', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byKey(const ValueKey('b')));
    await _frames(tester);
    await tester.tap(find.text('Two'));
    await _frames(tester);
    expect(sent.last, contains('"MoveToPage":{"tile":"b","page":"two"}'));
  });

  testWidgets('remove shows Undo', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byIcon(Icons.remove_rounded).first);
    await _frames(tester);
    expect(sent.last, contains('Remove'));
    await tester.tap(find.text('Undo'));
    await _frames(tester, 100);
    expect(sent.last, '"UndoRemove"');
  });

  testWidgets('holding a dragged tile at the right edge carries it to the next screen', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final g = await tester.startGesture(tester.getCenter(find.byKey(const ValueKey('a'))));
    for (var i = 0; i < 20; i++) {
      await g.moveBy(const Offset(44, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await _frames(tester, 900); // hold
    await g.up();
    await _frames(tester, 400);
    expect(sent, contains('{"MoveToPage":{"tile":"a","page":"two"}}'));
  });

  testWidgets('gallery adds a control; full items are dimmed', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    s.applyMessage({'Catalog': [
      {'id': 'mute', 'name': 'Mute', 'category': 'Audio', 'icon': 'mic', 'kind': 'Button', 'w': 1, 'h': 1},
      {'id': 'huge', 'name': 'Huge', 'category': 'Info', 'icon': null, 'kind': 'Weather', 'w': 8, 'h': 4},
    ]});
    await _pump(tester, s);
    await tester.tap(find.text('Add control'));
    await _frames(tester);
    expect(find.text('8×4 · no room'), findsOneWidget);
    await tester.tap(find.text('Huge'));
    await _frames(tester, 100);
    expect(sent, isEmpty, reason: 'no request for something that cannot fit');
    await tester.tap(find.text('Mute'));
    await _frames(tester);
    expect(sent.last, '{"Add":{"page":"one","catalog":"mute","at":null}}');
  });

  testWidgets('holding a button does not enter edit mode; empty space does', (tester) async {
    final sent = <String>[];
    final presses = <String>[];
    final s = _deck(sent)
      ..editing = false
      ..pressSink = presses.add;
    await _pump(tester, s);
    final g = await tester.startGesture(tester.getCenter(find.byKey(const ValueKey('a'))));
    await _frames(tester, 1200); // hold like push to talk
    await g.up();
    await _frames(tester, 100);
    expect(s.editing, isFalse, reason: 'holding a control must not open edit mode');
    expect(presses, ['press:a', 'release:a'], reason: 'held for the whole time, released once');
    // Empty cell: the right half of the first row.
    final box = tester.getRect(find.byType(DeckGrid));
    await tester.longPressAt(Offset(box.right - 30, box.top + 30));
    await _frames(tester, 100);
    expect(s.editing, isTrue);
  });
}
