// AI agents' questions on the phone: each button sends the answer the PC
// expects, questions step through to a review, the stack keeps its order,
// and a card that ends elsewhere says how. Goldens: test/goldens/ask-*.png.
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/agent_ask.dart';
import 'package:mira/ask_layer.dart';
import 'package:mira/deck_state.dart';

const _t0 = 1000000;

Map<String, dynamic> _ask(
  String kind, {
  String id = 'a1',
  int since = 100,
  String tool = 'Bash',
  String preview = 'cargo test -p mira-daemon -- history',
  List<Map<String, dynamic>> questions = const [],
  List<Map<String, dynamic>> scopes = const [],
  bool always = true,
  String risk = 'safe',
  String riskLabel = 'Read-only',
  String why = '',
  String project = 'mira',
  String agent = 'claude',
}) => {
  'ask': {
    'id': id, 'agent': agent, 'session': 's', 'project': project, 'kind': kind, 'tool': tool,
    'title': 'Run the history tests', 'preview': preview, 'questions': questions, 'can_always': always,
    'since': since, 'until': since + 120,
  },
  'session_title': 'feedback sliders', 'cwd': '~/Projects/Personal/mira', 'scopes': scopes,
  'risk': risk, 'risk_label': riskLabel, 'why': why, 'file': '', 'adds': 0, 'dels': 0,
};

Map<String, dynamic> _q(String q, {String header = 'H', bool multi = false, List<(String, String)> opts = const [('React', 'Components'), ('Vue', '')]}) => {
  'question': q, 'header': header, 'multi': multi,
  'options': [for (final (l, d) in opts) {'label': l, 'description': d}],
};

const _scopes = [
  {'index': 2, 'label': 'This exact command', 'detail': 'rm -rf build/ && cargo build --release'},
  {'index': 0, 'label': 'cargo build:*', 'detail': 'Any cargo build in this project'},
];

DeckState _state(List<String> sent, List<Map<String, dynamic>> asks, {List<Map<String, dynamic>> ended = const []}) {
  final s = DeckState()..pressSink = sent.add;
  s.applyMessage({'AgentQueue': {'asks': asks, 'ended': ended}});
  for (final id in s.askGot.keys) {
    s.askGot[id] = _t0;
  }
  return s;
}

List<Object?> _answers(List<String> sent) => [
  for (final m in sent)
    if ((jsonDecode(m.substring(4)) as Map).containsKey('AgentAnswer')) (jsonDecode(m.substring(4)) as Map)['AgentAnswer']['answer'],
];

List<Object?> _msgs(List<String> sent) => [for (final m in sent) jsonDecode(m.substring(4))];

/// One card on its own (no layer), at the design's size.
Future<void> _card(WidgetTester tester, DeckState s, {double width = 600}) async {
  tester.view.physicalSize = const Size(800, 360) * 3;
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      backgroundColor: Colors.black,
      body: Center(child: SizedBox(width: width, child: AgentAskCard(key: UniqueKey(), state: s, ask: s.agentAsks.first))),
    ),
  ));
  await tester.pump();
}

/// A stand-in Home under the layer.
class _Deck extends StatelessWidget {
  const _Deck();

  @override
  Widget build(BuildContext context) => Container(
    color: Colors.black,
    padding: const EdgeInsets.fromLTRB(40, 8, 10, 6),
    child: Row(
      children: [
        Expanded(child: Container(decoration: BoxDecoration(borderRadius: BorderRadius.circular(22), gradient: const LinearGradient(colors: [Color(0xFF4D5AA8), Color(0xFF121218)])))),
        const SizedBox(width: 8),
        Expanded(
          child: Column(
            children: [
              Expanded(child: Container(decoration: BoxDecoration(borderRadius: BorderRadius.circular(22), color: const Color(0xFF25213A)))),
              const SizedBox(height: 8),
              Expanded(child: Container(decoration: BoxDecoration(borderRadius: BorderRadius.circular(22), color: const Color(0xFF2C2C30)))),
            ],
          ),
        ),
      ],
    ),
  );
}

