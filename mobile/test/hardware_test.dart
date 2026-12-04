// What the PC has: several GPUs / batteries, lite mode capping the frame
// rate, and the brightness widget's feed format.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/wdesktop.dart' show trailingKeys;

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final rates = <int>[];
  setUp(() {
    rates.clear();
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (call) async {
      if (call.method == 'frameRate') rates.add((call.arguments as Map)['fps'] as int);
      return null;
    });
  });
  tearDown(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null));

  test('a PC in lite mode caps the frame rate at 60, and lifts it after', () {
    final s = DeckState()..pressSink = (_) {};
    expect(s.wantedRate, 120);
    s.applyMessage({
      'Hardware': {'gpus': [], 'power': [], 'lite': true},
    });
    expect(s.pcLite, isTrue);
    expect(s.wantedRate, 60);
    expect(rates, [60]);
    s.applyMessage({
      'Hardware': {'gpus': [], 'power': [], 'lite': false},
    });
    expect(s.wantedRate, 120);
    expect(rates, [60, 120]);
  });

  test('every GPU and power source is kept', () {
    final s = DeckState()..pressSink = (_) {};
    s.applyMessage({
      'Hardware': {
        'gpus': [
          {'id': 'card1', 'vendor': 'intel', 'discrete': false, 'asleep': false, 'info': {'name': 'Intel Iris Xe Graphics'}, 'fan_rpm': null},
          {'id': 'card0', 'vendor': 'nvidia', 'discrete': true, 'asleep': true, 'info': {'name': 'NVIDIA GeForce RTX 3060'}, 'fan_rpm': null},
        ],
        'power': [
          {'id': 'ups0', 'name': 'APC Back-UPS', 'kind': 'ups', 'pct': 100.0, 'charging': false, 'plugged': true},
        ],
        'lite': false,
      },
    });
    expect((s.hardware!['gpus'] as List).length, 2);
    expect(((s.hardware!['power'] as List).first as Map)['kind'], 'ups');
    expect(rates, isEmpty, reason: 'lite unchanged: no frame-rate call');
  });

  test('brightness items carry their value and how', () {
    expect(trailingKeys('value=0.420;how=ddc'), {'value': '0.420', 'how': 'ddc'});
    expect(trailingKeys('how=none'), {'how': 'none'});
    expect(trailingKeys(null), isEmpty);
  });
}
