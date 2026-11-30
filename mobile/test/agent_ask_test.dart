// AI agents' questions on the phone: each button sends the answer the PC
// expects, questions step through to a review, the stack keeps its order,
// and a card that ends elsewhere says how. Goldens: test/goldens/ask-*.png.
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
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

/// What went to the PC, but for AgentSeen (a touch on the card, which
/// every tap here is: see the test of its own).
List<Object?> _msgs(List<String> sent) => [
  for (final m in sent)
    if (!(jsonDecode(m.substring(4)) as Map).containsKey('AgentSeen')) jsonDecode(m.substring(4)),
];

List<Object?> _seen(List<String> sent) => [
  for (final m in sent)
    if ((jsonDecode(m.substring(4)) as Map).containsKey('AgentSeen')) jsonDecode(m.substring(4)),
];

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

Future<void> _layer(WidgetTester tester, DeckState s, {Widget home = const _Deck()}) async {
  tester.view.physicalSize = const Size(800, 360) * 3;
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.reset);
  askHost.value = s;
  addTearDown(() => askHost.value = null);
  await tester.pumpWidget(MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'),
    builder: (context, child) => Stack(children: [?child, const Positioned.fill(child: AgentAskLayer())]),
    home: home,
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

  testWidgets('a touch on the card keeps it on the phone: AgentSeen, once; not ✕, not elsewhere', (tester) async {
    final sent = <String>[];
    final s = _state(sent, [_ask('permission'), _ask('plan', id: 'a2')]);
    expect(sent, isEmpty, reason: 'nobody touched it yet: the PC only waits a glance');
    s.touchAsk('nope');
    expect(sent, isEmpty, reason: 'not an ask that waits');
    var later = 0;
    tester.view.physicalSize = const Size(800, 360) * 3;
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        backgroundColor: Colors.black,
        body: Center(child: SizedBox(width: 600, child: AgentAskCard(state: s, ask: s.agentAsks.first, onLater: () => later++))),
      ),
    ));
    await tester.pump();
    // ✕ puts it away: that mustn't hold the terminal up.
    await tester.tap(find.byKey(const ValueKey('ask-later')));
    expect((later, sent.length), (1, 0));
    // Anywhere else on the card counts: its title, the middle.
    await tester.tap(find.text('Claude Code · mira'));
    await tester.tapAt(tester.getCenter(find.byKey(const ValueKey('ask-card'))));
    await tester.pump();
    expect(_seen(sent), [{'AgentSeen': {'id': 'a1'}}], reason: 'once per ask');
    s.touchAsk('a2');
    expect(_seen(sent).last, {'AgentSeen': {'id': 'a2'}});
  });

  test('the ring counts the 10 s glance, then two minutes from the touch', () {
    final s = _state([], [_ask('permission')]);
    final a = s.agentAsks.first;
    // The PC's step for a new ask: its glance.
    s.applyMessage({'AgentSteps': [{'id': 'a1', 'step': 0, 'answers': [], 'since': 100, 'until': 110}]});
    expect(askClock(s, a), (4, 6, 10), reason: '4 s into the 10 s glance');
    // Touched at 7 s: the PC gives the step two minutes from then.
    askNow = () => _t0 + 7000;
    s.applyMessage({'AgentSteps': [{'id': 'a1', 'step': 0, 'answers': [], 'since': 107, 'until': 227}]});
    expect(askClock(s, a), (7, 120, 120));
    askNow = () => _t0 + 37000;
    expect(askClock(s, a), (37, 90, 120));
    // The same clock again (any other message): it keeps counting.
    s.applyMessage({'AgentSteps': [{'id': 'a1', 'step': 0, 'answers': [], 'since': 107, 'until': 227}]});
    expect(askClock(s, a), (37, 90, 120));
    expect(s.askMoved['a1'] ?? 0, 0, reason: 'a new clock is no move to follow');
  });

  test('a pick in the glance: its echo with the two minutes restarts the ring', () {
    final sent = <String>[];
    final s = _state(sent, [_ask('question', questions: [_q('Which music?'), _q('Which lights?')])]);
    final a = s.agentAsks.first;
    s.applyMessage({'AgentSteps': [{'id': 'a1', 'step': 0, 'answers': [], 'since': 100, 'until': 110}]});
    askNow = () => _t0 + 5000;
    s.askProgress('a1', 1, [['Which music?', 'Vue']]);
    askNow = () => _t0 + 5300;
    s.applyMessage({'AgentSteps': [{'id': 'a1', 'step': 1, 'answers': [['Which music?', 'Vue']], 'since': 105, 'until': 225}]});
    expect(askClock(s, a), (5, 120, 120));
  });

  test('asks the terminal took show as a short toast, each once', () {
    final s = DeckState()..pressSink = (_) {};
    final n = {'id': 'n1', 'text': 'Claude is asking in the terminal', 'profile': 'sol', 'project': 'mira', 'title': 'Run the tests', 'at': 1};
    s.applyMessage({'AgentNotices': [n]});
    expect((s.lastToast, s.toastSeq, s.toastSeconds), ('Claude is asking in the terminal · sol · Run the tests', 1, 6));
    s.applyMessage({'AgentNotices': [n]});
    expect(s.toastSeq, 1, reason: 'shown once');
    s.applyMessage({'AgentNotices': [n, {...n, 'id': 'n2', 'text': 'Asked in the terminal', 'profile': ''}]});
    expect((s.lastToast, s.toastSeq), ('Asked in the terminal · Run the tests', 2));
  });

  testWidgets('"Both": once the terminal has it, the card only says so', (tester) async {
    final sent = <String>[];
    final s = _state(sent, [_ask('question', questions: [_q('Which framework?')])]);
    await _card(tester, s);
    expect(find.text('React'), findsOneWidget, reason: 'answerable while the phone has it');
    expect(find.byKey(const ValueKey('ask-in-terminal')), findsNothing);
    s.applyMessage({'AgentInTerminal': ['a1']});
    await tester.pump();
    expect(s.askInTerminal, {'a1'});
    expect(find.byKey(const ValueKey('ask-in-terminal')), findsOneWidget);
    expect(find.text('Which framework?'), findsOneWidget);
    expect(find.text('Answering in the terminal'), findsOneWidget);
    expect(find.text('React'), findsNothing, reason: 'nothing to answer here');
    expect(find.byKey(const ValueKey('ask-pc')), findsNothing);
    expect(_answers(sent), isEmpty);
    // The whole list each time: gone from it, the card is as before.
    s.applyMessage({'AgentInTerminal': <String>[]});
    await tester.pump();
    expect(find.byKey(const ValueKey('ask-in-terminal')), findsNothing);
    expect(find.text('React'), findsOneWidget);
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

  test('stack order holds: what peeked next comes next', () {
    final asks = [
      {'id': 'bash', 'kind': 'permission', 'since': 1},
      {'id': 'edit', 'kind': 'permission', 'since': 2},
      {'id': 'plan', 'kind': 'plan', 'since': 3},
      {'id': 'rm', 'kind': 'permission', 'since': 4},
    ];
    var o = askStack([], asks);
    expect(o, ['bash', 'plan', 'edit', 'rm']);
    o = askStack(o, asks.skip(1).toList());
    expect(o, ['plan', 'edit', 'rm'], reason: 'the plan was promised next: the Edit stays behind it');
    final q = {'id': 'q', 'kind': 'question', 'since': 5};
    o = askStack(o, [...asks.skip(1), q], front: 'plan');
    expect(o, ['plan', 'q', 'edit', 'rm'], reason: 'a new question goes right behind the front card');
    final q2 = {'id': 'q2', 'kind': 'question', 'since': 6};
    o = askStack(o, [...asks.skip(1), q, q2], front: 'edit');
    expect(o, ['plan', 'q', 'edit', 'q2', 'rm'], reason: 'behind the card looked at');
    expect(askStack(o, [...asks.skip(1), q, q2, {'id': 'p9', 'kind': 'permission', 'since': 0}]).last, 'p9', reason: 'a permission joins the back');
  });

  test('a goodbye names the action: the command, or the file of an edit', () {
    final bash = _ask('permission', preview: 'npm run build');
    final flat = {...bash['ask'] as Map<String, dynamic>, ...bash}..remove('ask');
    expect(endText({'how': 'terminal', 'result': 'Allowed'}, flat).$2, 'Allowed · npm run build');
    final edit = {...flat, 'tool': 'Edit', 'preview': '@@ 41 41\n- old\n+ new', 'file': 'crates/mira-daemon/src/weather.rs'};
    expect(endText({'how': 'terminal', 'result': 'Allowed'}, edit).$2, 'Allowed · weather.rs');
    expect(endText({'how': 'terminal', 'result': 'Denied'}, {...edit, 'tool': 'Write', 'file': r'C:\src\Settings.tsx'}).$2, 'Denied · Settings.tsx');
  });

  test("a question's goodbye names it by its header, with no Allowed", () {
    final q = _ask('question', questions: [_q('Which music source should play?', header: 'Music source')]);
    final flat = {...q['ask'] as Map<String, dynamic>, ...q}..remove('ask');
    final (title, sub, _, _) = endText({'how': 'terminal', 'result': 'Allowed'}, flat);
    expect(title, 'Answered in the terminal');
    expect(sub, 'Music source');
    // "Both": the terminal's form won, or was declined there.
    expect(endText({'how': 'terminal', 'result': 'Answered'}, flat).$1, 'Answered in the terminal');
    expect(endText({'how': 'terminal', 'result': 'Declined'}, flat).$1, 'Declined in the terminal');
    // A permission prompt answered at the PC keeps its wording.
    final bash = _ask('permission', preview: 'npm run build');
    expect(endText({'how': 'terminal', 'result': 'Allowed'}, {...bash['ask'] as Map<String, dynamic>, ...bash}..remove('ask')).$1, 'Answered on the PC');
  });

  for (final (result, text) in [('Answered', 'Answered in the terminal'), ('Declined', 'Declined in the terminal')]) {
    testWidgets('a question answered in the terminal first ($result) says so and folds', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: [_q('Which music source should play?', header: 'Music source')])]);
      await _layer(tester, s);
      await _run(tester);
      expect(find.byKey(const ValueKey('ask-card')), findsOneWidget);
      s.applyMessage({'AgentQueue': {'asks': [], 'ended': [{'id': 'a1', 'how': 'terminal', 'result': result, 'at': 1}]}});
      await _run(tester, 900);
      expect(find.text(text), findsOneWidget);
      expect(find.text('Music source'), findsOneWidget, reason: 'named by its header');
      await _run(tester, 1200);
      expect(find.text(text), findsNothing, reason: 'folded away');
      expect(askShowing.value, isFalse);
      expect(_answers(sent), isEmpty, reason: 'the phone sent nothing');
    });
  }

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
      expect(find.text('Always allow'), findsOneWidget, reason: 'the narrowest: plain');
      await tester.tap(find.byKey(const ValueKey('ask-scopes')));
      await tester.pump();
      expect(find.text('Any cargo build in this project'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-scope-1')));
      await tester.pump();
      expect(_msgs(sent), isEmpty, reason: 'a row only picks the scope');
      expect(find.byKey(const ValueKey('ask-scope-menu')), findsNothing);
      expect(find.text('Always allow cargo build:*'), findsOneWidget, reason: 'the button says which');
      await tester.tap(find.byKey(const ValueKey('ask-always')));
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

    testWidgets('Always allow shows its whole scope; a long one gives way in the middle', (tester) async {
      Future<String> picked(List<Map<String, dynamic>> scopes, {int pick = 1, String risk = 'safe'}) async {
        await _card(tester, _state([], [_ask('permission', scopes: scopes, risk: risk)]));
        if (pick > 0) {
          await tester.tap(find.byKey(const ValueKey('ask-scopes')));
          await tester.pump();
          await tester.tap(find.byKey(ValueKey('ask-scope-$pick')));
          await tester.pump();
        }
        final text = find.descendant(of: find.byKey(const ValueKey('ask-always')), matching: find.byType(Text));
        expect(tester.renderObject<RenderParagraph>(text).didExceedMaxLines, isFalse, reason: 'never cut at the end');
        return tester.widget<Text>(text).data!;
      }

      expect(await picked(_scopes), 'Always allow cargo build:*');
      expect(await picked([{'index': 1, 'label': 'cargo test:*', 'detail': 'Any cargo test'}], pick: 0), 'Always allow cargo test:*');
      expect(await picked([{'index': 1, 'label': 'rm:*', 'detail': 'Any rm'}], pick: 0, risk: 'danger'), 'Always allow rm:*');
      expect(find.text('Open on PC'), findsOneWidget, reason: 'room enough: spelled out');
      const dir = '/home/user/Projects/Personal/mira/crates/mira-daemon/src/integrations/ask';
      final t = await picked([_scopes.first, {'index': 3, 'label': 'Allow access to $dir', 'detail': 'Read and edit there in this project'}]);
      expect(t, startsWith('Allow access to /home'));
      expect(t, contains('…'));
      expect(t, endsWith('/ask'), reason: 'the last folder stays');
      expect(find.text('Open on PC'), findsNothing, reason: 'short of room: Open on PC is only its icon');
      expect(find.byKey(const ValueKey('ask-pc')), findsOneWidget);
    });

    testWidgets('a long scope list stays inside the card, under the ring', (tester) async {
      const dirs = '/home/user/Projects/Personal/mira/crates/mira-daemon/src, /home/user/Projects/Personal/mira/mobile/lib/widgets, /home/user/Projects/Personal/website/src/pages';
      await _card(tester, _state([], [_ask('permission', scopes: [_scopes.first, {'index': 3, 'label': 'Allow access to $dirs', 'detail': 'Read and edit there in this project, $dirs'}])]));
      await tester.tap(find.byKey(const ValueKey('ask-scopes')));
      await tester.pump();
      final menu = tester.getRect(find.byKey(const ValueKey('ask-scope-menu')));
      final card = tester.getRect(find.byKey(const ValueKey('ask-card')));
      expect(menu.top, greaterThanOrEqualTo(tester.getRect(find.byKey(const ValueKey('ask-timer'))).bottom), reason: 'the ring and ✕ stay in sight');
      expect(menu.bottom, lessThanOrEqualTo(card.bottom));
      expect(menu.left, greaterThanOrEqualTo(card.left));
      for (final p in tester.widgetList<RichText>(find.descendant(of: find.byKey(const ValueKey('ask-scope-1')), matching: find.byType(RichText)))) {
        expect(p.maxLines, 2, reason: 'a row is at most two lines');
      }
      await tester.drag(find.byKey(const ValueKey('ask-scope-menu')), const Offset(0, -300));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('ask-scope-1')), warnIfMissed: false);
      await tester.pump();
      expect(find.byKey(const ValueKey('ask-scope-menu')), findsNothing, reason: 'its last row scrolls into reach');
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
    List<Object?> progress(List<String> sent) => [
      for (final m in _msgs(sent))
        if ((m as Map).containsKey('AgentProgress')) m['AgentProgress'],
    ];
    String ring(WidgetTester tester) => tester.widget<Text>(find.byKey(const ValueKey('ask-timer-label'))).data!;
    Map<String, dynamic> steps(int step, List<List<String>> answers, {int since = 100}) => {
      'AgentSteps': [{'id': 'a1', 'step': step, 'answers': answers, 'since': since, 'until': since + 120}],
    };
    final two = [_q('Which music?', header: 'Music'), _q('Which lights?', header: 'Lights')];

    testWidgets('each question has its own two minutes: the ring starts over on the next', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: two)]);
      s.applyMessage(steps(0, []));
      await _card(tester, s);
      expect(ring(tester), '1:56', reason: '4 s into the first question');
      askNow = () => _t0 + 90000;
      await tester.pump(const Duration(seconds: 1));
      expect(ring(tester), '30');
      await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')));
      await _run(tester, 700);
      expect(find.text('Which lights?'), findsOneWidget);
      expect(ring(tester), '2:00', reason: 'the second question starts its own countdown');
      expect(progress(sent), [
        {'id': 'a1', 'step': 0, 'answers': [['Which music?', 'Vue']]},
        {'id': 'a1', 'step': 1, 'answers': [['Which music?', 'Vue']]},
      ], reason: 'the pick, then the move');
      // The PC's echo of the pick lands after the move: no jump back, and
      // its clock for the new step doesn't restart the ring.
      askNow = () => _t0 + 100000;
      s.applyMessage(steps(0, [['Which music?', 'Vue']]));
      s.applyMessage(steps(1, [['Which music?', 'Vue']], since: 190));
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Which lights?'), findsOneWidget);
      expect(ring(tester), '1:50');
      // Back to the first one: its own two minutes again.
      await tester.tap(find.byKey(const ValueKey('ask-back')));
      await _run(tester, 700);
      expect(ring(tester), '2:00');
      expect((progress(sent).last as Map)['step'], 0);
    });

    testWidgets('another phone moving on moves this card too', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: two)]);
      s.applyMessage(steps(0, []));
      await _card(tester, s);
      expect(find.text('Which music?'), findsOneWidget);
      s.applyMessage(steps(1, [['Which music?', 'React']]));
      await _run(tester, 700);
      expect(find.text('Which lights?'), findsOneWidget);
      expect(ring(tester), '2:00');
      expect(find.text('✓ Music', findRichText: true), findsOneWidget, reason: 'its answer came along');
      expect(progress(sent), isEmpty, reason: 'following is not a move of its own');
      await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')));
      await _run(tester, 700);
      expect(find.text('Send these answers?'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('ask-send-all')));
      expect(_answers(sent), [
        {'Answers': [['Which music?', 'React'], ['Which lights?', 'Vue']]},
      ]);
    });

    test('an older PC hears no progress', () {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: two)]);
      s.askProgress('a1', 1, [['Which music?', 'Vue']]);
      expect(_msgs(sent), isEmpty);
    });

    testWidgets('one single-choice question: a tap answers it', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [_ask('question', questions: [_q('Which?')])]);
      await _card(tester, s);
      await tester.tap(find.byKey(const ValueKey('ask-opt-Vue')));
      await tester.pump(const Duration(milliseconds: 100));
      expect(_msgs(sent), isEmpty, reason: 'the tick shows first');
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
      expect(_msgs(sent), isEmpty, reason: 'nothing goes before Send answers');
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
      expect(_msgs(sent), isEmpty, reason: 'Send is off while empty');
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

  testWidgets('a step slides 24 dp sideways the way it goes, out the other side', (tester) async {
    final s = _state([], [
      _ask('question', questions: [
        _q('Where should the undo history live?', header: 'Storage'),
        _q('What should one undo step cover?', header: 'Scope'),
        _q('Which extras?', header: 'Extras', multi: true),
      ]),
    ]);
    await _card(tester, s, width: 680);
    const one = 'Where should the undo history live?', two = 'What should one undo step cover?';
    final x0 = tester.getTopLeft(find.text(one)).dx;
    await tester.tap(find.byKey(const ValueKey('ask-opt-React')));
    await tester.pump(const Duration(milliseconds: 250));
    await tester.pump(const Duration(milliseconds: 1));
    await tester.pump(const Duration(milliseconds: 140));
    var (out, inc) = (tester.getTopLeft(find.text(one)).dx - x0, tester.getTopLeft(find.text(two)).dx - x0);
    expect(out, lessThan(-8), reason: 'Next: the old step leaves to the left');
    expect(inc, greaterThan(0), reason: 'the new one comes from the right');
    expect(inc - out, greaterThan(16), reason: 'never at one x');
    await _run(tester, 600);
    expect(tester.getTopLeft(find.text(two)).dx, closeTo(x0, 0.01));
    await tester.tap(find.byKey(const ValueKey('ask-back')));
    await tester.pump(const Duration(milliseconds: 1));
    await tester.pump(const Duration(milliseconds: 140));
    (out, inc) = (tester.getTopLeft(find.text(two)).dx - x0, tester.getTopLeft(find.text(one)).dx - x0);
    expect(out, greaterThan(8), reason: 'Back: it leaves to the right');
    expect(inc, lessThan(0));
    expect(out - inc, greaterThan(16));
  });

  testWidgets('steps never cross-fade, and a step chip never blinks empty', (tester) async {
    final s = _state([], [
      _ask('question', questions: [_q('Where should the undo history live?', header: 'Storage'), _q('What should one undo step cover?', header: 'Scope')]),
    ]);
    await _card(tester, s, width: 680);
    const one = 'Where should the undo history live?', two = 'What should one undo step cover?';
    double op(String t) => tester.widget<Opacity>(find.ancestor(of: find.text(t), matching: find.byType(Opacity)).first).opacity;
    double contrast(Color a, Color b) {
      final (x, y) = (a.computeLuminance(), b.computeLuminance());
      return x > y ? (x + 0.05) / (y + 0.05) : (y + 0.05) / (x + 0.05);
    }

    await tester.tap(find.byKey(const ValueKey('ask-opt-React')));
    await tester.pump(const Duration(milliseconds: 250));
    var both = 0;
    for (var f = 0; f < 24; f++) {
      await tester.pump(const Duration(milliseconds: 16));
      if (find.text(one).evaluate().isNotEmpty && find.text(two).evaluate().isNotEmpty) {
        both++;
        expect(op(one) == 0 || op(two) == 0, isTrue, reason: 'frame $f: ${op(one)} / ${op(two)}');
      }
      for (final i in [0, 1]) {
        final chip = find.byKey(ValueKey('ask-stepchip-$i'));
        final bg = (tester.widget<DecoratedBox>(find.descendant(of: chip, matching: find.byType(DecoratedBox)).first).decoration as BoxDecoration).color!;
        final fg = tester.widget<RichText>(find.descendant(of: chip, matching: find.byType(RichText))).text.style!.color!;
        expect(contrast(Color.alphaBlend(fg, bg), bg), greaterThan(2.5), reason: 'chip $i readable at frame $f');
      }
    }
    expect(both, greaterThan(5), reason: 'the switch was seen');
    expect(op(two), 1);
  });

  testWidgets('the ring\'s label fits, minutes and all, with a large system font', (tester) async {
    tester.view.physicalSize = const Size(800, 360) * 3;
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    for (final (now, label) in [(12000, '1:48'), (5000, '1:55'), (100000, '20')]) {
      askNow = () => _t0 + now;
      final s = _state([], [_ask('permission')]);
      for (final scale in [1.0, 1.15, 1.3]) {
        await tester.pumpWidget(MaterialApp(
          builder: (c, child) => MediaQuery(data: MediaQuery.of(c).copyWith(textScaler: TextScaler.linear(scale)), child: child!),
          home: Scaffold(body: Center(child: SizedBox(width: 600, child: AgentAskCard(key: UniqueKey(), state: s, ask: s.agentAsks.first)))),
        ));
        await tester.pump();
        expect(find.text(label), findsOneWidget, reason: 'at $scale');
        final ring = tester.getRect(find.byKey(const ValueKey('ask-timer')));
        final text = tester.getRect(find.byKey(const ValueKey('ask-timer-label')));
        final p = tester.renderObject<RenderParagraph>(find.descendant(of: find.byKey(const ValueKey('ask-timer-label')), matching: find.byType(RichText)));
        expect(p.didExceedMaxLines, isFalse);
        expect(p.getMaxIntrinsicWidth(double.infinity) * 1.0, lessThanOrEqualTo(p.size.width + 0.5), reason: 'one line, nothing cut ($label at $scale)');
        expect(text.width, lessThanOrEqualTo(19.5), reason: 'inside the ring\'s hole ($label at $scale)');
        expect(ring.deflate(4).contains(text.center), isTrue);
        expect(text.left, greaterThanOrEqualTo(ring.left + 4));
        expect(text.right, lessThanOrEqualTo(ring.right - 4));
      }
    }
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

    testWidgets('the stack advances in the order the peeks showed', (tester) async {
      final sent = <String>[];
      final s = _state(sent, [
        _ask('permission', id: 'bash', since: 100),
        _ask('permission', id: 'edit', since: 101, tool: 'Edit', project: 'admin'),
        _ask('plan', id: 'plan', since: 102, project: 'site', preview: '1. Do it'),
        _ask('permission', id: 'rm', since: 103, preview: 'rm -rf build/', project: 'notes'),
      ]);
      await _layer(tester, s);
      await _run(tester);
      expect(find.text('1 of 4'), findsOneWidget);
      // The first peek sits lower (closer to the front card) than the second.
      expect(tester.getTopLeft(find.text('Claude Code · site')).dy, greaterThan(tester.getTopLeft(find.text('Claude Code · admin')).dy), reason: 'the plan peeks next');
      await tester.tap(find.byKey(const ValueKey('ask-allow')));
      await _run(tester, 800);
      expect(find.text('Claude Code · site — plan ready'), findsOneWidget, reason: 'what peeked next came next');
      expect(find.text('1 of 3'), findsOneWidget);
      expect(tester.getTopLeft(find.text('Claude Code · admin')).dy, greaterThan(tester.getTopLeft(find.text('Claude Code · notes')).dy));
      await tester.tap(find.byKey(const ValueKey('ask-approve')));
      await _run(tester, 800);
      expect(find.text('Edit'), findsWidgets, reason: 'then the Edit, still in its place');
      expect(find.text('Claude Code · admin'), findsOneWidget);
    });

    testWidgets('an ask ended elsewhere folds frozen and the next slides in', (tester) async {
      askNow = () => _t0 + 19000;
      final sent = <String>[];
      final s = _state(sent, [
        _ask('permission', id: 'a', since: 100),
        _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'),
        _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode'),
      ]);
      s.askGot['b'] = _t0 + 15000;
      s.askGot['c'] = _t0 + 15000;
      await _layer(tester, s);
      await _run(tester);
      expect(find.text('“feedback sliders” · waiting 0:19'), findsOneWidget);
      s.applyMessage({'AgentQueue': {'asks': [_ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'), _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode')], 'ended': [{'id': 'a', 'how': 'terminal', 'result': 'Allowed', 'at': 1}]}});
      for (var ms = 0; ms < 450; ms += 50) {
        await tester.pump(const Duration(milliseconds: 50));
        expect(find.text('“feedback sliders” · waiting 0:19'), findsOneWidget, reason: 'its header stays as it was ($ms ms)');
        expect(find.text('“feedback sliders” · waiting 0:00'), findsNothing);
        expect(find.text('1 of 3'), findsOneWidget, reason: 'and its place in the stack');
        expect(find.text('1:41'), findsOneWidget, reason: 'and its ring');
      }
      var sawResult = false;
      for (var ms = 450; ms < 2600; ms += 50) {
        await tester.pump(const Duration(milliseconds: 50));
        expect(find.text('Codex needs you'), findsNothing, reason: 'no arrival from scratch ($ms ms)');
        expect(askRecede.value, greaterThan(0.99), reason: 'Home never shows between the cards ($ms ms)');
        sawResult |= find.text('Answered on the PC').evaluate().isNotEmpty && find.text('Allowed · cargo test -p mira-daemon -- history').evaluate().isNotEmpty;
      }
      expect(sawResult, isTrue);
      expect(find.text('Codex · website'), findsOneWidget);
      expect(find.text('1 of 2'), findsOneWidget);
      expect(find.byKey(const ValueKey('l-leaving')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('ask-allow')));
      expect((jsonDecode(sent.last.substring(4)) as Map)['AgentAnswer']['id'], 'b');
    });

    testWidgets('a tap during the fold does not answer the unseen next card', (tester) async {
      // The user reaches for Allow just as the PC answers: the next card is
      // still invisible under the fold and must not take the tap.
      final sent = <String>[];
      final s = _state(sent, [
        _ask('permission', id: 'a', since: 100, scopes: _scopes),
        _ask('permission', id: 'b', since: 101, scopes: _scopes),
      ]);
      await _layer(tester, s);
      await _run(tester);
      final allow = tester.getCenter(find.byKey(const ValueKey('ask-allow')));
      s.applyMessage({'AgentQueue': {'asks': [_ask('permission', id: 'b', since: 101, scopes: _scopes)], 'ended': [{'id': 'a', 'how': 'terminal', 'result': 'Allowed', 'at': 1}]}});
      var at = 0;
      for (final ms in [100, 300, 550, 650]) {
        await tester.pump(Duration(milliseconds: ms - at));
        at = ms;
        await tester.tapAt(allow);
        await tester.pump();
        expect(_answers(sent), isEmpty, reason: 'nothing answered at $ms ms');
      }
      await _run(tester, 3000);
      await tester.tap(find.byKey(const ValueKey('ask-allow')));
      expect((jsonDecode(sent.last.substring(4)) as Map)['AgentAnswer']['id'], 'b', reason: 'once it is in, it answers');
    });

    testWidgets('alone, its goodbye keeps the clock it had', (tester) async {
      askNow = () => _t0 + 19000;
      final s = _state([], [_ask('permission')]);
      await _layer(tester, s);
      await _run(tester);
      s.applyMessage({'AgentQueue': {'asks': [], 'ended': [{'id': 'a1', 'how': 'timeout', 'result': '', 'at': 1}]}});
      for (var ms = 0; ms < 500; ms += 50) {
        await tester.pump(const Duration(milliseconds: 50));
        expect(find.text('“feedback sliders” · waiting 0:19'), findsOneWidget);
        expect(find.text('1:41'), findsOneWidget);
      }
    });

    testWidgets('a tall diff opened to see all fits its content', (tester) async {
      final a = _ask('permission', tool: 'Write', preview: '@@ 41 41\n- old\n+ new\n+ more', risk: '', riskLabel: '');
      a['file'] = 'admin/src/Settings.tsx';
      final s = _state([], [a]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-diff')));
      await _run(tester, 600);
      expect(find.text('+0 −0 · tap to shrink', findRichText: true), findsOneWidget);
      final card = tester.getRect(find.byKey(const ValueKey('ask-card')));
      final allow = tester.getRect(find.byKey(const ValueKey('ask-allow')));
      expect(card.bottom - allow.bottom, closeTo(14, 1), reason: 'no empty space under the buttons');
    });

    testWidgets('a preview opens to see all on a short spring', (tester) async {
      final a = _ask('permission', tool: 'Write', preview: '@@ 41 41\n- old\n+ new\n+ more', risk: '', riskLabel: '');
      a['file'] = 'admin/src/Settings.tsx';
      await _layer(tester, _state([], [a]));
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-diff')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 60));
      final w = tester.getSize(find.byKey(const ValueKey('ask-card'))).width;
      expect(w, greaterThan(601));
      expect(w, lessThan(779), reason: 'on its way, not snapped');
      await _run(tester, 400);
      expect(tester.getSize(find.byKey(const ValueKey('ask-card'))).width, closeTo(780, 0.5));
    });

    testWidgets('a diff opening to see all springs its height too, both ways', (tester) async {
      final a = _ask('permission', tool: 'Edit', preview: ['@@ 1 1', for (var i = 0; i < 12; i++) '+ line $i'].join('\n'), risk: '', riskLabel: '');
      a['file'] = 'lib/x.dart';
      await _layer(tester, _state([], [a]));
      await _run(tester);
      double h() => tester.getSize(find.byKey(const ValueKey('ask-diff'))).height;
      final shut = h();
      await tester.tap(find.byKey(const ValueKey('ask-diff')));
      await _run(tester, 600);
      final open = h();
      expect(open, greaterThan(shut + 100));
      for (final (from, to) in [(open, shut), (shut, open)]) {
        await tester.tap(find.byKey(const ValueKey('ask-diff')));
        await tester.pump();
        final seen = <double>[];
        for (var ms = 0; ms < 300; ms += 16) {
          await tester.pump(const Duration(milliseconds: 16));
          seen.add(h());
        }
        final between = seen.where((x) => (x - from).abs() > 4 && (x - to).abs() > 4).length;
        expect(between, greaterThanOrEqualTo(4), reason: 'it moves through in-between heights ($from → $to): $seen');
        await _run(tester, 400);
        expect(h(), closeTo(to, 0.5));
      }
    });

    testWidgets('an ended ask\'s line is gone before the next card shows', (tester) async {
      final s = _state([], [
        _ask('permission', id: 'a', since: 100),
        _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'),
      ]);
      await _layer(tester, s);
      await _run(tester);
      s.applyMessage({'AgentQueue': {'asks': [_ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex')], 'ended': [{'id': 'a', 'how': 'terminal', 'result': 'Allowed', 'at': 1}]}});
      double opacityIn(Key k) {
        final f = find.byKey(k);
        if (f.evaluate().isEmpty) return 0;
        return tester.widget<Opacity>(find.descendant(of: f, matching: find.byType(Opacity)).first).opacity;
      }
      var line = false, card = false;
      for (var ms = 0; ms < 3000; ms += 16) {
        await tester.pump(const Duration(milliseconds: 16));
        final l = opacityIn(const ValueKey('l-leaving'));
        final c = opacityIn(const ValueKey('l-front'));
        line |= l > 0.5;
        card |= c > 0.5;
        expect(l > 0.01 && c > 0.01, isFalse, reason: 'the line ($l) and the next card ($c) never share the screen ($ms ms)');
      }
      expect(line && card, isTrue, reason: 'both were seen');
      expect(find.text('Codex · website'), findsOneWidget);
    });

    testWidgets('an ask ended on the PC folds exactly as it stood', (tester) async {
      final edit = _ask('permission', id: 'a', since: 100, tool: 'Edit', preview: '@@ 1 1\n- a\n+ b\n+ c\n+ d\n+ e\n+ f\n+ g', risk: '', riskLabel: '');
      edit['file'] = 'lib/x.dart';
      final b = _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex');
      final c = _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode');
      final s = _state([], [edit, b, c]);
      await _layer(tester, s);
      await _run(tester);
      await tester.tap(find.byKey(const ValueKey('ask-diff')));
      await _run(tester, 600);
      expect(find.text('3 waiting'), findsOneWidget);
      s.applyMessage({'AgentQueue': {'asks': [b, c], 'ended': [{'id': 'a', 'how': 'terminal', 'result': 'Allowed', 'at': 1}]}});
      for (var ms = 50; ms <= 1100; ms += 50) {
        await tester.pump(const Duration(milliseconds: 50));
        expect(find.text('3 waiting'), findsOneWidget, reason: 'the count holds until the fold is done ($ms ms)');
        expect(find.text('2 waiting'), findsNothing);
        if (ms < 500) {
          final gone = find.byKey(const ValueKey('l-leaving'));
          expect(find.descendant(of: gone, matching: find.byKey(const ValueKey('ask-later'))), findsOneWidget, reason: 'its ✕ stays ($ms ms)');
          expect(find.descendant(of: gone, matching: find.textContaining('tap to shrink', findRichText: true)), findsOneWidget, reason: 'still opened ($ms ms)');
        }
      }
      await _run(tester, 1500);
      expect(find.text('2 waiting'), findsOneWidget, reason: 'then the stack advances');
      expect(find.text('Codex · website'), findsOneWidget);
    });

    testWidgets('from the AI widget: it lights up first, then grows into the card', (tester) async {
      final s = _state([], [_ask('permission')]);
      await _layer(
        tester,
        s,
        home: ColoredBox(
          color: Colors.black,
          child: Align(
            alignment: Alignment.topLeft,
            child: Padding(
              padding: const EdgeInsets.all(20),
              child: SizedBox(width: 300, height: 200, child: AskAttention(state: s, child: const ColoredBox(color: Color(0xFF25213A)))),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.byKey(const ValueKey('ask-widget')), findsOneWidget, reason: 'the widget shows it needs you');
      expect(find.byKey(const ValueKey('ask-card')), findsNothing, reason: 'the attention beat comes first');
      expect(find.text('Claude Code needs you'), findsNothing, reason: 'no capsule: the widget is the origin');
      expect(askShowing.value, isTrue);
      await _run(tester, 1600);
      expect(find.byKey(const ValueKey('ask-allow')), findsOneWidget);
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
        final rp = tester.renderObject<RenderParagraph>(find.text(text));
        expect(rp.didExceedMaxLines, isFalse, reason: 'all of its words');
        expect(tester.getRect(find.byKey(const ValueKey('l-leaving'))).width, lessThanOrEqualTo(800 - 20));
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
