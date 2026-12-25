// The PC's offer of a newer phone app: only a newer one, only from the PC
// the phone is on now.
import 'dart:typed_data';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/src/rust/api/client.dart' as link;
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    for (final c in ['mira/native', 'mira/discovery', 'mira/net']) {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(MethodChannel(c), (_) async => null);
    }
  });

  DeckState phone(String version) => DeckState()
    ..pressSink = (_) {}
    ..appVersion = version;
  void offer(DeckState s, String version) => s.applyMessage({'AppUpdate': {'version': version, 'size': 24000000, 'sha256': 'sha-$version'}});

  test('which version is newer', () {
    expect(DeckState.newerVersion('1.29.1', '1.29.0'), isTrue);
    expect(DeckState.newerVersion('1.10.0', '1.9.2'), isTrue);
    expect(DeckState.newerVersion('2.0', '1.29.0'), isTrue);
    expect(DeckState.newerVersion('1.29.0', '1.29.0'), isFalse);
    expect(DeckState.newerVersion('1.28.1', '1.29.0'), isFalse);
  });

  test('a PC that is behind offers nothing', () {
    final s = phone('1.29.0');
    offer(s, '1.28.1');
    expect(s.appUpdate, isNull);
    offer(s, '1.29.1');
    expect(s.appUpdate?['version'], '1.29.1');
  });

  test('an old offer ends when the PC says the phone is up to date', () {
    final s = phone('1.29.0')
      ..appUpdate = {'version': '1.28.1', 'size': 1, 'sha256': 'old'}
      ..updateError = 'The download was damaged; try again';
    offer(s, '1.29.0');
    expect(s.appUpdate, isNull);
    expect(s.updateError, isNull);
  });

  test('a new session or another PC: the last offer is gone until made again', () {
    final s = phone('1.28.0');
    offer(s, '1.28.1');
    s.applyEvent(const link.LinkEvent.reset());
    expect(s.appUpdate, isNull);
    offer(s, '1.28.1');
    s.applyEvent(link.LinkEvent.pcKey(key: Uint8List.fromList(List.filled(32, 7))));
    expect(s.appUpdate, isNull);
    offer(s, '1.29.0');
    expect(s.appUpdate?['version'], '1.29.0');
  });

  test('a download under way survives a new session, not another file', () {
    final s = phone('1.28.0');
    offer(s, '1.28.1');
    s.updateProgress = 0.4;
    s.applyEvent(const link.LinkEvent.reset());
    offer(s, '1.28.1');
    expect(s.updateProgress, 0.4);
    offer(s, '1.29.0');
    expect(s.updateProgress, isNull);
    expect(s.appUpdate?['version'], '1.29.0');
  });
}
