// Sheets and menus grow out of what was touched and close back into it
// (rise when there's nothing to come from); the long-press menu's drawn
// size choices; new widgets at their natural size.
//
// `MIRA_SHOTS=DIR flutter test test/morph_test.dart` also writes key frames
// (open start / mid / end, close mid) as PNGs to DIR.
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/context_menu.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/grid.dart';
import 'package:mira/main.dart';
import 'package:mira/morph.dart';
import 'package:mira/side_menu.dart';
import 'package:mira/tiles.dart';
import 'package:mira/wsheets.dart';

final _shots = Platform.environment['MIRA_SHOTS'];

Future<void> _loadFonts() async {
  Future<void> own(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      loader.addFont(Future.value(ByteData.sublistView(File('assets/fonts/$f').readAsBytesSync())));
    }
    await loader.load();
  }

  await own('Inter', ['Inter-Regular.ttf', 'Inter-Medium.ttf', 'Inter-SemiBold.ttf', 'Inter-Bold.ttf']);
  final icons = File('${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf');
  if (icons.existsSync()) {
    await (FontLoader('MaterialIcons')..addFont(Future.value(ByteData.sublistView(icons.readAsBytesSync())))).load();
  }
}

/// Writes the screen to `MIRA_SHOTS/name.png` (when set).
Future<void> _shot(WidgetTester tester, String name) async {
  final dir = _shots;
  if (dir == null) return;
  final el = tester.binding.rootElement!;
  await tester.runAsync(() async {
    final img = await captureImage(el);
    final png = await img.toByteData(format: ui.ImageByteFormat.png);
    File('$dir/$name.png')
      ..createSync(recursive: true)
      ..writeAsBytesSync(png!.buffer.asUint8List());
    img.dispose();
  });
}

RenderMorph _morph(WidgetTester tester) => tester.renderObject<RenderMorph>(find.byType(MorphFrom));

/// Where the morph's content is drawn now (its box through its transform).
Rect _drawn(WidgetTester tester) {
  final r = _morph(tester);
  final child = (r as RenderProxyBox).child!;
  return MatrixUtils.transformRect(child.getTransformTo(null), Offset.zero & child.size);
}

Future<void> _phone(WidgetTester tester) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
}

