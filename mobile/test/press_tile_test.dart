// What a finger on a tile does: a tap or a rest presses it, a page swipe
// that starts on it doesn't, and every press is followed by its release.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/controls.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/tiles.dart';
import 'package:mira/wtiles.dart' show WAudioControl;

Map<String, dynamic> _t(String id, int x, Object kind, [String icon = 'bolt']) =>
    {'id': id, 'x': x, 'y': 0, 'w': 1, 'h': 1, 'label': id.toUpperCase(), 'icon': icon, 'kind': kind};

void main() {
  late List<String> sent;

  Future<DeckState> deck(WidgetTester tester) async {
    sent = [];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({
      'Layout': {
        'form': 'phone', 'cols': 8, 'rows': 4,
        'pages': [
          {'id': 'one', 'name': 'One', 'tiles': [_t('b', 2, 'Button'), _t('t', 3, 'Toggle'), _t('pad', 4, 'Touchpad'), _t('here', 5, 'PcAudioHere')]},
          {'id': 'two', 'name': 'Two', 'tiles': []},
        ],
      },
    });
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 100));
    sent.clear();
    return s;
  }

  Finder tile(String id) => find.byKey(ValueKey(id));
  Iterable<String> presses() => sent.where((m) => m.startsWith('press:') || m.startsWith('release:'));

  /// Leaves nothing running.
  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 20));
  }

  testWidgets('a quick tap: press and release on lift', (tester) async {
    await deck(tester);
    final g = await tester.startGesture(tester.getCenter(tile('b')));
    await tester.pump(const Duration(milliseconds: 40));
    expect(presses(), isEmpty);
    await g.up();
    expect(presses(), ['press:b', 'release:b']);
    await done(tester);
  });

  testWidgets('a finger resting on a button presses it; the lift releases it (push to talk)', (tester) async {
    await deck(tester);
    final g = await tester.startGesture(tester.getCenter(tile('b')));
    await tester.pump(const Duration(milliseconds: 130));
    expect(presses(), ['press:b']);
    // Drifting while held doesn't end it.
    await g.moveBy(const Offset(0, 30));
    await tester.pump(const Duration(seconds: 1));
    expect(presses(), ['press:b']);
    await g.up();
    expect(presses(), ['press:b', 'release:b']);
    await done(tester);
  });

  testWidgets('a page swipe that starts on a tile fires nothing', (tester) async {
    final s = await deck(tester);
    for (final id in ['b', 't', 'pad', 'here']) {
      final g = await tester.startGesture(tester.getCenter(tile(id)));
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 16));
        await g.moveBy(const Offset(-12, 0));
      }
      // Slowly back again, so the page stays.
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 30));
        await g.moveBy(const Offset(9, 0));
      }
      await g.up();
      await tester.pump(const Duration(milliseconds: 500));
      expect(presses(), isEmpty, reason: id);
    }
    expect(s.phoneMedia.pcAudio, isFalse);
    expect(find.byType(DeckGrid), findsWidgets, reason: 'the touchpad did not open');
    await done(tester);
  });

  testWidgets('a slow swipe does not press on the way', (tester) async {
    await deck(tester);
    final g = await tester.startGesture(tester.getCenter(tile('b')));
    for (var i = 0; i < 12; i++) {
      await tester.pump(const Duration(milliseconds: 60)); // 4 px each: past the slop after 270 ms
      await g.moveBy(const Offset(-4, 0));
    }
    await g.up();
    expect(presses(), isEmpty);
    await done(tester);
  });

  testWidgets('a toggle: a tap flips it, a hold presses while held, a swipe does nothing', (tester) async {
    await deck(tester);
    final tap = await tester.startGesture(tester.getCenter(tile('t')));
    expect(presses(), isEmpty);
    await tap.up();
    expect(presses(), ['press:t', 'release:t']);
    sent.clear();
    final hold = await tester.startGesture(tester.getCenter(tile('t')));
    await tester.pump(const Duration(milliseconds: 130));
    expect(presses(), ['press:t']);
    await hold.moveBy(const Offset(-60, 0));
    await tester.pump(const Duration(milliseconds: 500));
    await hold.up();
    expect(presses(), ['press:t', 'release:t']);
    sent.clear();
    final swipe = await tester.startGesture(tester.getCenter(tile('t')));
    await swipe.moveBy(const Offset(-60, 0));
    await tester.pump(const Duration(milliseconds: 500));
    await swipe.up();
    final c = await tester.startGesture(tester.getCenter(tile('t')));
    await c.cancel();
    expect(presses(), isEmpty);
    await done(tester);
  });

  testWidgets('a tile that goes away while held is released', (tester) async {
    await deck(tester);
    final g = await tester.startGesture(tester.getCenter(tile('b')));
    await tester.pump(const Duration(milliseconds: 200));
    expect(presses(), ['press:b']);
    await done(tester);
    expect(presses(), ['press:b', 'release:b']);
    await g.up();
  });

  testWidgets('a mic control: a swipe that starts on it does not flip it', (tester) async {
    sent = [];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage({'Audio': {'outputs': [], 'inputs': [{'id': 'in:mic', 'label': 'Mic', 'volume': 0.5, 'mute': true, 'is_default': true}], 'apps': []}});
    await tester.pumpWidget(MaterialApp(
      home: Center(child: SizedBox.square(dimension: 96, child: WAudioControl(state: s, target: 'in:default', label: 'Mic', round: true))),
    ));
    final at = tester.getCenter(find.byType(WAudioControl));
    final g = await tester.startGesture(at);
    await g.moveBy(const Offset(-40, 0));
    await tester.pump(const Duration(milliseconds: 600));
    await g.up();
    expect(sent.where((m) => m.startsWith('mute:')), isEmpty);
    await tester.tapAt(at);
    expect(sent.where((m) => m.startsWith('mute:')), ['mute:in:default:false']);
    // Held: talks while held, and goes back to muted whatever the PC said.
    sent.clear();
    final h = await tester.startGesture(at);
    await tester.pump(const Duration(milliseconds: 600));
    await h.up();
    expect(sent.where((m) => m.startsWith('mute:')), ['mute:in:default:false', 'mute:in:default:true']);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 5));
  });

  group('for a screen reader', () {
    testWidgets('a button and a toggle: name, state and a tap that works', (tester) async {
      final handle = tester.ensureSemantics();
      final s = await deck(tester);
      s.applyMessage({'TileState': {'tile': 't', 'state': {'On': true}}});
      await tester.pump(const Duration(milliseconds: 400));
      expect(tester.getSemantics(find.bySemanticsLabel('B')), isSemantics(label: 'B', isButton: true, hasTapAction: true));
      expect(tester.getSemantics(find.bySemanticsLabel('T')), isSemantics(label: 'T', isButton: true, hasToggledState: true, isToggled: true, hasTapAction: true));
      sent.clear();
      tester.semantics.tap(find.semantics.byLabel('B'));
      expect(presses(), ['press:b', 'release:b']);
      await done(tester);
      handle.dispose();
    });

    testWidgets('a round control and a slider', (tester) async {
      final handle = tester.ensureSemantics();
      sent = [];
      final s = DeckState()..pressSink = sent.add;
      s.applyMessage({'TileState': {'tile': 'v', 'state': {'Value': 0.5}}});
      await tester.pumpWidget(MaterialApp(
        home: Row(children: [
          SizedBox.square(dimension: 80, child: RoundControl(state: s, id: 'dnd')),
          SizedBox(width: 300, height: 60, child: SliderTile(tile: TileDef('v', 0, 0, 3, 1, 'Volume', null, 'Slider', null), state: s)),
        ]),
      ));
      expect(tester.getSemantics(find.bySemanticsLabel('Do not disturb')), isSemantics(label: 'Do not disturb', isButton: true, hasToggledState: true, isToggled: false, hasTapAction: true));
      expect(tester.getSemantics(find.bySemanticsLabel('Volume')), isSemantics(label: 'Volume', isSlider: true, value: '50%', hasIncreaseAction: true, hasDecreaseAction: true));
      tester.semantics.increase(find.semantics.byLabel('Volume'));
      expect(s.tileStates['v'], closeTo(0.55, 1e-9));
      await tester.pumpWidget(const SizedBox());
      handle.dispose();
    });
  });
}
