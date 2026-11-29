// Renders the deck with sample data at phone and tablet sizes and writes
// PNGs to test/goldens/. Run: flutter test --update-goldens
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/home.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/expand.dart' show fullOpen, saverOn, expand, Look;
import 'package:mira/glance.dart';
import 'package:mira/theme.dart';
import 'package:mira/wweather.dart' show fxUsers;
import 'package:mira/tiles.dart';

Future<void> _loadFonts() async {
  final dir = '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  Future<void> load(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      final bytes = File('$dir/$f').readAsBytesSync();
      loader.addFont(Future.value(ByteData.sublistView(bytes)));
    }
    await loader.load();
  }

  await load('Roboto', ['Roboto-Regular.ttf', 'Roboto-Medium.ttf', 'Roboto-Bold.ttf', 'Roboto-Black.ttf']);
  await load('MaterialIcons', ['MaterialIcons-Regular.otf']);
  Future<void> own(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      loader.addFont(Future.value(ByteData.sublistView(File('assets/fonts/$f').readAsBytesSync())));
    }
    await loader.load();
  }

  await own('Inter', ['Inter-Light.ttf', 'Inter-Regular.ttf', 'Inter-Medium.ttf', 'Inter-SemiBold.ttf', 'Inter-Bold.ttf']);
  await own('JetBrainsMono', ['JetBrainsMono-Regular.ttf', 'JetBrainsMono-Medium.ttf']);
}

/// The daemon's real starter config, so previews can't drift from it.
Map<String, dynamic> _starterLayout() {
  final cfg = jsonDecode(File('../crates/mira-daemon/src/starter-config.json').readAsStringSync());
  final phone = cfg['layouts']['phone'] as Map<String, dynamic>;
  return {
    'form': 'phone',
    'cols': phone['cols'],
    'rows': phone['rows'],
    'pages': [
      for (final p in phone['pages'] as List)
        {
          'id': p['id'],
          'name': p['name'],
          'tiles': [
            for (final t in p['tiles'] as List)
              {
                'id': t['id'], 'x': t['x'], 'y': t['y'], 'w': t['w'] ?? 1, 'h': t['h'] ?? 1,
                'label': t['label'] ?? '', 'icon': t['icon'], 'kind': t['kind'],
              }
          ],
        }
    ],
  };
}

