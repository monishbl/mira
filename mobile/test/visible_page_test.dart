// PC stats are only sampled while a page showing them can be seen: from the
// first layout on, on sub-pages and in Smart Stacks, not under the
// screensaver, dark for the PC, or with the app hidden.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart';
import 'package:mira/main.dart';

Map<String, dynamic> _t(String id, Object kind) => {'id': id, 'x': 1, 'y': 0, 'w': 2, 'h': 2, 'label': id, 'icon': null, 'kind': kind};
const _stat = {'Stat': {'metric': 'cpu'}};

void main() {
  late List<bool> watch;

  Future<DeckState> deck(WidgetTester tester, List<Map<String, dynamic>> pages, {List<List<String>> parents = const []}) async {
    watch = [];
    shownPage.clear();
    final s = DeckState()
      ..statsToSink = true
      ..pressSink = (m) {
        if (!m.startsWith('msg:')) return;
        if (jsonDecode(m.substring(4)) case {'WatchStats': {'on': final bool on}}) watch.add(on);
      };
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    // The layout comes after the screen is up, as with a real PC.
    await tester.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: DeckScreen(state: s, autoStart: false)));
    s.applyMessage({'PageParents': {'links': parents}});
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': pages}});
    await tester.pump(const Duration(milliseconds: 100));
    return s;
  }

  Future<void> frames(WidgetTester tester, [int ms = 1200]) async {
    for (var t = 0; t < ms; t += 16) {
      await tester.pump(const Duration(milliseconds: 16));
    }
  }

  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 20));
  }

  testWidgets('a Stat on the first page is watched without any swipe', (tester) async {
    await deck(tester, [{'id': 'one', 'name': 'One', 'tiles': [_t('s', _stat)]}]);
    expect(watch.last, isTrue);
    await done(tester);
  });

  testWidgets('a Stat inside a Smart Stack counts', (tester) async {
    await deck(tester, [{'id': 'one', 'name': 'One', 'tiles': [_t('s', {'Stack': {'items': ['Clock', _stat]}})]}]);
    expect(watch.last, isTrue);
    await done(tester);
  });

  testWidgets('swiping down to a sub-page with a Stat, and back', (tester) async {
    await deck(tester, [
      {'id': 'one', 'name': 'One', 'tiles': [_t('c', 'Clock')]},
      {'id': 'sub', 'name': 'Sub', 'tiles': [_t('s', _stat)]},
    ], parents: [['sub', 'one']]);
    expect(watch.last, isFalse);
    await tester.flingFrom(const Offset(700, 300), const Offset(0, -250), 1500);
    await frames(tester);
    expect(shownPage['one'], 'sub');
    expect(watch.last, isTrue);
    await tester.flingFrom(const Offset(700, 100), const Offset(0, 250), 1500);
    await frames(tester);
    expect(watch.last, isFalse);
    await done(tester);
  });

  testWidgets('off under the screensaver, dark for the PC and with the app hidden; on again after', (tester) async {
    final s = await deck(tester, [{'id': 'one', 'name': 'One', 'tiles': [_t('s', _stat)]}]);
    expect(watch.last, isTrue);
    watch.clear();
    expand(tester.element(find.byType(DeckScreen)), s, 'clock', saver: true);
    await frames(tester);
    expect(watch, [false]);
    await tester.tapAt(const Offset(457, 200));
    await frames(tester);
    expect(watch, [false, true]);

    s.applyMessage({'Presence': {'state': 'Locked'}});
    await tester.pump();
    expect(s.pcDark.value, isTrue);
    expect(watch.last, isFalse);
    s.applyMessage({'Presence': {'state': 'Active'}});
    await tester.pump();
    expect(watch, [false, true, false, true]);

    for (final st in [AppLifecycleState.inactive, AppLifecycleState.hidden]) {
      tester.binding.handleAppLifecycleStateChanged(st);
    }
    expect(watch.last, isFalse);
    // A new session while hidden doesn't switch them on.
    s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
    expect(watch.last, isFalse);
    for (final st in [AppLifecycleState.inactive, AppLifecycleState.resumed]) {
      tester.binding.handleAppLifecycleStateChanged(st);
    }
    expect(watch.last, isTrue);
    await done(tester);
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
  });
}