Future<void> _layer(WidgetTester tester, DeckState s) async {
  tester.view.physicalSize = const Size(800, 360) * 3;
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  askHost.value = s;
  addTearDown(() => askHost.value = null);
  await tester.pumpWidget(MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'),
    builder: (context, child) => Stack(children: [?child, const Positioned.fill(child: AgentAskLayer())]),
    home: const _Deck(),
  ));
}

Future<void> _run(WidgetTester tester, [int ms = 2500]) async {
  for (var i = 0; i < ms ~/ 50; i++) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

Future<void> _fonts() async {
  final dir = '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  final icons = FontLoader('MaterialIcons')..addFont(Future.value(ByteData.sublistView(File('$dir/MaterialIcons-Regular.otf').readAsBytesSync())));
  await icons.load();
  Future<void> own(String family, List<String> files) async {
    final l = FontLoader(family);
    for (final f in files) {
      l.addFont(Future.value(ByteData.sublistView(File('assets/fonts/$f').readAsBytesSync())));
    }
    await l.load();
  }

  await own('Inter', ['Inter-Light.ttf', 'Inter-Regular.ttf', 'Inter-Medium.ttf', 'Inter-SemiBold.ttf', 'Inter-Bold.ttf']);
  await own('JetBrainsMono', ['JetBrainsMono-Regular.ttf', 'JetBrainsMono-Medium.ttf']);
}

void main() {
  setUpAll(_fonts);
  setUp(() => askNow = () => _t0 + 4000);

  test('a touch tells the PC someone is at the phone, once per ask', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'AgentQueue': {'asks': [_ask('permission')], 'ended': []}});
    expect(sent, isEmpty, reason: 'nobody touched it yet: the PC only waits a glance');
    s.phoneTouched();
    s.phoneTouched();
    expect(_msgs(sent), [{'AgentSeen': {'id': 'a1'}}]);
    sent.clear();
    s.applyMessage({'AgentQueue': {'asks': [_ask('permission'), _ask('plan', id: 'a2')], 'ended': []}});
    expect(_msgs(sent), [{'AgentSeen': {'id': 'a2'}}], reason: 'arriving while the phone is in use counts as seen');
  });

  test('the full queue wins over the plain list', () {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({'AgentAsks': [_ask('permission')['ask']]});
    expect(s.agentAsks.single['id'], 'a1', reason: 'an older PC only sends the plain list');
    s.applyMessage({'AgentQueue': {'asks': [_ask('permission', id: 'a2')], 'ended': [{'id': 'a1', 'how': 'terminal', 'result': 'Allowed', 'at': 1}]}});
    expect(s.agentAsks.single['cwd'], '~/Projects/Personal/mira', reason: 'flat: the ask and its extras');
    expect(s.agentAsks.single['kind'], 'permission');
    expect(s.askEnds['a1']?['how'], 'terminal');
    s.applyMessage({'AgentAsks': [_ask('permission')['ask']]});
    expect(s.agentAsks.single['id'], 'a2', reason: 'ignored once the queue came');
  });

  test('stack order: oldest first, a question never behind two prompts', () {
    final l = askOrder([
      {'id': 'p3', 'kind': 'permission', 'since': 3},
      {'id': 'q', 'kind': 'question', 'since': 4},
      {'id': 'p1', 'kind': 'permission', 'since': 1},
      {'id': 'p2', 'kind': 'permission', 'since': 2},
    ]);
    expect([for (final a in l) a['id']], ['p1', 'q', 'p2', 'p3']);
    expect([for (final a in askOrder([{'id': 'p', 'kind': 'permission', 'since': 2}, {'id': 'x', 'kind': 'plan', 'since': 1}])) a['id']], ['x', 'p']);
  });

  group('permission', () {
    testWidgets('Allow, and the header', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('permission')]);
      await _card(tester, s);
      expect(find.text('Run this command?'), findsOneWidget);
      expect(find.text('Claude Code · mira'), findsOneWidget);
      expect(find.text('“feedback sliders” · waiting 0:04'), findsOneWidget);
      expect(find.text('Read-only'), findsOneWidget);
      expect(find.text('Allow'), findsOneWidget, reason: 'read-only: plain Allow');
      await tester.tap(find.byKey(const ValueKey('ask-allow')));
      expect(_answers(sent), ['Allow']);
      expect(s.agentAsks, isEmpty, reason: 'answered: gone here at once');
    });

    testWidgets('risky: plain words, red chip, Allow once', (tester) async {
      final s = _state([], [_ask('permission', preview: 'rm -rf build/ && cargo build --release', risk: 'danger', riskLabel: 'Deletes files', why: 'Deletes the build/ folder, then runs cargo build.', scopes: _scopes)]);
      await _card(tester, s);
      expect(find.text('Deletes the build/ folder, then runs cargo build.'), findsOneWidget);
      expect(find.text('Deletes files'), findsOneWidget);
      expect(find.text('Allow once'), findsOneWidget);
    });

    testWidgets('Deny… passes what to do instead', (tester) async {
      for (final (typed, answer) in [('use cargo clean', {'DenyWith': 'use cargo clean'}), ('', 'Deny')]) {
        final sent = <String>[];
        final s = _state(sent, [_ask('permission')]);
        await _card(tester, s);
        await tester.tap(find.byKey(const ValueKey('ask-deny')));
        await tester.pump();
        expect(find.textContaining('Tell Claude what to do instead'), findsOneWidget);
        if (typed.isNotEmpty) await tester.enterText(find.byType(TextField), typed);
        await tester.tap(find.byKey(const ValueKey('ask-deny-send')));
        expect(_answers(sent), [answer]);
      }
    });

    testWidgets('Always allow: narrowest scope, or one from the list', (tester) async {
      var sent = <String>[];
      var s = _state(sent, [_ask('permission', scopes: _scopes)]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-always')));
      expect(_answers(sent), [{'AlwaysAllowAt': 2}], reason: 'the exact command, narrowest first');

      sent = <String>[];
      s = _state(sent, [_ask('permission', scopes: _scopes)]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-scopes')));
      await tester.pump();
      expect(find.text('Any cargo build in this project'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-scope-1')));
      expect(_answers(sent), [{'AlwaysAllowAt': 0}], reason: "the agent's own index");

      // An older PC: no list, its first suggestion.
      sent = <String>[];
      s = _state(sent, [_ask('permission')]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-always')));
      expect(_answers(sent), ['AlwaysAllow']);

      s = _state([], [_ask('permission', always: false)]);
      await _card(tester, s);
      expect(find.byKey(const ValueKey('ask-always')), findsNothing, reason: 'no rule to add');
    });

    testWidgets('Open on PC without the layer hands over at once', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('permission')]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-pc')));
      expect(_msgs(sent), [
        {'AgentFocus': {'id': 'a1'}},
        {'AgentAnswer': {'id': 'a1', 'answer': 'OpenOnPc'}},
      ]);
    });

    testWidgets('edits show a coloured diff with counts', (tester) async {
      final a = _ask('permission', tool: 'Write', preview: '@@ 41 41\n- old\n+ new\n+ more', risk: '', riskLabel: '');
      a['file'] = 'admin/src/Settings.tsx';
      a['adds'] = 2;
      a['dels'] = 1;
      final s = _state([], [a]);
      await _card(tester, s);
      expect(find.text('+2 −1 · tap to see all', findRichText: true), findsOneWidget);
      expect(find.text('- old'), findsOneWidget);
      expect(find.text('41'), findsNWidgets(2), reason: 'old and new line numbers');
    });
  });

  group('questions', () {
    testWidgets('one single-choice question: a tap answers it', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: [_q('Which?')])]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')));
      await tester.pump(const Duration(milliseconds: 100));
      expect(sent, isEmpty, reason: 'the tick shows first');
      await tester.pump(const Duration(milliseconds: 200));
      expect(_answers(sent), [{'Answers': [['Which?', 'Vue']]}]);
    });

    testWidgets('several: steps, multi-select, review, change, send', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [
        _ask('question', questions: [
          _q('Where should the undo history live?', header: 'Storage', opts: [('On the PC (Recommended)', 'Survives restarts'), ('On the phone', 'Works offline')]),
          _q('What should one undo step cover?', header: 'Scope', opts: [('One gesture', ''), ('Every edit', '')]),
          _q('Which extras?', header: 'Extras', multi: true, opts: [('Redo', ''), ('History list', ''), ('Shake to undo', '')]),
        ]),
      ]);
      await _card(tester, s, width: 680);
      expect(find.text('asks 3 questions · waiting 0:04'), findsOneWidget);
      expect(find.text('RECOMMENDED', findRichText: true), findsNothing);
      expect(find.textContaining('RECOMMENDED', findRichText: true), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-opt-On the PC (Recommended)')));
      await _run(tester, 700);
      expect(find.text('What should one undo step cover?'), findsOneWidget, reason: 'single choice moves on by itself');
      expect(find.text('✓ Storage', findRichText: true), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-opt-Every edit')));
      await _run(tester, 700);
      // Multi-select: checkboxes and Next.
      expect(tester.widget<GestureDetector>(find.ancestor(of: find.text('Next'), matching: find.byType(GestureDetector)).first).onTap, isNull);
      await tester.tap(find.byKey(const ValueKey('ask-opt-Redo')));
      await tester.tap(find.byKey(const ValueKey('ask-opt-Shake to undo')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      await _run(tester, 700);
      expect(find.text('Send these answers?'), findsOneWidget);
      expect(find.text('Redo, Shake to undo'), findsOneWidget);
      // Change the second one.
      await tester.tap(find.byKey(const ValueKey('ask-change-1')));
      await _run(tester, 700);
      await tester.tap(find.byKey(const ValueKey('ask-opt-One gesture')));
      await _run(tester, 700);
      expect(find.text('Which extras?'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      await _run(tester, 700);
      expect(sent, isEmpty, reason: 'nothing goes before Send answers');
      await tester.tap(find.byKey(const ValueKey('ask-send-all')));
      expect(_answers(sent), [
        {'Answers': [
          ['Where should the undo history live?', 'On the PC (Recommended)'],
          ['What should one undo step cover?', 'One gesture'],
          ['Which extras?', 'Redo, Shake to undo'],
        ]},
      ]);
    });

    testWidgets('Other… becomes a text answer', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: [_q('Which config file?')])]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-other')));
      await tester.pump();
      await tester.enterText(find.byType(TextField), 'config.rs, next to frame_rate');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      expect(_answers(sent), [{'Answers': [['Which config file?', 'config.rs, next to frame_rate']]}]);
    });

    testWidgets('a text question: Send waits for words; quick replies send', (tester) async {
      final sent = <String>[];
      final q = _q('What should the empty-cart message say?', opts: [('Keep the current text', ''), ('Something shorter', '')])..['text'] = true;
      final s = _state(sent, [_ask('question', agent: 'codex', project: 'website', questions: [q])]);
      await _card(tester, s);
      expect(find.text('Codex · website'), findsOneWidget);
      expect(tester.testTextInput.isVisible, isFalse, reason: 'no surprise keyboard');
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      expect(sent, isEmpty, reason: 'Send is off while empty');
      await tester.tap(find.byKey(const ValueKey('ask-quick-Something shorter')));
      expect(_answers(sent), [{'Answers': [['What should the empty-cart message say?', 'Something shorter']]}]);

      final sent2 = <String>[];
      final s2 = _state(sent2, [_ask('question', questions: [_q('Why?', opts: [])])]);
      await _card(tester, s2);
      expect(find.byKey(const ValueKey('ask-mic')), findsNothing, reason: 'no recognizer here: no mic');
      await tester.enterText(find.byType(TextField), 'Because');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      expect(_answers(sent2), [{'Answers': [['Why?', 'Because']]}]);
    });
    testWidgets('stepping between two text questions keeps each its own field', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: [_q('Why?', opts: []), _q('How?', opts: [])])]);
      await _card(tester, s);
      await tester.enterText(find.byType(TextField), 'Because');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      // Mid cross-fade both steps' fields are in the tree.
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.byType(TextField, skipOffstage: false), findsNWidgets(2));
      await _run(tester, 700);
      await tester.enterText(find.byType(TextField), 'Carefully');
      await tester.tap(find.byKey(const ValueKey('ask-back')));
      await tester.pump(const Duration(milliseconds: 100));
      await _run(tester, 700);
      expect(find.text('Because'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  });

  testWidgets('plan approval', (tester) async {
    for (final (key, typed, answer) in [
      ('ask-approve-auto', '', 'ApproveAcceptEdits'),
      ('ask-approve', '', 'Approve'),
      ('ask-keep', 'Split step 2', {'KeepPlanningWith': 'Split step 2'}),
      ('ask-keep', '', 'KeepPlanning'),
    ]) {
      final sent = <String>[];
      final s = _state(sent, [_ask('plan', preview: '# Offline\n1. Add `offline`\n2. Tests')]);
      await _card(tester, s, width: 728);
      expect(find.text('Claude Code · mira — plan ready'), findsOneWidget);
      expect(find.text('“feedback sliders” · 2 steps · waiting 0:04'), findsOneWidget);
      await tester.tap(find.byKey(ValueKey(key)));
      await tester.pump();
      if (key == 'ask-keep') {
        if (typed.isNotEmpty) await tester.enterText(find.byType(TextField), typed);
        await tester.tap(find.byKey(const ValueKey('ask-keep-send')));
      }
      expect(_answers(sent), [answer]);
    }
  });

  group('layer', () {
    testWidgets('arrives as a capsule, opens into the card, Later folds it', (tester) async {
      final s = _state([], [_ask('permission')]);
      await _layer(tester, s);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Claude Code needs you'), findsOneWidget);
      expect(find.byKey(const ValueKey('ask-allow')), findsNothing, reason: 'holds a beat first');
      expect(askShowing.value, isTrue);
      await _run(tester, 1600);
      expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget);
      expect(askRecede.value, closeTo(1, 0.01), reason: 'Home recedes');
      await tester.tap(find.byKey(const ValueKey('ask-later')));
      await _run(tester, 1200);
      expect(find.byKey(const ValueKey('ask-allow')), findsNothing);
      expect(s.agentAsks, hasLength(1), reason: 'still waiting');
      expect(find.byKey(const ValueKey('ask-waiting')), findsOneWidget, reason: 'no AI widget: a capsule keeps it');
      await tester.tap(find.byKey(const ValueKey('ask-waiting')));
      await _run(tester, 1200);
      expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget);
    });

    testWidgets('a stack: 1 of 3, oldest first, answering brings the next', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [
        _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'),
        _ask('permission', id: 'a', since: 100),
        _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode'),
      ]);
      await _layer(tester, s);
      await _run(tester);
      expect(find.text('1 of 3'), findsOneWidget);
      expect(find.text('3 waiting'), findsOneWidget);
      expect(find.text('Claude Code · mira'), findsOneWidget);
      expect(find.text('Codex · website'), findsOneWidget, reason: 'peeking behind');
      await tester.tap(find.byKey(const ValueKey('ask-allow')));
      expect(_answers(sent), ['Allow']);
      expect((jsonDecode(sent.last.substring(4)) as Map)['AgentAnswer']['id'], 'a');
      await _run(tester, 800);
      expect(find.text('1 of 2'), findsOneWidget);
      expect(find.text('Codex · website'), findsWidgets);
      // Swipe to look ahead.
      await tester.drag(find.byKey(const ValueKey('l-front')), const Offset(-200, 0));
      await _run(tester, 800);
      expect(find.text('2 of 2'), findsOneWidget);
    });

    for (final (how, result, text) in [
      ('terminal', 'Allowed', 'Answered on the PC'),
      ('timeout', '', 'Back in the terminal — nothing was decided'),
      ('gone', '', 'Claude Code stopped asking'),
      ('answered', 'Denied', 'Answered on another phone'),
    ]) {
      testWidgets('ended elsewhere ($how) says so and leaves', (tester) async {
        final sent = <String>[];
        final s = _state(sent, [_ask('permission')]);
        await _layer(tester, s);
        await _run(tester);
        s.applyMessage({'AgentQueue': {'asks': [], 'ended': [{'id': 'a1', 'how': how, 'result': result, 'at': 1}]}});
        await _run(tester, 900);
        expect(find.text(text), findsOneWidget);
        if (result.isNotEmpty) expect(find.textContaining(result), findsOneWidget);
        await _run(tester, 1200);
        expect(find.text(text), findsNothing);
        expect(askShowing.value, isFalse);
        expect(_answers(sent), isEmpty, reason: 'never decides by itself');
      });
    }

    testWidgets('Open on PC: a chip for 2 s, tap brings it back, then the terminal', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('permission')]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-pc')));
      await _run(tester, 1500);
      expect(find.text('Opened on the PC'), findsOneWidget);
      expect(_msgs(sent), [{'AgentFocus': {'id': 'a1'}}], reason: 'the terminal comes forward; the ask keeps waiting');
      await tester.tap(find.byKey(const ValueKey('ask-chip')));
      await _run(tester, 1500);
      expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget, reason: 'back on the phone');
      await tester.tap(find.byKey(const ValueKey('ask-pc')));
      await _run(tester, 4000);
      expect(_answers(sent), ['OpenOnPc']);
      expect(find.text('Opened on the PC'), findsNothing);
    });

    testWidgets('a chip whose ask went meanwhile goes, and the next ask still comes', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('permission')]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-pc')));
      await _run(tester, 1500);
      s.applyMessage({'AgentQueue': {'asks': [], 'ended': [{'id': 'a1', 'how': 'timeout', 'result': '', 'at': 1}]}});
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-chip')));
      await _run(tester, 1500);
      expect(find.byKey(const ValueKey('ask-chip')), findsNothing, reason: 'not stranded');
      final next = _ask('permission')..['id'] = 'a2';
      s.applyMessage({'AgentQueue': {'asks': [next], 'ended': []}});
      s.askGot['a2'] = _t0;
      await _run(tester, 3000);
      expect(find.byKey(const ValueKey('ask-card')), findsOneWidget, reason: 'later asks still show');
      expect(_answers(sent), isEmpty);
    });

    testWidgets('typing in landscape docks a compact card above the keyboard', (tester) async {
      final s = _state([], [_ask('question', questions: [_q('Which config file should the flag live in?')])]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-other')));
      await tester.pump();
      await tester.showKeyboard(find.byType(TextField));
      tester.view.viewInsets = const FakeViewPadding(bottom: 168 * 3);
      await _run(tester, 600);
      expect(find.byKey(const ValueKey('ask-compact')), findsOneWidget);
      expect(tester.getTopLeft(find.byKey(const ValueKey('ask-card'))).dy, 8);
      expect(find.text('Claude Code · mira · Other answer'), findsOneWidget);
    });

    testWidgets('the pop-up follows the setting', (tester) async {
      final s = _state([], [_ask('permission')]);
      s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
        {'id': 'one', 'name': 'One', 'tiles': [{'id': 'ai', 'x': 0, 'y': 0, 'w': 4, 'h': 4, 'label': 'AI', 'icon': null, 'kind': 'AiSessions'}]},
      ]}});
      await s.setAskMode('widget');
      await _layer(tester, s);
      await _run(tester);
      expect(find.byKey(const ValueKey('ask-allow')), findsNothing, reason: 'only in the AI widget');
      await s.setAskMode('popup');
      await _run(tester);
      expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget);
    });
  });

  group('goldens', () {
    Future<void> shot(WidgetTester tester, String name) async {
      await expectLater(find.byType(MaterialApp), matchesGoldenFile('goldens/ask-$name.png'));
    }

    testWidgets('permission', (tester) async {
      final s = _state([], [_ask('permission', preview: 'rm -rf build/ && cargo build --release', risk: 'danger', riskLabel: 'Deletes files', why: 'Deletes the build/ folder, then runs cargo build.', scopes: _scopes)]);
      await _layer(tester, s);
      await _run(tester);
      await shot(tester, 'permission');
      await tester.tap(find.byKey(const ValueKey('ask-scopes')));
      await _run(tester, 300);
      await shot(tester, 'permission-scopes');
    });

    testWidgets('questions', (tester) async {
      final s = _state([], [
        _ask('question', questions: [
          _q('Where should the undo history live?', header: 'Storage', opts: [('On the PC (Recommended)', 'Survives phone restarts; one place for every device'), ('On the phone', 'Works offline; lost when the app restarts')]),
          _q('What should one undo step cover?', header: 'Scope', opts: [('One gesture', 'A move to another screen is one step'), ('Every edit', 'Finest control, more taps')]),
          _q('Which extras do you want? (pick any)', header: 'Extras', multi: true, opts: [('Redo', 'Step forward again'), ('History list', 'See every change and jump to one')]),
        ]),
      ]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-opt-On the PC (Recommended)')));
      await _run(tester, 800);
      await shot(tester, 'question-step');
      await tester.tap(find.byKey(const ValueKey('ask-opt-One gesture')));
      await _run(tester, 800);
      await tester.tap(find.byKey(const ValueKey('ask-opt-Redo')));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-next')));
      await _run(tester, 800);
      await shot(tester, 'question-review');
    });

    testWidgets('plan', (tester) async {
      final s = _state([], [
        _ask('plan', preview: '## Offline switch + local-first lyrics\n1. Add `offline` to `Config` and the admin panel.\n2. Wrap the shared `reqwest::Client`: refuse requests when offline.\n3. Weather: keep the last value, mark it stale.\n4. Lyrics: Cider API → `.lrc` → embedded tags → LRCLIB.\n5. Phone: Settings → Connection → "Offline".\n6. Tests: guard refuses, lyrics order, config parse.\n7. Build, install, check on the phone.'),
      ]);
      await _layer(tester, s);
      await _run(tester);
      await shot(tester, 'plan');
    });

    testWidgets('stack', (tester) async {
      final s = _state([], [
        _ask('permission', id: 'a', since: 100, preview: 'git push origin feat/offline', risk: '', riskLabel: ''),
        _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'),
        _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode'),
      ]);
      await _layer(tester, s);
      await _run(tester);
      await shot(tester, 'stack');
    });

    testWidgets('keyboard dock', (tester) async {
      final s = _state([], [_ask('question', questions: [_q('Which config file should the flag live in?')])]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-other')));
      await tester.pump();
      await tester.enterText(find.byType(TextField), 'crates/mira-daemon/src/config.rs, next to frame_rate');
      tester.view.viewInsets = const FakeViewPadding(bottom: 168 * 3);
      await _run(tester, 600);
      await shot(tester, 'keyboard');
    });
  });
}
