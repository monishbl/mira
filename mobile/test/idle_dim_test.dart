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
