// What the phone and the PC do for each other: buttons on PC notifications,
// find my phone, talking instead of typing, and the other paired PCs.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/agent_ask.dart' show askWho;
import 'package:mira/deck_state.dart';
import 'package:mira/find_phone.dart';
import 'package:mira/tiles.dart';
import 'package:mira/voice.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  late List<String> sent;
  late DeckState s;
  List<Map<String, dynamic>> msgs(String type) => [
    for (final m in sent)
      if (m.startsWith('msg:{"$type"')) (jsonDecode(m.substring(4)) as Map)[type] as Map<String, dynamic>,
  ];

  Future<void> show(WidgetTester t, Widget w) async {
    t.view.physicalSize = const Size(915, 412) * 2.5;
    t.view.devicePixelRatio = 2.5;
    addTearDown(t.view.reset);
    await t.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: Scaffold(body: Stack(children: [w, const FindPhoneLayer()]))));
  }

  late List<MethodCall> native;
  void channel(WidgetTester t, String name) {
    native = [];
    t.binding.defaultBinaryMessenger.setMockMethodCallHandler(MethodChannel(name), (c) async {
      native.add(c);
      return null;
    });
    addTearDown(() => t.binding.defaultBinaryMessenger.setMockMethodCallHandler(MethodChannel(name), null));
  }

  Future<void> fromNative(WidgetTester t, String name, String method, [Object? args]) async {
    await t.binding.defaultBinaryMessenger.handlePlatformMessage(name, const StandardMethodCodec().encodeMethodCall(MethodCall(method, args)), (_) {});
    await t.pump();
  }

  setUp(() {
    sent = [];
    s = DeckState()..pressSink = sent.add;
  });

  group('PC notifications', () {
    final n = {'app': 'Chat', 'title': 'Alex', 'body': 'Lunch?', 'time': 100};
    Map<String, dynamic> control({List buttons = const [], bool reply = false}) => {
      'NotifControls': [{'id': 7, 'app': 'Chat', 'title': 'Alex', 'time': 100, 'buttons': buttons, 'reply': reply}],
    };

    testWidgets('offer what the PC can do, and no more', (t) async {
      Dictation.forTest(onPhone: false);
      s.applyMessage({'Notifications': [n]});
      await show(t, NotificationsTile(state: s));
      await t.tap(find.text('Alex'));
      await t.pumpAndSettle();
      expect(find.text('Dismiss'), findsNothing, reason: 'the PC never said it can');

      s.applyMessage(control());
      await t.pump();
      expect(find.text('Dismiss'), findsOneWidget);
      expect(find.byKey(const ValueKey('notif-reply')), findsNothing);

      s.applyMessage(control(buttons: [{'key': 'default', 'label': 'Open'}], reply: true));
      await t.pump();
      await t.enterText(find.byKey(const ValueKey('notif-reply')), ' At one ');
      await t.tap(find.byTooltip('Send'));
      await t.pumpAndSettle();
      expect(msgs('NotifAct'), [{'id': 7, 'act': 'reply', 'text': 'At one'}]);

      await t.tap(find.text('Alex'));
      await t.pumpAndSettle();
      await t.tap(find.text('Open'));
      await t.pumpAndSettle();
      expect(msgs('NotifAct').last, {'id': 7, 'act': 'default', 'text': ''});
    });
  });

  group('find my phone', () {
    testWidgets('rings, and tells the PC when it is found', (t) async {
      channel(t, 'mira/ring');
      s.applyMessage({'Continuity': {'notifications': true, 'dismiss': true, 'clipboard': true}});
      expect(msgs('PhoneCan'), [{'ring': true}]);
      await show(t, const SizedBox());
      s.applyMessage({'Ring': {'on': true}});
      await t.pump();
      expect(find.text('Here I am'), findsOneWidget);
      await t.tap(find.text('Found it'));
      await t.pump();
      expect(find.text('Here I am'), findsNothing);
      expect(native.map((c) => c.method), ['start', 'stop']);
      expect(sent.where((m) => m == 'msg:"RingEnded"'), hasLength(1));

      // Stopped on the notification.
      s.applyMessage({'Ring': {'on': true}});
      await t.pump();
      await fromNative(t, 'mira/ring', 'ended');
      expect(find.text('Here I am'), findsNothing);
      expect(sent.where((m) => m == 'msg:"RingEnded"'), hasLength(2));
    });
  });

  group('talking', () {
    testWidgets('no mic when neither the phone nor the PC can', (t) async {
      Dictation.forTest(onPhone: false);
      final c = TextEditingController();
      await show(t, MicButton(state: s, controller: c));
      await t.pump();
      expect(find.bySemanticsLabel('Speak'), findsNothing);
      s.applyMessage({'Speech': {'ready': true, 'why': ''}});
      await t.pump();
      expect(find.bySemanticsLabel('Speak'), findsOneWidget);
    });

    testWidgets('the PC writes it down after what was typed; nothing is sent by itself', (t) async {
      channel(t, 'mira/speech');
      Dictation.forTest(onPhone: false);
      native.clear();
      s.applyMessage({'Speech': {'ready': true, 'why': ''}});
      final c = TextEditingController(text: 'Please');
      await show(t, MicButton(state: s, controller: c));
      await t.tap(find.bySemanticsLabel('Speak'));
      await t.pump();
      expect(native.single.method, 'record');
      final id = msgs('Dictate').single['id'];
      expect(msgs('Dictate').single, {'id': id, 'op': 'start', 'rate': 16000});
      await t.tap(find.bySemanticsLabel('Stop listening'));
      await t.pump(const Duration(milliseconds: 250));
      expect(msgs('Dictate').last, {'id': id, 'op': 'stop', 'rate': 16000});
      expect(find.bySemanticsLabel('Writing it down'), findsOneWidget);
      s.applyMessage({'Dictated': {'id': id, 'ok': true, 'text': 'run the tests'}});
      await t.pump();
      expect(c.text, 'Please run the tests');
      expect(find.bySemanticsLabel('Speak'), findsOneWidget);
      expect(sent.where((m) => !m.contains('Dictate')), isEmpty);
    });

    testWidgets('the phone does it itself when it can', (t) async {
      channel(t, 'mira/speech');
      Dictation.forTest(onPhone: true);
      native.clear();
      final c = TextEditingController();
      await show(t, MicButton(state: s, controller: c));
      await t.tap(find.bySemanticsLabel('Speak'));
      await t.pump();
      expect(native.single.method, 'start');
      await fromNative(t, 'mira/speech', 'words', {'text': 'hello', 'final': true});
      await fromNative(t, 'mira/speech', 'end');
      expect(c.text, 'hello');
      expect(sent, isEmpty, reason: 'the PC hears nothing of it');
    });

    testWidgets('typed on the PC only after a look', (t) async {
      Dictation.forTest(onPhone: true);
      final typed = <String>[];
      late BuildContext ctx;
      await show(t, Builder(builder: (c) { ctx = c; return const SizedBox(); }));
      showVoiceTyping(ctx, s, type: typed.add, enter: () => typed.add('<enter>'));
      await t.pumpAndSettle();
      await t.enterText(find.byKey(const ValueKey('voice-text')), 'git status');
      await t.pump();
      expect(typed, isEmpty);
      await t.tap(find.text('Type it and press Enter'));
      await t.pumpAndSettle();
      expect(typed, ['git status', '<enter>']);
    });
  });

  group('the other PCs', () {
    late List<(String, String)> other;
    Map<String, dynamic> ask(String id) => {'id': id, 'kind': 'permission', 'tool': 'Bash', 'title': 'Run it?', 'preview': 'ls', 'session': 's-$id', 'project': 'app', 'questions': []};
    Map<String, dynamic> queue(List<String> ids) => {'AgentQueue': {'asks': [for (final id in ids) {'ask': ask(id)}], 'ended': []}};

    setUp(() {
      other = [];
      s.pcs = [PcEntry('AAAA', 'system1', []), PcEntry('BBBB', 'MONISH', [])];
      s.activePc = 'AAAA';
      s.otherSink = (pc, json) => other.add((pc, json));
    });

    test('questions of both wait together, and each answer goes to its own', () {
      s.applyMessage(queue(['1']));
      s.onOtherPc('BBBB', queue(['1', '2']));
      expect(s.agentAsks.map((a) => a['id']), ['1', 'BBBB/1', 'BBBB/2']);
      expect(askWho(s.agentAsks[1]), endsWith('on MONISH'));
      expect(askWho(s.agentAsks[0]), isNot(contains('MONISH')));
      expect(s.asksOn('BBBB'), 2);

      s.touchAsk('BBBB/2');
      s.answerAsk('BBBB/2', 'Allow');
      expect(sent, isEmpty);
      expect(other, [
        ('BBBB', '{"AgentSeen":{"id":"2"}}'),
        ('BBBB', '{"AgentAnswer":{"id":"2","answer":"Allow"}}'),
      ]);
      s.answerAsk('1', 'Deny');
      expect(msgs('AgentAnswer').single, {'id': '1', 'answer': 'Deny'});
      expect(other, hasLength(2));

      // Each PC's list is only about its own.
      s.applyMessage(queue([]));
      expect(s.agentAsks.map((a) => a['id']), ['BBBB/1']);
      s.onOtherPc('BBBB', queue([]));
      expect(s.agentAsks, isEmpty);
    });

    test('forgetting one takes its questions along', () async {
      SharedPreferences.setMockInitialValues({});
      s.applyMessage(queue(['1']));
      s.onOtherPc('BBBB', queue(['2']));
      await s.forgetPc('BBBB');
      expect(s.agentAsks.map((a) => a['id']), ['1']);
      expect(s.pcs.map((p) => p.key), ['AAAA']);
      expect(s.othersUp, isEmpty);
      s.onOtherPc('BBBB', queue(['3']));
      expect(s.agentAsks, hasLength(1), reason: 'a late message of a forgotten PC');
    });

    test('nothing else of theirs is taken', () {
      s.onOtherPc('BBBB', {'ShowPage': {'page': 'x'}});
      s.onOtherPc('BBBB', {'Toast': {'text': 'x'}});
      expect(s.showPageId, isNull);
      expect(s.lastToast, isNull);
      s.onOtherPc('BBBB', {'Notification': {'app': 'Chat', 'title': 'Alex', 'body': 'hi', 'time': 1}});
      expect(s.banner!['app'], 'Chat · MONISH');
      expect(s.notifications, isEmpty, reason: 'that list is the PC on screen’s');
    });
  });
}
