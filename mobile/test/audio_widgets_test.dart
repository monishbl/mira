// The soundboard and app-routing widgets: both read list feeds from the
// PC and answer with feed taps (no wire changes).
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/tiles.dart';
import 'package:mira/waudio.dart';
import 'package:mira/wtiles.dart';

TileDef _feed(String feed, {int w = 4, int h = 3}) =>
    TileDef.fromJson({'id': 't', 'x': 0, 'y': 0, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'Feed': {'feed': feed}}});

Widget _host(Widget child) => MaterialApp(
  home: Scaffold(body: Center(child: SizedBox(width: 420, height: 300, child: child))),
);

void main() {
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

  testWidgets('soundboard pads play clips; the stop button stops them', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.feeds = {
      'soundboard': {
        'title': 'Soundboard',
        'status': 'Playing',
        'items': [
          {'title': 'Air horn', 'sub': 'ctrl+alt+1', 'trailing': '', 'accent': 'green', 'tap': 'play:airhorn', 'image': null},
          {'title': 'Applause', 'sub': '', 'trailing': '', 'accent': '', 'tap': 'play:applause', 'image': null},
        ],
      },
    };
    await t.pumpWidget(_host(buildTile(_feed('soundboard'), s)));
    expect(find.byType(SoundboardTile), findsOneWidget);
    expect(find.text('Air horn'), findsOneWidget);
    expect(find.text('ctrl+alt+1'), findsOneWidget);
    expect(find.byIcon(Icons.stop_rounded), findsOneWidget, reason: 'the playing clip shows stop');
    await t.tap(find.text('Applause'));
    await t.tap(find.byIcon(Icons.stop_circle_rounded));
    expect(sent, ['feed:soundboard:play:applause', 'feed:soundboard:stop']);
  });

  testWidgets('an app row opens the outputs and moves it', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.audio = Audio([
      AudioStream('out:speakers', 'Speakers', 1, false, true),
      AudioStream('out:hdmi', 'TV', 1, false, false),
      AudioStream('out:mira_soundboard', 'Mira Soundboard (mix)', 1, false, false),
    ], [], []);
    s.feeds = {
      'audio:routes': {
        'title': 'App audio',
        'status': '1 app',
        'items': [
          {'title': 'Spotify', 'sub': 'Speakers', 'trailing': '', 'accent': '', 'tap': 'stream:7:speakers', 'image': null},
        ],
      },
    };
    await t.pumpWidget(_host(buildTile(_feed('audio:routes'), s)));
    expect(find.byType(RoutesTile), findsOneWidget);
    await t.tap(find.text('Spotify'));
    await t.pumpAndSettle();
    expect(find.text('Play Spotify on'), findsOneWidget);
    expect(find.text('Mira Soundboard (mix)'), findsNothing);
    await t.tap(find.text('TV'));
    await t.pumpAndSettle();
    expect(sent, ['feed:audio:routes:move:7:hdmi']);
  });

  test('the new gallery icons are drawn, and none is read as PC audio', () {
    for (final i in ['panic_mute', 'bedtime', 'stop', 'campaign']) {
      expect(iconFor(i), isNot(Icons.circle_outlined), reason: i);
    }
    expect(audioTarget('panic_mute', 'Mute all'), isNull, reason: 'emergency mute is its own action, not the default mic');
    expect(audioTarget('campaign', 'Air horn'), isNull);
  });
}
