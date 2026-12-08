// Screenshots of every AI question card state on a landscape phone (the
// main target: it sits landscape on a desk), a portrait phone and a
// tablet, for layout passes. Only with MIRA_SHOTS=<dir>: writes
// <dir>/<device>-<state>.png; otherwise every test is skipped.
import 'dart:io';
import 'dart:ui' as ui;

// ignore: deprecated_member_use (as every test here, until the move to material_ui)
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/ask_layer.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart' show saverState;

const _t0 = 1000000;
final _dir = Platform.environment['MIRA_SHOTS'];

Map<String, dynamic> _ask(
  String kind, {
  String id = 'a1',
  int since = 100,
  int span = 120,
  String tool = 'Bash',
  String preview = 'cargo test -p mira-daemon -- history',
  List<Map<String, dynamic>> questions = const [],
  List<Map<String, dynamic>> scopes = const [],
  String risk = 'safe',
  String riskLabel = 'Read-only',
  String why = '',
  String project = 'mira',
  String agent = 'claude',
  String file = '',
}) => {
  'ask': {
    'id': id, 'agent': agent, 'session': 's', 'project': project, 'profile': 'sol', 'kind': kind, 'tool': tool,
    'title': 'Run the history tests', 'preview': preview, 'questions': questions, 'can_always': true,
    'since': since, 'until': since + span,
  },
  'session_title': 'offline switch', 'cwd': '~/Projects/Personal/mira', 'scopes': scopes,
  'risk': risk, 'risk_label': riskLabel, 'why': why, 'file': file, 'adds': 6, 'dels': 2,
};

Map<String, dynamic> _q(String q, {String header = '', bool multi = false, List<(String, String)> opts = const []}) => {
  'question': q, 'header': header, 'multi': multi,
  'options': [for (final (l, d) in opts) {'label': l, 'description': d}],
};

const _scopes = [
  {'index': 2, 'label': 'This exact command', 'detail': 'rm -rf build/ && cargo build --release'},
  {'index': 0, 'label': 'cargo build:*', 'detail': 'Any cargo build in this project'},
  {'index': 3, 'label': 'Allow access to ~/Projects/Personal/mira/build', 'detail': 'Read and edit there in this project'},
];

const _plan = '''## Offline switch + local-first lyrics
The phone never goes online; the PC decides what may. This adds one switch and makes lyrics work without the network.

### Steps
1. Add `offline` to `Config` and the admin panel (**default off**).
2. Wrap the shared `reqwest::Client`: refuse requests when offline, with a clear error.
3. Weather: keep the last value, mark it stale after 3 h.
4. Lyrics: Cider API → `.lrc` next to the file → embedded tags → LRCLIB.
   - cache LRCLIB answers for 30 days
   - never block playback on a lookup
5. Phone: Settings → Connection → "Offline".
6. Tests: guard refuses, lyrics order, config parse.
7. Build, install, check on the phone.

### Risks
- Cider's API changes between versions; keep the `.lrc` path first.
- The admin panel needs a reload after the switch.

```
[network]
offline = true
```
''';

DeckState _state(List<Map<String, dynamic>> asks, {int glance = 0}) {
  final s = DeckState()..pressSink = (_) {};
  s.applyMessage({'AgentQueue': {'asks': asks, 'ended': []}});
  for (final id in s.askGot.keys) {
    s.askGot[id] = _t0;
  }
  if (glance > 0) {
    s.applyMessage({'AgentSteps': [for (final id in s.askGot.keys) {'id': id, 'step': 0, 'answers': [], 'since': 100, 'until': 100 + glance}]});
  }
  return s;
}

/// A stand-in Home under the layer.
class _Deck extends StatelessWidget {
  const _Deck({this.saver = false});
  final bool saver;

