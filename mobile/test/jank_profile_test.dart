// Hot paths, frame by frame: how much each frame rebuilds, lays out and
// repaints while widgets open and close, screens swipe, the music view
// pages, edit mode starts and an AI question arrives. The counts are the
// jank budget: a frame that rebuilds or repaints far more than the motion
// needs is where the phone drops frames. PROFILE=1 prints the table (and
// what was rebuilt/repainted most); the budgets below always apply.
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/expand.dart' show fullOpen;
import 'package:mira/main.dart';

import 'support/sample_deck.dart';

/// What one scenario cost, per frame.
class _Cost {
  _Cost(this.name);
  final String name;
  final builds = <int>[], layouts = <int>[], paints = <int>[];
  final us = <int>[];
  final built = <String, int>{}, painted = <String, int>{}, laid = <String, int>{};

  static int _avg(List<int> l) => l.isEmpty ? 0 : (l.reduce((a, b) => a + b) / l.length).round();
  static int _max(List<int> l) => l.isEmpty ? 0 : l.reduce((a, b) => a > b ? a : b);
  int get avgBuilds => _avg(builds);
  int get avgLayouts => _avg(layouts);
  int get avgPaints => _avg(paints);
  int get maxPaints => _max(paints);
  int get maxBuilds => _max(builds);

  String row() {
    final sorted = [...us]..sort();
    final p50 = sorted.isEmpty ? 0 : sorted[sorted.length ~/ 2];
    final p90 = sorted.isEmpty ? 0 : sorted[(sorted.length * 0.9).floor().clamp(0, sorted.length - 1)];
    return '${name.padRight(22)} frames ${builds.length.toString().padLeft(3)}  '
        'build avg ${avgBuilds.toString().padLeft(4)} max ${maxBuilds.toString().padLeft(4)}  '
        'layout avg ${avgLayouts.toString().padLeft(4)} max ${_max(layouts).toString().padLeft(4)}  '
        'paint avg ${avgPaints.toString().padLeft(4)} max ${maxPaints.toString().padLeft(4)}  '
        'cpu p50 ${(p50 / 1000).toStringAsFixed(1)} ms p90 ${(p90 / 1000).toStringAsFixed(1)} ms';
  }

  String top(Map<String, int> m, int n) {
    final e = m.entries.toList()..sort((a, b) => b.value.compareTo(a.value));
    return e.take(n).map((e) => '${e.key}×${e.value}').join(', ');
  }
}

/// Counts what each pumped frame does while [_Cost] is recording.
class _Probe {
  _Cost? cur;
  int _b = 0, _l = 0, _p = 0;
  DebugPrintCallback? _print;

  void on() {
    _print = debugPrint;
    debugOnRebuildDirtyWidget = (e, _) {
      _b++;
      final c = cur;
      if (c != null) c.built.update(e.widget.runtimeType.toString(), (v) => v + 1, ifAbsent: () => 1);
    };
    debugOnProfilePaint = (r) {
      _p++;
      final c = cur;
      if (c != null) c.painted.update(r.runtimeType.toString(), (v) => v + 1, ifAbsent: () => 1);
    };
    debugPrintLayouts = true;
    debugPrint = (String? m, {int? wrapWidth}) {
      if (m != null && m.startsWith('Laying out')) {
        _l++;
        final c = cur;
        // "Laying out (with resize allowed) RenderFoo#1234 …": the type.
        if (c != null) {
          final t = RegExp(r'\) (\w+)').firstMatch(m)?.group(1) ?? '?';
          c.laid.update(t, (v) => v + 1, ifAbsent: () => 1);
        }
        return;
      }
      _print!(m, wrapWidth: wrapWidth);
    };
  }

  void off() {
    debugOnRebuildDirtyWidget = null;
    debugOnProfilePaint = null;
    debugPrintLayouts = false;
    if (_print != null) debugPrint = _print!;
    _print = null;
  }

