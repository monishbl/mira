// The PC's music as an Android media session and its mic as a Quick Settings
// tile: what Android is told, and what its buttons send.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/pc_media.dart';

void main() {
  final messenger = TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
  const ch = MethodChannel('mira/pcmedia');
  late List<MethodCall> calls;
  late List<String> sent;
  late DeckState s;
  late PcMedia m;
  var now = DateTime(2026);

  Map<String, dynamic> song(String title, {bool playing = true, int at = 0}) => {
    'NowPlaying': {'player': 'p', 'title': title, 'artist': 'M83', 'album': '', 'playing': playing, 'position_ms': at, 'length_ms': 200000, 'can_seek': true, 'art_key': null},
  };
  Map<String, dynamic> mic(bool mute) => {
    'Audio': {'outputs': [], 'inputs': [{'id': 'in:mic', 'label': 'Mic', 'volume': 1.0, 'mute': mute, 'is_default': true}], 'apps': []},
  };

  setUp(() {
    now = DateTime(2026);
    clockNow = () => now;
    calls = [];
    sent = [];
    messenger.setMockMethodCallHandler(ch, (c) async {
      calls.add(c);
      return null;
    });
    s = DeckState()
      ..pressSink = sent.add
      ..path = LinkPath.usb;
    m = PcMedia(s);
  });
  tearDown(() {
    m.dispose();
    messenger.setMockMethodCallHandler(ch, null);
    clockNow = DateTime.now;
  });

  Future<void> android(String method, [Object? args]) =>
      messenger.handlePlatformMessage('mira/pcmedia', const StandardMethodCodec().encodeMethodCall(MethodCall(method, args)), (_) {});

  test('a song is shown once, again when it changes, and goes with the PC', () async {
    s.applyMessage(song('Midnight City'));
    expect(calls.map((c) => c.method), ['update']);
    expect(calls.last.arguments, containsPair('title', 'Midnight City'));
    now = now.add(const Duration(seconds: 30)); // Android counts on by itself
    s.applyMessage(mic(true));
    expect(calls.where((c) => c.method == 'update'), hasLength(1));
    s.applyMessage(song('Midnight City', playing: false, at: 30000));
    expect(calls.last.arguments, containsPair('playing', false));
    s.path = LinkPath.offline;
    s.applyMessage(mic(false));
    expect(calls.map((c) => c.method), contains('clear'));
  });

  test('its buttons are the deck\'s own commands', () async {
    s.applyMessage(song('Midnight City'));
    await android('cmd', 'PlayPause');
    await android('cmd', 'Seek:5000');
    expect(sent, ['media:PlayPause', 'media:Seek:5000']);
  });

  test('the mic tile follows the PC and flips its mute', () async {
    await android('toggleMic');
    expect(sent, isEmpty, reason: 'not known yet');
    s.applyMessage(mic(true));
    expect(calls.last.method, 'mic');
    expect(calls.last.arguments, {'muted': true});
    await android('toggleMic');
    expect(sent, ['mute:in:default:false']);
    s.path = LinkPath.offline;
    s.applyMessage(mic(true));
    expect(calls.last.arguments, {'muted': null});
  });
}
