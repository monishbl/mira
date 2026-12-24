// Screenshots of the AI message line, "New task" and "Needs you". Only with
// MIRA_SHOTS=<dir>; otherwise skipped.
import 'dart:io';
import 'dart:ui' as ui;

// ignore: deprecated_member_use (as every test here, until the move to material_ui)
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/ai_screen.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/steer.dart';
import 'package:mira/tiles.dart';
import 'package:mira/wsheets.dart';

final _dir = Platform.environment['MIRA_SHOTS'];

Future<void> _font(String family, List<String> files) async {
  final l = FontLoader(family);
  for (final f in files) {
    l.addFont(Future.value(ByteData.sublistView(File(f).readAsBytesSync())));
  }
  await l.load();
}

void main() {
  setUpAll(() async {
    if (_dir == null) return;
    await _font('MaterialIcons', ['${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf']);
    await _font('Inter', ['assets/fonts/Inter-Regular.ttf', 'assets/fonts/Inter-Medium.ttf', 'assets/fonts/Inter-SemiBold.ttf']);
    await _font('JetBrainsMono', ['assets/fonts/JetBrainsMono-Regular.ttf']);
  });

  for (final (name, size) in [('landscape', const Size(915, 412)), ('portrait', const Size(412, 915))]) {
    testWidgets('$name shots', (t) async {
      t.view.physicalSize = size * 2;
      t.view.devicePixelRatio = 2;
      addTearDown(t.view.reset);
      final s = DeckState()..pressSink = (_) {};
      s.applyMessage({'AiSteering': {
        'on': true,
        'projects': [{'id': 'p1', 'name': 'mira', 'tool': 'claude'}, {'id': 'p2', 'name': 'site', 'tool': 'opencode'}],
        'sessions': [{'id': 'oc1', 'tool': 'opencode', 'title': 'site', 'send': true, 'stop': true, 'why': ''}],
      }});
      s.applyMessage({'Feed': {'id': 'inbox', 'feed': {'title': 'Needs you', 'status': '3 waiting', 'items': [
        {'title': 'Run the history tests', 'sub': 'Claude Code · mira', 'trailing': 'allow?', 'accent': 'orange', 'tap': 'ask:a1', 'image': null},
        {'title': 'api', 'sub': 'tap to run it again', 'trailing': 'exit 1', 'accent': 'red', 'tap': 'dev:tasks|toggle:task:api', 'image': null},
        {'title': 'Footer fixed', 'sub': 'done', 'trailing': 'done', 'accent': 'blue', 'tap': 'ai:oc1', 'image': null},
      ]}}});
      final tile = TileDef.fromJson({'id': 'i', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': '', 'icon': '', 'kind': {'Feed': {'feed': 'inbox'}}});
      final key = GlobalKey();
      late BuildContext ctx;
      await t.pumpWidget(RepaintBoundary(key: key, child: MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'),
        home: Scaffold(backgroundColor: Colors.black, body: Builder(builder: (c) {
          ctx = c;
          return Center(child: SizedBox(width: 390, height: 340, child: FeedTile(tile: tile, state: s)));
        })),
      )));
      Future<void> shot(String what) async {
        await t.pump();
        await t.pump(const Duration(seconds: 1));
        await t.pump(const Duration(seconds: 1));
        await t.runAsync(() async {
          final img = await (key.currentContext!.findRenderObject()! as RenderRepaintBoundary).toImage(pixelRatio: 1.5);
          final png = await img.toByteData(format: ui.ImageByteFormat.png);
          File('$_dir/$name-$what.png').writeAsBytesSync(png!.buffer.asUint8List());
        });
      }

      await shot('inbox');
      showSteerCard(ctx, s, 'oc1');
      await shot('steer');
      Navigator.of(ctx, rootNavigator: true).pop();
      await t.pump(const Duration(seconds: 1));
      showBigCard<void>(ctx, builder: (_) => AiSessionScreen(state: s, id: 'oc1', inCard: true));
      await t.pump(const Duration(seconds: 1));
      t.view.viewInsets = FakeViewPadding(bottom: (name == 'landscape' ? 190 : 330) * 2);
      await shot('session-keyboard');
      t.view.resetViewInsets();
      Navigator.of(ctx, rootNavigator: true).pop();
      await t.pump(const Duration(seconds: 1));
      showNewTask(ctx, s);
      await t.pump(const Duration(seconds: 1));
      t.view.viewInsets = FakeViewPadding(bottom: (name == 'landscape' ? 190 : 330) * 2);
      await shot('task-keyboard');
      t.view.resetViewInsets();
      await t.pumpWidget(const SizedBox());
    }, skip: _dir == null);
  }
}
