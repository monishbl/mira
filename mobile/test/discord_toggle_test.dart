// An app's mute toggle (Discord, an OBS input) is the app's, not the PC
// microphone's.
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/wtiles.dart';

void main() {
  test('the Discord mute icon is not read as the PC mic', () {
    expect(audioTarget('discord_mute', 'Mute'), isNull);
    expect(audioTarget('discord_mute', 'Discord mic'), isNull, reason: 'whatever it is called');
    expect(audioTarget('mic_off', 'Mic'), 'in:default');
  });

  test('an OBS input mute is not the PC mic either', () {
    expect(audioTarget('obs_mute', 'Mute Mic/Aux'), isNull);
  });
}
