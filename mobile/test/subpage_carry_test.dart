// Carrying a widget from a sub-page (a page below a screen): it stays on
// that sub-page, or goes to the screen it's carried to, never to the
// sub-page's parent.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/theme.dart';
import 'package:mira/tiles.dart';

Map<String, dynamic> _t(String id, int x, int y, int w, int h) =>
    {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': 'Button'};

Future<void> _frames(WidgetTester tester, [int ms = 600]) async {
  for (var t = 0; t < ms; t += 50) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

/// Screen "one" with sub-page "sub" under it, and screen "two"; the deck
/// scrolled down to "sub".
Future<DeckState> _onSubPage(WidgetTester tester, List<String> sent) async {
  shownPage.clear();
  final s = DeckState()..editSink = sent.add;
  s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
  s.applyMessage({
    'Layout': {
      'form': 'phone',
      'cols': 8,
      'rows': 4,
      'pages': [
        {'id': 'one', 'name': 'One', 'tiles': [_t('a', 0, 0, 1, 1)]},
        {'id': 'sub', 'name': 'Sub', 'tiles': [_t('s', 1, 1, 1, 1)]},
        {'id': 'two', 'name': 'Two', 'tiles': []},
      ],
    },
  });
  s.applyMessage({'PageParents': {'links': [['sub', 'one']]}});
  s.editing = true;
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
    home: DeckScreen(state: s, autoStart: false),
  ));
  await tester.pump(const Duration(milliseconds: 100));
  final a = tester.getRect(find.byKey(const ValueKey('a')));
  await tester.flingFrom(a.center + Offset(a.width * 3, a.height * 2), const Offset(0, -300), 1500);
  await _frames(tester, 800);
  expect(shownPage['one'], 'sub');
  return s;
}

/// Every edit sent, with batches opened up.
List<Object?> _edits(List<String> sent) => [
  for (final e in sent)
    if (jsonDecode(e) case {'Batch': {'edits': final List es}}) ...es else jsonDecode(e),
];

void main() {
  setUp(() => WidgetController.hitTestWarningShouldBeFatal = true);

  testWidgets('moved within a sub-page: it stays there', (tester) async {
    final sent = <String>[];
    await _onSubPage(tester, sent);
    final r = tester.getRect(find.byKey(const ValueKey('s')));
    await tester.dragFrom(r.center, Offset(r.width * 3, 0));
    await _frames(tester, 400);
    expect(_edits(sent), [
      {'Place': {'page': 'sub', 'tiles': [{'tile': 's', 'x': 4, 'y': 1, 'w': 1, 'h': 1}]}},
    ]);
  });

  testWidgets('carried to another screen and back: it lands on the sub-page, not its parent', (tester) async {
    final sent = <String>[];
    await _onSubPage(tester, sent);
    final r = tester.getRect(find.byKey(const ValueKey('s')));
    final g = await tester.startGesture(r.center);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(Offset((905 - r.center.dx) / 20, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await _frames(tester, 900); // held at the right: screen two
    expect(carry.over, 'two');
    await g.moveTo(Offset(10, r.center.dy));
    await _frames(tester, 900); // held at the left: back to one, still on its sub-page
    expect(carry.over, 'sub');
    await g.moveTo(Offset(400, r.center.dy));
    await _frames(tester, 500);
    await g.up();
    await _frames(tester, 400);
    final edits = _edits(sent);
    expect(edits.where((e) => '$e'.contains('MoveToPage')), isEmpty);
    expect(edits.single, {'Place': {'page': 'sub', 'tiles': [isA<Map>().having((t) => t['tile'], 'tile', 's')]}});
  });

  testWidgets('carried from a sub-page to another screen: it goes to that screen', (tester) async {
    final sent = <String>[];
    await _onSubPage(tester, sent);
    final r = tester.getRect(find.byKey(const ValueKey('s')));
    final g = await tester.startGesture(r.center);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(Offset((905 - r.center.dx) / 20, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await _frames(tester, 900);
    await g.moveTo(Offset(400, r.center.dy));
    await _frames(tester, 500);
    await g.up();
    await _frames(tester, 400);
    expect(sent, hasLength(1), reason: 'one change');
    expect(_edits(sent), contains(equals({'MoveToPage': {'tile': 's', 'page': 'two'}})));
    expect(_edits(sent).where((e) => '$e'.contains('page: one')), isEmpty, reason: 'nothing for the parent');
  });

  testWidgets('a screen built again comes back on the sub-page it showed', (tester) async {
    final sent = <String>[];
    final s = await _onSubPage(tester, sent);
    // A fresh deck (as after the app was away): no scroll state to restore.
    await tester.pumpWidget(MaterialApp(
      key: UniqueKey(),
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
      home: DeckScreen(key: UniqueKey(), state: s, autoStart: false),
    ));
    await _frames(tester, 300);
    expect(find.byKey(const ValueKey('a')), findsNothing);
    expect(tester.getRect(find.byKey(const ValueKey('s'))).top, inInclusiveRange(0, 412));
    expect(shownPage['one'], 'sub', reason: 'what a carried widget aims for is what shows');
  });
}
