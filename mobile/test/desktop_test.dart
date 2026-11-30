// Desktop widgets: the app dock, clipboard history and the presenter send
// the PC the right feed taps (long-press menus included).
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/wdesktop.dart';
import 'package:mira/wtiles.dart' show audioTarget;

DeckState _state(List<String> sent) {
  final s = DeckState()..pressSink = sent.add;
  s.applyMessage({
    'Feed': {
      'id': 'desktop:windows',
      'feed': {
        'title': 'Apps',
        'status': '2 open',
        'items': [
          {'title': 'Docs — Firefox', 'sub': 'Firefox', 'trailing': '2', 'accent': 'blue', 'tap': 'win:focus:0xa1', 'image': 'icon:firefox'},
          {'title': 'Cider', 'sub': 'Cider', 'trailing': 'hidden', 'accent': '', 'tap': 'win:focus:0xb2', 'image': null},
        ],
      },
    },
  });
  s.applyMessage({
    'Feed': {
      'id': 'desktop:clipboard',
      'feed': {
        'title': 'Clipboard',
        'status': '1 items',
        'items': [
          {'title': 'hello', 'sub': '5 chars', 'trailing': '12:00', 'accent': '', 'tap': 'clip:7', 'image': null},
        ],
      },
    },
  });
  return s;
}

Widget _host(Widget child, {Size size = const Size(460, 300)}) => MaterialApp(
  home: Scaffold(body: Center(child: SizedBox.fromSize(size: size, child: child))),
);

TileDef _tile(String feed, {int w = 4, int h = 4}) => TileDef('t', 0, 0, w, h, '', null, 'Feed', feed);

void main() {
  testWidgets('a window row focuses it; its menu minimizes and closes', (t) async {
    final sent = <String>[];
    final s = _state(sent);
    await t.pumpWidget(_host(desktopFeed(_tile('desktop:windows'), s)));
    await t.tap(find.text('Docs — Firefox'));
    expect(sent.last, 'feed:desktop:windows:win:focus:0xa1');
    expect(sent.any((m) => m.contains('WantArt') && m.contains('icon:firefox')), isTrue, reason: 'the icon is asked of the PC');

    await t.longPress(find.text('Docs — Firefox'));
    await t.pumpAndSettle();
    await t.tap(find.text('Close'));
    await t.pumpAndSettle();
    expect(sent.last, 'feed:desktop:windows:win:close:0xa1');

    await t.longPress(find.text('Cider').first);
    await t.pumpAndSettle();
    expect(find.text('Minimize'), findsNothing, reason: 'it is minimized already');
    await t.tap(find.text('Show'));
    await t.pumpAndSettle();
    expect(sent.last, 'feed:desktop:windows:win:focus:0xb2');
  });

  testWidgets('a short dock shows icons and a letter for apps without one', (t) async {
    final s = _state([]);
    await t.pumpWidget(_host(desktopFeed(_tile('desktop:windows', h: 2), s), size: const Size(460, 120)));
    expect(find.text('C'), findsOneWidget);
    expect(find.text('Docs — Firefox'), findsNothing);
  });

  testWidgets('clipboard: tap copies on the PC, the menu pastes', (t) async {
    final sent = <String>[];
    final s = _state(sent);
    await t.pumpWidget(_host(desktopFeed(_tile('desktop:clipboard'), s)));
    await t.tap(find.text('hello'));
    expect(sent.last, 'feed:desktop:clipboard:clip:7');
    await t.longPress(find.text('hello'));
    await t.pumpAndSettle();
    await t.tap(find.text('Paste on the PC'));
    await t.pumpAndSettle();
    expect(sent.last, 'feed:desktop:clipboard:clip:paste:7');
  });

  testWidgets('presenter: next, previous, black', (t) async {
    final sent = <String>[];
    final s = _state(sent);
    await t.pumpWidget(_host(desktopFeed(_tile('desktop:presenter'), s)));
    await t.tap(find.text('Next'));
    await t.tap(find.byIcon(Icons.chevron_left_rounded));
    await t.tap(find.text('Black'));
    expect(sent.where((m) => m.startsWith('feed:desktop:presenter:')).toList(), [
      'feed:desktop:presenter:pres:next',
      'feed:desktop:presenter:pres:prev',
      'feed:desktop:presenter:pres:black',
    ]);
  });

  test('the talk clock runs and resets', () async {
    final c = TalkClock.instance..reset();
    expect(c.text, '00:00');
    c.toggle();
    expect(c.running, isTrue);
    c.toggle();
    expect(c.running, isFalse);
    c.reset();
    expect(c.elapsed, Duration.zero);
  });

  test('a brightness slider is not taken for PC audio', () {
    expect(audioTarget('brightness', 'Built-in display'), isNull);
    expect(audioTarget('brightness', 'DELL U2720Q'), isNull);
  });
}
