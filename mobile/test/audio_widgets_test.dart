// The audio widgets: soundboard (every size, the full view), emergency
// mute, sleep timer, ducking and app routing. All read list feeds from the
// PC and answer with feed taps (no wire changes).
//
// With MIRA_SHOTS=<dir>, also renders each widget at each size to PNGs
// there (for looking at; not compared).
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/tiles.dart';
import 'package:mira/waudio.dart';
import 'package:mira/wtiles.dart';

TileDef _feed(String feed, {int w = 4, int h = 3}) =>
    TileDef.fromJson({'id': 't', 'x': 0, 'y': 0, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'Feed': {'feed': feed}}});

/// A w×h tile's size on the phone (8×4 cells, ~96 dp, 12 dp gaps).
Size _cells(int w, int h) => Size(w * 96.0 + (w - 1) * 12, h * 96.0 + (h - 1) * 12);

const _screen = ValueKey('screen');

Widget _host(Widget child, {Size size = const Size(420, 300)}) => RepaintBoundary(key: _screen, child: MaterialApp(
  debugShowCheckedModeBanner: false,
  home: Scaffold(
    backgroundColor: Colors.black,
    body: Center(child: RepaintBoundary(child: SizedBox(width: size.width, height: size.height, child: child))),
  ),
));

Map _clip(String id, String name, {bool playing = false, String meta = 'mic=1', String hotkey = ''}) =>
    {'title': name, 'sub': hotkey, 'trailing': meta, 'accent': playing ? 'green' : '', 'tap': 'play:$id', 'image': null};

const _names = ['Air horn', 'Applause', 'Drum roll', 'Sad trombone', 'Crickets', 'Bruh', 'Ding', 'Wow', 'Boo', 'Laugh', 'Tada', 'Goat'];
// Emoji (drawn as boxes in tests: no colour emoji font) and app icon names.
const _emoji = ['campaign', '👏', 'bolt', '🎺', '', 'pan_tool', '🔔', 'coffee', '👻', 'groups', '🎉', 'music'];
const _colors = ['red', 'orange', 'yellow', 'purple', 'green', 'gray', 'teal', 'blue', 'indigo', 'pink', 'orange', 'green'];

/// [n] clips; the first plays (with a ring 40 % through) unless [idle].
Map<String, dynamic> _board(int n, {bool idle = false, bool mic = true, bool loop = false}) => {
  'title': 'Soundboard',
  'status': idle ? '' : 'Playing',
  'items': [
    for (var i = 0; i < n; i++)
      _clip(
        'c$i',
        _names[i % _names.length],
        playing: !idle && i == 0,
        hotkey: i < 3 ? 'ctrl+alt+${i + 1}' : '',
        meta: [
          'color=${_colors[i % _colors.length]}',
          if (_emoji[i % _emoji.length].isNotEmpty) 'icon=${_emoji[i % _emoji.length]}',
          'ms=2500',
          if (loop && i == 0) 'loop=1',
          if (i == 1) 'last=1',
          if (mic) 'mic=1',
        ].join(';'),
      ),
  ],
};

DeckState _state(List<String> sent) {
  final s = DeckState()..pressSink = sent.add;
  // Rings: the first clip started 1 s ago (of 2.5 s).
  final t0 = DateTime(2026, 1, 1, 12);
  PadClock.since.clear();
  PadClock.now = () => t0;
  PadClock.since['c0'] = t0.subtract(const Duration(seconds: 1));
  return s;
}

/// The widget alone, or the whole screen ([whole]: sheets, the full view).
Future<void> _shot(WidgetTester t, String name, {bool whole = false}) async {
  final dir = Platform.environment['MIRA_SHOTS'];
  if (dir == null) return;
  final boundary = t.renderObject<RenderRepaintBoundary>(
    whole ? find.byKey(_screen) : find.descendant(of: find.byType(Scaffold).first, matching: find.byType(RepaintBoundary)).first,
  );
  await t.runAsync(() async {
    final img = await boundary.toImage(pixelRatio: 2.5);
    final png = await img.toByteData(format: ui.ImageByteFormat.png);
    File('$dir/$name.png').writeAsBytesSync(png!.buffer.asUint8List());
  });
}

