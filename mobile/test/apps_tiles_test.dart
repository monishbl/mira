// Smart Stack (which widget it turns to), the app widgets (batteries,
// truck, Minecraft, meeting) at their gallery sizes, and the Tailscale
// address check.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/apps_tiles.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/tiles.dart';

// An 8×4 grid on a ~941×423 dp landscape phone (as tall_toggle_test).
const _gap = 12.0;
final _cw = (941 - 12 - _gap * 7) / 8, _ch = (423 - _gap * 3) / 4;
Size _cells(int w, int h) => Size(w * _cw + (w - 1) * _gap, h * _ch + (h - 1) * _gap);

TileDef _stack() => TileDef.fromJson({
  'id': 's', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': 'Smart Stack',
  'kind': {
    'Stack': {
      'items': [
        'NowPlaying',
        {'Feed': {'feed': 'meeting'}},
        'AiSessions',
        {'Feed': {'feed': 'github'}},
        'Clock',
      ],
    },
  },
});

Future<void> _show(WidgetTester t, Widget w, Size size) => t.pumpWidget(MaterialApp(
  home: Scaffold(backgroundColor: Colors.black, body: Center(child: SizedBox.fromSize(size: size, child: w))),
));

void main() {
  test('a Smart Stack tile carries its widgets', () {
    final s = _stack();
    expect(s.kind, 'Stack');
    expect([for (final i in s.stack) i.kind], ['NowPlaying', 'Feed', 'AiSessions', 'Feed', 'Clock']);
    expect(s.stack[1].metric, 'meeting');
    expect(s.stack[3].id, 's#3');
    expect(s.copy().stack.length, 5);
  });

  test('it turns to what matters most', () {
    final items = _stack().stack;
    expect(stackFocus(items), isNull);
    expect(stackFocus(items, playing: true), 0);
    expect(stackFocus(items, playing: true, ciFailing: true), 3);
    expect(stackFocus(items, playing: true, ciFailing: true, meeting: true), 1);
    expect(stackFocus(items, playing: true, meeting: true, aiAsk: true), 2);
    // A stack without that widget doesn't move for it.
    expect(stackFocus([items[4]], aiAsk: true, playing: true), isNull);
  });

  test('stack focus from feeds: failing checks and a meeting', () {
    final s = DeckState();
    final items = _stack().stack;
    expect(stackFocusOf(items, s), isNull);
    s.feeds = {
      'github': {'items': [{'title': 'PR', 'accent': 'red', 'trailing': '✗ checks'}]},
    };
    expect(stackFocusOf(items, s), 3);
    s.feeds = {...s.feeds, 'meeting': {'title': 'Zoom', 'items': [{'title': 'Mute', 'tap': 'mute'}]}};
    expect(stackFocusOf(items, s), 1);
  });

  test('batteries, telemetry and Minecraft are read only while on screen', () {
    TileDef feed(String f) => TileDef.fromJson({'id': f, 'x': 0, 'y': 0, 'w': 4, 'h': 2, 'kind': {'Feed': {'feed': f}}});
    expect(DeckState.showsLiveData(feed('peripherals')), isTrue);
    expect(DeckState.showsLiveData(feed('ets2')), isTrue);
    expect(DeckState.showsLiveData(feed('github')), isFalse);
    expect(DeckState.showsLiveData(_stack()), isFalse);
    final withTruck = TileDef.fromJson({'id': 's', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'kind': {'Stack': {'items': [{'Feed': {'feed': 'ets2'}}]}}});
    expect(DeckState.showsLiveData(withTruck), isTrue);
  });

  test('Tailscale addresses (kept from a Welcome only over USB)', () {
    for (final u in ['ws://100.64.0.1:7701/link', 'ws://100.78.140.29:7701/link', 'ws://[fd7a:115c:a1e0::5]:7701/link']) {
      expect(DeckState.isTailnetUrl(u), isTrue, reason: u);
    }
    for (final u in ['ws://192.168.1.5:7701/link', 'ws://100.128.0.1:7701/link', 'ws://[fd00::1]:7701/link', 'ws://100.63.0.1:7701/link']) {
      expect(DeckState.isTailnetUrl(u), isFalse, reason: u);
    }
  });

  testWidgets('app widgets fit their gallery sizes', (t) async {
    final s = DeckState()
      ..feeds = {
        'peripherals': {
          'title': 'Batteries', 'status': '3 devices',
          'items': [
            {'title': 'MX Master 3', 'sub': 'Mouse', 'trailing': '12%', 'accent': 'red', 'tap': 'kind:mouse'},
            {'title': 'K380', 'sub': 'Keyboard · charging', 'trailing': '80%', 'accent': 'green', 'tap': 'kind:keyboard'},
            {'title': 'Headset', 'sub': 'Headset', 'trailing': '', 'accent': '', 'tap': 'kind:headset'},
          ],
        },
        'ets2': {
          'title': 'Euro Truck Simulator 2', 'status': 'Driving',
          'items': [
            {'title': 'Speed', 'trailing': '84', 'sub': 'km/h · limit 80', 'accent': 'red'},
            {'title': 'Gear', 'trailing': '11', 'sub': '1290 rpm', 'accent': ''},
            {'title': 'Fuel', 'trailing': '9%', 'sub': '63 / 700 L', 'accent': 'red'},
            {'title': 'Job: Berlin → Praha', 'trailing': '242 km', 'sub': 'Cement', 'accent': 'blue'},
          ],
        },
        'minecraft': {
          'title': 'Minecraft', 'status': 'Online · 2 playing',
          'items': [
            {'title': 'My world', 'sub': '1.21.4 · 127.0.0.1:25565', 'trailing': '2/20', 'accent': 'green'},
            {'title': 'Steve'},
            {'title': 'Alex'},
          ],
        },
        'meeting': {
          'title': 'Zoom', 'status': 'In a meeting',
          'items': [
            {'title': 'Mute', 'tap': 'mute'},
            {'title': 'Camera', 'tap': 'camera'},
            {'title': 'Raise hand', 'tap': 'hand'},
            {'title': 'Leave', 'tap': 'leave', 'accent': 'red'},
          ],
        },
      };
    final sent = <String>[];
    s.pressSink = sent.add;
    for (final (feed, w, h, text) in [
      ('peripherals', 4, 2, '12%'),
      ('ets2', 4, 4, '84'),
      ('minecraft', 4, 3, 'Steve'),
      ('meeting', 4, 2, 'Leave'),
    ]) {
      final tile = TileDef.fromJson({'id': feed, 'x': 0, 'y': 0, 'w': w, 'h': h, 'kind': {'Feed': {'feed': feed}}});
      await _show(t, buildTile(tile, s), _cells(w, h));
      expect(find.text(text), findsOneWidget, reason: feed);
      expect(t.takeException(), isNull, reason: '$feed overflows');
    }
    await t.tap(find.byIcon(Icons.call_end_rounded));
    expect(sent.last, 'feed:meeting:leave');
  });

  testWidgets('a Smart Stack swipes and auto-rotates', (t) async {
    final s = DeckState()..stackAutoRotate = true;
    await _show(t, SmartStackTile(tile: _stack(), state: s), _cells(4, 4));
    expect(find.text('No meeting right now'), findsNothing);
    // A meeting starts: the stack turns to it.
    s.feeds = {'meeting': {'title': 'Zoom', 'status': 'In a meeting', 'items': [{'title': 'Mute', 'tap': 'mute'}]}};
    s.notifyListeners();
    await t.pumpAndSettle();
    expect(find.byIcon(Icons.mic_off_rounded), findsOneWidget);
    // Swiping up shows the next widget.
    await t.drag(find.byType(PageView), const Offset(0, -300));
    await t.pumpAndSettle();
    expect(find.byIcon(Icons.mic_off_rounded), findsNothing);
  });
}