  @override
  Widget build(BuildContext context) {
    if (saver) {
      return Container(
        color: Colors.black,
        alignment: Alignment.center,
        child: Text('21:47', style: TextStyle(fontFamily: 'Inter', fontSize: 120, fontWeight: FontWeight.w200, color: Colors.white.withValues(alpha: 0.5))),
      );
    }
    final portrait = MediaQuery.sizeOf(context).aspectRatio < 1;
    Widget tile(Color c) => Expanded(child: Container(decoration: BoxDecoration(borderRadius: BorderRadius.circular(22), color: c)));
    return Container(
      color: Colors.black,
      padding: const EdgeInsets.all(10),
      child: Flex(
        direction: portrait ? Axis.vertical : Axis.horizontal,
        children: [
          Expanded(child: Container(decoration: BoxDecoration(borderRadius: BorderRadius.circular(22), gradient: const LinearGradient(colors: [Color(0xFF4D5AA8), Color(0xFF121218)])))),
          const SizedBox(width: 8, height: 8),
          Expanded(
            child: Flex(
              direction: portrait ? Axis.horizontal : Axis.vertical,
              children: [tile(const Color(0xFF25213A)), const SizedBox(width: 8, height: 8), tile(const Color(0xFF2C2C30))],
            ),
          ),
        ],
      ),
    );
  }
}

final _screen = GlobalKey();

/// Where the phone's keyboard would be (tests only set the inset).
class _Keyboard extends StatelessWidget {
  const _Keyboard();

  @override
  Widget build(BuildContext context) {
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    if (kb <= 0) return const SizedBox.shrink();
    return Align(
      alignment: Alignment.bottomCenter,
      child: Container(
        height: kb,
        color: const Color(0xFF26262A),
        alignment: Alignment.center,
        child: const Text('keyboard', style: TextStyle(fontFamily: 'Inter', fontSize: 14, color: Color(0x66FFFFFF), decoration: TextDecoration.none)),
      ),
    );
  }
}

typedef _Device = (String name, Size dp, double dpr, EdgeInsets pad, double kb);

const _devices = <_Device>[
  // 2400×1080 at 2.6: the main target, a cut-out on the left.
  ('land', Size(923, 415), 2.6, EdgeInsets.only(left: 28), 190),
  ('port', Size(415, 923), 2.6, EdgeInsets.only(top: 28, bottom: 16), 300),
  ('tab', Size(1280, 800), 2.0, EdgeInsets.only(top: 24), 330),
];

Future<void> _layer(WidgetTester tester, _Device d, DeckState s, {bool saver = false}) async {
  tester.view.physicalSize = d.$2 * d.$3;
  tester.view.devicePixelRatio = d.$3;
  tester.view.padding = FakeViewPadding(left: d.$4.left * d.$3, top: d.$4.top * d.$3, bottom: d.$4.bottom * d.$3);
  addTearDown(tester.view.reset);
  saverState.value = saver;
  addTearDown(() => saverState.value = false);
  askHost.value = s;
  addTearDown(() => askHost.value = null);
  await tester.pumpWidget(RepaintBoundary(
    key: _screen,
    child: MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'),
      builder: (context, child) => Stack(children: [?child, const Positioned.fill(child: AgentAskLayer()), const Positioned.fill(child: _Keyboard())]),
      home: _Deck(saver: saver),
    ),
  ));
}

