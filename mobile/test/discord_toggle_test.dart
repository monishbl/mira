// A Discord mute toggle is Discord's, not the PC microphone's.
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/wtiles.dart';

void main() {
  test('the Discord mute icon is not read as the PC mic', () {
    expect(audioTarget('discord_mute', 'Mute'), isNull);
    expect(audioTarget('mic_off', 'Mic'), 'in:default');
  });
}