DeckState _sample({bool editing = false, int page = 0}) {
  final s = DeckState();
  final layout = _starterLayout();
  // A test-only screen with list feeds.
  (layout['pages'] as List).add({
    'id': 'feeds', 'name': 'Today',
    'tiles': [
      {'id': 'cal', 'x': 0, 'y': 0, 'w': 3, 'h': 4, 'label': 'Calendar', 'icon': null, 'kind': {'Feed': {'feed': 'calendar'}}},
      {'id': 'gh', 'x': 3, 'y': 0, 'w': 3, 'h': 2, 'label': 'GitHub', 'icon': null, 'kind': {'Feed': {'feed': 'github'}}},
      {'id': 'tw', 'x': 3, 'y': 2, 'w': 3, 'h': 2, 'label': 'Twitch', 'icon': null, 'kind': {'Feed': {'feed': 'twitch:chat'}}},
      {'id': 'q', 'x': 6, 'y': 0, 'w': 2, 'h': 4, 'label': 'Up next', 'icon': null, 'kind': {'Feed': {'feed': 'queue'}}},
    ],
  });
  if (page != 0) {
    final pages = layout['pages'] as List;
    pages.insert(0, pages.removeAt(page));
  }
  s.applyMessage({'Welcome': {'daemon_version': '0.1.0', 'host': 'system1', 'os': 'linux', 'lan_urls': []}});
  s.applyMessage({'Layout': layout});
  s.applyMessage({'TileState': {'tile': 'vol', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'home-vol', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'home-mic', 'state': {'On': true}}});
  s.applyMessage({'TileState': {'tile': 'mic', 'state': {'On': true}}});
  s.applyMessage({'TileState': {'tile': 'vol2', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'micvol', 'state': {'Value': 0.8}}});
  s.applyMessage({'Audio': {'outputs': [{'id': 'out:spk', 'label': 'Speakers', 'volume': 0.62, 'mute': false, 'is_default': true}], 'inputs': [{'id': 'in:mic', 'label': 'Microphone', 'volume': 0.8, 'mute': true, 'is_default': true}], 'apps': [{'id': 'app:Spotify', 'label': 'Spotify', 'volume': 0.9, 'mute': false, 'is_default': false}, {'id': 'app:Firefox', 'label': 'Firefox', 'volume': 0.4, 'mute': false, 'is_default': false}]}});
  s.applyMessage({
    'NowPlaying': {
      'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': "Hurry Up, We're Dreaming",
      'playing': false, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null,
    }
  });
  for (final c in [12, 18, 25, 22, 30, 41, 35, 28, 33, 38, 27, 24]) {
    s.applyMessage({
      'Stats': {
        'cpu_pct': c, 'per_core_pct': [], 'mem_used': 12 << 30, 'mem_total': 32 << 30, 'swap_used': 0,
        'swap_total': 0, 'cpu_temp_c': 52.0, 'net_rx_bps': 1200, 'net_tx_bps': 800, 'disks': [], 'uptime_s': 3600,
      }
    });
  }
  s.applyMessage({
    'Weather': {
      'place': 'Bengaluru, Karnataka, IN', 'unit': '°C', 'temp': 22.9, 'feels': 23.4, 'code': 2, 'is_day': true,
      'humidity': 80, 'wind_kmh': 9.0, 'high': 28.5, 'low': 20.2,
      'hourly': [[20, 22.7, 3], [21, 21.5, 3], [22, 20.9, 61], [23, 20.6, 61], [0, 20.4, 3], [1, 20.3, 2]],
    }
  });
  final t0 = DateTime.now().millisecondsSinceEpoch ~/ 1000;
  s.applyMessage({
    'Ai': {
      'tokens_today': 4720364, 'tokens_5h': 1053387,
      'usage': {
        'cost_today': 112.4, 'cost_week': 980.2, 'tokens_week': 90000000,
        'models': [{'model': 'opus-5-5', 'input': 1000, 'output': 2100000, 'cache_read': 400000000, 'cache_write': 5000000, 'cost': 110.2}],
        'days': [for (final (i, d) in ['Sat', 'Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri'].indexed) {'day': d, 'tokens': 1000000 * (i + 1), 'cost': 20.0 * ((i * 37) % 7 + 1)}],
        'profiles': [{'profile': 'claude', 'tokens_today': 3000000, 'cost_today': 90.0, 'block': [t0 - 7200, t0 + 10800], 'block_tokens': 2400000, 'block_cost': 40.0}],
        'quota': [
          {'profile': 'claude', 'label': 'Week', 'used_pct': 51.0, 'resets_at': t0 + 480000},
          {'profile': 'claude', 'label': 'Week · Fable', 'used_pct': 0.0, 'resets_at': t0 + 480000},
          {'profile': 'claude-sol', 'label': 'Week', 'used_pct': 39.0, 'resets_at': t0 + 300000},
          {'profile': 'claude-sol', 'label': 'Week · Fable', 'used_pct': 6.0, 'resets_at': t0 + 300000},
        ],
        'shares': [
          {'profile': 'claude', 'name': 'Claude Code', 'percent_of_limit': 50.0},
          {'profile': 'claude-sol', 'name': 'Claude Code', 'percent_of_limit': 31.0},
          {'profile': 'claude-sol', 'name': 'Cowork', 'percent_of_limit': 8.0},
        ],
        'quota_note': 'claude-mov: login expired (open this Claude Code profile once to refresh it)',
      },
      'sessions': [
        {'tool': 'claude', 'id': 'a', 'title': 'Fix flaky login test', 'project': 'webapp', 'branch': 'main', 'model': 'claude-opus-5-5',
         'status': 'waiting', 'detail': 'Claude needs your permission to use Bash', 'last_activity': t0 - 20, 'last_prompt': '', 'tokens_today': 12000, 'cost_today': 1.2, 'agents_running': 0, 'profile': 'claude'},
        {'tool': 'claude', 'id': 'b', 'title': 'Mira M7 integrations', 'project': 'mira', 'branch': 'main', 'model': 'claude-opus-5-5',
         'status': 'working', 'detail': '', 'last_activity': t0 - 2, 'last_prompt': 'add the AI sessions gallery', 'tokens_today': 900000, 'cost_today': 98.4, 'agents_running': 3, 'profile': 'claude-sol'},
        {'tool': 'claude', 'id': 'c', 'title': 'Tessera audit findings', 'project': 'iRice', 'branch': 'audit-fixes', 'model': 'claude-opus-5-5',
         'status': 'your-turn', 'detail': '', 'last_activity': t0 - 70, 'last_prompt': 'summarise the remaining issues', 'tokens_today': 300000, 'cost_today': 12.1, 'agents_running': 0, 'profile': 'claude'},
        {'tool': 'claude', 'id': 'd', 'title': 'Spaces on Cloudflare D1', 'project': 'Spaces', 'branch': 'd1-migration', 'model': 'claude-sonnet-5-5',
         'status': 'idle', 'detail': '', 'last_activity': t0 - 9900, 'last_prompt': 'migrate the schema', 'tokens_today': 40000, 'cost_today': 0.0, 'agents_running': 0, 'profile': 'claude'},
      ],
    }
  });
  Map<String, dynamic> item(String t, String sub, String trail, String accent) =>
      {'title': t, 'sub': sub, 'trailing': trail, 'accent': accent, 'tap': 'open:https://example.com'};
  s.applyMessage({'Feed': {'id': 'calendar', 'feed': {'title': 'Calendar', 'status': '3 today', 'items': [
    item('Standup', 'Today 18:00–18:15 · Meet', 'now', 'green'),
    item('Design review', 'Today 18:30–19:30', 'in 16m', 'blue'),
    item('Dinner with Sam', 'Today 20:00–21:30 · Toit', 'in 1h', 'blue'),
    item('Christmas', 'Fri 25 · all day', '', 'purple'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'github', 'feed': {'title': 'GitHub', 'status': '1 to review', 'items': [
    item('Fix flaky login test', 'Review requested · acme/webapp#412 · sam', 'review', 'orange'),
    item('Multi-PC support', 'monishbl/mira#7 · approved', '✓ checks', 'green'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'twitch:chat', 'feed': {'title': '#chess chat', 'status': 'live chat', 'items': [
    item('what an opening', 'knightrider', '', 'purple'),
    item('gg', 'pawnstar', '', 'purple'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next · Spotify', 'status': '12 queued', 'items': [
    item('Midnight City', 'Now playing · M83', '4:03', 'green'),
    item('Outro', 'M83', '4:07', ''),
    item('Wait', 'M83', '5:43', ''),
    item('Reunion', 'M83', '3:59', ''),
  ]}}});
  s.editing = editing;
  s.path = LinkPath.usb;
  s.wifiUp = true;
  return s;
}

void main() {
  setUpAll(() async {
    clockNow = () => DateTime(2026, 11, 27, 18, 14);
    await _loadFonts();
  });

  // The test phone uses 115% text; nothing may overflow there either.
  // Starter pages: 0 home, 1 glance, 2 controls, 3 shortcuts, 4 ai, 5 feeds (test-only).
  for (final page in [0, 1, 2, 3, 4]) {
    // MOTION PROBE: records every transition frame by frame (30 fps) into
  // test/motion/<scenario>/NNN.png for tools/motion/compare.py.
  testWidgets('MOTION PROBE', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 1.0 * 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.pressSink = (_) {};
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    Future<void> idle(int n) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    await idle(20);
    var scene = '';
    var k = 0;
    // Every painted piece of text and its exact box on screen, per frame
    // (motion/<scene>/NNN.json): the numbers behind the pictures.
    bool painted(RenderObject r) {
      RenderObject? a = r;
      while (a != null) {
        if (a is RenderOffstage && a.offstage) return false;
        if (a is RenderOpacity && a.opacity == 0) return false;
        if (a is RenderAnimatedOpacity && a.opacity.value == 0) return false;
        a = a.parent;
      }
      return true;
    }

    void dumpRects(String path) {
      final out = <Map<String, Object>>[];
      void visit(RenderObject r) {
        if (r is RenderParagraph && r.hasSize && r.attached && painted(r)) {
          final t = r.text.toPlainText().trim();
          if (t.isNotEmpty) {
            final rect = MatrixUtils.transformRect(r.getTransformTo(null), Offset.zero & r.size);
            out.add({'t': t, 'x': rect.left, 'y': rect.top, 'w': rect.width, 'h': rect.height});
          }
        }
        r.visitChildren(visit);
      }

      visit(tester.binding.renderViews.first);
      final f = File('test/$path')..createSync(recursive: true);
      f.writeAsStringSync(jsonEncode(out));
    }

    Future<void> shot() async {
      final name = 'motion/$scene/${(k++).toString().padLeft(3, '0')}';
      dumpRects('$name.json');
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('$name.png'));
    }

    // n frames at 30 fps (two 16 ms pumps each).
    Future<void> rec(int n) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 17));
        await shot();
      }
    }

    void start(String name) {
      scene = name;
      k = 0;
    }

    // A finger pulling down from [at] by [dy] over [frames] frames, filmed.
    Future<void> pull(Offset at, double dy, int frames) async {
      final g = await tester.startGesture(at);
      for (var i = 0; i < frames; i++) {
        await g.moveBy(Offset(0, dy / frames));
        await tester.pump(const Duration(milliseconds: 33));
        await shot();
      }
      await g.up();
    }

    final cases = <(String, Future<void> Function())>[
      ('clock', () => tester.tap(find.text('18:14').first)),
      ('weather', () => tester.tap(find.text('23°').first)),
      ('music', () => tester.tapAt(const Offset(200, 150))),
    ];
    for (final (name, open) in cases) {
      start('$name-open');
      await shot();
      await open();
      await rec(24);
      await idle(30);
      start('$name-close-tap');
      await tester.binding.handlePopRoute();
      await rec(24);
      await idle(30);
      await open();
      await idle(60);
      start('$name-close-pull');
      await pull(const Offset(457, 120), 260, 10);
      await rec(20);
      await idle(30);
    }
    // Side menu in and out.
    final grab = find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber');
    if (grab.evaluate().isNotEmpty) {
      start('menu-open');
      await shot();
      await tester.tap(grab);
      await rec(16);
      start('menu-close');
      await tester.tapAt(const Offset(880, 200));
      await rec(16);
      await idle(20);
    }
    // Swipe to the next screen and back.
    start('swipe');
    await shot();
    final g = await tester.startGesture(const Offset(800, 300));
    for (var i = 0; i < 6; i++) {
      await g.moveBy(const Offset(-60, 0));
      await tester.pump(const Duration(milliseconds: 33));
      await shot();
    }
    await g.up();
    await rec(16);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  }, skip: !Platform.environment.containsKey('MOTION')); // MOTION=1 flutter test … to record

  testWidgets('large text, screen $page', (tester) async {
      tester.view.physicalSize = const Size(915, 412) * 2.5;
      tester.view.devicePixelRatio = 2.5;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(MediaQuery(
        data: const MediaQueryData(size: Size(915, 412), textScaler: TextScaler.linear(1.15)),
        child: MaterialApp(
          theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
          builder: (c, w) => MediaQuery(data: MediaQuery.of(c).copyWith(textScaler: const TextScaler.linear(1.15)), child: w!),
          home: DeckScreen(state: _sample(page: page), autoStart: false),
        ),
      ));
      await tester.pump(const Duration(milliseconds: 300));
      expect(tester.takeException(), isNull);
    });
  }

  // Home: cards left, clock right; long-press morphs fullscreen; idle = saver.
  testWidgets('home', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setHomeLayout('b');
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': [
      {'title': 'Wait', 'sub': 'M83', 'trailing': '', 'accent': 'past', 'tap': 'spotify:0', 'image': null},
      {'title': 'Midnight City', 'sub': 'Now playing · M83', 'trailing': '', 'accent': 'green', 'tap': null, 'image': null},
      {'title': 'Starwaves', 'sub': 'M83', 'trailing': '', 'accent': '', 'tap': 'spotify:2', 'image': null},
    ]}}});
    final pressed = <String>[];
    s.pressSink = pressed.add;
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> settle([int n = 16]) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 50));
      }
    }
    await settle();
    expect(tester.takeException(), isNull);
    expect(find.text('18:14'), findsOneWidget);
    expect(find.text('Midnight City'), findsOneWidget);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/home.png'));
    // Every layout renders cleanly.
    for (final l in ['d', 'b']) { // ends on b, which the rest uses
      await s.setHomeLayout(l);
      await settle();
      expect(tester.takeException(), isNull, reason: 'layout $l');
      await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/home-$l.png'));
    }
    // Long-press the clock: fullscreen clock; swipe down: back.
    await tester.longPress(find.text('18:14'));
    await settle(24);
    expect(fullOpen.value, 1);
    expect(tester.takeException(), isNull);
    // Only the live face shows the time: the opening animation's copy is gone
    // (it used to stay under the faces and show through when swiping them).
    final inView = find.text('18:14').evaluate().where((e) {
      var onHome = false;
      e.visitAncestorElements((a) => !(onHome = a.widget is HomeScreen));
      return !onHome;
    });
    expect(inView.length, 1);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-clock.png'));
    await tester.flingFrom(const Offset(457, 120), const Offset(0, 300), 1500);
    await settle(24);
    expect(fullOpen.value, 0);
    // Grabbed mid-collapse, then let go open: it must stay usable (and close later).
    await tester.longPress(find.text('18:14'));
    await settle(24);
    expect(fullOpen.value, 1);
    await tester.flingFrom(const Offset(680, 120), const Offset(0, 90), 1500);
    await tester.pump(const Duration(milliseconds: 60));
    expect(fullOpen.value, 1, reason: 'collapsing');
    final grab = await tester.startGesture(const Offset(680, 200));
    await tester.pump(const Duration(milliseconds: 16));
    for (var k = 0; k < 6; k++) {
      await grab.moveBy(const Offset(0, -40));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await grab.up();
    await settle(24);
    expect(fullOpen.value, 1, reason: 'grabbed back open');
    // It still updates live: a new song shows up in the open view's data.
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Outro', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 0, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    await tester.pump(const Duration(milliseconds: 50));
    await tester.tapAt(const Offset(880, 380));
    await settle(24);
    expect(fullOpen.value, 0, reason: 'and still closes');
    // Next card (weather), then its fullscreen; tap empty space to go back.
    await tester.flingFrom(const Offset(220, 300), const Offset(0, -200), 1500);
    await settle();
    expect(find.text('BENGALURU'), findsWidgets);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/home-weather.png'));
    await tester.longPressAt(const Offset(220, 200));
    // Filmstrip of the expansion (for review), every 60 ms.
    for (var i = 1; i <= 6; i++) {
      await tester.pump(const Duration(milliseconds: 120));
      if (Platform.environment['FILMSTRIP'] == '1') await expectLater(find.byType(MaterialApp), matchesGoldenFile('../build/film/w$i.png'));
    }
    await settle(24);
    expect(fullOpen.value, 1);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-weather-full.png'));
    // Idle with weather open: it becomes the saver in place (music is
    // playing, so the cover-flow) without closing; a touch brings weather back.
    await tester.pump(const Duration(seconds: 31));
    await settle(20);
    expect(saverOn, isTrue);
    expect(fullOpen.value, 1, reason: 'never closed and reopened');
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-saver-inplace.png'));
    await tester.tapAt(const Offset(457, 200));
    await settle(20);
    expect(saverOn, isFalse);
    expect(fullOpen.value, 1);
    expect(find.textContaining('Partly cloudy'), findsWidgets, reason: 'back on weather');
    await tester.tapAt(const Offset(880, 380));
    await settle(24);
    expect(fullOpen.value, 0);
    // Idle: the saver (music is playing: cover-flow) over Home; a touch wakes it.
    await tester.pump(const Duration(seconds: 31));
    await settle(30);
    expect(saverOn, isTrue);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-saver.png'));
    pressed.clear();
    await tester.tapAt(const Offset(457, 200));
    await settle(24);
    expect(saverOn, isFalse);
    expect(pressed, isEmpty, reason: 'waking presses nothing');
    // Nothing playing: the saver is the clock, on the face picked last (flip).
    s.applyMessage({'NowPlaying': null});
    s.setClockFace(1);
    await settle();
    await tester.pump(const Duration(seconds: 31));
    await settle(30);
    expect(saverOn, isTrue);
    expect(find.byWidgetPredicate((w) => w.runtimeType.toString() == 'FlipClock'), findsOneWidget, reason: 'saver = picked face');
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-saver-clock.png'));
    await tester.tapAt(const Offset(457, 200));
    await settle(24);
    expect(saverOn, isFalse);
    s.setClockFace(0);
    // Swipe right past Home: the menu follows the finger in.
    final g = await tester.startGesture(const Offset(40, 380));
    for (var k = 0; k < 12; k++) {
      await g.moveBy(const Offset(30, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await settle();
    expect(find.text('SCREENS'), findsOneWidget);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/home-menu.png'));
    await tester.tapAt(const Offset(800, 200));
    await settle();
    expect(tester.takeException(), isNull);
    await tester.pump(const Duration(seconds: 1));
  }, skip: true); // the old built-in Pebble Home (replaced: Pebble draws your screens)

  // No queue (browser/YouTube): the cover-flow view shows just the song.
  testWidgets('home solo', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.feeds.remove('queue');
    await s.setHomeLayout('b'); // music card on the left
    final thumb = await tester.runAsync(() async {
      final rec = ui.PictureRecorder();
      Canvas(rec).drawRect(const Rect.fromLTWH(0, 0, 160, 90),
          Paint()..shader = ui.Gradient.linear(Offset.zero, const Offset(160, 90), [const Color(0xFF6A4BC4), const Color(0xFFF08A5D)]));
      final img = await rec.endRecording().toImage(160, 90);
      return (await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List();
    });
    s.art['yt'] = thumb!;
    s.applyMessage({'NowPlaying': {'player': 'firefox', 'title': 'Lo-fi beats to relax to', 'artist': 'Lofi Girl', 'album': '', 'playing': true, 'position_ms': 1000, 'length_ms': 0, 'can_seek': false, 'art_key': 'yt'}});
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> settle([int n = 16]) async {
      for (var i = 0; i < n; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 10)));
        await tester.pump(const Duration(milliseconds: 50));
      }
    }
    await settle();
    await tester.longPressAt(const Offset(120, 200));
    await settle(30);
    expect(tester.takeException(), isNull);
    expect(find.byType(CoverFlowStage), findsOneWidget);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/home-solo.png'));
  }, skip: true); // the old built-in Pebble Home (replaced: Pebble draws your screens)

  testWidgets('up next filmstrip', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    if (Platform.environment['FILMSTRIP'] != '1') return;
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': [
      {'title': 'Midnight City', 'sub': 'Now playing · M83', 'trailing': '', 'accent': 'green', 'tap': null, 'image': null},
      {'title': 'Starwaves', 'sub': 'M83', 'trailing': '', 'accent': '', 'tap': 'spotify:2', 'image': null},
    ]}}});
    s.ai = null;
    s.pressSink = (_) {};
    await s.setHomeLayout('d');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    await tester.pump(const Duration(milliseconds: 500));
    await tester.tap(find.text('Starwaves'));
    for (var i = 1; i <= 6; i++) {
      await tester.pump(const Duration(milliseconds: 70));
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('../build/film/u$i.png'));
    }
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('media filmstrip', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    if (Platform.environment['FILMSTRIP'] != '1') return;
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    final art = await tester.runAsync(() async {
      final rec = ui.PictureRecorder();
      Canvas(rec).drawRect(const Rect.fromLTWH(0, 0, 120, 120),
          Paint()..shader = ui.Gradient.linear(Offset.zero, const Offset(120, 120), [const Color(0xFFE0604A), const Color(0xFF3A2A8C)]));
      final img = await rec.endRecording().toImage(120, 120);
      return (await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List();
    });
    s.art['a'] = art!;
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': 'a'}});
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': [
      for (var i = 0; i < 3; i++) {'title': 'Past $i', 'sub': 'x', 'trailing': '', 'accent': 'past', 'tap': 'q:$i', 'image': null},
      {'title': 'Midnight City', 'sub': 'Now playing · M83', 'trailing': '', 'accent': 'green', 'tap': null, 'image': null},
      for (var i = 4; i < 8; i++) {'title': 'Next $i', 'sub': 'x', 'trailing': '', 'accent': '', 'tap': 'q:$i', 'image': null},
    ]}}});
    s.pressSink = (_) {};
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    for (var i = 0; i < 6; i++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 20)));
      await tester.pump(const Duration(milliseconds: 60));
    }
    await tester.longPressAt(const Offset(220, 200));
    for (var i = 1; i <= 8; i++) {
      await tester.pump(const Duration(milliseconds: 80));
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('../build/film/m$i.png'));
    }
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('glance tile', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    // Glance page: the same music view on top, everything else below.
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
      home: Scaffold(body: Padding(padding: const EdgeInsets.all(14), child: GlanceTile(state: s))),
    ));
    await tester.pump(const Duration(milliseconds: 600));
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(GlanceTile), matchesGoldenFile('goldens/glance.png'));
  });

  // Side-by-side check against the reference: seven coloured covers.
  testWidgets('coverflow reference', (tester) async {
    look.style = 'pebble';
    addTearDown(() => look.style = 'widget');
    tester.view.physicalSize = const Size(900, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    Future<Uint8List> swatch(Color c1, Color c2) async {
      final rec = ui.PictureRecorder();
      final canvas = Canvas(rec);
      canvas.drawRect(const Rect.fromLTWH(0, 0, 64, 64),
          Paint()..shader = ui.Gradient.linear(Offset.zero, const Offset(64, 64), [c1, c2]));
      final img = await rec.endRecording().toImage(64, 64);
      return (await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List();
    }
    final s = DeckState();
    final colors = [
      (const Color(0xFF8E5A7A), const Color(0xFF2A1A22)), (const Color(0xFFB07A4A), const Color(0xFF3A2A1E)),
      (const Color(0xFF3A7AD8), const Color(0xFFE8C090)), (const Color(0xFF7BC86A), const Color(0xFFF08AB8)),
      (const Color(0xFF2B6FD6), const Color(0xFF9CC4F0)), (const Color(0xFFF2F2F2), const Color(0xFF404040)),
      (const Color(0xFF6A3A22), const Color(0xFF1A0E08)),
    ];
    final bytes = <Uint8List>[];
    await tester.runAsync(() async {
      for (final (a, b) in colors) {
        bytes.add(await swatch(a, b));
      }
    });
    final covers = [
      for (var i = 0; i < 7; i++)
        Cover(title: i == 3 ? 'Deep Breath' : 'Track $i', artist: 'Levon Tutundzhian', image: MemoryImage(bytes[i]), current: i == 3, tap: i == 3 ? null : 'c:$i'),
    ];
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Roboto'),
      home: Scaffold(backgroundColor: const Color(0xFFF4F4F4), body: Center(child: SizedBox(width: 846, height: 233, child: CoverFlowStage(state: s, debugCovers: (covers, 3))))),
    ));
    await tester.runAsync(() async {
      for (final c in covers) {
        await precacheImage(c.image!, tester.element(find.byType(CoverFlowStage)));
      }
    });
    for (var k = 0; k < 4; k++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
      await tester.pump(const Duration(milliseconds: 200));
    }
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(Scaffold), matchesGoldenFile('goldens/coverflow-reference.png'));
    // Mid-swipe frames: the incoming cover tucks out, then slides in.
    final g = await tester.startGesture(tester.getCenter(find.byType(CoverFlowStage)));
    for (final (f, name) in [(0.3, 'a'), (0.3, 'b'), (0.3, 'c')]) {
      await g.moveBy(Offset(-CoverFlowStage.debugLastStep * f, 0));
      await tester.pump(const Duration(milliseconds: 16));
      await expectLater(find.byType(Scaffold), matchesGoldenFile('goldens/coverflow-swipe-$name.png'));
    }
    await g.up();
    for (var k = 0; k < 20; k++) {
      await tester.pump(const Duration(milliseconds: 60));
    }
    await expectLater(find.byType(Scaffold), matchesGoldenFile('goldens/coverflow-browsing.png'));
    await tester.pump(const Duration(seconds: 6));
  });

  // Widget style with the dynamic wallpaper and gentle living motion.
  testWidgets('widget home, dynamic canvas, living motion', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setLook(canvas: 'wallpaper', motion: 'living');
    addTearDown(() => look
      ..canvas = 'black'
      ..motion = 'static');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    for (var i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
    expect(tester.takeException(), isNull);
    expect(ambient.value, greaterThan(1.5), reason: 'the ambient clock runs');
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/widget-living.png'));
    await s.setLook(motion: 'static');
    await tester.pump(const Duration(milliseconds: 100));
    final frozen = ambient.value;
    await tester.pump(const Duration(seconds: 1));
    expect(ambient.value, frozen, reason: 'stops when motion is off');
    await tester.pumpWidget(const SizedBox());
  });

  // Widget style: opening a widget moves the widget itself (one element,
  // same State) into the open view and back; nothing is copied or swapped.
  testWidgets('widget morphs move the widget itself', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> frames(int n) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    await frames(10);
    State morphState(String type) => tester.state(find.byWidgetPredicate((w) => w.runtimeType.toString() == type, skipOffstage: false).first);
    for (final (label, type, golden) in [('23°', '_WeatherMorph', 'weather'), ('18:14', '_ClockMorph', 'clock')]) {
      final before = type == '_ClockMorph' ? morphState(type) : null;
      final els = find.byWidgetPredicate((w) => w.runtimeType.toString() == 'MorphView', skipOffstage: false).evaluate().length;
      await tester.tap(find.text(label).first);
      await frames(14); // mid-flight
      expect(tester.takeException(), isNull);
      expect(find.byWidgetPredicate((w) => w.runtimeType.toString() == 'MorphView', skipOffstage: false).evaluate().length, els, reason: '$label: moved, not copied');
      if (before != null) expect(identical(morphState(type), before), isTrue, reason: 'same element mid-flight');
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/morph-$golden-mid.png'));
      await frames(60);
      expect(fullOpen.value, 1);
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/morph-$golden-open.png'));
      await tester.flingFrom(const Offset(457, 120), const Offset(0, 300), 1500);
      await frames(80);
      expect(fullOpen.value, 0);
      expect(tester.takeException(), isNull);
      if (before != null) expect(identical(morphState(type), before), isTrue, reason: 'the same element came back');
    }
    // Clock faces page vertically inside the same element; only one copy
    // of the time is ever drawn, and Home keeps the face you leave on.
    await tester.tap(find.text('18:14').first);
    await frames(70);
    expect(fullOpen.value, 1);
    expect(find.text('18:14'), findsOneWidget, reason: 'one clock, not a live copy over a morph copy');
    await tester.drag(find.text('18:14'), const Offset(0, -300));
    await frames(40);
    expect(s.clockFace, 1, reason: 'swiped up to the flip face');
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/morph-clock-flip-open.png'));
    await tester.tapAt(const Offset(40, 380));
    await frames(80);
    expect(fullOpen.value, 0);
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/morph-clock-flip-home.png'));
    // A list widget opens as a card holding the widget itself.
    await tester.pumpWidget(const SizedBox());
  });

  // Widget style chrome: the menu (from the edge grabber), Settings, edit
  // mode and the widget gallery.
  testWidgets('widget menu, settings, edit, gallery', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.catalog = [
      CatalogEntry('np', 'Now playing', 'Media', null, 'NowPlaying', 4, 4),
      CatalogEntry('clock', 'Clock', 'Time', null, 'Clock', 4, 2),
      CatalogEntry('weather', 'Weather', 'Info', null, 'Weather', 2, 2),
      CatalogEntry('mic', 'Mic mute', 'Audio', 'mic_off', 'Toggle', 1, 1),
      CatalogEntry('cpu', 'CPU', 'System', null, 'Stat', 2, 2),
      CatalogEntry('todo', 'Checklist', 'Info', null, 'Notes', 2, 2),
    ];
    final edits = <String>[];
    s.editSink = edits.add;
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> frames([int n = 30]) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 20));
      }
    }

    await frames();
    await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
    await frames();
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/widget-menu.png'));
    await tester.tap(find.text('Settings'));
    await frames(40);
    expect(tester.takeException(), isNull);
    expect(find.text('Look'.toUpperCase()), findsOneWidget);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/widget-settings.png'));
    await tester.dragUntilVisible(find.text('Gentle living'), find.byType(ListView).last, const Offset(0, -120));
    await frames(10);
    await tester.tap(find.text('Gentle living'));
    await frames(10);
    expect(s.motion, 'living');
    await s.setLook(motion: 'static');
    Navigator.of(tester.element(find.text('Settings').last)).pop();
    await frames(30);
    s.setEditing(true);
    await frames(30);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/widget-edit.png'));
    await tester.tap(find.text('Add widget'));
    await frames(40);
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/widget-gallery.png'));
    await tester.pumpWidget(const SizedBox());
  });

  // Pebble: the same screens, drawn as flat pebbles (shapes by size).
  for (final (page, name) in [(0, 'home'), (2, 'controls'), (3, 'ai'), (4, 'feeds')]) {
    testWidgets('pebble deck $name', (tester) async {
      tester.view.physicalSize = const Size(915, 412) * 2.5;
      tester.view.devicePixelRatio = 2.5;
      addTearDown(tester.view.reset);
      final s = _sample(page: page);
      await s.setLook(style: 'pebble');
      addTearDown(() => look.style = 'widget');
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
        home: DeckScreen(state: s, autoStart: false),
      ));
      await tester.pump(const Duration(milliseconds: 400));
      expect(tester.takeException(), isNull);
      await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/pebble-$name.png'));
      await tester.pumpWidget(const SizedBox());
    });
  }

  // Pebble widgets at every size (the shapes their cells give them).
  Map<String, dynamic> pt(String id, int x, int y, int w, int h, Object kind) =>
      {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': kind};
  final pebbleGalleries = <String, List<Map<String, dynamic>>>{
    'music': [
      pt('m1', 0, 0, 2, 4, 'NowPlaying'), pt('m2', 2, 0, 4, 2, 'NowPlaying'), pt('m3', 6, 0, 2, 2, 'NowPlaying'),
      pt('m4', 2, 2, 4, 2, {'MusicView': {'view': 'upnext'}}), pt('m5', 6, 2, 2, 2, {'MusicView': {'view': 'vinyl'}}),
    ],
    'music-big': [pt('m1', 0, 0, 4, 4, 'NowPlaying'), pt('c', 4, 0, 4, 2, 'Clock'), pt('w', 4, 2, 2, 2, 'Weather'), pt('c2', 6, 2, 2, 2, 'Clock')],
    'weather': [
      pt('a', 0, 0, 4, 2, {'WeatherView': {'view': 'sky'}}), pt('b', 4, 0, 2, 2, {'WeatherView': {'view': 'sun'}}), pt('c', 6, 0, 2, 4, {'WeatherView': {'view': 'hourly'}}),
      pt('d', 0, 2, 2, 2, {'WeatherView': {'view': 'text'}}), pt('f', 2, 2, 2, 2, 'Weather'), pt('e', 4, 2, 2, 2, {'WeatherView': {'view': 'week'}}),
    ],
    'controls': [
      {...pt('b1', 0, 0, 1, 1, 'Button'), 'label': 'Lock', 'icon': 'lock'},
      {...pt('b2', 1, 0, 1, 1, 'Toggle'), 'label': 'Focus', 'icon': 'do_not_disturb'},
      {...pt('b3', 0, 1, 2, 1, 'Toggle'), 'label': 'Night light', 'icon': 'nightlight'},
      {...pt('b4', 2, 0, 2, 2, 'Touchpad'), 'label': 'Touchpad', 'icon': 'touch_app'},
      {...pt('mic', 0, 2, 1, 1, 'Toggle'), 'label': 'Mic', 'icon': 'mic_off', 'bind': 'mute:in:default'},
      {...pt('home-mic', 1, 2, 2, 1, 'Toggle'), 'label': 'Mic', 'icon': 'mic_off', 'bind': 'mute:in:default'},
      {...pt('vol', 4, 0, 1, 4, 'Slider'), 'label': 'Volume', 'icon': 'volume_up'},
      {...pt('vol2', 5, 0, 3, 1, 'Slider'), 'label': 'Volume', 'icon': 'volume_up'},
      {...pt('b5', 0, 3, 4, 1, 'Button'), 'label': 'Screenshot', 'icon': 'screenshot'},
      {...pt('b6', 5, 1, 2, 2, 'Button'), 'label': 'Terminal', 'icon': 'terminal'},
    ],
    'stats': [
      pt('s1', 0, 0, 2, 2, {'Stat': {'metric': 'cpu'}}), pt('s2', 2, 0, 2, 2, {'Stat': {'metric': 'mem'}}), pt('s3', 4, 0, 4, 2, {'Stat': {'metric': 'cpu'}}),
      pt('s4', 0, 2, 4, 2, {'Stat': {'metric': 'mem'}}), pt('s5', 4, 2, 2, 1, {'Stat': {'metric': 'cpu_temp'}}), pt('s6', 4, 3, 2, 1, {'Stat': {'metric': 'mem'}}),
      pt('s7', 6, 2, 2, 2, {'Stat': {'metric': 'cpu_temp'}}),
    ],
  };
  for (final e in pebbleGalleries.entries) {
    testWidgets('pebble widgets ${e.key}', (tester) async {
      tester.view.physicalSize = const Size(915, 412) * 2.5;
      tester.view.devicePixelRatio = 2.5;
      addTearDown(tester.view.reset);
      final s = _sample();
      s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [{'id': 'g', 'name': 'G', 'tiles': e.value}]}});
      final art = await tester.runAsync(() async {
        final rec = ui.PictureRecorder();
        Canvas(rec).drawRect(const Rect.fromLTWH(0, 0, 120, 120),
            Paint()..shader = ui.Gradient.linear(Offset.zero, const Offset(120, 120), [const Color(0xFFE07A3C), const Color(0xFF3A1E5C)]));
        final img = await rec.endRecording().toImage(120, 120);
        return (await img.toByteData(format: ui.ImageByteFormat.png))!.buffer.asUint8List();
      });
      s.art['a1'] = art!;
      s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': 'a1'}});
      if (e.key == 'stats') {
        for (final (id, st) in [('s2', 'gauge'), ('s4', 'graph'), ('s7', 'gauge'), ('s6', 'number')]) {
          await s.setTileStyle(id, st);
        }
      }
      await s.setLook(style: 'pebble');
      addTearDown(() => look.style = 'widget');
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
        home: DeckScreen(state: s, autoStart: false),
      ));
      for (var i = 0; i < 8; i++) {
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 10)));
        await tester.pump(const Duration(milliseconds: 50));
      }
      expect(tester.takeException(), isNull);
      await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/pebble-w-${e.key}.png'));
      await tester.pumpWidget(const SizedBox());
    });
  }

  // Pebble: a view grows out of the widget's own shape on a springy spring.
  testWidgets('pebble morph frames', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setLook(style: 'pebble');
    addTearDown(() => look.style = 'widget');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    await tester.pump(const Duration(milliseconds: 300));
    for (final (name, at) in [('weather', const Offset(570, 300)), ('clock', const Offset(680, 100))]) {
      await tester.tapAt(at);
      final shots = <String>[];
      for (final (i, ms) in [60, 60, 80, 120, 200, 400].indexed) {
        await tester.pump(Duration(milliseconds: ms));
        shots.add('$ms');
        if (const {1, 3}.contains(i)) {
          await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-open-$name-$i.png'));
        }
      }
      expect(tester.takeException(), isNull);
      expect(fullOpen.value, 1, reason: '$name opened');
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-open-$name.png'));
      // Close (tap empty space isn't there fullscreen: pull down).
      await tester.dragFrom(const Offset(450, 120), const Offset(0, 300));
      for (var i = 0; i < 20; i++) {
        await tester.pump(const Duration(milliseconds: 50));
      }
      expect(tester.takeException(), isNull);
      expect(fullOpen.value, 0, reason: '$name closed');
    }
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('pebble screensaver', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setLook(style: 'pebble');
    addTearDown(() => look.style = 'widget');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    await tester.pump(const Duration(milliseconds: 300));
    expand(tester.element(find.byType(DeckScreen)), s, 'clock', saver: true, look: Look.widget, from: const Rect.fromLTWH(480, 10, 420, 190));
    for (var i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-saver.png'));
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('pebble menu, settings, edit', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setLook(style: 'pebble');
    addTearDown(() => look.style = 'widget');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> frames([int n = 30]) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 20));
      }
    }

    await frames();
    await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
    await frames();
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-menu.png'));
    await tester.tap(find.text('Settings'));
    await frames(40);
    expect(tester.takeException(), isNull);
    await tester.dragUntilVisible(find.text('PEBBLE'), find.byType(ListView).last, const Offset(0, -120));
    await frames(10);
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-settings.png'));
    await tester.tap(find.text('Expressive mix'));
    await frames(10);
    expect(look.pebbleShape, 'mix');
    await s.setPebble(shape: 'auto');
    Navigator.of(tester.element(find.text('Settings').last)).pop();
    await frames(30);
    s.setEditing(true);
    await frames(30);
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/pebble-edit.png'));
    s.setEditing(false);
    await frames(30);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('widget style, gradients off (flat)', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await s.setLook(gradient: 'off', motion: 'living');
    addTearDown(() => look
      ..gradient = 'vivid'
      ..motion = 'static');
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    await tester.pump(const Duration(milliseconds: 300));
    expect(tester.takeException(), isNull);
    expect(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Glow'), findsNothing, reason: 'no glow layers at all');
    final before = ambient.value;
    await tester.pump(const Duration(seconds: 1));
    expect(ambient.value, before, reason: 'no ambient clock with nothing to move');
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/widget-flat.png'));
    await tester.pumpWidget(const SizedBox());
  });

  // Sensor widgets (temps, GPU, fans, battery, cores) in every style.
  testWidgets('sensor widgets, all styles', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    Map<String, dynamic> st(String id, int x, int y, int w, int h, String metric) =>
        {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'Stat': {'metric': metric}}};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'sens', 'name': 'Sensors', 'tiles': [
        st('t1', 0, 0, 2, 2, 'cpu_temp'), st('t2', 2, 0, 2, 2, 'gpu'), st('t3', 4, 0, 4, 2, 'cores'),
        st('t4', 0, 2, 4, 2, 'temps'), st('t5', 4, 2, 2, 2, 'fans'), st('t6', 6, 2, 2, 1, 'battery'), st('t7', 6, 3, 2, 1, 'mem'),
      ]},
    ]}});
    s.applyMessage({'Stats': {
      'cpu_pct': 34, 'per_core_pct': [12, 40, 88, 20, 33, 65, 5, 18, 22, 70, 41, 9], 'mem_used': 12 << 30, 'mem_total': 32 << 30, 'swap_used': 0,
      'swap_total': 0, 'cpu_temp_c': 72.0, 'net_rx_bps': 1200, 'net_tx_bps': 800, 'disks': [], 'uptime_s': 3600,
    }});
    for (final t in [58, 61, 66, 70, 72, 69, 72]) {
      s.applyMessage({'Sensors': {
        'temps': [
          {'id': 'coretemp/temp1', 'label': 'Package id 0', 'group': 'cpu', 'value': t},
          {'id': 'coretemp/temp2', 'label': 'Core 0', 'group': 'core', 'value': t - 1},
          {'id': 'nvme/temp1', 'label': 'Composite', 'group': 'disk', 'value': 43.8},
          {'id': 'dell_ddv/temp2', 'label': 'Ambient', 'group': 'board', 'value': 48},
          {'id': 'dell_ddv/temp3', 'label': 'Memory', 'group': 'board', 'value': 53},
          {'id': 'iwl/temp1', 'label': 'Wi‑Fi', 'group': 'other', 'value': 45},
        ],
        'fans': [{'id': 'dell_ddv/fan1', 'label': 'CPU Fan', 'group': 'fan', 'value': 3407}],
        'gpu': {'name': 'Intel GPU', 'load_pct': null, 'temp_c': null, 'vram_used': null, 'vram_total': null, 'power_w': null, 'mhz': 650 + t * 3},
        'battery': {'pct': 100, 'charging': true, 'power_w': 4.2},
        'cpu_mhz': 2840,
      }});
    }
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    await tester.pump(const Duration(milliseconds: 300));
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/widget-sensors.png'));
    for (final (id, style) in [('t1', 'number'), ('t2', 'graph'), ('t3', 'gauge'), ('t4', 'gauge'), ('t5', 'graph'), ('t6', 'gauge')]) {
      await s.setTileStyle(id, style);
    }
    await tester.pump(const Duration(milliseconds: 300));
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/widget-sensors-styles.png'));
    // No sensors at all: a calm "not available" note, not an error.
    s.applyMessage({'Sensors': {'temps': [], 'fans': [], 'gpu': null, 'battery': null, 'cpu_mhz': null}});
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.textContaining('Not available on'), findsWidgets);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('weather widgets', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    Map<String, dynamic> v(String id, int x, int y, int w, int h, String view) =>
        {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'WeatherView': {'view': view}}};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'wx', 'name': 'Weather', 'tiles': [
        v('a', 0, 0, 4, 2, 'sky'), v('b', 4, 0, 2, 2, 'sun'), v('c', 6, 0, 2, 4, 'sky'), v('d', 0, 2, 2, 2, 'text'), v('f', 2, 2, 2, 2, 'sky'), v('e', 4, 2, 2, 2, 'week'),
      ]},
    ]}});
    s.applyMessage({'Weather': {
      'place': 'Bengaluru, Karnataka, IN', 'unit': '°C', 'temp': 28.4, 'feels': 29, 'code': 1, 'is_day': true,
      'humidity': 42, 'wind_kmh': 10.0, 'high': 29.0, 'low': 20.1, 'sunrise': '06:24', 'sunset': '17:50',
      'hourly': [[14, 28, 2], [15, 28, 2], [16, 27, 1], [17, 27, 2], [18, 25, 3], [19, 23, 3]],
    }});
    final days = ['Sat', 'Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri'];
    s.applyMessage({'Forecast': {
      'hourly': [for (var i = 0; i < 24; i++) {'hour': (14 + i) % 24, 'temp': 22 + 6 * math.cos((i + 1) / 24 * 2 * math.pi), 'code': i > 8 && i < 13 ? 61 : 2, 'rain_pct': i > 7 && i < 14 ? 60 : (i % 5) * 4, 'is_day': i < 4 || i > 16}],
      'daily': [for (var i = 0; i < 7; i++) {'day': days[i], 'high': 27 + (i % 3), 'low': 18 + (i % 2), 'code': i == 3 ? 63 : (i == 5 ? 95 : 2), 'rain_pct': i == 3 ? 80 : i * 5, 'sunrise': '06:24', 'sunset': '17:50'}],
    }});
    clockNow = () => DateTime(2026, 11, 28, 14, 10);
    addTearDown(() => clockNow = () => DateTime(2026, 11, 27, 18, 14));
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
    expect(tester.takeException(), isNull);
    expect(fxUsers.value, 3, reason: 'three animated skies registered');
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/weather-widgets.png'));
    // Rain at night.
    s.applyMessage({'Weather': {
      'place': 'Bengaluru, Karnataka, IN', 'unit': '°C', 'temp': 21.0, 'feels': 21, 'code': 63, 'is_day': false,
      'humidity': 90, 'wind_kmh': 14.0, 'high': 26.0, 'low': 19.0, 'sunrise': '06:24', 'sunset': '17:50', 'hourly': [],
    }});
    clockNow = () => DateTime(2026, 11, 28, 22, 10);
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/weather-widgets-rain.png'));
    await tester.pumpWidget(const SizedBox());
  });

  // Changing canvas or gradients and closing Settings right away used to
  // rebuild the deck with its pager attached twice (a grey/white screen).
  testWidgets('canvas and gradient changes never break the deck', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    Future<void> frames([int n = 30]) async { for (var i = 0; i < n; i++) { await tester.pump(const Duration(milliseconds: 20)); } }
    await frames();
    await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
    await frames();
    await tester.tap(find.text('Settings'));
    await frames(40);
    for (final (c, g) in [('wallpaper', 'vivid'), ('black', 'vivid'), ('wallpaper', 'off'), ('wallpaper', 'full'), ('black', 'off'), ('black', 'subtle')]) {
      if (find.text('Settings').evaluate().isEmpty) {
        await tester.tap(find.byWidgetPredicate((w) => w.runtimeType.toString() == '_Grabber'));
        await frames();
        await tester.tap(find.text('Settings'));
        await frames(40);
      }
      await s.setLook(canvas: c, gradient: g);
      // Close right away (the user's path).
      Navigator.of(tester.element(find.text('Settings').last)).pop();
      await frames(30);
      expect(tester.takeException(), isNull, reason: 'canvas $c, gradients $g');
      expect(find.text('18:14'), findsWidgets, reason: 'the deck still shows (canvas $c, gradients $g)');
    }
    await s.setLook(canvas: 'black', gradient: 'vivid'); // the defaults, for the tests after this one
    await tester.pumpWidget(const SizedBox());
  });

  // Every widget on every screen: long-press (menu), tap a menu entry, tap
  // the widget itself — no errors anywhere (an error is a grey screen).
  testWidgets('every widget survives long-press and tap', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.pressSink = (_) {};
    s.editSink = (_) {};
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    Future<void> frames([int n = 30]) async { for (var i = 0; i < n; i++) { await tester.pump(const Duration(milliseconds: 20)); } }
    await frames();
    final pager = tester.widget<PageView>(find.byType(PageView).first).controller!;
    final problems = <String>[];
    final pages = s.layout!.pages.where((p) => !s.isSubPage(p.id)).toList();
    for (var pi = 0; pi < pages.length; pi++) {
      pager.jumpToPage(pi);
      await frames();
      final grid = find.byWidgetPredicate((w) => w.runtimeType.toString() == 'DeckGrid').hitTestable();
      if (grid.evaluate().isEmpty) continue;
      final box = tester.getRect(grid.first);
      final page = pages[pi];
      for (final t in page.tiles) {
        final cw = box.width / s.layout!.cols, ch = box.height / s.layout!.rows;
        final c = Offset(box.left + (t.x + t.w / 2) * cw, box.top + (t.y + t.h / 2) * ch);
        for (final action in ['hold', 'tap']) {
          final g = await tester.startGesture(c);
          if (action == 'hold') await tester.pump(const Duration(milliseconds: 700));
          await g.up();
          await frames(40);
          final e = tester.takeException();
          if (e != null) problems.add('${page.name}/${t.kind}${t.metric == null ? '' : '(${t.metric})'} $action: $e');
          // Close whatever opened (menu, card, full view).
          while (Navigator.of(tester.element(find.byType(DeckScreen))).canPop()) {
            Navigator.of(tester.element(find.byType(DeckScreen))).pop();
            await frames(40);
            final e2 = tester.takeException();
            if (e2 != null) problems.add('${page.name}/${t.kind} $action close: $e2');
          }
        }
      }
    }
    // Edit mode: tapping a widget opens its card (size, look, move…).
    pager.jumpToPage(0);
    await frames();
    s.setEditing(true);
    await frames(40);
    for (var pi = 0; pi < pages.length; pi++) {
      pager.jumpToPage(pi);
      await frames();
      final grid = find.byWidgetPredicate((w) => w.runtimeType.toString() == 'DeckGrid').hitTestable();
      if (grid.evaluate().isEmpty) continue;
      final box = tester.getRect(grid.first);
      for (final t in pages[pi].tiles) {
        final cw = box.width / s.layout!.cols, ch = box.height / s.layout!.rows;
        await tester.tapAt(Offset(box.left + (t.x + t.w / 2) * cw, box.top + (t.y + t.h / 2) * ch));
        await frames(40);
        final e = tester.takeException();
        if (e != null) problems.add('edit ${pages[pi].name}/${t.kind}: $e');
        while (Navigator.of(tester.element(find.byType(DeckScreen))).canPop()) {
          Navigator.of(tester.element(find.byType(DeckScreen))).pop();
          await frames(40);
          final e2 = tester.takeException();
          if (e2 != null) problems.add('edit ${pages[pi].name}/${t.kind} close: $e2');
        }
      }
    }
    s.setEditing(false);
    await frames();
    expect(problems, isEmpty, reason: problems.join('\n'));
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  // A slow pull down (like a real finger) closes the clock; so does a
  // pull that starts while it is still opening.
  testWidgets('slow pull closes a view', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> frames(int n) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    await frames(10);
    await tester.tap(find.text('18:14').first);
    await frames(80);
    expect(fullOpen.value, 1);
    await tester.timedDragFrom(const Offset(457, 120), const Offset(0, 250), const Duration(milliseconds: 1500));
    await frames(80);
    expect(fullOpen.value, 0, reason: 'slow pull closed it');
    // Grab it mid-open and pull it back closed.
    await tester.tap(find.text('18:14').first);
    await frames(8);
    await tester.timedDragFrom(const Offset(600, 150), const Offset(0, 200), const Duration(milliseconds: 600));
    await frames(80);
    expect(fullOpen.value, 0, reason: 'grabbed mid-open and pulled closed');
    // Weather and music too.
    for (final open in [() => tester.tap(find.text('23°').first), () => tester.tapAt(const Offset(200, 150))]) {
      await open();
      await frames(80);
      expect(fullOpen.value, 1);
      await tester.timedDragFrom(const Offset(457, 120), const Offset(0, 250), const Duration(milliseconds: 1500));
      await frames(80);
      expect(fullOpen.value, 0, reason: 'slow pull closed it');
    }
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
  });

  // Widget-style music: one cover-flow from the first frame to the last;
  // the widget's controls become the player bar; lyrics below.
  testWidgets('music view is one element', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.pressSink = (_) {};
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    s.applyMessage({'MediaExtras': {'shuffle': false, 'repeat': 0, 'liked': true}});
    s.applyMessage({'Lyrics': {'key': 'Midnight City\x1fM83', 'synced': true, 'lines': [
      {'ms': 80000, 'text': 'Waiting in a car'}, {'ms': 90000, 'text': 'Waiting for a ride in the dark'}, {'ms': 100000, 'text': 'The night city grows'}, {'ms': 110000, 'text': 'Look and see her eyes, they glow'},
    ]}});
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    Future<void> frames(int n) async {
      for (var i = 0; i < n; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }
    }

    await frames(10);
    final stages = find.byType(CoverFlowStage);
    // Tap the art area of the music widget (not a button).
    await tester.tapAt(const Offset(200, 150));
    await frames(14);
    expect(tester.takeException(), isNull);
    final first = tester.state(stages.first);
    expect(stages, findsOneWidget, reason: 'one cover-flow while it opens');
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/music-mid.png'));
    await frames(60);
    expect(fullOpen.value, 1);
    expect(stages, findsOneWidget, reason: 'still the same single cover-flow fully open');
    expect(identical(tester.state(stages.first), first), isTrue, reason: 'never swapped for another');
    expect(find.byIcon(Icons.favorite_rounded), findsOneWidget, reason: 'like shows (liked)');
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/music-open.png'));
    // Swipe up: lyrics.
    await tester.dragFrom(const Offset(457, 150), const Offset(0, -320));
    await frames(40);
    expect(find.text('Waiting for a ride in the dark'), findsOneWidget);
    await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/music-lyrics.png'));
    // Back up to the covers, then pull down to close.
    await tester.dragFrom(const Offset(457, 120), const Offset(0, 320));
    await frames(40);
    await tester.dragFrom(const Offset(457, 60), const Offset(0, 300));
    await frames(80);
    expect(fullOpen.value, 0);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  });

  testWidgets('music widgets', (tester) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = _sample();
    s.pressSink = (_) {};
    Map<String, dynamic> v(String id, int x, int y, int w, int h, String view) =>
        {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'MusicView': {'view': view}}};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'mu', 'name': 'Music', 'tiles': [v('a', 0, 0, 4, 2, 'vinyl'), v('b', 4, 0, 4, 2, 'visualizer'), v('c', 0, 2, 4, 2, 'lyrics'), v('d', 4, 2, 2, 2, 'vinyl'), v('e', 6, 2, 2, 2, 'upnext')]},
    ]}});
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    s.applyMessage({'Lyrics': {'key': 'Midnight City\x1fM83', 'synced': true, 'lines': [
      {'ms': 80000, 'text': 'Waiting in a car'}, {'ms': 90000, 'text': 'Waiting for a ride in the dark'}, {'ms': 100000, 'text': 'The night city grows'},
    ]}});
    s.applyMessage({'Levels': {'bands': [40, 120, 200, 230, 180, 150, 160, 120, 90, 110, 80, 60, 50, 40, 30, 20]}});
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
      home: DeckScreen(state: s, autoStart: false),
    ));
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 33));
    }
    expect(tester.takeException(), isNull);
    await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/music-widgets.png'));
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 2));
  });

  const cases = <String, (Size, bool, int)>{
    'phone-landscape': (Size(915, 412), false, 0),
    'phone-landscape-controls': (Size(915, 412), false, 2),
    'phone-landscape-ai': (Size(915, 412), false, 3),
    'phone-landscape-feeds': (Size(915, 412), false, 4),
    'phone-landscape-edit': (Size(915, 412), true, 0),
    'tablet-landscape': (Size(1280, 800), false, 0),
    'phone-portrait': (Size(412, 915), false, 0),
  };

  for (final MapEntry(key: name, value: (size, editing, page)) in cases.entries) {
    testWidgets('deck $name', (tester) async {
      tester.view.physicalSize = size * 2.5;
      tester.view.devicePixelRatio = 2.5;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Inter'),
        home: DeckScreen(state: _sample(editing: editing, page: page), autoStart: false),
      ));
      await tester.pump(const Duration(milliseconds: 300));
      expect(tester.takeException(), isNull); // no overflow errors
      await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/$name.png'));
    });
  }
}
