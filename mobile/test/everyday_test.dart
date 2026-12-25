// Everyday lists: words typed on the phone, how loud one person in a Discord
// call is, and the ready-made messages for an AI session.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/steer.dart';
import 'package:mira/tiles.dart';

void main() {
  late List<String> sent;
  late DeckState s;

  Future<void> show(WidgetTester t, Widget w, {Size size = const Size(915, 412)}) async {
    t.view.physicalSize = size * 2.5;
    t.view.devicePixelRatio = 2.5;
    addTearDown(t.view.reset);
    await t.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: Scaffold(body: w)));
  }

  void feed(String id, List<Map<String, Object?>> items) => s.applyMessage({'Feed': {'id': id, 'feed': {'title': 'T', 'status': 'ok', 'items': [
    for (final i in items) {'sub': '', 'trailing': '', 'accent': '', 'tap': null, 'image': null, ...i},
  ]}}});

  FeedTile tile(String id) => FeedTile(tile: TileDef.fromJson({'id': 'i', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': '', 'icon': '', 'kind': {'Feed': {'feed': id}}}), state: s);

  Future<void> settle(WidgetTester t) async {
    await t.pump();
    await t.pump(const Duration(seconds: 1));
  }

  setUp(() {
    sent = [];
    s = DeckState()..pressSink = sent.add;
  });

  testWidgets('typed words go to the list; nothing typed sends nothing', (t) async {
    feed('day:library', [{'title': 'Mix', 'tap': 'spotify:playlist:1'}]);
    await show(t, SizedBox(width: 420, height: 380, child: tile('day:library')));
    await t.tap(find.bySemanticsLabel('Search music'));
    await settle(t);
    await t.tap(find.text('Search'));
    await settle(t);
    expect(sent.where((m) => m.contains('find:')), isEmpty);
    await t.tap(find.bySemanticsLabel('Search music'));
    await settle(t);
    await t.enterText(find.byType(TextField), ' blue train ');
    await t.tap(find.text('Search'));
    await settle(t);
    expect(sent.last, 'feed:day:library:find:blue train');
  });

  testWidgets('other lists have no such button', (t) async {
    feed('day:news', [{'title': 'Story'}]);
    await show(t, SizedBox(width: 420, height: 380, child: tile('day:news')));
    expect(find.byIcon(Icons.search_rounded), findsNothing);
    expect(find.byIcon(Icons.add_rounded), findsNothing);
  });

  testWidgets('a person in the call: volume and silence, only for you', (t) async {
    feed('discord', [{'title': 'Ana', 'trailing': '80 %', 'tap': 'person:1:80:0'}]);
    await show(t, SizedBox(width: 420, height: 380, child: tile('discord')));
    await t.tap(find.text('Ana'));
    await settle(t);
    expect(sent.where((m) => m.contains('person:')), isEmpty, reason: 'opens here, the PC is not asked');
    expect(t.widget<Slider>(find.byType(Slider)).value, 80);
    await t.drag(find.byType(Slider), const Offset(2000, 0));
    await t.pump();
    expect(sent.last, 'feed:discord:volume:1:200');
    await t.tap(find.byType(Switch));
    await t.pump();
    expect(sent.last, 'feed:discord:hush:1:1');
  });

  for (final size in const [Size(915, 412), Size(412, 915), Size(320, 640)]) {
    testWidgets('ready-made messages wait for Send (${size.width.round()} wide)', (t) async {
      s.applyMessage({'AiSteering': {'on': true, 'projects': [], 'sessions': [{'id': 'a', 'tool': 'claude', 'title': 'app', 'send': true, 'stop': false, 'why': ''}]}});
      await show(t, SteerBar(state: s, id: 'a'), size: size);
      await t.ensureVisible(find.text('Commit'));
      await t.pumpAndSettle();
      await t.tap(find.text('Commit'));
      await t.pump();
      expect(sent.where((m) => m.contains('AiSteer')), isEmpty, reason: 'nothing goes out by itself');
      await t.tap(find.bySemanticsLabel('Send'));
      await t.pump();
      final m = (jsonDecode(sent.lastWhere((m) => m.contains('AiSteer')).substring(4)) as Map)['AiSteer'] as Map;
      expect(m['text'], contains('Do not push'));
      s.applyMessage({'AiSteered': {'id': m['id'], 'ok': true, 'text': 'Sent'}});
      await t.pump();
      await t.pump();
      expect(find.text('Commit'), findsOneWidget, reason: 'the buttons are back');
      expect(t.takeException(), isNull);
    });
  }
}