Future<void> _run(WidgetTester tester, [int ms = 2500]) async {
  for (var i = 0; i < ms ~/ 50; i++) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

Future<void> _keyboard(WidgetTester tester, _Device d) async {
  tester.view.viewInsets = FakeViewPadding(bottom: d.$5 * d.$3);
  await _run(tester, 600);
}

Future<void> _shot(WidgetTester tester, _Device d, String name) async {
  final b = tester.renderObject<RenderRepaintBoundary>(find.byKey(_screen));
  await tester.runAsync(() async {
    final img = await b.toImage(pixelRatio: double.tryParse(Platform.environment['SHOT_SCALE'] ?? '') ?? 2);
    final png = await img.toByteData(format: ui.ImageByteFormat.png);
    File('$_dir/${d.$1}-$name.png').writeAsBytesSync(png!.buffer.asUint8List());
  });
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

/// Each state: the asks, then what to do before the shot.
final _states = <String, (List<Map<String, dynamic>> Function(), Future<void> Function(WidgetTester, _Device)?)>{
  'single': (
    () => [_ask('question', questions: [_q('Which music source should play when the deck wakes?', header: 'Music source', opts: [('Cider (Recommended)', 'Apple Music through Cider'), ('Spotify', 'The desktop app')])])],
    null,
  ),
  'multi': (
    () => [_ask('question', questions: [_q('Which extras do you want? (pick any)', header: 'Extras', multi: true, opts: [('Redo', 'Step forward again'), ('History list', 'See every change and jump to one'), ('Shake to undo', 'Like iOS')])])],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-opt-Redo')));
      await t.tap(find.byKey(const ValueKey('ask-opt-History list')));
      await _run(t, 300);
    },
  ),
  'four': (
    () => [
      _ask('question', questions: [
        _q('How should the deck behave when the PC goes to sleep while music is playing on the phone speakers?', header: 'Sleep', opts: [
          ('Keep playing (Recommended)', 'The phone keeps the last queue and plays it locally until the PC wakes up again, then hands playback back without a gap.'),
          ('Pause and dim', 'Playback pauses, the screen dims to the clock, and a tap anywhere resumes once the PC answers again.'),
          ('Show the screensaver', 'Go straight to the screensaver with the album art; the music stops with the PC because nothing is streaming any more.'),
          ('Ask every time', 'A small card asks what to do whenever the PC sleeps; handy while testing, noisy every day.'),
        ]),
      ]),
    ],
    null,
  ),
  'step': (
    () => [
      _ask('question', questions: [
        _q('Where should the undo history live?', header: 'Storage', opts: [('On the PC (Recommended)', 'Survives phone restarts; one place for every device'), ('On the phone', 'Works offline; lost when the app restarts')]),
        _q('What should one undo step cover?', header: 'Scope', opts: [('One gesture', 'A move to another screen is one step'), ('Every edit', 'Finest control, more taps')]),
        _q('Which extras do you want? (pick any)', header: 'Extras', multi: true, opts: [('Redo', 'Step forward again'), ('History list', 'See every change and jump to one')]),
      ]),
    ],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-opt-On the PC (Recommended)')));
      await _run(t, 800);
    },
  ),
  'review': (
    () => [
      _ask('question', questions: [
        _q('Where should the undo history live?', header: 'Storage', opts: [('On the PC (Recommended)', 'Survives phone restarts; one place for every device'), ('On the phone', 'Works offline; lost when the app restarts')]),
        _q('What should one undo step cover?', header: 'Scope', opts: [('One gesture', 'A move to another screen is one step'), ('Every edit', 'Finest control, more taps')]),
        _q('Which extras do you want? (pick any)', header: 'Extras', multi: true, opts: [('Redo', 'Step forward again'), ('History list', 'See every change and jump to one')]),
      ]),
    ],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-opt-On the PC (Recommended)')));
      await _run(t, 800);
      await t.tap(find.byKey(const ValueKey('ask-opt-One gesture')));
      await _run(t, 800);
      await t.tap(find.byKey(const ValueKey('ask-opt-Redo')));
      await t.tap(find.byKey(const ValueKey('ask-opt-History list')));
      await t.pump();
      await t.tap(find.byKey(const ValueKey('ask-next')));
      await _run(t, 800);
    },
  ),
  'text': (
    () => [
      _ask('question', agent: 'codex', project: 'website', questions: [
        _q('What should the empty-cart message say?', opts: [('Keep the current text', ''), ('Something shorter', ''), ('Make it playful', '')])..['text'] = true,
      ]),
    ],
    null,
  ),
  'typing': (
    () => [_ask('question', questions: [_q('Which config file should the flag live in?', header: 'Config', opts: [('config.toml', 'The main config'), ('mira.json', 'The phone layout file')])])],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-other')));
      await t.pump();
      await t.enterText(find.byType(TextField), 'crates/mira-daemon/src/config.rs, next to frame_rate');
      await t.showKeyboard(find.byType(TextField));
      await _keyboard(t, d);
    },
  ),
  'typing-text': (
    () => [_ask('question', questions: [_q('Why should the flag default to off?', opts: [])])],
    (t, d) async {
      await t.tap(find.byType(TextField));
      await t.enterText(find.byType(TextField), 'Because most people run it at home with the network on');
      await t.showKeyboard(find.byType(TextField));
      await _keyboard(t, d);
    },
  ),
  'permission': (
    () => [_ask('permission', preview: 'rm -rf build/ && cargo build --release', risk: 'danger', riskLabel: 'Deletes files', why: 'Deletes the build/ folder, then runs cargo build.', scopes: _scopes)],
    null,
  ),
  'permission-scopes': (
    () => [_ask('permission', preview: 'rm -rf build/ && cargo build --release', risk: 'danger', riskLabel: 'Deletes files', why: 'Deletes the build/ folder, then runs cargo build.', scopes: _scopes)],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-scopes')));
      await _run(t, 300);
    },
  ),
  'permission-long': (
    () => [
      _ask('permission',
          preview: 'cd crates/mira-daemon && \\\n  RUST_LOG=debug cargo test -p mira-daemon --features cider,lyrics -- \\\n  history::undo history::redo \\\n  --test-threads=1 \\\n  --nocapture \\\n  | tee /tmp/history.log \\\n  && grep -c PASS /tmp/history.log',
          risk: 'safe',
          riskLabel: 'Runs tests',
          scopes: [_scopes[0], _scopes[1]]),
    ],
    null,
  ),
  'edit': (
    () => [
      _ask('permission', tool: 'Edit', file: 'admin/src/Settings.tsx', risk: '', riskLabel: '', preview: '@@ 41 41\n  const [offline, setOffline] = useState(false);\n- const label = "Online";\n+ const label = offline ? "Offline" : "Online";\n+ const hint = offline ? "The PC refuses requests" : "";\n  return (\n    <Row label={label} hint={hint}>\n'),
    ],
    null,
  ),
  'deny': (
    () => [_ask('permission', preview: 'git push --force origin main', risk: 'danger', riskLabel: 'Rewrites history')],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-deny')));
      await _run(t, 300);
    },
  ),
  'plan': ((() => [_ask('plan', preview: _plan)]), null),
  'plan-keep': (
    () => [_ask('plan', preview: _plan)],
    (t, d) async {
      await t.tap(find.byKey(const ValueKey('ask-keep')));
      await _run(t, 300);
    },
  ),
  'terminal': (
    () => [_ask('question', questions: [_q('Which music source should play when the deck wakes?', header: 'Music source', opts: [('Cider', ''), ('Spotify', '')])])],
    null,
  ),
  'stack': (
    () => [
      _ask('permission', id: 'a', since: 100, preview: 'git push origin feat/offline', risk: '', riskLabel: ''),
      _ask('permission', id: 'b', since: 101, project: 'website', agent: 'codex'),
      _ask('permission', id: 'c', since: 102, project: 'notes', agent: 'opencode'),
    ],
    null,
  ),
};

