// App panels (one tile holding an app's buttons and toggles) and the
// widget picker's Widgets | Apps split.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/apps_tiles.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/picker_gallery.dart';
import 'package:mira/tiles.dart';

Map<String, dynamic> _part(String id, String label, String kind, String icon) =>
    {'id': id, 'x': 0, 'y': 0, 'w': 1, 'h': 1, 'label': label, 'icon': icon, 'kind': kind};

TileDef _obsPanel(int n) => TileDef.fromJson({
  'id': 'obs', 'x': 0, 'y': 0, 'w': 4, 'h': 2, 'label': 'OBS',
  'kind': {
    'Panel': {
      'parts': [
        for (var i = 0; i < n; i++) _part('obs/$i', ['Record', 'Go live', 'Pause', 'Mic', 'Scene A', 'Scene B'][i % 6], i < 3 ? 'Toggle' : 'Button', 'videocam'),
      ],
    },
  },
});

CatalogEntry _e(String id, String cat, String kind, int w, int h) => CatalogEntry(id, id, cat, null, kind, w, h);

void main() {
  test('a panel carries its parts with their own ids', () {
    final p = _obsPanel(3);
    expect(p.kind, 'Panel');
    expect([for (final t in p.stack) t.id], ['obs/0', 'obs/1', 'obs/2']);
    expect([for (final t in p.stack) t.kind], ['Toggle', 'Toggle', 'Toggle']);
  });

  test('the panel grid makes the biggest buttons it can', () {
    expect(panelGrid(1, 200, 100), (1, 1));
    expect(panelGrid(4, 400, 100), (4, 1), reason: 'wide: one row');
    expect(panelGrid(4, 200, 200), (2, 2), reason: 'square: two by two');
    expect(panelGrid(6, 390, 190), (3, 2));
    expect(panelGrid(3, 100, 400), (1, 3), reason: 'tall: one column');
    final (c, r) = panelGrid(7, 400, 200);
    expect(c * r >= 7 && (c - 1) * r < 7, isTrue, reason: 'room for all, no spare column');
  });

  testWidgets('pressing a panel part presses that part on the PC', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.tileStates['obs/1'] = true; // live: lit
    await t.pumpWidget(MaterialApp(
      home: Scaffold(
        backgroundColor: Colors.black,
        body: Center(child: SizedBox(width: 420, height: 200, child: buildTile(_obsPanel(6), s))),
      ),
    ));
    expect(t.takeException(), isNull);
    expect(find.byType(PressTile), findsNWidgets(6));
    expect(find.text('OBS'), findsOneWidget, reason: 'room for the header');
    for (final l in ['Record', 'Go live', 'Scene B']) {
      expect(find.text(l), findsOneWidget, reason: '$l is named');
    }
    await t.tap(find.byType(PressTile).at(1));
    expect(sent, ['press:obs/1', 'release:obs/1']);
  });

  testWidgets('a short panel fits without its header', (t) async {
    final s = DeckState()..pressSink = (_) {};
    await t.pumpWidget(MaterialApp(
      home: Scaffold(body: Center(child: SizedBox(width: 200, height: 90, child: buildTile(_obsPanel(2), s)))),
    ));
    expect(t.takeException(), isNull);
    expect(find.byType(PressTile), findsNWidgets(2));
  });

  test('apps and Mira\'s own widgets are apart, in rail order', () {
    final cat = [
      _e('cpu', 'System', 'Stat', 2, 2),
      _e('np', 'Media', 'NowPlaying', 4, 4),
      _e('rec', 'OBS', 'Toggle', 1, 1),
      _e('mute', 'Discord', 'Toggle', 1, 1),
      _e('lights', 'Smart lights plugin', 'Button', 1, 1),
      _e('copy', 'Input', 'Button', 1, 1),
    ];
    expect(pickerCategories(cat, apps: false), ['Media', 'System', 'Input']);
    expect(pickerCategories(cat, apps: true), ['Discord', 'OBS', 'Smart lights plugin'], reason: 'known apps first, plugins after');
    expect(isAppCategory('Home Assistant'), isTrue);
    expect(isAppCategory('Audio'), isFalse);
    expect(categoryLabel('Info'), 'Weather');
  });

  test('an app\'s panel and widgets come apart from its single tiles', () {
    final (panels, tiles) = panelsAndTiles([
      _e('obs:record', 'OBS', 'Toggle', 1, 1),
      _e('panel:OBS', 'OBS', 'Panel', 2, 2),
      _e('obs:stream', 'OBS', 'Toggle', 2, 1),
      _e('discord:voice', 'Discord', 'Feed', 4, 3),
    ]);
    expect([for (final e in panels) e.id], ['panel:OBS', 'discord:voice']);
    expect([for (final e in tiles) e.id], ['obs:record', 'obs:stream']);
  });

  testWidgets('the picker: Widgets | Apps, an app\'s panel apart from its tiles', (t) async {
    t.view.physicalSize = const Size(915, 412) * 2.5;
    t.view.devicePixelRatio = 2.5;
    addTearDown(t.view.reset);
    final sent = <String>[];
    final s = DeckState()
      ..editSink = sent.add
      ..pressSink = (_) {};
    s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
    s.applyMessage({
      'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [{'id': 'p', 'name': 'Apps', 'tiles': []}]},
    });
    Map<String, dynamic> e(String id, String name, String cat, Object kind, int w, int h) =>
        {'id': id, 'name': name, 'category': cat, 'icon': 'bolt', 'kind': kind, 'w': w, 'h': h};
    s.catalog = [
      for (final j in [
        e('cpu', 'CPU', 'System', {'Stat': {'metric': 'cpu'}}, 2, 2),
        e('copy', 'Copy', 'Input', 'Button', 1, 1),
        e('obs:record', 'Record', 'OBS', 'Toggle', 1, 1),
        e('obs:stream', 'Go live', 'OBS', 'Toggle', 1, 1),
        e('panel:OBS', 'OBS panel', 'OBS', {
          'Panel': {'parts': [_part('panel:OBS/0', 'Record', 'Toggle', 'videocam'), _part('panel:OBS/1', 'Go live', 'Toggle', 'public')]},
        }, 2, 1),
      ])
        CatalogEntry.fromJson(j),
    ];
    late BuildContext ctx;
    await t.pumpWidget(MaterialApp(home: Builder(builder: (c) {
      ctx = c;
      return const Scaffold(backgroundColor: Colors.black);
    })));
    showPicker(ctx, s, 'p');
    await t.pumpAndSettle();
    expect(t.takeException(), isNull);
    // Mira's own widgets first, by category; no app in sight.
    expect(find.text('All widgets'), findsOneWidget);
    expect(find.text('Input'), findsWidgets);
    expect(find.text('OBS panel'), findsNothing);

    await t.tap(find.text('Apps & integrations'));
    await t.pumpAndSettle();
    expect(find.text('All apps'), findsOneWidget);
    await t.tap(find.text('OBS').first);
    await t.pumpAndSettle();
    expect(t.takeException(), isNull);
    expect(find.text('PANEL'), findsOneWidget);
    expect(find.text('SINGLE TILES'), findsOneWidget);
    expect(find.text('OBS panel'), findsOneWidget);
    expect(find.text('Set up more'), findsNothing, reason: 'only under All apps');

    await t.tap(find.text('OBS panel'));
    await t.pumpAndSettle();
    expect(sent.map((m) => m.contains('panel:OBS')).contains(true), isTrue, reason: '$sent');
  });
}
