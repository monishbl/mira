// Renders the deck with sample data at phone and tablet sizes and writes
// PNGs to test/goldens/. Run: flutter test --update-goldens
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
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
}

DeckState _sample() {
  final s = DeckState();
  final layout = {
    'cols': 5,
    'rows': 3,
    'pages': [
      {
        'id': 'home',
        'name': 'Home',
        'tiles': [
          {'id': 'np', 'x': 0, 'y': 0, 'w': 2, 'h': 2, 'label': '', 'icon': null, 'kind': 'NowPlaying'},
          {'id': 'prev', 'x': 2, 'y': 0, 'w': 1, 'h': 1, 'label': 'Prev', 'icon': 'skip_previous', 'kind': 'Button'},
          {'id': 'play', 'x': 3, 'y': 0, 'w': 1, 'h': 1, 'label': 'Play/Pause', 'icon': 'play_pause', 'kind': 'Button'},
          {'id': 'next', 'x': 4, 'y': 0, 'w': 1, 'h': 1, 'label': 'Next', 'icon': 'skip_next', 'kind': 'Button'},
          {'id': 'mic', 'x': 2, 'y': 1, 'w': 1, 'h': 1, 'label': 'Mic', 'icon': 'mic_off', 'kind': 'Toggle'},
          {'id': 'ptt', 'x': 3, 'y': 1, 'w': 1, 'h': 1, 'label': 'Push to talk', 'icon': 'mic', 'kind': 'Button'},
          {'id': 'spk', 'x': 4, 'y': 1, 'w': 1, 'h': 1, 'label': 'Speakers', 'icon': 'volume_off', 'kind': 'Toggle'},
          {'id': 'vol', 'x': 0, 'y': 2, 'w': 3, 'h': 1, 'label': 'Volume', 'icon': null, 'kind': 'Slider'},
          {'id': 'cpu', 'x': 3, 'y': 2, 'w': 1, 'h': 1, 'label': 'CPU', 'icon': null, 'kind': {'Stat': {'metric': 'cpu'}}},
          {'id': 'clock', 'x': 4, 'y': 2, 'w': 1, 'h': 1, 'label': '', 'icon': null, 'kind': 'Clock'},
        ],
      },
    ],
  };
  s.applyMessage({'Welcome': {'daemon_version': '0.1.0', 'host': 'system1', 'os': 'linux', 'lan_urls': []}});
  s.applyMessage({'Layout': layout});
  s.applyMessage({'TileState': {'tile': 'vol', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'mic', 'state': {'On': true}}});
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
  s.path = LinkPath.usb;
  s.wifiUp = true;
  return s;
}

void main() {
  setUpAll(() async {
    clockNow = () => DateTime(2026, 11, 27, 18, 14);
    await _loadFonts();
  });

  const sizes = {
    'phone-portrait': Size(412, 915),
    'phone-landscape': Size(915, 412),
    'tablet-landscape': Size(1280, 800),
    'tablet-portrait': Size(800, 1280),
  };

  for (final MapEntry(key: name, value: size) in sizes.entries) {
    testWidgets('deck $name', (tester) async {
      tester.view.physicalSize = size * 2.5;
      tester.view.devicePixelRatio = 2.5;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg, fontFamily: 'Roboto'),
        home: DeckScreen(state: _sample(), autoStart: false),
      ));
      await tester.pump(const Duration(milliseconds: 300));
      expect(tester.takeException(), isNull); // no overflow errors
      await expectLater(find.byType(DeckScreen), matchesGoldenFile('goldens/$name.png'));
    });
  }
}