void main() {
  setUpAll(_loadFonts);

  group('sizes', () {
    test('size choices: the shapes at or above the minimum that fit, current added', () {
      expect(sizeChoices('Button', 8, 4, (1, 1)), [(1, 1), (2, 1), (1, 2), (2, 2), (4, 2), (4, 4)]);
      expect(sizeChoices('Clock', 8, 4, (4, 2)), [(2, 1), (2, 2), (4, 2), (4, 4)]);
      expect(sizeChoices('NowPlaying', 8, 4, (2, 2)), [(2, 2), (4, 2), (4, 4)]);
      expect(sizeChoices('NowPlaying', 8, 4, (3, 3)), [(2, 2), (4, 2), (3, 3), (4, 4)], reason: 'an odd current size shows (highlighted)');
      expect(sizeChoices('NowPlaying', 4, 2, (2, 2)), [(2, 2), (4, 2)], reason: 'never bigger than the grid');
    });

    TileDef t(String id, int x, int y, int w, int h, [String kind = 'Button']) => TileDef(id, x, y, w, h, id, null, kind, null);

    test('natural size: the catalog size, at least the minimum, at most the grid', () {
      expect(naturalSize('Button', 1, 1, 8, 4), (1, 1));
      expect(naturalSize('NowPlaying', 1, 1, 8, 4), (2, 2));
      expect(naturalSize('Weather', 12, 6, 8, 4), (8, 4));
    });

    test('natural spot: at its size covering the tapped cell, else the first free', () {
      final tiles = [t('a', 0, 0, 1, 1), t('b', 1, 0, 2, 1), t('big', 0, 1, 4, 3, 'NowPlaying')];
      expect(naturalSpot(tiles, 'Button', 1, 1, 8, 4), (3, 0, 1, 1));
      expect(naturalSpot(tiles, 'Clock', 4, 2, 8, 4, at: (6, 3)), (4, 2, 4, 2), reason: 'covers the tapped cell');
      expect(naturalSpot(tiles, 'Clock', 4, 2, 8, 4, at: (5, 0)), (4, 0, 4, 2));
    });

    test('natural spot: no room at its size → the largest free area, cut to it', () {
      final tiles = [t('a', 0, 0, 4, 4, 'NowPlaying'), t('b', 4, 0, 4, 2, 'Clock'), t('c', 4, 2, 2, 2, 'Weather')];
      // Only a 2×2 is left; a 4×2 clock is cut to 2×2 (≥ its 2×1 minimum).
      expect(naturalSpot(tiles, 'Clock', 4, 2, 8, 4), (6, 2, 2, 2));
      // A 4×4 music widget's minimum is 2×2: fits the same way.
      expect(naturalSpot(tiles, 'NowPlaying', 4, 4, 8, 4, at: (7, 3)), (6, 2, 2, 2));
      final full = [...tiles, t('d', 6, 2, 2, 2, 'Weather')];
      expect(naturalSpot(full, 'Button', 1, 1, 8, 4), isNull);
    });
  });

  group('origin-aware sheets', () {
    Future<void> app(WidgetTester tester, {required void Function(BuildContext) onTap, Key? key}) async {
      await _phone(tester);
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: Colors.black, fontFamily: 'Inter'),
        home: Scaffold(
          body: Stack(
            children: [
              Positioned(
                left: 60,
                top: 260,
                width: 120,
                height: 80,
                child: Builder(
                  builder: (context) => GestureDetector(
                    key: key ?? const ValueKey('origin'),
                    onTap: () => onTap(context),
                    child: const ColoredBox(color: Color(0xFF3A3A3C), child: Center(child: Text('Open'))),
                  ),
                ),
              ),
            ],
          ),
        ),
      ));
      LastTouch.install();
    }

    var builds = 0;
    Widget body(BuildContext context) {
      builds++;
      return WSheet(title: 'Sound', children: [WGroup(children: [const SizedBox(height: 120)])]);
    }

    testWidgets('a card grows out of the tapped widget and shrinks back into it', (tester) async {
      builds = 0;
      await app(tester, onTap: (c) => showCard<void>(c, builder: body));
      final origin = tester.getRect(find.byKey(const ValueKey('origin')));
      await tester.tap(find.byKey(const ValueKey('origin')));
      await tester.pump(); // pushed
      await tester.pump(const Duration(milliseconds: 16));
      expect(_morph(tester).mode, MorphMode.grow);
      expect(_morph(tester).originRect, origin);
      // First frames: drawn over the origin, about its size.
      final start = _drawn(tester);
      expect((start.center - origin.center).distance, lessThan(40), reason: 'starts where the finger was');
      expect(start.width, lessThan(origin.width * 2.6));
      await _shot(tester, 'card-open-0-start');
      await tester.pump(const Duration(milliseconds: 90));
      final mid = _drawn(tester);
      await _shot(tester, 'card-open-1-mid');
      expect(mid.center.dx, greaterThan(start.center.dx), reason: 'on its way to the right edge');
      await tester.pump(const Duration(milliseconds: 600));
      expect(_morph(tester).mode, MorphMode.rest);
      await _shot(tester, 'card-open-2-end');
      final end = _drawn(tester);
      expect(end.right, closeTo(915 - 10, 1));
      // Built once: the motion repaints, it doesn't rebuild.
      expect(builds, 1, reason: 'no rebuild per frame');

      // Close: back into the origin.
      Navigator.of(tester.element(find.text('Sound'))).pop();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 150));
      expect(_morph(tester).mode, MorphMode.grow);
      final closing = _drawn(tester);
      await _shot(tester, 'card-close-1-mid');
      expect((closing.center - origin.center).distance, lessThan((end.center - origin.center).distance), reason: 'heading back');
      expect(closing.width, lessThan(end.width));
      await tester.pump(const Duration(milliseconds: 300));
      expect(find.text('Sound'), findsNothing);
      expect(builds, 1);
    });

    testWidgets('no recent touch: a gentle rise', (tester) async {
      late BuildContext ctx;
      await app(tester, onTap: (c) => ctx = c);
      await tester.tap(find.byKey(const ValueKey('origin')));
      await tester.pump();
      LastTouch.when = null; // opened by a timer, say
      showCard<void>(ctx, builder: body);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 40));
      expect(_morph(tester).mode, MorphMode.rise);
      await tester.pump(const Duration(milliseconds: 700));
      expect(_morph(tester).mode, MorphMode.rest);
    });

    testWidgets('origin removed while the card is up: it closes with a rise', (tester) async {
      final show = ValueNotifier(true);
      await _phone(tester);
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          body: ValueListenableBuilder<bool>(
            valueListenable: show,
            builder: (context, on, _) => Stack(children: [
              if (on)
                Positioned(
                  left: 60,
                  top: 260,
                  width: 120,
                  height: 80,
                  child: GestureDetector(
                    key: const ValueKey('origin'),
                    onTap: () => showCard<void>(context, builder: body),
                    child: const ColoredBox(color: Colors.grey),
                  ),
                ),
            ]),
          ),
        ),
      ));
      LastTouch.install();
      await tester.tap(find.byKey(const ValueKey('origin')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 700));
      show.value = false; // e.g. the widget was removed
      await tester.pump();
      Navigator.of(tester.element(find.text('Sound'))).pop();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      expect(_morph(tester).mode, MorphMode.rise);
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Sound'), findsNothing);
    });

    testWidgets('bottom sheet and popup grow from the touch too', (tester) async {
      await app(tester, onTap: (c) => showSheet<void>(c, builder: (_) => const SizedBox(height: 160, child: Center(child: Text('Sheet')))));
      final origin = tester.getRect(find.byKey(const ValueKey('origin')));
      await tester.tap(find.byKey(const ValueKey('origin')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));
      expect(_morph(tester).originRect, origin);
      await tester.pump(const Duration(milliseconds: 700));
      expect(_morph(tester).mode, MorphMode.rest);
      // Drag down to close.
      await tester.drag(find.text('Sheet'), const Offset(0, 300));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Sheet'), findsNothing);
    });
  });

  group('deck', () {
    DeckState deck(List<String> sent) {
      final s = DeckState()..editSink = sent.add;
      s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
      s.applyMessage({
        'Layout': {
          'form': 'phone', 'cols': 8, 'rows': 4,
          'pages': [
            {'id': 'one', 'name': 'One', 'tiles': [
              {'id': 'clock', 'x': 0, 'y': 0, 'w': 4, 'h': 2, 'label': 'Clock', 'icon': null, 'kind': 'Clock'},
              {'id': 'a', 'x': 4, 'y': 0, 'w': 1, 'h': 1, 'label': 'A', 'icon': 'bolt', 'kind': 'Button'},
            ]},
          ],
        }
      });
      return s;
    }

    Future<void> pumpDeck(WidgetTester tester, DeckState s) async {
      await _phone(tester);
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
        home: DeckScreen(state: s, autoStart: false),
      ));
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 20));
      }
    }

    testWidgets('long-press menu: sizes drawn as shapes; tap one resizes with a spring', (tester) async {
      final sent = <String>[];
      final s = deck(sent);
      await pumpDeck(tester, s);
      final tile = tester.getRect(find.byKey(const ValueKey('clock')));
      await tester.longPressAt(tile.center);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));
      // The menu grows out of the widget.
      expect(_morph(tester).mode, MorphMode.grow);
      expect(_morph(tester).originRect!.center.dx, closeTo(tile.center.dx, 2));
      await _shot(tester, 'menu-open-0-start');
      await tester.pump(const Duration(milliseconds: 90));
      await _shot(tester, 'menu-open-1-mid');
      await tester.pump(const Duration(milliseconds: 600));
      await _shot(tester, 'menu-open-2-end');
      expect(find.byType(SizeChoices), findsOneWidget);
      // Clock: 2×1 up; 4×2 is current.
      final chips = find.bySemanticsLabel(RegExp(r'^Size \d by \d$'));
      expect(chips, findsNWidgets(4));
      final choices = tester.widget<SizeChoices>(find.byType(SizeChoices));
      expect([for (final c in choices.shapes) (c.$1, c.$2)], [(2, 1), (2, 2), (4, 2), (4, 4)]);
      expect(choices.current, (4, 2));
      expect(choices.shapes.every((c) => c.$3), isTrue, reason: 'all have room on this screen');
      expect(find.text('Small'), findsNothing, reason: 'no text list of sizes any more');
      // Tap 2×2.
      await tester.tap(find.bySemanticsLabel('Size 2 by 2'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 120));
      await _shot(tester, 'menu-close-resize-mid');
      final edit = sent.lastWhere((e) => e.contains('clock'));
      expect(edit, contains('"w":2'));
      expect(edit, contains('"h":2'));
      // The tile springs to its new size (mid-way it's in between).
      final mid = tester.getRect(find.byKey(const ValueKey('clock')));
      expect(mid.width, lessThan(tile.width));
      for (var i = 0; i < 40; i++) {
        await tester.pump(const Duration(milliseconds: 20));
      }
      await _shot(tester, 'menu-close-resize-end');
      final end = tester.getRect(find.byKey(const ValueKey('clock')));
      expect(end.width, closeTo(tile.width / 2 - 4, 8));
      expect(tester.takeException(), isNull);
    });

    testWidgets('side menu slides without rebuilding itself every frame; back closes it', (tester) async {
      final sent = <String>[];
      final s = deck(sent);
      await pumpDeck(tester, s);
      var menuBuilds = 0;
      debugOnRebuildDirtyWidget = (e, _) {
        if (e.widget is SideMenu) menuBuilds++;
      };
      addTearDown(() => debugOnRebuildDirtyWidget = null);
      await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
      var frames = 0;
      for (var i = 0; i < 30; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        frames++;
        if (i == 4) await _shot(tester, 'side-open-1-mid');
      }
      await _shot(tester, 'side-open-2-end');
      expect(find.text('SCREENS'), findsOneWidget);
      expect(menuBuilds, lessThan(frames ~/ 4), reason: 'built when opened, not per frame ($menuBuilds builds / $frames frames)');
      // Back closes the top thing: the menu.
      await tester.binding.handlePopRoute();
      for (var i = 0; i < 80; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(find.text('SCREENS'), findsNothing);
    });

    testWidgets('drag the side menu: it follows the finger and settles on a spring', (tester) async {
      final sent = <String>[];
      final s = deck(sent);
      await pumpDeck(tester, s);
      final g = await tester.startGesture(const Offset(8, 200));
      await tester.pump();
      await g.moveBy(const Offset(60, 0));
      await tester.pump();
      await g.moveBy(const Offset(60, 0));
      await tester.pump();
      // Part-way open, under the finger.
      final panel = find.byType(SideMenu);
      expect(panel, findsOneWidget);
      final x = tester.getRect(panel).right;
      expect(x, greaterThan(30), reason: 'follows the finger');
      expect(x, lessThan(915 / 2 - 20));
      await g.moveBy(const Offset(120, 0));
      await g.up();
      for (var i = 0; i < 40; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
      expect(tester.getRect(panel).left, closeTo(0, 0.5), reason: 'settled open');
    });

    testWidgets('picker: a tap adds at the natural size', (tester) async {
      final sent = <String>[];
      final s = deck(sent);
      s.applyMessage({'Catalog': [
        {'id': 'wx', 'name': 'Weather', 'category': 'Info', 'icon': null, 'kind': 'Weather', 'w': 2, 'h': 2},
      ]});
      s.editing = true;
      await pumpDeck(tester, s);
      // Tap an empty cell (bottom right): the picker grows from it.
      final grid = tester.getRect(find.byType(DeckGrid));
      await tester.tapAt(Offset(grid.right - 20, grid.bottom - 20));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 16));
      expect(_morph(tester).mode, MorphMode.grow);
      expect(_morph(tester).originRect!.contains(Offset(grid.right - 20, grid.bottom - 20)), isTrue);
      await _shot(tester, 'picker-open-0-start');
      await tester.pump(const Duration(milliseconds: 100));
      await _shot(tester, 'picker-open-1-mid');
      await tester.pump(const Duration(milliseconds: 600));
      final name = tester.getRect(find.text('Weather').last);
      await tester.tapAt(Offset(name.center.dx, name.top - 40));
      await tester.pump(const Duration(milliseconds: 500));
      final add = jsonDecode(sent.lastWhere((e) => e.contains('AddAt')))['AddAt'] as Map;
      expect([add['x'], add['y'], add['w'], add['h']], [6, 2, 2, 2], reason: 'its own 2×2, covering the tapped cell');
    });
  });
}
