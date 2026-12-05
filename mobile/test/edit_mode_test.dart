// Edit mode gestures on the real deck widget: drag, resize, tap-to-edit,
// remove + undo. Edits are captured instead of sent to a PC.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/ai_screen.dart';
import 'package:mira/glance.dart';
import 'package:mira/tiles.dart';

DeckState _deck(List<String> sent) {
  final s = DeckState()..editSink = sent.add;
  s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
  Map<String, dynamic> t(String id, int x, int y, int w, int h) =>
      {'id': id, 'x': x, 'y': y, 'w': w, 'h': h, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': 'Button'};
  s.applyMessage({
    'Layout': {
      'form': 'phone', 'cols': 8, 'rows': 4,
      'pages': [
        {'id': 'one', 'name': 'One', 'tiles': [t('a', 0, 0, 1, 1), t('b', 1, 0, 2, 1), t('big', 0, 1, 4, 3)]},
        {'id': 'two', 'name': 'Two', 'tiles': []},
      ],
    }
  });
  s.editing = true;
  return s;
}

Future<void> _pump(WidgetTester tester, DeckState s) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
    home: DeckScreen(state: s, autoStart: false),
  ));
  await tester.pump(const Duration(milliseconds: 100));
}

/// Animations (sheets, snackbars) need frames, not one big jump.
Future<void> _frames(WidgetTester tester, [int ms = 600]) async {
  for (var t = 0; t < ms; t += 50) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

Map<String, dynamic> _place(List<String> sent) =>
    (jsonDecode(sent.lastWhere((e) => e.contains('Place'))) as Map)['Place'] as Map<String, dynamic>;

void main() {
  setUp(() => WidgetController.hitTestWarningShouldBeFatal = true);

  testWidgets('dragging a tile moves it (and does not swipe the page)', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final from = tester.getCenter(find.byKey(const ValueKey('a')));
    final cell = tester.getTopLeft(find.byKey(const ValueKey('b'))).dx - tester.getTopLeft(find.byKey(const ValueKey('a'))).dx; // one column
    final g = await tester.startGesture(from);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(Offset(cell * 4 / 20, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await tester.pump(const Duration(milliseconds: 400));
    final p = _place(sent);
    final a = (p['tiles'] as List).firstWhere((t) => t['tile'] == 'a');
    expect(a['x'], greaterThanOrEqualTo(3));
    expect(p['page'], 'one', reason: 'still on the first screen');
  });

  testWidgets('resize handle grows a tile and the drag finishes', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final handles = find.byIcon(Icons.open_in_full_rounded);
    expect(handles, findsNWidgets(3));
    // The big tile's handle is the lowest one.
    final h = handles.evaluate().map((e) => tester.getCenter(find.byWidget(e.widget))).reduce((a, b) => a.dy > b.dy ? a : b);
    final g = await tester.startGesture(h);
    for (var i = 0; i < 20; i++) {
      await g.moveBy(const Offset(12, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await tester.pump(const Duration(milliseconds: 400));
    final big = (_place(sent)['tiles'] as List).firstWhere((t) => t['tile'] == 'big');
    expect(big['w'], greaterThan(4));
    // Not stuck: all badges are back.
    expect(find.byIcon(Icons.remove_rounded), findsNWidgets(3));
  });

  testWidgets('tap opens the tile sheet; size chip resizes; rename sends', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byKey(const ValueKey('a')));
    await _frames(tester);
    expect(find.textContaining('SIZE'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'Lights');
    await tester.dragUntilVisible(find.text('2×2').first, find.byType(ListView).last, const Offset(0, -80));
    await _frames(tester, 300);
    await tester.tap(find.text('2×2').first);
    await _frames(tester);
    expect(sent.where((e) => !e.contains('Place')).toList(), contains(contains('Lights')));
    final a = (_place(sent)['tiles'] as List).firstWhere((t) => t['tile'] == 'a');
    expect((a['w'], a['h']), (2, 2));
  });

  testWidgets('move to another screen from the sheet', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byKey(const ValueKey('b')));
    await _frames(tester);
    await tester.dragUntilVisible(find.text('Two'), find.byType(ListView).last, const Offset(0, -120));
    await tester.tap(find.text('Two'));
    await _frames(tester);
    expect(sent.last, contains('"MoveToPage":{"tile":"b","page":"two"}'));
  });

  testWidgets('remove shows Undo', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byIcon(Icons.remove_rounded).first);
    await _frames(tester);
    expect(sent.last, contains('Remove'));
    await tester.tap(find.text('Undo'));
    await _frames(tester, 100);
    expect(sent.last, '"UndoRemove"');
  });

  testWidgets('holding a dragged tile at the right edge carries it to the next screen', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    final g = await tester.startGesture(tester.getCenter(find.byKey(const ValueKey('a'))));
    for (var i = 0; i < 20; i++) {
      await g.moveBy(const Offset(44, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await _frames(tester, 900); // hold
    await g.up();
    await _frames(tester, 400);
    // One change (one undo step): the move travels inside a Batch.
    expect(sent, anyElement(allOf(startsWith('{"Batch"'), contains('{"MoveToPage":{"tile":"a","page":"two"}}'))));
    expect(sent.where((e) => !e.contains('BeginEdit')), hasLength(1));
    expect(s.undoSteps, 1);
    // The PC refusing it (no room after all): no step to undo.
    s.applyMessage({'EditRejected': {'reason': 'no room'}});
    expect(s.undoSteps, 0);
  });

  testWidgets('gallery: tapping a whole card places it at its natural size', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    s.applyMessage({'Catalog': [
      {'id': 'mute', 'name': 'Mute', 'category': 'Audio', 'icon': 'mic', 'kind': 'Button', 'w': 1, 'h': 1},
      {'id': 'huge', 'name': 'Huge', 'category': 'Info', 'icon': null, 'kind': 'Weather', 'w': 8, 'h': 4},
    ]});
    await _pump(tester, s);
    await tester.tap(find.byWidgetPredicate((w) => w is Icon && w.semanticLabel == 'Add widget'));
    await _frames(tester);
    expect(find.text('No room here'), findsNothing, reason: 'sizes are free now');
    // The rail and the headings under All: the PC's categories (Info reads Weather).
    expect(find.text('Audio'), findsNWidgets(2));
    expect(find.text('Weather'), findsNWidgets(2));
    expect(find.text('Media'), findsNothing, reason: 'empty categories are hidden');
    // Tap the preview, not the name: the whole card counts.
    final name = tester.getRect(find.text('Mute'));
    await tester.tapAt(Offset(name.center.dx, name.top - 40));
    await _frames(tester);
    // Page one: a 1×1, a 2×1 and a 4×3 in the left half. The button keeps
    // its natural 1×1, in the first free cell (it no longer fills 4×4).
    expect(sent.last, '{"AddAt":{"page":"one","catalog":"mute","x":3,"y":0,"w":1,"h":1}}');
    expect(find.text('Add a widget'), findsNothing, reason: 'the picker closes');
    // Hold: the picker fades out of the way while dragging, closes on release.
    await tester.tap(find.byWidgetPredicate((w) => w is Icon && w.semanticLabel == 'Add widget'));
    await _frames(tester);
    await tester.tap(find.text('Weather').first); // its category, from the rail
    await _frames(tester);
    final g = await tester.startGesture(tester.getCenter(find.text('Huge')));
    await _frames(tester, 800);
    await g.moveBy(const Offset(-200, 40));
    await _frames(tester, 300);
    expect(find.text('Add a widget'), findsOneWidget, reason: 'not popped mid-drag');
    final fade = tester.widget<AnimatedOpacity>(find.ancestor(of: find.text('Add a widget'), matching: find.byType(AnimatedOpacity)).first);
    expect(fade.opacity, 0);
    await g.up();
    await _frames(tester);
    expect(find.text('Add a widget'), findsNothing);
  });

  testWidgets('holding a button does nothing extra; empty space opens the menu', (tester) async {
    final sent = <String>[];
    final presses = <String>[];
    final s = _deck(sent)
      ..editing = false
      ..pressSink = presses.add;
    await _pump(tester, s);
    final g = await tester.startGesture(tester.getCenter(find.byKey(const ValueKey('a'))));
    await _frames(tester, 1200); // hold like push to talk
    await g.up();
    await _frames(tester, 100);
    expect(s.editing, isFalse, reason: 'holding a control must not open edit mode');
    expect(find.text('SCREENS'), findsNothing, reason: 'nor the menu');
    expect(presses, ['press:a', 'release:a'], reason: 'held for the whole time, released once');
    // Empty cell: the right half of the first row.
    final box = tester.getRect(find.byType(DeckGrid));
    await tester.longPressAt(Offset(box.right - 30, box.top + 30));
    await _frames(tester, 500);
    expect(find.text('SCREENS'), findsOneWidget);
    expect(s.editing, isFalse, reason: 'edit is in the menu now');
  });

  testWidgets('toasts go away on their own, even with Undo', (tester) async {
    final sent = <String>[];
    final s = _deck(sent);
    await _pump(tester, s);
    await tester.tap(find.byIcon(Icons.remove_rounded).first);
    await _frames(tester, 600);
    expect(find.text('Undo'), findsOneWidget);
    // A toast from the PC replaces it instead of queueing behind it.
    s.applyMessage({'Toast': {'text': 'Deploy finished'}});
    await _frames(tester, 600);
    expect(find.text('Deploy finished'), findsOneWidget);
    await _frames(tester, 4000);
    expect(find.byType(SnackBar), findsNothing);
  });

  testWidgets('swipes on sliders move the slider, never the screen', (tester) async {
    final presses = <String>[];
    final s = DeckState()..pressSink = presses.add;
    s.applyMessage({'Welcome': {'daemon_version': '0', 'host': 'pc', 'os': 'linux', 'lan_urls': []}});
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'one', 'name': 'One', 'tiles': [
        {'id': 'vert', 'x': 0, 'y': 0, 'w': 1, 'h': 4, 'label': 'V', 'icon': 'light', 'kind': 'Slider'},
        {'id': 'horiz', 'x': 1, 'y': 0, 'w': 4, 'h': 1, 'label': 'H', 'icon': 'light', 'kind': 'Slider'},
        {'id': 'mix', 'x': 1, 'y': 1, 'w': 6, 'h': 3, 'label': 'Mixer', 'icon': null, 'kind': 'Mixer'},
      ]},
      {'id': 'two', 'name': 'Two', 'tiles': []},
    ]}});
    s.applyMessage({'TileState': {'tile': 'horiz', 'state': {'Value': 0.2}}});
    s.applyMessage({'Audio': {'outputs': [{'id': 'out:spk', 'label': 'Speakers', 'volume': 0.3, 'mute': false, 'is_default': true}],
      'inputs': [], 'apps': []}});
    await _pump(tester, s);
    PageView pager() => tester.widget<PageView>(find.byType(PageView));

    Future<void> swipe(Finder f, Offset by) async {
      final g = await tester.startGesture(tester.getCenter(f));
      for (var i = 0; i < 15; i++) {
        await g.moveBy(by / 15);
        await tester.pump(const Duration(milliseconds: 16));
      }
      await g.up();
      await _frames(tester, 500);
    }

    await swipe(find.byKey(const ValueKey('vert')), const Offset(-400, 0));
    expect(pager().controller!.page, 0, reason: 'sideways swipe on a vertical slider keeps the screen');
    await swipe(find.byKey(const ValueKey('horiz')), const Offset(-300, 0));
    expect(pager().controller!.page, 0);
    expect(presses, contains('slider:horiz'));
    expect(s.tileStates['horiz'], 0.0, reason: 'dragged left to the start');
    final bar = tester.getRect(find.text('Speakers'));
    final g = await tester.startGesture(Offset(bar.right + 120, bar.center.dy));
    for (var i = 0; i < 15; i++) {
      await g.moveBy(const Offset(-20, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await g.up();
    await _frames(tester, 500);
    expect(pager().controller!.page, 0, reason: 'mixer bar keeps the screen');
    expect(presses, contains('volume:out:spk'));
    // Empty space still swipes screens.
    final grid = tester.getRect(find.byType(DeckGrid).first);
    final e = await tester.startGesture(Offset(grid.right - 20, grid.top + 20));
    for (var i = 0; i < 15; i++) {
      await e.moveBy(const Offset(-40, 0));
      await tester.pump(const Duration(milliseconds: 16));
    }
    await e.up();
    await _frames(tester, 1500);
    expect(pager().controller!.page, closeTo(1, 0.01));
  });

  testWidgets('AI session detail page: agents, worktrees, tasks, activity', (tester) async {
    final presses = <String>[];
    final s = DeckState()..pressSink = presses.add;
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    s.applyMessage({'Ai': {'tokens_today': 1, 'tokens_5h': 1, 'usage': {'cost_today': 0, 'cost_week': 0, 'tokens_week': 0, 'models': [], 'days': [], 'profiles': [], 'quota': [], 'quota_note': 'off'},
      'sessions': [{'tool': 'claude', 'id': 's1', 'title': 'Spaces on Cloudflare D1', 'project': 'Spaces', 'branch': 'd1-migration', 'model': 'claude-opus-5-5',
        'status': 'working', 'detail': 'Running Agent', 'last_activity': now, 'last_prompt': '', 'tokens_today': 1, 'cost_today': 119.4, 'agents_running': 2, 'profile': 'claude'}]}});
    s.applyMessage({'AiDetail': {'id': 's1', 'cwd': '/home/u/Spaces', 'permission_mode': 'auto', 'started': now - 7200, 'tokens_total': 3500000, 'cost_total': 119.45,
      'prompts': ['make the card art photoreal', 'deploy it'],
      'recent': [for (var i = 0; i < 6; i++) {'at': now - i * 60, 'tool': ['Agent', 'Bash', 'Read', 'Edit', 'Grep', 'TodoWrite'][i], 'summary': 'step $i of the photoreal pass with a long description'}],
      'files': ['/home/u/Spaces/src/lib/card/render.ts', '/home/u/Spaces/src/routes/+page.svelte'],
      'todos': [{'text': 'New kinds 11–13', 'status': 'completed'}, {'text': 'Detail pass', 'status': 'in_progress'}, {'text': 'Deploy', 'status': 'pending'}],
      'agents': [
        {'id': 'a1', 'kind': 'general-purpose', 'description': 'Photoreal pass: new kinds 11–13', 'model': 'opus-5-5', 'running': true, 'background': true,
         'worktree': '/home/u/Spaces/.claude/worktrees/agent-a1', 'branch': 'worktree-agent-a1', 'last_activity': now, 'current': 'Bash: npm run build', 'tokens': 800000},
        {'id': 'a2', 'kind': 'Explore', 'description': 'Find card renderers', 'model': 'haiku-5-5', 'running': false, 'background': false,
         'worktree': '', 'branch': '', 'last_activity': now - 3600, 'current': '', 'tokens': 90000},
      ],
      'worktrees': [{'path': '/home/u/Spaces', 'branch': 'd1-migration', 'head': 'abc12345', 'is_main': true, 'agent': ''},
        {'path': '/home/u/Spaces/.claude/worktrees/agent-a1', 'branch': 'worktree-agent-a1', 'head': 'def67890', 'is_main': false, 'agent': 'Photoreal pass'}],
      'background': [{'description': 'npm run dev', 'started': now - 600, 'done': false}, {'description': 'deploy', 'started': now - 3000, 'done': true}],
    }});
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(brightness: Brightness.dark, scaffoldBackgroundColor: kBg),
      builder: (c, w) => MediaQuery(data: MediaQuery.of(c).copyWith(textScaler: const TextScaler.linear(1.15)), child: w!),
      home: AiSessionScreen(state: s, id: 's1'),
    ));
    await _frames(tester, 300);
    expect(tester.takeException(), isNull);
    expect(presses, contains('ai:s1'), reason: 'asks the PC for details');
    expect(find.text('Photoreal pass: new kinds 11–13'), findsOneWidget);
    expect(find.text('1 running · 2 total'), findsOneWidget);
    expect(find.text('Worktrees'), findsOneWidget);
    await expectLater(find.byType(AiSessionScreen), matchesGoldenFile('goldens/ai-session-detail.png'));
  });

  testWidgets('Glance: swipe to a queued song and tap plays it; vertical swipes scroll', (tester) async {
    final presses = <String>[];
    final s = DeckState()..pressSink = presses.add;
    s.applyMessage({'NowPlaying': {'player': 'cider', 'title': 'The Way You Make Me Feel', 'artist': 'Michael Jackson', 'album': '',
      'playing': true, 'position_ms': 0, 'length_ms': 1000, 'can_seek': false, 'art_key': null}});
    Map<String, dynamic> item(String t, String accent, String? tap) => {'title': t, 'sub': 'Michael Jackson', 'trailing': '', 'accent': accent, 'tap': tap, 'image': null};
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next · Apple Music', 'status': '', 'items': [
      item('Billie Jean', 'past', 'cider:0'),
      item('The Way You Make Me Feel', 'green', null),
      item('Beat It', '', 'cider:2'),
      item('Thriller', '', 'cider:3'),
    ]}}});
    s.applyMessage({'Notifications': [for (var i = 0; i < 5; i++) {'app': 'App', 'title': 'Note $i', 'body': 'body', 'time': 0}]});
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(brightness: Brightness.dark),
      home: Scaffold(body: Padding(padding: const EdgeInsets.all(14), child: GlanceTile(state: s))),
    ));
    await _frames(tester, 300);
    // Order: played · playing · next.
    expect(find.text('Billie Jean'), findsNothing, reason: 'only the front card shows its title');
    expect(find.text('The Way You Make Me Feel'), findsWidgets);
    // Swipe left once: "Beat It" comes to the front with a play badge.
    final stage = tester.getRect(find.byType(CoverFlowStage));
    // Swipe one card to the left, finger-paced.
    final g = await tester.startGesture(stage.center);
    final steps = 16;
    for (var k = 0; k < steps; k++) {
      await g.moveBy(Offset(-CoverFlowStage.debugLastStep / steps, 0));
      await tester.pump(const Duration(milliseconds: 20));
    }
    await tester.pump(const Duration(milliseconds: 120)); // hold: no fling
    await g.up();
    await _frames(tester, 600);
    expect(find.byIcon(Icons.play_arrow_rounded), findsWidgets);
    await tester.tapAt(stage.center);
    await _frames(tester, 100);
    expect(presses, contains('feed:queue:cider:2'));
    // Seamless start: the player switches first, the queue reorders later;
    // the card in front never moves.
    void still(String why) {
      expect(CoverFlowStage.debugFrontKey, 'beat it', reason: why);
      expect((CoverFlowStage.debugPos - CoverFlowStage.debugPos.round()).abs(), lessThan(0.001), reason: why);
    }
    still('settled on the tapped song');
    s.applyMessage({'NowPlaying': {'player': 'cider', 'title': 'Beat It', 'artist': 'Michael Jackson', 'album': '',
      'playing': true, 'position_ms': 0, 'length_ms': 1000, 'can_seek': false, 'art_key': null}});
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 40));
      still('no slide when the song starts');
    }
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next · Apple Music', 'status': '', 'items': [
      item('Billie Jean', 'past', 'cider:0'),
      item('The Way You Make Me Feel', 'past', 'cider:1'),
      item('Beat It', 'green', null),
      item('Thriller', '', 'cider:3'),
    ]}}});
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 40));
      still('no slide when the queue catches up');
    }
    expect(find.byIcon(Icons.play_arrow_rounded), findsNothing, reason: 'badge gone once it plays');
    // A vertical swipe over the covers scrolls the page down to notifications.
    final before = tester.getTopLeft(find.byType(CoverFlowStage)).dy;
    await tester.dragFrom(stage.center, const Offset(0, -250));
    await _frames(tester, 600);
    expect(tester.getTopLeft(find.byType(CoverFlowStage)).dy, lessThan(before - 150));
    // ... and over the notifications too.
    final nBefore = tester.getTopLeft(find.byType(NotificationsTile)).dy;
    await tester.dragFrom(tester.getCenter(find.byType(NotificationsTile)), const Offset(0, -150));
    await _frames(tester, 600);
    expect(tester.getTopLeft(find.byType(NotificationsTile)).dy, lessThan(nBefore - 60));
  });

  testWidgets('Glance opens on the playing song whatever order updates arrive in', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(brightness: Brightness.dark),
      home: Scaffold(body: Padding(padding: const EdgeInsets.all(14),
          child: ListenableBuilder(listenable: s, builder: (_, _) => GlanceTile(state: s)))),
    ));
    await _frames(tester, 100);
    // 1. The song arrives first.
    s.applyMessage({'NowPlaying': {'player': 'cider', 'title': 'Careless', 'artist': 'NEFFEX', 'album': '',
      'playing': true, 'position_ms': 0, 'length_ms': 1000, 'can_seek': false, 'art_key': null}});
    await _frames(tester, 100);
    Map<String, dynamic> item(String t, String accent, String tap) => {'title': t, 'sub': 'x', 'trailing': '', 'accent': accent, 'tap': tap, 'image': null};
    List<Map<String, dynamic>> q(int cur) => [
      for (var i = 0; i < 16; i++)
        item(['Zombie', 'Rasputin', 'Legends Are Made', 'Careless', 'Rumors', 'Never Give Up'][i % 6] + (i < 6 ? '' : ' $i'),
            i < cur ? 'past' : (i == cur ? 'green' : ''), 'cider:$i'),
    ];
    // 2. A stale queue (previous song still marked current)...
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': q(2)}}});
    await tester.pump(const Duration(milliseconds: 60));
    // 3. ...corrected moments later, mid-glide.
    s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next', 'status': '', 'items': q(3)}}});
    await _frames(tester, 900);
    final front = tester.widgetList<Text>(find.byType(Text)).first.data;
    expect(front, 'Careless');
    expect(find.byIcon(Icons.play_arrow_rounded), findsNothing, reason: 'the playing song has no play badge');
  });

  testWidgets('Glance follows the next song when the queue shifts under it', (tester) async {
    final s = DeckState()..pressSink = (_) {};
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(brightness: Brightness.dark),
      home: Scaffold(body: ListenableBuilder(listenable: s, builder: (_, _) => CoverFlowStage(state: s))),
    ));
    Map<String, dynamic> item(String t, String accent) => {'title': t, 'sub': 'x', 'trailing': '', 'accent': accent, 'tap': 'c:$t', 'image': null};
    // 8 past (the cap), playing, then next: advancing keeps "current" at index 8.
    List<Map<String, dynamic>> q(int now) => [
      for (var i = now - 8; i < now; i++) item('Song $i', 'past'),
      item('Song $now', 'green'),
      for (var i = now + 1; i < now + 6; i++) item('Song $i', ''),
    ];
    void play(int n) {
      s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': '', 'status': '', 'items': q(n)}}});
      s.applyMessage({'NowPlaying': {'player': 'cider', 'title': 'Song $n', 'artist': 'x', 'album': '',
        'playing': true, 'position_ms': 0, 'length_ms': 1000, 'can_seek': false, 'art_key': null}});
    }
    play(10);
    await _frames(tester, 400);
    expect(CoverFlowStage.debugFrontKey, 'song 10');
    play(11); // queue first, then the player
    await _frames(tester, 1200);
    expect(CoverFlowStage.debugFrontKey, 'song 11', reason: 'glides to the new song');
    expect(find.byIcon(Icons.chevron_left_rounded), findsNothing);
  });

  testWidgets('menu: two-finger tap opens; long press on a tile does not', (tester) async {
    final s = _deck([])..pressSink = (_) {};
    await _pump(tester, s);
    s.setEditing(false);
    await _frames(tester, 300);
    // Long press on a tile: no menu.
    await tester.longPress(find.byKey(const ValueKey('a')));
    await _frames(tester, 400);
    expect(find.text('SCREENS'), findsNothing);
    // Two-finger tap: menu.
    final a = await tester.startGesture(const Offset(300, 200), pointer: 7);
    final b = await tester.startGesture(const Offset(400, 220), pointer: 8);
    await tester.pump(const Duration(milliseconds: 60));
    await a.up();
    await b.up();
    await _frames(tester, 500);
    expect(find.text('SCREENS'), findsOneWidget);
    expect(s.editing, isFalse);
  });

  testWidgets('a screen with pages below: swipe up to them; they are not their own screens', (tester) async {
    final sent = <String>[];
    final s = _deck(sent)..editing = false;
    Map<String, dynamic> t(String id) => {'id': id, 'x': 0, 'y': 0, 'w': 1, 'h': 1, 'label': id.toUpperCase(), 'icon': 'bolt', 'kind': 'Button'};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [
      {'id': 'one', 'name': 'One', 'tiles': [t('a')]},
      {'id': 'below', 'name': 'Below', 'tiles': [t('z')]},
      {'id': 'two', 'name': 'Two', 'tiles': [t('b')]},
    ]}});
    s.applyMessage({'PageParents': {'links': [['below', 'one']]}});
    await _pump(tester, s);
    PageView pager() => tester.widget<PageView>(find.byType(PageView).first);
    expect(pager().childrenDelegate.estimatedChildCount, 2, reason: 'two screens: One (with Below under it) and Two');
    expect(find.byKey(const ValueKey('a')), findsOneWidget);
    await tester.dragFrom(const Offset(450, 300), const Offset(0, -300));
    await _frames(tester, 800);
    expect(find.byKey(const ValueKey('z')), findsOneWidget, reason: 'the page under One');
    // The edit op for a new one.
    s.addPageBelow('More', 'one');
    expect(sent.last, '{"AddPageBelow":{"name":"More","parent":"one"}}');
  });
}
