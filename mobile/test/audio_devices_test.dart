// The speakers & mics widget (feed `audio:devices`): both lists at big
// sizes, what's on now at small ones; taps go back as feed taps.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/tiles.dart';

TileDef _feed({int w = 4, int h = 4}) =>
    TileDef.fromJson({'id': 't', 'x': 0, 'y': 0, 'w': w, 'h': h, 'label': '', 'icon': null, 'kind': {'Feed': {'feed': 'audio:devices'}}});

Size _cells(int w, int h) => Size(w * 96.0 + (w - 1) * 12, h * 96.0 + (h - 1) * 12);

Widget _host(Widget child, Size size) => MaterialApp(
  home: Scaffold(
    backgroundColor: Colors.black,
    body: Center(child: SizedBox(width: size.width, height: size.height, child: child)),
  ),
);

Map _dev(String title, String tap, String meta, {String sub = ''}) =>
    {'title': title, 'sub': sub, 'trailing': meta, 'accent': meta.contains('default=1') ? 'blue' : '', 'tap': tap, 'image': null};

DeckState _state(List<String> sent) {
  final s = DeckState()..pressSink = sent.add;
  s.feeds = {
    'audio:devices': {
      'title': 'Audio devices',
      'status': '',
      'items': [
        _dev('Speakers', 'out:alsa_output.pci', 'dir=out;kind=speakers;default=1', sub: 'Built-in Audio Analog Stereo'),
        _dev('WH-1000XM4', 'out:bluez_output.AC', 'dir=out;kind=bluetooth'),
        _dev('HDMI 2', 'out:alsa_output.hdmi', 'dir=out;kind=hdmi'),
        _dev('Yeti Stereo Microphone', 'in:alsa_input.usb-yeti', 'dir=in;kind=usb;default=1'),
        _dev('HD Pro Webcam C920', 'in:alsa_input.usb-c920', 'dir=in;kind=webcam'),
      ],
    },
  };
  return s;
}

void main() {
  testWidgets('big: both lists, the defaults ticked, a tap switches', (t) async {
    final sent = <String>[];
    final s = _state(sent);
    await t.pumpWidget(_host(buildTile(_feed(), s), _cells(4, 4)));
    expect(find.text('OUTPUT'), findsOneWidget);
    expect(find.text('INPUT'), findsOneWidget);
    expect(find.byIcon(Icons.check_rounded), findsNWidgets(2), reason: 'the default output and input');
    expect(find.byIcon(Icons.bluetooth_audio_rounded), findsOneWidget);
    expect(find.byIcon(Icons.videocam_rounded), findsOneWidget);
    // Not streaming the phone mic yet: offered anyway.
    expect(find.text('Phone mic'), findsOneWidget);
    await t.tap(find.text('WH-1000XM4'));
    await t.pump();
    expect(sent, ['feed:audio:devices:out:bluez_output.AC']);
    // The one in use isn't tapped again.
    await t.tap(find.text('Speakers'));
    await t.pump();
    expect(sent.length, 1);
  });

  testWidgets('wide: output and input side by side', (t) async {
    final s = _state([]);
    await t.pumpWidget(_host(buildTile(_feed(w: 4, h: 2), s), _cells(4, 2)));
    expect(find.text('OUTPUT'), findsOneWidget);
    expect(find.text('INPUT'), findsOneWidget);
    expect(t.getTopLeft(find.text('INPUT')).dx, greaterThan(t.getTopLeft(find.text('OUTPUT')).dx + 100));
    expect(t.takeException(), isNull);
  });

  testWidgets('pebble (2×1): both on one tile', (t) async {
    final s = _state([]);
    await t.pumpWidget(_host(buildTile(_feed(w: 2, h: 1), s), _cells(2, 1)));
    expect(find.text('Speakers'), findsOneWidget);
    expect(find.text('Yeti Stereo Microphone'), findsOneWidget);
    expect(t.takeException(), isNull);
  });

  testWidgets('small: what is on now; the arrow cycles, a tap opens the lists', (t) async {
    final sent = <String>[];
    final s = _state(sent);
    await t.pumpWidget(_host(buildTile(_feed(w: 2, h: 2), s), _cells(2, 2)));
    expect(find.text('Speakers'), findsOneWidget);
    expect(find.text('Yeti Stereo Microphone'), findsOneWidget);
    expect(find.text('WH-1000XM4'), findsNothing);
    await t.tap(find.byIcon(Icons.swap_horiz_rounded).first);
    await t.pump();
    expect(sent, ['feed:audio:devices:next:out']);
    await t.tap(find.text('Speakers'));
    await t.pumpAndSettle();
    expect(find.text('Speakers & mics'), findsOneWidget);
    expect(find.text('HDMI 2'), findsOneWidget);
    await t.tap(find.text('HD Pro Webcam C920'));
    await t.pump();
    expect(sent.last, 'feed:audio:devices:in:alsa_input.usb-c920');
  });

  testWidgets('waiting for the PC', (t) async {
    final s = DeckState()..pressSink = (_) {};
    await t.pumpWidget(_host(buildTile(_feed(), s), _cells(4, 4)));
    expect(find.text('Waiting for the PC…'), findsOneWidget);
  });

  test('battery changes worth telling the PC', () {
    expect(DeckState.batteryChanged(null, {'level': 50, 'charging': false}), isTrue);
    expect(DeckState.batteryChanged({'level': 50, 'charging': false}, {'level': 50, 'charging': false}), isFalse);
    expect(DeckState.batteryChanged({'level': 50, 'charging': false}, {'level': 49, 'charging': false}), isTrue);
    expect(DeckState.batteryChanged({'level': 50, 'charging': false}, {'level': 50, 'charging': true}), isTrue);
  });
}
