// Working with AI from the phone, and the "Needs you" list: what each tap
// sends, what the PC's answer does, and nothing shown unless it's on.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/ai_screen.dart';
import 'package:mira/ask_layer.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/steer.dart';
import 'package:mira/tiles.dart';
import 'package:mira/wsheets.dart';

void main() {
  late List<String> sent;
  late DeckState s;

  Map<String, dynamic>? steered() {
    final m = sent.where((m) => m.contains('AiSteer')).lastOrNull;
    return m == null ? null : (jsonDecode(m.substring(4)) as Map)['AiSteer'] as Map<String, dynamic>;
  }

  void steering({bool on = true, bool send = true, bool stop = false, String why = '', List projects = const []}) => s.applyMessage({
    'AiSteering': {
      'on': on,
      'projects': projects,
      'sessions': [{'id': 'oc1', 'tool': 'opencode', 'title': 'app', 'send': send, 'stop': stop, 'why': why}],
    },
  });

  Future<void> show(WidgetTester t, Widget w) async {
    t.view.physicalSize = const Size(915, 412) * 2.5;
    t.view.devicePixelRatio = 2.5;
    addTearDown(t.view.reset);
    await t.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: Scaffold(body: w)));
  }

  setUp(() {
    sent = [];
    s = DeckState()..pressSink = sent.add;
  });

  testWidgets('a message goes out once; the text stays if the PC refuses', (t) async {
    steering();
    await show(t, SteerBar(state: s, id: 'oc1'));
    await t.enterText(find.byKey(const ValueKey('steer-text')), ' run the tests ');
    await t.tap(find.bySemanticsLabel('Send'));
    await t.pump();
    final m = steered()!;
    expect([m['op'], m['target'], m['text']], ['send', 'oc1', 'run the tests']);
    expect(find.bySemanticsLabel('Send'), findsNothing, reason: 'on its way');
    s.applyMessage({'AiSteered': {'id': m['id'], 'ok': false, 'text': 'That window is closed.'}});
    await t.pump();
    await t.pump();
    expect(find.text('That window is closed.'), findsOneWidget);
    expect(find.text(' run the tests '), findsOneWidget);
    await t.tap(find.bySemanticsLabel('Send'));
    await t.pump();
    final again = steered()!;
    expect(again['id'], isNot(m['id']));
    s.applyMessage({'AiSteered': {'id': again['id'], 'ok': true, 'text': 'Sent'}});
    await t.pump();
    await t.pump();
    expect(find.text(' run the tests '), findsNothing);
  });

  testWidgets('no answer: says so, and sends nothing by itself', (t) async {
    steering();
    await show(t, SteerBar(state: s, id: 'oc1'));
    await t.enterText(find.byType(TextField), 'x');
    await t.tap(find.bySemanticsLabel('Send'));
    await t.pump(DeckState.steerWait + const Duration(seconds: 1));
    await t.pump();
    expect(find.textContaining('Check there before you send it again'), findsOneWidget);
    expect(sent.where((m) => m.contains('AiSteer')).length, 1);
  });

  testWidgets('only what the PC offers', (t) async {
    steering(send: false, stop: true, why: 'Working. Stop it, or write when it’s done.');
    await show(t, SteerBar(state: s, id: 'oc1'));
    expect(find.byType(TextField), findsNothing);
    await t.tap(find.bySemanticsLabel('Stop'));
    await t.pump();
    expect(steered()!['op'], 'stop');
    s.applyMessage({'AiSteered': {'id': steered()!['id'], 'ok': true, 'text': 'Stopped'}});
    steering(send: false, why: 'It’s open in a terminal.');
    await t.pump();
    await t.pump();
    expect(find.bySemanticsLabel('Stop'), findsNothing);
    steering(on: false);
    await t.pump();
    expect(find.byType(Text), findsNothing);
  });

  testWidgets('the message line stays above the keyboard', (t) async {
    steering(stop: true);
    await show(t, Builder(builder: (c) => TextButton(onPressed: () => showBigCard<void>(c, builder: (_) => AiSessionScreen(state: s, id: 'oc1', inCard: true)), child: const Text('go'))));
    await t.tap(find.text('go'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    t.view.viewInsets = const FakeViewPadding(bottom: 200 * 2.5);
    await t.enterText(find.byKey(const ValueKey('steer-text')), 'a\nb\nc\nd');
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    expect(t.takeException(), isNull);
    expect(t.getBottomLeft(find.byKey(const ValueKey('steer-text'))).dy, lessThanOrEqualTo(412 - 200));
    expect(t.getBottomLeft(find.bySemanticsLabel('Send')).dy, lessThanOrEqualTo(412 - 200));
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('a new task: picks a project the PC listed', (t) async {
    steering(projects: [{'id': 'p1', 'name': 'mira', 'tool': 'claude'}, {'id': 'p2', 'name': 'site', 'tool': 'opencode'}]);
    await show(t, Builder(builder: (c) => TextButton(onPressed: () => showNewTask(c, s), child: const Text('go'))));
    await t.tap(find.text('go'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    await t.tap(find.text('site · OpenCode'));
    await t.enterText(find.byKey(const ValueKey('task-text')), 'fix the footer');
    await t.pump();
    await t.tap(find.text('Start'));
    await t.pump();
    expect([steered()!['op'], steered()!['target'], steered()!['text']], ['start', 'p2', 'fix the footer']);
    s.applyMessage({'AiSteered': {'id': steered()!['id'], 'ok': true, 'text': 'Started in site'}});
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    await t.pump(const Duration(seconds: 1));
    expect(find.text('New task'), findsNothing);
  });

  testWidgets('an add-on camera: asks for the picture, keeps the last one', (t) async {
    void frame(String key) => s.applyMessage({'Feed': {'id': 'plugin:printer:status', 'feed': {'title': 'Printer', 'status': '42%', 'items': [
      {'title': 'Camera', 'sub': '', 'trailing': '', 'accent': '', 'tap': null, 'image': key},
    ]}}});
    frame('addon:printer:1:http://p/snap');
    final tile = TileDef.fromJson({'id': 'i', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': '', 'icon': '', 'kind': {'Feed': {'feed': 'plugin:printer:status'}}});
    await show(t, SizedBox(width: 420, height: 380, child: ListenableBuilder(listenable: s, builder: (_, _) => FeedTile(tile: tile, state: s))));
    expect(sent.where((m) => m.contains('WantArt') && m.contains('addon:printer:1:')).length, 1);
    expect(find.byIcon(Icons.videocam_rounded), findsOneWidget);
    s.art.put('addon:printer:1:http://p/snap', base64Decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='));
    s.applyMessage({'AiSteering': {'on': false, 'projects': [], 'sessions': []}});
    await t.pump();
    expect(find.byType(Image), findsOneWidget);
    // The next frame is on its way: no flicker back to the icon.
    frame('addon:printer:2:http://p/snap');
    await t.pump();
    expect(sent.where((m) => m.contains('addon:printer:2:')).length, 1);
    expect(find.byType(Image), findsOneWidget);
  });

  testWidgets('the Needs you list: a waiting question opens its card', (t) async {
    s.applyMessage({'AgentQueue': {'asks': [{
      'ask': {'id': 'a1', 'agent': 'claude', 'session': 's', 'project': 'mira', 'profile': '', 'kind': 'permission', 'tool': 'Bash',
        'title': 'Run the tests', 'preview': 'cargo test', 'questions': [], 'can_always': false, 'since': 100, 'until': 700},
      'session_title': 't', 'cwd': '~', 'scopes': [], 'risk': 'safe', 'risk_label': '', 'why': '', 'file': '', 'adds': 0, 'dels': 0,
    }], 'ended': []}});
    s.asksHidden.add('a1');
    askHost.value = s;
    addTearDown(() => askHost.value = null);
    s.applyMessage({'Feed': {'id': 'inbox', 'feed': {'title': 'Needs you', 'status': '1 waiting', 'items': [
      {'title': 'Run it?', 'sub': 'mira', 'trailing': 'allow?', 'accent': 'orange', 'tap': 'ask:a1', 'image': null},
    ]}}});
    final tile = TileDef.fromJson({'id': 'i', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': '', 'icon': '', 'kind': {'Feed': {'feed': 'inbox'}}});
    await show(t, Stack(children: [SizedBox(width: 420, height: 380, child: FeedTile(tile: tile, state: s)), const Positioned.fill(child: AgentAskLayer())]));
    await t.pump(const Duration(seconds: 1));
    expect(find.textContaining('cargo test'), findsNothing);
    await t.tap(find.text('Run it?'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    expect(s.asksHidden, isEmpty);
    expect(find.textContaining('cargo test'), findsWidgets);
    expect(sent.where((m) => m.startsWith('feed:')), isEmpty);
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('the Needs you list: sessions open here, the rest runs on the PC', (t) async {
    steering();
    s.applyMessage({'Feed': {'id': 'inbox', 'feed': {'title': 'Needs you', 'status': '2 waiting', 'items': [
      {'title': 'api', 'sub': 'tap to run it again', 'trailing': 'exit 1', 'accent': 'red', 'tap': 'dev:tasks|toggle:task:api', 'image': null},
      {'title': 'Footer fixed', 'sub': 'done', 'trailing': '', 'accent': 'blue', 'tap': 'ai:oc1', 'image': null},
    ]}}});
    final tile = TileDef.fromJson({'id': 'i', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': '', 'icon': '', 'kind': {'Feed': {'feed': 'inbox'}}});
    await show(t, SizedBox(width: 420, height: 380, child: FeedTile(tile: tile, state: s)));
    await t.tap(find.text('api'));
    expect(sent.last, 'feed:inbox:dev:tasks|toggle:task:api');
    final n = sent.length;
    await t.tap(find.text('Footer fixed'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    expect(find.byType(SteerBar), findsOneWidget);
    expect(sent.skip(n).where((m) => m.startsWith('feed:')), isEmpty);
  });
}