void main() {
  setUpAll(() async {
    if (_dir != null) await _fonts();
  });
  setUp(() => askNow = () => _t0 + 4000);

  for (final d in _devices) {
    for (final MapEntry(key: name, value: (asks, act)) in _states.entries) {
      testWidgets('${d.$1} $name', skip: _dir == null, (tester) async {
        final s = _state(asks());
        if (name == 'terminal') s.applyMessage({'AgentInTerminal': ['a1']});
        await _layer(tester, d, s);
        await _run(tester);
        if (act != null) await act(tester, d);
        await _shot(tester, d, name);
      });
    }

    testWidgets('${d.$1} capsule', skip: _dir == null, (tester) async {
      final s = _state([_ask('permission')], glance: 10);
      await _layer(tester, d, s);
      await _run(tester, 450);
      await _shot(tester, d, 'capsule');
      await _run(tester, 2000);
      await _shot(tester, d, 'glance');
    });

    testWidgets('${d.$1} saver', skip: _dir == null, (tester) async {
      final s = _state([_ask('question', questions: [_q('Ship 1.19 tonight?', header: 'Release', opts: [('Yes, build and install', 'Runs the release script'), ('Tomorrow', 'Leave it for the morning')])])], glance: 10);
      await _layer(tester, d, s, saver: true);
      await _run(tester, 2000);
      await _shot(tester, d, 'saver');
    });
  }
}
