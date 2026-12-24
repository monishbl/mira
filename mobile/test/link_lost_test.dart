// The PC away, another PC, no PC: what stays on screen and what still works.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/away.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart' show fullOpen;
import 'package:mira/main.dart';
import 'package:mira/src/rust/api/client.dart' as link;
import 'package:shared_preferences/shared_preferences.dart';

import 'support/sample_deck.dart';

Map<String, dynamic> _t(String id, int x, Object kind) =>
    {'id': id, 'x': x, 'y': 0, 'w': 1, 'h': 2, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': kind};

final _layout = {
  'form': 'phone', 'cols': 8, 'rows': 4,
  'pages': [
    {'id': 'one', 'name': 'One', 'tiles': [_t('b', 1, 'Button'), _t('v', 2, 'Slider'), _t('timer', 4, 'Timer'), _t('st', 6, {'Stack': {'items': ['Clock', 'NowPlaying']}})]},
    {'id': 'sub', 'name': 'Sub', 'tiles': []},
  ],
};

link.LinkEvent _status(String? active) =>
    link.LinkEvent.status(active: active, usb: active == 'usb', lan: active == 'lan', host: null, tether: false, lanVia: active == 'lan' ? 'wifi' : '');

void main() {
  setUpAll(loadTestFonts);
  late List<String> sent, haptics;
  setUp(() {
    sent = [];
    haptics = [];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/feedback'), (c) async {
      haptics.add((c.arguments as Map)['kind'] as String);
      return null;
    });
  });
  tearDown(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/feedback'), null));

  Future<void> show(WidgetTester tester, DeckState s) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 100));
  }

  Future<void> done(WidgetTester tester, DeckState s) async {
    s.applyEvent(_status('usb')); // no reconnect or dark timers left
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 25));
  }

  bool dim(WidgetTester tester, String id) =>
      tester.widgetList<Dim>(find.descendant(of: find.byKey(ValueKey(id)), matching: find.byType(Dim))).any((d) => d.on);

  testWidgets('offline for a second: says so, dims the PC\'s tiles, refuses, and comes back', (tester) async {
    final s = DeckState()..pressSink = sent.add;
    s.applyEvent(_status('usb'));
    s.applyMessage({'Layout': _layout});
    s.applyMessage({'TileState': {'tile': 'v', 'state': {'Value': 0.5}}});
    await show(tester, s);
    s.applyEvent(_status(null));
    await tester.pump(const Duration(milliseconds: 900));
    expect(find.text('Reconnecting…'), findsNothing, reason: 'a hop between USB and Wi-Fi is no outage');
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('Reconnecting…'), findsOneWidget);
    expect([dim(tester, 'b'), dim(tester, 'v'), dim(tester, 'timer'), dim(tester, 'st')], [true, true, false, false], reason: 'timers and a stacked clock stay');

    sent.clear();
    haptics.clear();
    await tester.tap(find.byKey(const ValueKey('b')), warnIfMissed: false);
    await tester.pump(const Duration(milliseconds: 500));
    expect(haptics, ['bump']);
    await tester.drag(find.byKey(const ValueKey('v')), const Offset(0, -40), warnIfMissed: false);
    s
      ..slider('v', 0.9)
      ..system('DisplayOff')
      ..system('DndOn');
    expect(s.tileStates['v'], 0.5);
    expect(s.displayOff, isFalse);
    expect(s.pcDnd, isNull);
    s.setEditing(true);
    expect(s.editing, isFalse);
    expect(sent, isEmpty);

    // Takes a while: the capsule offers help.
    await tester.pump(const Duration(seconds: 10));
    expect(find.textContaining('Help'), findsOneWidget);

    s.applyEvent(_status('lan'));
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.textContaining('Can’t reach'), findsNothing);
    expect(dim(tester, 'b'), isFalse);
    await tester.tap(find.byKey(const ValueKey('b')));
    expect(sent.where((m) => m.contains(':b')), ['press:b', 'release:b']);
    await done(tester, s);
  });

  testWidgets('the tiles Home draws itself (music, weather) too, not the clock', (tester) async {
    final s = sampleDeck()..pressSink = sent.add;
    await show(tester, s);
    String id(String kind) => s.layout!.pages.first.tiles.firstWhere((t) => t.kind == kind).id;
    s.applyEvent(_status(null));
    await tester.pump(const Duration(milliseconds: 1100));
    expect([for (final k in ['NowPlaying', 'Weather', 'Clock']) dim(tester, id(k))], [true, true, false]);
    haptics.clear();
    await tester.tap(find.byKey(ValueKey(id('Weather'))), warnIfMissed: false);
    await tester.pump(const Duration(seconds: 1));
    expect(fullOpen.value, 0);
    expect(haptics, ['bump']);
    await done(tester, s);
  });

  testWidgets('a button held while the link goes still gets its release', (tester) async {
    final s = DeckState()..pressSink = sent.add;
    s.applyEvent(_status('usb'));
    s.applyMessage({'Layout': _layout});
    await show(tester, s);
    final g = await tester.startGesture(tester.getCenter(find.byKey(const ValueKey('b'))));
    await tester.pump(const Duration(milliseconds: 200));
    s.applyEvent(_status(null));
    await tester.pump(const Duration(milliseconds: 1200));
    expect(s.linkLost, isTrue);
    await g.up();
    expect(sent.where((m) => m.contains(':b')), ['press:b', 'release:b']);
    await done(tester, s);
  });

  group('one PC\'s deck', () {
    final a = base64Encode(List.filled(32, 1)), b = base64Encode(List.filled(32, 2));
    Future<DeckState> two({bool both = true}) async {
      SharedPreferences.setMockInitialValues({
        'pcs': jsonEncode([
          {'key': a, 'name': 'A', 'urls': <String>[]},
          if (both) {'key': b, 'name': 'B', 'urls': <String>[]},
        ]),
        'active_pc': a,
      });
      final s = DeckState()..pressSink = sent.add;
      await s.loadPcsForTest();
      expect(s.activePc, a);
      s.applyEvent(_status('usb'));
      s.applyMessage({'Layout': _layout});
      s.applyMessage({'PageParents': {'links': [['sub', 'one']]}});
      s.applyMessage({'TileState': {'tile': 'b', 'state': {'On': true}}});
      s.applyMessage({'NowPlaying': {'player': 'p', 'title': 'Song', 'artist': 'X', 'album': '', 'playing': true, 'position_ms': 0, 'length_ms': 1000, 'can_seek': false, 'art_key': null}});
      s.applyMessage({'Feed': {'id': 'github', 'feed': {'title': 'GitHub', 'status': null, 'items': <Object>[]}}});
      return s;
    }

    void expectClear(DeckState s) {
      expect(s.layout, isNull);
      expect(s.tileStates, isEmpty);
      expect(s.nowPlaying, isNull);
      expect(s.history, isEmpty);
      expect(s.feeds, isEmpty);
      expect(s.linkLost, isFalse);
    }

    testWidgets('forgetting the only PC shows the connect screen, and it stays lit', (tester) async {
      final s = await two(both: false);
      await show(tester, s);
      await s.forgetPc(a);
      await tester.pump(const Duration(milliseconds: 100));
      expectClear(s);
      expect(find.text('Looking for your PC…'), findsOneWidget);
      await tester.pump(const Duration(seconds: 25));
      expect(s.pcDark.value, isFalse);
      final prefs = await SharedPreferences.getInstance();
      expect(prefs.getKeys().where((k) => k.startsWith('layout:')), isEmpty);
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 25));
    });

    test('switching clears the old PC\'s deck; back again shows it from the cache', () async {
      final s = await two();
      await s.switchPc(b);
      expectClear(s);
      await s.switchPc(a);
      expect(s.layout!.pages.first.id, 'one');
      expect(s.linkLost, isTrue);
    });

    test('the cable is another paired PC: its key clears the deck', () async {
      final s = await two();
      s.applyEvent(link.LinkEvent.pcKey(key: base64Decode(a)));
      expect(s.layout, isNotNull, reason: 'the same PC again');
      s.applyEvent(link.LinkEvent.pcKey(key: base64Decode(b)));
      expectClear(s);
      expect(s.activePc, b);
    });

    testWidgets('a cold start shows the last deck, dimmed, until the PC answers', (tester) async {
      await two();
      await tester.pump(const Duration(milliseconds: 10));
      final s = DeckState()..pressSink = sent.add;
      await s.loadPcsForTest();
      s.showCachedLayoutForTest();
      expect(s.layout!.pages, hasLength(2));
      expect(s.isSubPage('sub'), isTrue);
      await show(tester, s);
      expect(find.text('Reconnecting…'), findsOneWidget);
      expect(dim(tester, 'b'), isTrue);
      expect(dim(tester, 'timer'), isFalse);
      s.time.countdown('timer').start(const Duration(minutes: 1));
      await tester.pump(const Duration(milliseconds: 100));
      s.applyEvent(_status('usb'));
      s.applyMessage({'Layout': _layout});
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.text('Reconnecting…'), findsNothing);
      expect(dim(tester, 'b'), isFalse);
      await done(tester, s);
    });

    test('a cache this version can\'t read is dropped', () async {
      SharedPreferences.setMockInitialValues({'pcs': jsonEncode([{'key': a, 'name': 'A', 'urls': <String>[]}]), 'active_pc': a, 'layout:$a': '{"layout": 5}'});
      final s = DeckState()..pressSink = sent.add;
      await s.loadPcsForTest();
      s.showCachedLayoutForTest();
      expect(s.layout, isNull);
      expect(s.linkLost, isFalse);
      expect((await SharedPreferences.getInstance()).getString('layout:$a'), isNull);
    });
  });
}
