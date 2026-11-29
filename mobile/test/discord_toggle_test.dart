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

  test('OBS source and scene toggles are not PC audio by their names', () {
    expect(audioTarget('visibility', 'Show Mic/Aux'), isNull);
    expect(audioTarget('visibility', 'Show Mic'), isNull);
    expect(audioTarget('home', 'Desktop sound'), isNull);
    expect(audioTarget('videocam', 'Speaker cam'), isNull);
    expect(audioTarget('headset_off', 'Deafen'), isNull);
  });

  test('the PC icons still drive the PC audio', () {
    expect(audioTarget('mic', 'Talk'), 'in:default');
    expect(audioTarget('volume_off', 'Speakers'), 'out:default');
    expect(audioTarget('volume_up', 'Anything'), 'out:default');
    expect(audioTarget(null, 'Mic'), 'in:default', reason: 'no icon: the name decides');
    expect(audioTarget('', 'Output volume'), 'out:default');
  });
}