  Future<void> frame(WidgetTester tester, [Duration d = const Duration(milliseconds: 16)]) async {
    _b = _l = _p = 0;
    final sw = Stopwatch()..start();
    await tester.pump(d);
    sw.stop();
    final c = cur;
    if (c == null) return;
    c.builds.add(_b);
    c.layouts.add(_l);
    c.paints.add(_p);
    c.us.add(sw.elapsedMicroseconds);
  }
}

Map<String, dynamic> _t(String id, int x, int y, int w, int h, Object kind) =>
    {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id, 'icon': null, 'kind': kind};

void main() {
  final verbose = Platform.environment.containsKey('PROFILE');
  final results = <_Cost>[];

  setUpAll(() async {
    clockNow = () => DateTime(2026, 11, 27, 18, 14);
    await loadTestFonts();
  });

  tearDownAll(() {
    if (!verbose) return;
    stdout.writeln('\n== jank profile (per frame) ==');
    for (final c in results) {
      stdout.writeln(c.row());
    }
    for (final c in results) {
      stdout.writeln('\n${c.name}\n  built:   ${c.top(c.built, 8)}\n  laid:    ${c.top(c.laid, 8)}\n  painted: ${c.top(c.painted, 8)}');
    }
  });

  Future<(DeckState, _Probe)> deck(WidgetTester tester, {bool alt = false}) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = sampleDeck();
    s.pressSink = (_) {};
    s.editSink = (_) {};
    s.applyMessage({'NowPlaying': {'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': '', 'playing': true, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null}});
    if (alt) {
      s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
        {'id': 'home', 'name': 'Home', 'tiles': [
          _t('sky', 0, 0, 4, 2, {'WeatherView': {'view': 'sky'}}),
          _t('ram', 6, 0, 2, 2, {'Stat': {'metric': 'mem'}}),
          _t('ai', 0, 2, 5, 2, 'AiSessions'),
        ]},
      ]}});
    }
    await tester.pumpWidget(MaterialApp(debugShowCheckedModeBanner: false, theme: ThemeData(brightness: Brightness.dark, fontFamily: 'Inter'), home: DeckScreen(state: s, autoStart: false)));
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    final p = _Probe()..on();
    addTearDown(p.off);
    return (s, p);
  }

  Future<void> done(WidgetTester tester, _Probe p) async {
    p.off();
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
  }

  // Opening and closing each kind: a tap, 40 frames open, back, 50 frames.
  for (final (name, at, alt) in [
    ('clock', const Offset(700, 100), false),
    ('weather', const Offset(570, 300), false),
    ('music', const Offset(200, 150), false),
    ('sky (zoom)', const Offset(200, 100), true),
    ('stat (card)', const Offset(780, 100), true),
  ]) {
    testWidgets('open/close $name', (tester) async {
      final (_, p) = await deck(tester, alt: alt);
      final open = _Cost('open $name'), close = _Cost('close $name');
      await tester.tapAt(at);
      p.cur = open;
      for (var i = 0; i < 40; i++) {
        await p.frame(tester);
      }
      expect(fullOpen.value, 1);
      await tester.binding.handlePopRoute();
      p.cur = close;
      for (var i = 0; i < 50; i++) {
        await p.frame(tester);
      }
      p.cur = null;
      expect(fullOpen.value, 0);
      results.addAll([open, close]);
      // Budgets (measured 1.17: music opened at 232 rebuilt widgets a
      // frame and closed at 183, the cover-flow and player rebuilt every
      // frame; now ~90 and ~56).
      expect(open.avgBuilds, lessThan(name == 'music' ? 140 : 120), reason: open.row());
      expect(close.avgBuilds, lessThan(name == 'music' ? 100 : 100), reason: close.row());
      await done(tester, p);
    });
  }

  testWidgets('page swipe', (tester) async {
    final (_, p) = await deck(tester);
    final c = _Cost('page swipe');
    p.cur = c;
    final g = await tester.startGesture(const Offset(800, 300));
    for (var i = 0; i < 8; i++) {
      await g.moveBy(const Offset(-50, 0));
      await p.frame(tester);
    }
    await g.up();
    for (var i = 0; i < 40; i++) {
      await p.frame(tester);
    }
    p.cur = null;
    results.add(c);
    await done(tester, p);
  });

  testWidgets('music view: covers, lyrics', (tester) async {
    final (s, p) = await deck(tester);
    s.applyMessage({'Lyrics': {'key': 'Midnight City\x1fM83', 'synced': true, 'lines': [
      {'ms': 80000, 'text': 'Waiting in a car'}, {'ms': 90000, 'text': 'Waiting for a ride in the dark'}, {'ms': 100000, 'text': 'The night city grows'},
    ]}});
    await tester.tapAt(const Offset(200, 150));
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    final idle = _Cost('music idle (open)');
    p.cur = idle;
    for (var i = 0; i < 30; i++) {
      await p.frame(tester);
    }
    final page = _Cost('music → lyrics');
    p.cur = page;
    final g = await tester.startGesture(const Offset(457, 300));
    for (var i = 0; i < 8; i++) {
      await g.moveBy(const Offset(0, -40));
      await p.frame(tester);
    }
    await g.up();
    for (var i = 0; i < 40; i++) {
      await p.frame(tester);
    }
    p.cur = null;
    results.addAll([idle, page]);
    // Paging to lyrics rebuilt the whole morph every scroll frame (156
    // widgets, 123 repaints a frame); now the view only moves.
    expect(page.avgBuilds, lessThan(40), reason: page.row());
    expect(page.avgPaints, lessThan(70), reason: page.row());
    await done(tester, p);
  });

  testWidgets('edit mode', (tester) async {
    final (s, p) = await deck(tester);
    final rest = _Cost('home idle');
    p.cur = rest;
    for (var i = 0; i < 30; i++) {
      await p.frame(tester);
    }
    results.add(rest);
    final c = _Cost('edit mode on');
    p.cur = c;
    s.setEditing(true);
    for (var i = 0; i < 40; i++) {
      await p.frame(tester);
    }
    // Settled (the tiles' own little animations into edit mode are done).
    p.cur = null;
    for (var i = 0; i < 60; i++) {
      await p.frame(tester);
    }
    final w = _Cost('edit mode idle');
    p.cur = w;
    for (var i = 0; i < 30; i++) {
      await p.frame(tester);
    }
    p.cur = null;
    s.setEditing(false);
    for (var i = 0; i < 30; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    results.addAll([c, w]);
    // The wobble repainted ~330 render objects every frame while editing.
    expect(w.avgPaints, lessThan(40), reason: w.row());
    expect(w.avgBuilds, lessThan(3), reason: w.row());
    await done(tester, p);
  });

  testWidgets('AI question arrives', (tester) async {
    final (s, p) = await deck(tester);
    final c = _Cost('AI card arrives');
    p.cur = c;
    s.applyMessage({'AgentQueue': {'asks': [
      {
        'ask': {
          'id': 'a1', 'agent': 'claude', 'session': 's', 'project': 'mira', 'kind': 'permission', 'tool': 'Bash',
          'title': 'Run the tests', 'preview': 'cargo test', 'questions': [], 'can_always': true,
          'since': DateTime(2026, 11, 27, 18, 14).millisecondsSinceEpoch ~/ 1000, 'until': DateTime(2026, 11, 27, 18, 16).millisecondsSinceEpoch ~/ 1000,
        },
        'session_title': 'tests', 'cwd': '~/mira', 'scopes': [], 'risk': 'safe', 'risk_label': 'Read-only', 'why': '', 'file': '', 'adds': 0, 'dels': 0,
      },
    ], 'ended': []}});
    for (var i = 0; i < 50; i++) {
      await p.frame(tester);
    }
    p.cur = null;
    results.add(c);
    s.applyMessage({'AgentQueue': {'asks': [], 'ended': []}});
    for (var i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    await done(tester, p);
  });
}
