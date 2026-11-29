
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  // Calls DeckState makes on the native channel.
  late List<MethodCall> calls;
  setUp(() {
    calls = [];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(
      const MethodChannel('mira/native'),
      (c) async {
        calls.add(c);
        return null;
      },
    );
  });
  tearDown(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(const MethodChannel('mira/native'), null));

  List<Object?> rates() => [for (final c in calls) if (c.method == 'frameRate') (c.arguments as Map)['fps']];

  test('back in front, the current rate is asked for again', () async {
    final s = DeckState();
    s.applyFrameRate(60); // idle: the screensaver's 60 Hz
    s.applyFrameRate(60); // unchanged: not re-sent
    await Future<void>.delayed(Duration.zero);
    expect(rates(), [60]);
    // Android re-applied another mode while the app was away; Dart still
    // believes 60 is set. Resuming must send it again, not skip it.
    s.resendFrameRate();
    await Future<void>.delayed(Duration.zero);
    expect(rates(), [60, 60]);
    expect((calls.last.arguments as Map)['save'], false, reason: 'the idle rate is never saved as your choice');
    s.applyFrameRate(120);
    s.resendFrameRate();
    await Future<void>.delayed(Duration.zero);
    expect(rates(), [60, 60, 120, 120]);
  });

  test('locks: Wi-Fi while it carries the link, CPU while streaming or asked', () async {
    final s = DeckState();
    Map last() => calls.lastWhere((c) => c.method == 'locks').arguments as Map;
    s.path = LinkPath.usb;
    s.usbUp = true;
    s.wifiUp = true;
    s.notifyListeners();
    await Future<void>.delayed(Duration.zero);
    expect(last(), {'cpu': false, 'wifi': false}, reason: 'USB carries it: no Wi-Fi lock');
    s.usbUp = false; // the cable went: warm Wi-Fi up before it takes over
    s.notifyListeners();
    await Future<void>.delayed(Duration.zero);
    expect(last(), {'cpu': false, 'wifi': true});
    s.path = LinkPath.wifi;
    s.agentAsks = [
      {'id': 'a'},
    ];
    s.notifyListeners();
    await Future<void>.delayed(Duration.zero);
    expect(last(), {'cpu': true, 'wifi': true});
    int sent() => calls.where((c) => c.method == 'locks').length;
    final n = sent();
    s.notifyListeners(); // nothing changed: nothing sent
    await Future<void>.delayed(Duration.zero);
    expect(sent(), n);
  });

  group('art cache', () {
    Uint8List kb(int n) => Uint8List(n * 1024);

    test('bounded by bytes, oldest out first', () {
      final a = ArtCache(maxBytes: 100 * 1024);
      for (var i = 0; i < 6; i++) {
        a.put('c$i', kb(30));
      }
      expect(a.bytes, lessThanOrEqualTo(100 * 1024));
      expect(a.length, 3);
      expect(a['c0'], isNull);
      expect(a['c5'], isNotNull);
    });

    test('a cover in use stays (least recently used goes)', () {
      final a = ArtCache(maxBytes: 90 * 1024);
      a.put('now', kb(30));
      a.put('q1', kb(30));
      a.put('q2', kb(30));
      expect(a['now'], isNotNull); // on screen: just used
      a.put('q3', kb(30));
      expect(a['now'], isNotNull);
      expect(a['q1'], isNull);
    });

    test('bounded by count; a single huge cover still shows', () {
      final a = ArtCache(maxBytes: 10 * 1024, maxCount: 2);
      a.put('big', kb(50));
      expect(a['big'], isNotNull);
      a.put('x', kb(1));
      a.put('y', kb(1));
      a.put('z', kb(1));
      expect(a.length, lessThanOrEqualTo(2));
      expect(a.length, 2);
      a.put('y', kb(2)); // replacing counts the new size only
      expect(a.bytes, 3 * 1024); // y (2 KB) and z (1 KB)
    });
  });
}
