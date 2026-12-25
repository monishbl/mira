// The idle countdown ends in the screensaver whatever is open: over a sheet
// (which keeps what was typed), another page, or after leaving edit mode.
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart';
import 'package:mira/main.dart';
import 'package:mira/wsheets.dart';

import 'support/sample_deck.dart';

/// The screensaver's fade, 0..1 (null: it isn't fading).
double? fade(WidgetTester tester) {
  final o = find.descendant(of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded'), matching: find.byType(Opacity));
  return o.evaluate().isEmpty ? null : (o.evaluate().first.widget as Opacity).opacity;
}

/// The screensaver's view, as laid out.
Size saverSize(WidgetTester tester) => tester.getSize(find.descendant(
  of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded').last,
  matching: find.byWidgetPredicate((w) => w is MorphView),
).last);

void main() {
  setUpAll(loadTestFonts);
  setUp(() {
    clockNow = () => DateTime(2026, 11, 27, 14);
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (_) async => null);
  });
  tearDown(() {
    clockNow = DateTime.now;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
  });

  Future<DeckState> deck(WidgetTester tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = sampleDeck()
      ..pressSink = (_) {}
      ..editSink = (_) {}
      ..dimAfter = 30;
    await tester.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 100));
    return s;
  }

  Future<void> frames(WidgetTester tester, [int ms = 1500]) async {
    for (var t = 0; t < ms; t += 16) {
      await tester.pump(const Duration(milliseconds: 16));
    }
  }

  Future<void> idle(WidgetTester tester) async {
    await tester.pump(const Duration(seconds: 31));
    await frames(tester);
  }

  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 40));
  }

  testWidgets('over a sheet: dims, wakes to the sheet with its text, and dims again', (tester) async {
    await deck(tester);
    askText(tester.element(find.byType(DeckGrid).first), 'Rename', '');
    await frames(tester);
    await tester.enterText(find.byType(TextField), 'half a wo');
    await tester.tapAt(tester.getCenter(find.text('Rename'))); // a touch: the countdown starts here
    for (var round = 0; round < 2; round++) {
      expect(saverOn, isFalse);
      await idle(tester);
      expect(saverOn, isTrue, reason: 'round $round');
      await tester.tapAt(const Offset(457, 200));
      await frames(tester);
      expect(saverOn, isFalse);
      expect(find.text('half a wo'), findsOneWidget);
    }
    expect(homeOut.value, 0);
    await done(tester);
  });

  testWidgets('over a view with a sheet on it: the view is as it was after', (tester) async {
    final s = await deck(tester);
    expand(tester.element(find.byType(DeckScreen)), s, 'weather');
    await frames(tester);
    expect(homeOut.value, closeTo(1, 0.01));
    askText(tester.element(find.byType(DeckGrid, skipOffstage: false).first), 'Rename', 'x');
    await frames(tester);
    await tester.tapAt(tester.getCenter(find.text('Rename')));
    await idle(tester);
    expect(saverOn, isTrue);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(saverOn, isFalse);
    expect(find.text('Rename'), findsOneWidget);
    expect(homeOut.value, closeTo(1, 0.01), reason: 'Home stays hidden behind the view');
    await done(tester);
  });

  testWidgets('over another page', (tester) async {
    await deck(tester);
    Navigator.of(tester.element(find.byType(DeckGrid).first)).push(MaterialPageRoute<void>(builder: (_) => const Scaffold(body: Text('another page'))));
    await frames(tester);
    await tester.tapAt(const Offset(400, 300));
    await idle(tester);
    expect(saverOn, isTrue);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(find.text('another page'), findsOneWidget);
    await done(tester);
  });

  testWidgets('edit mode ends', (tester) async {
    final s = await deck(tester);
    s.setEditing(true);
    await frames(tester, 300);
    await idle(tester);
    expect(s.editing, isFalse);
    expect(saverOn, isTrue);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    await done(tester);
  });

  /// Goes idle and checks it fades in at full size, never as a tile.
  Future<void> fadesIn(WidgetTester tester) async {
    final seen = <double>[];
    await tester.pump(const Duration(seconds: 31));
    for (var i = 0; i < 90; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      final f = fade(tester);
      if (f == null) continue;
      seen.add(f);
      expect(saverSize(tester), const Size(915, 412), reason: 'full size from the first frame');
    }
    expect(seen.where((f) => f > 0.05 && f < 0.95), isNotEmpty, reason: 'it fades');
    expect(seen.last, closeTo(1, 0.01));
    expect(saverOn, isTrue);
  }

  testWidgets('on another screen: fades in over it, and wakes to that screen', (tester) async {
    await deck(tester);
    final pager = tester.widget<PageView>(find.byType(PageView).first).controller!;
    pager.jumpToPage(1);
    await frames(tester);
    await tester.tapAt(const Offset(2, 2));
    for (var round = 0; round < 2; round++) {
      await fadesIn(tester);
      expect(pager.page, 1, reason: 'it does not go Home');
      expect(homeOut.value, 0);
      expect(homeFrozen.value, isTrue, reason: 'nothing redraws under it');
      await tester.tapAt(const Offset(457, 200));
      await frames(tester);
      expect(saverOn, isFalse);
      expect(pager.page, 1);
      expect(homeFrozen.value, isFalse);
    }
    await done(tester);
  });

  testWidgets('over settings: fades in at full size, wakes to settings', (tester) async {
    await deck(tester);
    Navigator.of(tester.element(find.byType(DeckGrid).first)).push(MaterialPageRoute<void>(builder: (_) => const Scaffold(body: Text('settings page'))));
    await frames(tester);
    await tester.tapAt(const Offset(400, 300));
    await fadesIn(tester);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(find.text('settings page'), findsOneWidget);
    await done(tester);
  });

  testWidgets('over an open card: fades in over it, and the card is there after', (tester) async {
    final s = await deck(tester);
    expand(tester.element(find.byType(DeckScreen)), s, 'notifs', card: const Text('the card'), content: GlobalKey());
    await frames(tester);
    await tester.tapAt(const Offset(457, 200));
    await tester.pump(const Duration(seconds: 31));
    await frames(tester);
    expect(saverOn, isTrue);
    expect(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded'), findsNWidgets(2), reason: 'over it, not instead of it');
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(saverOn, isFalse);
    expect(find.text('the card'), findsOneWidget);
    await done(tester);
  });

  testWidgets('with the menu open: it stays open under the fade', (tester) async {
    await deck(tester);
    await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
    await frames(tester);
    expect(find.text('Settings'), findsWidgets);
    await fadesIn(tester);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(saverOn, isFalse);
    expect(find.text('Settings'), findsWidgets);
    await done(tester);
  });

  testWidgets('on Home the widget itself still grows into it', (tester) async {
    final s = await deck(tester);
    expect(widgetAnchors[saverKind(s)]?.currentContext, isNotNull);
    await idle(tester);
    expect(saverOn, isTrue);
    expect(homeOut.value, closeTo(1, 0.01), reason: 'the seamless one, not the fade');
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(saverOn, isFalse);
    expect(homeOut.value, 0);
    await done(tester);
  });

  // ---- smart standby ----

  Map<String, dynamic> meeting(bool on) => {'Feed': {'id': 'meeting', 'feed': {'title': 'Zoom', 'status': 'In a meeting', 'items': [
    if (on) {'title': 'Mute', 'sub': '', 'trailing': '', 'accent': '', 'tap': 'mute', 'image': null},
  ]}}};
  Map<String, dynamic> discord(bool on) => {'Feed': {'id': 'discord', 'feed': {'title': 'Lounge', 'status': '1 in voice', 'items': [
    {'title': on ? 'Alex' : 'Saved', 'sub': '', 'trailing': '', 'accent': '', 'tap': on ? 'person:1:100:0' : 'join:1', 'image': null},
  ]}}};
  Map<String, dynamic> song(bool on) => {'NowPlaying': {'player': 'spotify', 'title': 'Low Tide', 'artist': 'Arden Vale', 'album': '', 'playing': on, 'position_ms': 0, 'length_ms': 243000, 'can_seek': true, 'art_key': null}};
  String showing(WidgetTester tester) => tester.widgetList<MorphView>(find.descendant(
    of: find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Expanded').last,
    matching: find.byType(MorphView),
  )).last.kind;

  test('what standby offers, what matters most first', () {
    final s = DeckState()..pressSink = (_) {};
    expect(standbyViews(s), ['clock']);
    s.applyMessage(song(true));
    s.applyMessage(discord(false));
    expect(standbyViews(s), ['music', 'clock'], reason: 'saved channels are not a call');
    s.applyMessage(discord(true));
    s.applyMessage(meeting(true));
    expect(standbyViews(s), ['meeting', 'discord', 'music', 'clock']);
    expect(standbyViews(s, open: 'weather'), ['meeting', 'discord', 'music', 'weather', 'clock']);
    clockNow = () => DateTime(2026, 11, 27, 23, 30);
    expect(standbyViews(s), ['clock'], reason: 'night');
  });

  testWidgets('swiping sideways goes through the views without waking; a tap wakes', (tester) async {
    final s = await deck(tester);
    s.applyMessage(song(true));
    s.applyMessage(discord(true));
    await tester.tapAt(const Offset(2, 2));
    await idle(tester);
    expect(saverOn, isTrue);
    expect(showing(tester), 'discord');
    for (final next in ['music', 'clock', 'discord']) {
      await tester.dragFrom(const Offset(600, 200), const Offset(-200, 0));
      await frames(tester, 700);
      expect(saverOn, isTrue);
      expect(showing(tester), next);
    }
    await tester.dragFrom(const Offset(300, 200), const Offset(200, 0));
    await frames(tester, 700);
    expect(showing(tester), 'clock');
    expect(tester.takeException(), isNull);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(saverOn, isFalse);
    await done(tester);
  });

  testWidgets('it follows what starts and ends; a short pause changes nothing', (tester) async {
    final s = await deck(tester);
    s.applyMessage(song(true));
    await tester.tapAt(const Offset(2, 2));
    await idle(tester);
    expect(showing(tester), 'music');
    s.applyMessage(meeting(true));
    await frames(tester, 700);
    expect(showing(tester), 'meeting');
    s.applyMessage(meeting(false));
    await tester.pump(const Duration(seconds: 16));
    await frames(tester, 700);
    expect(showing(tester), 'music');
    s.applyMessage(song(false));
    await tester.pump(const Duration(seconds: 5));
    s.applyMessage(song(true));
    await tester.pump(const Duration(seconds: 20));
    expect(showing(tester), 'music');
    s.applyMessage(song(false));
    await tester.pump(const Duration(seconds: 16));
    await frames(tester, 700);
    expect(showing(tester), 'clock');
    expect(saverOn, isTrue);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    await done(tester);
  });

  testWidgets('"Remove animations" keeps the decorative motion still', (tester) async {
    tester.platformDispatcher.accessibilityFeaturesTestValue = const FakeAccessibilityFeatures(disableAnimations: true);
    addTearDown(tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
    final s = await deck(tester);
    await tester.pump(const Duration(milliseconds: 100));
    s.setEditing(true);
    await frames(tester, 2000); // the edit bar and badges settle
    expect(tester.binding.hasScheduledFrame, isFalse, reason: 'no wobble');
    await done(tester);
  });
}
