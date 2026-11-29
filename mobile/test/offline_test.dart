// The PC's offline switch and music services: the messages in and out, the
// Settings rows that send them, and weather that says it's old.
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
  {'id': 'spotify', 'name': 'Spotify', 'state': 'offline', 'detail': 'Needs the internet', 'can_connect': false, 'guide': ''},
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
  test('side menu chip says Offline while the PC is offline', () {
    expect(linkChipText(LinkPath.usb, wifiUp: true, pcOffline: false), 'USB · Wi‑Fi ready');
    expect(linkChipText(LinkPath.usb, wifiUp: true, pcOffline: true), 'USB · Wi‑Fi ready · Offline');
    expect(linkChipText(LinkPath.wifi, wifiUp: false, pcOffline: true), 'Wi‑Fi · Offline');
    expect(linkChipText(LinkPath.offline, wifiUp: false, pcOffline: true), 'Offline');
  });

  test('Offline and MusicServices from the PC; setOffline and musicConnect to it', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'Offline': {'on': true}});
    expect(s.offline, isTrue);
    s.applyMessage({'MusicServices': _services});
    expect(s.musicServices.map((m) => m['id']), ['cider', 'spotify', 'mpd']);
    s.setOffline(false);
    expect(s.offline, isFalse, reason: 'optimistic');
    s.musicConnect('cider');
    expect(_msgs(sent), [
      {'SetOffline': {'on': false}},
      {'MusicConnect': {'id': 'cider'}},
    ]);
  });

  testWidgets('Music services: Connect sends MusicConnect, setup shows the steps', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'MusicServices': _services});
    await _openSettings(tester, s, 'Widgets');
    await tester.scrollUntilVisible(find.text('Cider found'), 200, scrollable: find.byType(Scrollable).last);
    expect(find.text('Offline'), findsOneWidget, reason: 'Spotify');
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

  testWidgets('Connection: the Offline switch sends SetOffline', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    await _openSettings(tester, s, 'Connection');
    await tester.scrollUntilVisible(find.text('Offline (no internet)'), 200, scrollable: find.byType(Scrollable).last);
    final row = find.ancestor(of: find.text('Offline (no internet)'), matching: find.byType(WRow));
    await tester.tap(find.descendant(of: row, matching: find.byWidgetPredicate((w) => w.runtimeType.toString() == 'CupertinoSwitch')));
    await tester.pump();
    expect(s.offline, isTrue);
    expect(_msgs(sent), [
      {'SetOffline': {'on': true}},
    ]);
  });

  testWidgets('offline weather: the last reading greyed and labelled, none: no set-up prompt', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({'Offline': {'on': true}});
    Future<void> show() => tester.pumpWidget(MaterialApp(home: SizedBox(width: 340, height: 160, child: weatherView('sky', s))));
    await show();
    expect(find.text('Add your city in the admin panel'), findsNothing);
    expect(find.text('Offline'), findsNothing);
    s.applyMessage({
      'Weather': {'place': 'Lisbon', 'temp': 18, 'feels': 17, 'high': 21, 'low': 12, 'code': 1, 'is_day': true, 'unit': '°C'},
    });
    await show();
    expect(find.text('Offline'), findsOneWidget);
    expect(find.byType(ColorFiltered), findsOneWidget);
  });
}
