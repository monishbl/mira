// The AI agent answer card: each button sends the answer the PC expects.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/agent_ask.dart';
import 'package:mira/deck_state.dart';

Map<String, dynamic> _ask(String kind, {List<Map<String, dynamic>> questions = const [], bool always = true}) => {
  'id': 'a1', 'agent': 'claude', 'session': 's', 'project': 'mira', 'kind': kind, 'tool': 'Bash',
  'title': 'Run tests', 'preview': 'cargo test', 'questions': questions, 'can_always': always, 'since': 100, 'until': 210,
};

Map<String, dynamic> _q(String q, {bool multi = false}) => {
  'question': q, 'header': 'H', 'multi': multi,
  'options': [{'label': 'React', 'description': 'Components'}, {'label': 'Vue', 'description': ''}],
};

Future<DeckState> _show(WidgetTester tester, Map<String, dynamic> ask) async {
  final s = DeckState()..pressSink = (_) {};
  s.applyMessage({'AgentAsks': [ask]});
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: AgentAskCard(state: s, ask: s.agentAsks.first)))));
  return s;
}

List<Object?> _answers(DeckState s, List<String> sent) => [for (final m in sent) (jsonDecode(m.substring(4)) as Map)['AgentAnswer']];

void main() {
  test('a touch tells the PC someone is at the phone, once per ask', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'AgentAsks': [_ask('permission')]});
    expect(sent, isEmpty, reason: 'nobody touched it yet: the PC only waits a glance');
    s.phoneTouched();
    s.phoneTouched();
    expect([for (final m in sent) jsonDecode(m.substring(4))], [{'AgentSeen': {'id': 'a1'}}]);
    // An ask arriving while the phone is in use counts as seen.
    sent.clear();
    s.applyMessage({'AgentAsks': [_ask('permission'), {..._ask('plan'), 'id': 'a2'}]});
    expect([for (final m in sent) jsonDecode(m.substring(4))], [{'AgentSeen': {'id': 'a2'}}]);
  });

  testWidgets('permission buttons', (tester) async {
    for (final (key, answer) in [('ask-allow', 'Allow'), ('ask-deny', 'Deny'), ('ask-always', 'AlwaysAllow'), ('ask-pc', 'OpenOnPc')]) {
      final sent = <String>[];
      final s = DeckState()..pressSink = sent.add;
      s.applyMessage({'AgentAsks': [_ask('permission')]});
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: AgentAskCard(state: s, ask: s.agentAsks.first)))));
      expect(find.text('cargo test\n', findRichText: true), findsOneWidget);
      await tester.tap(find.byKey(ValueKey(key)));
      expect(_answers(s, sent), [{'id': 'a1', 'answer': answer}]);
      expect(s.agentAsks, isEmpty, reason: 'answered: the card goes at once');
    }
  });

  testWidgets('no Always allow without a rule to add', (tester) async {
    final s = await _show(tester, _ask('permission', always: false));
    expect(find.byKey(const ValueKey('ask-always')), findsNothing);
    expect(s.agentAsks.length, 1);
  });

  testWidgets('plan approval', (tester) async {
    for (final (key, answer) in [('ask-approve', 'Approve'), ('ask-keep', 'KeepPlanning')]) {
      final sent = <String>[];
      final s = DeckState()..pressSink = sent.add;
      s.applyMessage({'AgentAsks': [_ask('plan')]});
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: AgentAskCard(state: s, ask: s.agentAsks.first)))));
      await tester.tap(find.byKey(ValueKey(key)));
      expect(_answers(s, sent), [{'id': 'a1', 'answer': answer}]);
    }
  });

  testWidgets('one question: a tap answers it', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'AgentAsks': [_ask('question', questions: [_q('Which?')])]});
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: AgentAskCard(state: s, ask: s.agentAsks.first)))));
    await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')));
    expect(_answers(s, sent), [
      {'id': 'a1', 'answer': {'Answers': [['Which?', 'Vue']]}},
    ]);
  });

  testWidgets('several questions, multi-select and typed answers', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'AgentAsks': [_ask('question', questions: [_q('Which?', multi: true), _q('Why?')])]});
    tester.view.physicalSize = const Size(412, 1400) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: AgentAskCard(state: s, ask: s.agentAsks.first)))));
    await tester.tap(find.byKey(const ValueKey('ask-send')));
    expect(sent, isEmpty, reason: 'not every question has an answer yet');
    await tester.tap(find.byKey(const ValueKey('ask-opt-React')).first);
    await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')).first);
    await tester.enterText(find.byKey(const ValueKey('ask-text-Why?')), 'Smaller');
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('ask-send')));
    expect(_answers(s, sent), [
      {'id': 'a1', 'answer': {'Answers': [['Which?', 'React, Vue'], ['Why?', 'Smaller']]}},
    ]);
  });

  testWidgets('an ask answered elsewhere leaves the list', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({'AgentAsks': [_ask('permission')]});
    final seq = s.askSeq;
    s.applyMessage({'AgentAsks': [_ask('permission')]});
    expect(s.askSeq, seq, reason: 'the same ask again is not new');
    s.applyMessage({'AgentAsks': []});
    expect(s.agentAsks, isEmpty);
    expect(s.askGot, isEmpty);
  });

  testWidgets('the pop-up follows the setting', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'one', 'name': 'One', 'tiles': [{'id': 'ai', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': 'AI', 'icon': null, 'kind': 'AiSessions'}]},
    ]}});
    s.applyMessage({'AgentAsks': [_ask('permission')]});
    askHost.value = s;
    addTearDown(() => askHost.value = null);
    await tester.pumpWidget(MaterialApp(
      builder: (context, child) => Stack(children: [?child, const Positioned.fill(child: AgentAskLayer())]),
      home: const Scaffold(body: SizedBox.expand()),
    ));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('ask-hide')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('ask-allow')), findsNothing, reason: 'put away');
    s.asksHidden.clear();
    await s.setAskMode('widget');
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('ask-allow')), findsNothing, reason: 'only in the AI widget');
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [{'id': 'one', 'name': 'One', 'tiles': []}]}});
    s.setAskMode('widget');
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget, reason: 'no AI widget: it pops up anyway');
  });
}