Future<void> _loadFonts() async {
  if (Platform.environment['MIRA_SHOTS'] == null) return;
  Future<void> load(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      if (File(f).existsSync()) loader.addFont(Future.value(ByteData.sublistView(File(f).readAsBytesSync())));
    }
    await loader.load();
  }

  final m = '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  await load('Roboto', ['$m/Roboto-Regular.ttf', '$m/Roboto-Medium.ttf']);
  await load('MaterialIcons', ['$m/MaterialIcons-Regular.otf']);
  await load('Inter', [for (final w in ['Light', 'Regular', 'Medium', 'SemiBold', 'Bold']) 'assets/fonts/Inter-$w.ttf']);
  await load('JetBrainsMono', ['assets/fonts/JetBrainsMono-Regular.ttf', 'assets/fonts/JetBrainsMono-Medium.ttf']);
  await load('NotoColorEmoji', ['/usr/share/fonts/noto/NotoColorEmoji.ttf']);
}

void main() {
  setUpAll(_loadFonts);
  tearDown(() => PadClock.now = DateTime.now);

  test('pad details read from the feed', () {
    final p = Pad(_clip('horn', 'Air horn', playing: true, meta: 'color=purple;icon=📯;ms=2400;loop=1;last=1;mic=1'));
    expect((p.id, p.name, p.playing, p.looping, p.last, p.mic, p.ms, p.icon), ('horn', 'Air horn', true, true, true, true, 2400, '📯'));
    expect(p.color, isNotNull);
    final plain = Pad(_clip('x', 'X', meta: ''));
    expect((plain.color, plain.ms, plain.mic, plain.icon), (null, null, false, ''));
    expect(feedMeta('a=1;b=x=y;;c'), {'a': '1', 'b': 'x=y'});
  });

  test('a ring runs through the clip, wrapping when it loops', () {
    final t0 = DateTime(2026);
    PadClock.since.clear();
    PadClock.now = () => t0;
    final p = Pad(_clip('a', 'A', playing: true, meta: 'ms=2000'));
    PadClock.sync([p]);
    PadClock.now = () => t0.add(const Duration(milliseconds: 500));
    expect(PadClock.progress(p), closeTo(0.25, 1e-9));
    PadClock.now = () => t0.add(const Duration(milliseconds: 2500));
    expect(PadClock.progress(p), 1.0);
    expect(PadClock.progress(Pad(_clip('a', 'A', playing: true, meta: 'ms=2000;loop=1'))), closeTo(0.25, 1e-9));
    PadClock.sync([Pad(_clip('a', 'A', meta: 'ms=2000'))]);
    expect(PadClock.since, isEmpty, reason: 'stopped clips forget their start');
  });

  testWidgets('pads play on tap, loop on hold, and the stop button stops all', (t) async {
    final sent = <String>[];
    final s = _state(sent)..feeds = {'soundboard': _board(4)};
    await t.pumpWidget(_host(buildTile(_feed('soundboard'), s), size: _cells(4, 3)));
    expect(find.text('Air horn'), findsOneWidget);
    expect(find.text('SOUNDBOARD'), findsOneWidget);
    expect(find.text('Mic'), findsOneWidget, reason: 'clips go into Mira Mic');
    await t.tap(find.text('Applause'));
    await t.longPress(find.text('Drum roll'));
    await t.longPress(find.text('Air horn'));
    await t.tap(find.byIcon(Icons.stop_circle_rounded));
    expect(sent, ['feed:soundboard:play:c1', 'feed:soundboard:loop:c2', 'feed:soundboard:play:c0', 'feed:soundboard:stop']);
    await _shot(t, 'soundboard-4x3');
  });

  testWidgets('no Mic badge when clips stay on the speakers; a loop shows its mark', (t) async {
    final s = _state([])..feeds = {'soundboard': _board(3, mic: false, loop: true)};
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 4, h: 2), s), size: _cells(4, 2)));
    expect(find.text('Mic'), findsNothing);
    expect(find.byIcon(Icons.repeat_rounded), findsOneWidget);
  });

  testWidgets('1×1: plays the last clip again, hold for a random one, stop while playing', (t) async {
    final sent = <String>[];
    final s = _state(sent)..feeds = {'soundboard': _board(5, idle: true)};
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 1, h: 1), s), size: _cells(1, 1)));
    expect(find.text('Applause'), findsOneWidget, reason: 'the clip played last');
    await _shot(t, 'soundboard-1x1');
    await t.tap(find.text('Applause'));
    await t.longPress(find.text('Applause'));
    s.feeds = {'soundboard': _board(5)};
    s.notifyListeners();
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 1, h: 1), s), size: _cells(1, 1)));
    await t.pump();
    expect(find.text('Stop'), findsOneWidget);
    await _shot(t, 'soundboard-1x1-playing');
    await t.tap(find.text('Stop'));
    expect(sent, ['feed:soundboard:last', 'feed:soundboard:random', 'feed:soundboard:stop']);
  });

  for (final (w, h, n, shownPads, more) in [(2, 2, 3, 3, false), (2, 2, 9, 3, true), (4, 2, 8, 8, false), (4, 2, 12, 7, true), (4, 3, 12, 12, false), (4, 4, 12, 12, false), (2, 4, 12, 9, true)]) {
    testWidgets('$w×$h with $n clips: $shownPads pads${more ? ' and "+more"' : ''}, nothing overflows', (t) async {
      final s = _state([])..feeds = {'soundboard': _board(n)};
      await t.pumpWidget(_host(buildTile(_feed('soundboard', w: w, h: h), s), size: _cells(w, h)));
      expect(t.takeException(), isNull);
      expect(find.byType(PadButton), findsNWidgets(shownPads));
      expect(find.text('+${n - shownPads}'), more ? findsOneWidget : findsNothing);
      await _shot(t, 'soundboard-${w}x$h-$n');
    });
  }

  testWidgets('"+N" opens every clip, with a search', (t) async {
    final sent = <String>[];
    final s = _state(sent)..feeds = {'soundboard': _board(12)};
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 2, h: 2), s), size: _cells(2, 2)));
    await t.tap(find.text('+9'));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    expect(find.text('Soundboard'), findsOneWidget);
    expect(find.text('ctrl+alt+1'), findsOneWidget, reason: 'the full view shows hotkeys');
    await t.binding.setSurfaceSize(const Size(900, 420));
    await t.pump(const Duration(milliseconds: 500));
    await _shot(t, 'soundboard-full', whole: true);
    await t.enterText(find.byType(TextField), 'goa');
    await t.pump();
    expect(find.descendant(of: find.byType(SoundboardFull), matching: find.byType(PadButton)), findsOneWidget);
    await t.tap(find.text('Goat'));
    expect(sent, ['feed:soundboard:play:c11']);
    await t.enterText(find.byType(TextField), 'zzz');
    await t.pump();
    expect(find.textContaining('Nothing called'), findsOneWidget);
    await t.binding.setSurfaceSize(null);
  });

  testWidgets('empty states say what to do', (t) async {
    final s = _state([]);
    await t.pumpWidget(_host(buildTile(_feed('soundboard'), s), size: _cells(4, 3)));
    expect(find.text('Waiting for the PC…'), findsOneWidget);
    s.feeds = {'soundboard': {'title': 'Soundboard', 'status': '', 'items': []}};
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 4, h: 2), s), size: _cells(4, 2)));
    expect(find.text('No clips yet'), findsOneWidget);
    expect(find.text('Add sounds under Audio in Mira on the PC'), findsOneWidget);
    await _shot(t, 'soundboard-empty-4x2');
    await t.pumpWidget(_host(buildTile(_feed('soundboard', w: 1, h: 1), s), size: _cells(1, 1)));
    expect(find.text('No clips'), findsOneWidget);
    await _shot(t, 'soundboard-empty-1x1');
  });

  // ---- emergency mute --------------------------------------------------------------

  for (final (w, h) in [(1, 1), (2, 1), (2, 2)]) {
    testWidgets('emergency mute $w×$h: one tap, says what it muted, tap again to undo', (t) async {
      final sent = <String>[];
      final s = DeckState()..pressSink = sent.add;
      s.feeds = {'sound:panic': {'title': 'Mute everything', 'status': '', 'items': []}};
      await t.pumpWidget(_host(buildTile(_feed('sound:panic', w: w, h: h), s), size: _cells(w, h)));
      expect(t.takeException(), isNull);
      if (w > 1) expect(find.text('Mute all'), findsOneWidget);
      await _shot(t, 'panic-${w}x$h-off');
      await t.tap(find.byType(PanicTile));
      await t.pump();
      expect(sent, ['feed:sound:panic:panic']);
      s.feeds = {
        'sound:panic': {
          'title': 'Mute everything',
          'status': 'on',
          'items': [for (final m in ['Speakers', 'Headset mic', 'Discord']) {'title': m, 'sub': '', 'trailing': '', 'accent': '', 'tap': 'panic', 'image': null}],
        },
      };
      await t.pumpWidget(_host(buildTile(_feed('sound:panic', w: w, h: h), s), size: _cells(w, h)));
      await t.pumpAndSettle();
      if (w == 1) {
        expect(find.text('MUTED'), findsOneWidget);
      } else {
        expect(find.textContaining('Speakers, Headset mic, Discord'), findsOneWidget);
      }
      await _shot(t, 'panic-${w}x$h-on');
    });
  }

  test('emergency mute stays red as a plain toggle, too', () {
    expect(iconFor('panic_mute'), Icons.volume_off_rounded);
  });

  // ---- sleep timer -----------------------------------------------------------------

  testWidgets('sleep timer: presets start it; while on, the time left and cancel', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.feeds = {'sound:sleep': {'title': 'Sleep timer', 'status': '', 'items': []}};
    final now = DateTime(2026, 1, 1, 23);
    await t.pumpWidget(_host(SleepTile(tile: _feed('sound:sleep', w: 2, h: 2), state: s, now: () => now), size: _cells(2, 2)));
    expect(find.text('15'), findsOneWidget);
    await _shot(t, 'sleep-2x2-off');
    await t.tap(find.text('15'));
    await t.tap(find.text('1'));
    expect(sent, ['feed:sound:sleep:sleep:15', 'feed:sound:sleep:sleep:60']);
    final until = now.millisecondsSinceEpoch ~/ 1000 + 23 * 60;
    s.feeds = {
      'sound:sleep': {
        'title': 'Sleep timer',
        'status': 'on',
        'items': [{'title': 'Sleep timer', 'sub': '', 'trailing': 'until=$until;secs=1800;suspend=1', 'accent': '', 'tap': 'sleep:cancel', 'image': null}],
      },
    };
    for (final (w, h) in [(2, 2), (4, 2), (1, 1), (2, 1)]) {
      await t.pumpWidget(_host(SleepTile(tile: _feed('sound:sleep', w: w, h: h), state: s, now: () => now), size: _cells(w, h)));
      expect(t.takeException(), isNull);
      await _shot(t, 'sleep-${w}x$h-on');
    }
    await t.pumpWidget(_host(SleepTile(tile: _feed('sound:sleep', w: 2, h: 2), state: s, now: () => now), size: _cells(2, 2)));
    expect(find.text('23'), findsOneWidget);
    await t.tap(find.text('Cancel'));
    expect(sent.last, 'feed:sound:sleep:sleep:cancel');
    expect(sleepLeftText(23 * 60), '23 min');
    expect(sleepLeftText(245), '4:05');
    expect(sleepLeftText(45), '45 s');
  });

  // ---- ducking ---------------------------------------------------------------------

  testWidgets('ducking: a toggle that says when it is ducking', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    Map feed(String st) => {
      'title': 'Ducking',
      'status': st,
      'items': [{'title': 'Ducking', 'sub': 'meetings · Discord voice', 'trailing': '30%', 'accent': '', 'tap': 'duck', 'image': null}],
    };
    for (final st in ['off', 'on', 'ducking']) {
      s.feeds = {'sound:duck': Map<String, dynamic>.from(feed(st))};
      await t.pumpWidget(_host(buildTile(_feed('sound:duck', w: 2, h: 1), s), size: _cells(2, 1)));
      await t.pumpAndSettle();
      await _shot(t, 'duck-2x1-$st');
    }
    expect(find.text('Ducking now · 30%'), findsOneWidget);
    await t.tap(find.byType(DuckTile));
    expect(sent, ['feed:sound:duck:duck']);
  });

  // ---- routing ---------------------------------------------------------------------

  test('routing taps carry the stream and the chosen output', () {
    final r = RouteStream.parse('stream:42:alsa_output.usb-Foo:1.analog-stereo')!;
    expect(r.index, '42');
    expect(r.sink, 'alsa_output.usb-Foo:1.analog-stereo', reason: 'sink names may hold colons');
    expect(r.moveTo('out:bluez_output.AA'), 'move:42:bluez_output.AA');
    expect(RouteStream.parse('play:x'), isNull);
    expect(RouteStream.parse(null), isNull);
  });

  test("Mira's own virtual outputs aren't offered", () {
    final a = Audio([
      AudioStream('out:alsa_output.pci', 'Speakers', 1, false, true),
      AudioStream('out:mira_soundboard', 'Mira Soundboard (mix)', 1, false, false),
      AudioStream('out:mira_phone_mic_sink', 'Mira Phone Mic (input)', 1, false, false),
    ], [], []);
    expect(routeOutputs(a).map((o) => o.id), ['out:alsa_output.pci']);
  });

  testWidgets('an app row opens its volume, mute and outputs', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.audio = Audio([
      AudioStream('out:speakers', 'Speakers', 1, false, true),
      AudioStream('out:hdmi', 'TV', 1, false, false),
      AudioStream('out:mira_soundboard', 'Mira Soundboard (mix)', 1, false, false),
    ], [], [AudioStream('app:Spotify', 'Spotify', 0.6, false, false)]);
    s.feeds = {
      'audio:routes': {
        'title': 'App audio',
        'status': '1 app',
        'items': [
          {'title': 'Spotify', 'sub': 'Speakers', 'trailing': '', 'accent': '', 'tap': 'stream:7:speakers', 'image': null},
        ],
      },
    };
    await t.pumpWidget(_host(buildTile(_feed('audio:routes'), s), size: _cells(4, 3)));
    expect(find.text('60%'), findsOneWidget, reason: 'the row shows its volume');
    await _shot(t, 'routes-4x3');
    await t.tap(find.text('Spotify'));
    await t.pumpAndSettle();
    expect(find.text('PLAY ON'), findsOneWidget);
    expect(find.text('Mira Soundboard (mix)'), findsNothing);
    expect(find.byIcon(Icons.check_rounded), findsOneWidget, reason: 'the current output is ticked');
    await _shot(t, 'routes-sheet', whole: true);
    await t.tap(find.byIcon(Icons.volume_up_rounded));
    await t.pump();
    await t.tapAt(t.getTopLeft(find.byType(AppVolumeBar)) + const Offset(200, 22));
    await t.pump();
    await t.tap(find.text('TV'));
    await t.pumpAndSettle();
    expect(sent.first, 'mute:app:Spotify:true');
    expect(sent.where((x) => x == 'volume:app:Spotify'), isNotEmpty);
    expect(sent.last, 'feed:audio:routes:move:7:hdmi');
  });

  test('the gallery icons are drawn, and none is read as PC audio', () {
    for (final i in ['panic_mute', 'bedtime', 'stop', 'campaign']) {
      expect(iconFor(i), isNot(Icons.circle_outlined), reason: i);
    }
    expect(audioTarget('panic_mute', 'Mute all'), isNull, reason: 'emergency mute is its own action, not the default mic');
    expect(audioTarget('campaign', 'Air horn'), isNull);
  });
}
