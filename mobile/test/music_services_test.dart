// Music services and the end of the PC "offline" switch: the messages in
// and out, the Settings rows that send them, and no "Offline" left anywhere
// the internet is concerned (the PC always has it; the phone never uses it).
import 'dart:convert';

// ignore: deprecated_member_use (as every test here, until the move to material_ui)
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/side_menu.dart';
import 'package:mira/wsheets.dart';
import 'package:mira/wweather.dart';

const _services = [
  {'id': 'cider', 'name': 'Cider', 'state': 'found', 'detail': 'Running on this PC', 'can_connect': true, 'guide': ''},
  {'id': 'spotify', 'name': 'Spotify', 'state': 'connected', 'detail': 'Queue and likes', 'can_connect': false, 'guide': ''},
  {'id': 'mpd', 'name': 'MPD', 'state': 'setup', 'detail': 'Its API is off', 'can_connect': false, 'guide': 'Open its settings\nTurn on the API'},
];

List<Object?> _msgs(List<String> sent) => [for (final m in sent) jsonDecode(m.substring(4))];

Future<void> _openSettings(WidgetTester tester, DeckState s, String cat) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark),
    home: Builder(builder: (context) => Scaffold(body: TextButton(onPressed: () => showWidgetSettings(context, s, onPortrait: (_) {}), child: const Text('open')))),
  ));
  await tester.tap(find.text('open'));
  await tester.pumpAndSettle();
  await tester.tap(find.text(cat));
  await tester.pumpAndSettle();
}

void main() {
  test('side menu chip: only how the phone reaches the PC', () {
    expect(linkChipText(LinkPath.usb, wifiUp: true), 'USB · Wi‑Fi ready');
    expect(linkChipText(LinkPath.usb, wifiUp: false), 'USB');
    expect(linkChipText(LinkPath.wifi, wifiUp: false), 'Wi‑Fi');
    expect(linkChipText(LinkPath.offline, wifiUp: false), 'Offline');
  });

  test('a 1.11–1.12 PC\'s Offline message is ignored; musicConnect goes out', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'Offline': {'on': true}});
    s.applyMessage({'MusicServices': _services});
    expect(s.musicServices.map((m) => m['id']), ['cider', 'spotify', 'mpd']);
    s.musicConnect('cider');
    expect(_msgs(sent), [
      {'MusicConnect': {'id': 'cider'}},
    ]);
  });

  testWidgets('Music services: Connect sends MusicConnect, setup shows the steps', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'MusicServices': _services});
    await _openSettings(tester, s, 'Widgets');
    await tester.scrollUntilVisible(find.text('Cider found'), 200, scrollable: find.byType(Scrollable).last);
    expect(find.text('Connected'), findsOneWidget, reason: 'Spotify');
    expect(find.text('Offline'), findsNothing);
    expect(find.text('Open its settings\nTurn on the API'), findsOneWidget);
    await tester.tap(find.text('Connect'));
    expect(_msgs(sent), [
      {'MusicConnect': {'id': 'cider'}},
    ]);
  });

  testWidgets('Music services: an absent Spotify shows its set-up steps', (tester) async {
    final s = DeckState();
    s.applyMessage({
      'MusicServices': [
        {'id': 'spotify', 'name': 'Spotify', 'state': 'absent', 'detail': 'Not set up', 'can_connect': false, 'guide': 'Admin panel → Integrations → Music services\nAdd your Spotify app\'s client id, then Connect'},
      ],
    });
    await _openSettings(tester, s, 'Widgets');
    await tester.scrollUntilVisible(find.text('Spotify'), 200, scrollable: find.byType(Scrollable).last);
    expect(find.text('Admin panel → Integrations → Music services\nAdd your Spotify app\'s client id, then Connect'), findsOneWidget);
  });

  testWidgets('Connection: no Offline switch any more', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    await _openSettings(tester, s, 'Connection');
    expect(find.text('Offline (no internet)'), findsNothing);
    expect(find.text('Internet'), findsNothing);
    expect(_msgs(sent).where((m) => (m as Map).containsKey('SetOffline')), isEmpty);
  });

  testWidgets('weather: shown as is, even after an old Offline message', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({'Offline': {'on': true}});
    Future<void> show() => tester.pumpWidget(MaterialApp(home: SizedBox(width: 340, height: 160, child: weatherView('sky', s))));
    await show();
    expect(find.text('Add your city in the admin panel'), findsOneWidget);
    s.applyMessage({
      'Weather': {'place': 'Lisbon', 'temp': 18, 'feels': 17, 'high': 21, 'low': 12, 'code': 1, 'is_day': true, 'unit': '°C'},
    });
    await show();
    expect(find.text('Offline'), findsNothing);
    expect(find.byType(ColorFiltered), findsNothing);
  });
}
