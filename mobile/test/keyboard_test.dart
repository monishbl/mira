// Mira's keyboard: what reaches the PC for taps, shifts, shortcuts, accents,
// cursor swipes and other scripts. Also renders previews at 115% text.
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/keyboard.dart';
import 'package:mira/keyboard_layouts.dart';
import 'package:mira/tiles.dart';
import 'package:shared_preferences/shared_preferences.dart';

class RecSink extends KeySink {
  RecSink(this.out);
  final List<String> out;
  @override
  void text(String t) => out.add('text:$t');
  @override
  void combo(String c) => out.add('combo:$c');
}

Future<void> _fonts() async {
  final dir = '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  final l = FontLoader('Roboto');
  for (final f in ['Roboto-Regular.ttf', 'Roboto-Medium.ttf', 'Roboto-Bold.ttf']) {
    l.addFont(Future.value(ByteData.sublistView(File('$dir/$f').readAsBytesSync())));
  }
  await l.load();
  final i = FontLoader('MaterialIcons')
    ..addFont(Future.value(ByteData.sublistView(File('$dir/MaterialIcons-Regular.otf').readAsBytesSync())));
  await i.load();
}

Future<void> _pump(WidgetTester t, List<String> out, List<String> langs) async {
  SharedPreferences.setMockInitialValues({'kb_layouts': langs, 'kb_current': 0});
  t.view.physicalSize = const Size(915, 412) * 2.5;
  t.view.devicePixelRatio = 2.5;
  addTearDown(t.view.reset);
  await t.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
    builder: (c, w) => MediaQuery(data: MediaQuery.of(c).copyWith(textScaler: const TextScaler.linear(1.15)), child: w!),
    home: Scaffold(
      body: Align(
        alignment: Alignment.bottomCenter,
        child: Padding(padding: const EdgeInsets.all(12), child: MiraKeyboard(sink: RecSink(out), height: 264)),
      ),
    ),
  ));
  await t.pump(const Duration(milliseconds: 50));
  await t.pump(const Duration(milliseconds: 50));
}

Future<void> _tap(WidgetTester t, String label) async {
  await t.tap(find.text(label).last);
  await t.pump(const Duration(milliseconds: 30));
}

void main() {
  setUpAll(_fonts);
  setUp(() => WidgetController.hitTestWarningShouldBeFatal = true);

  testWidgets('letters, shift, shortcuts, enter, backspace', (t) async {
    final out = <String>[];
    await _pump(t, out, ['en']);
    await _tap(t, 'h');
    await t.tap(find.byIcon(Icons.arrow_upward_rounded));
    await t.pump(const Duration(milliseconds: 400));
    await _tap(t, 'I'); // shifted row shows capitals
    await _tap(t, 'i'); // shift was one-shot
    await _tap(t, 'Ctrl');
    await _tap(t, 'c');
    await _tap(t, 'Ctrl');
    await _tap(t, 'Alt');
    await t.tap(find.byIcon(Icons.keyboard_return_rounded));
    await t.pump(const Duration(milliseconds: 30));
    final g = await t.startGesture(t.getCenter(find.byIcon(Icons.backspace_outlined)));
    await t.pump(const Duration(milliseconds: 20));
    await g.up();
    expect(out, ['text:h', 'text:I', 'text:i', 'combo:ctrl+c', 'combo:ctrl+alt+enter', 'combo:backspace']);
  });

  testWidgets('Russian: letters as text, Ctrl+С is Ctrl+C', (t) async {
    final out = <String>[];
    await _pump(t, out, ['ru', 'en']);
    await _tap(t, 'п');
    await _tap(t, 'Ctrl');
    await _tap(t, 'с'); // Cyrillic es sits on the US "c" key
    expect(out, ['text:п', 'combo:ctrl+c']);
    // 🌐 switches to English
    await t.tap(find.byIcon(Icons.language_rounded).last);
    await t.pump(const Duration(milliseconds: 30));
    expect(find.text('English'), findsOneWidget);
  });

  testWidgets('long-press accents, symbols page, space swipe', (t) async {
    final out = <String>[];
    await _pump(t, out, ['fr']);
    final e = await t.startGesture(t.getCenter(find.text('e').last));
    await t.pump(const Duration(milliseconds: 500));
    await e.moveBy(const Offset(42, 0)); // slide to the 2nd alternate
    await t.pump(const Duration(milliseconds: 30));
    await e.up();
    await t.pump(const Duration(milliseconds: 30));
    expect(out.last, 'text:é');
    await _tap(t, '?123');
    await _tap(t, '@');
    expect(out.last, 'text:@');
    await _tap(t, 'ABC');
    final sp = await t.startGesture(t.getCenter(find.text('Français')));
    for (var i = 0; i < 6; i++) {
      await sp.moveBy(const Offset(10, 0));
      await t.pump(const Duration(milliseconds: 16));
    }
    await sp.up();
    expect(out.where((o) => o == 'combo:right').length, 4);
    expect(out.contains('text: '), isFalse, reason: 'a swipe is not a space');
  });

  test('device languages pick layouts', () {
    expect(defaultLayouts(['hi', 'en']), ['hi', 'en']);
    expect(defaultLayouts(['ru']), ['ru', 'en']);
    expect(defaultLayouts(['fi', 'sv']), ['sv']);
    expect(defaultLayouts(['zh']), ['en']);
    for (final l in layouts) {
      expect(l.keys.length, 3, reason: l.id);
      expect(l.shiftKeys.map((r) => r.length), l.keys.map((r) => r.length), reason: '${l.id} shift rows match');
    }
  });

  for (final id in ['en', 'de', 'ru', 'hi', 'ar', 'el']) {
    testWidgets('preview $id', (t) async {
      await _pump(t, [], [id, 'en']);
      expect(t.takeException(), isNull);
      await expectLater(find.byType(MiraKeyboard), matchesGoldenFile('goldens/keyboard-$id.png'));
    });
  }
}
