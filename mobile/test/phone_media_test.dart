// The phone camera and mic tiles: the lens switcher, the live preview (5 s
// after the camera starts, again on a tap) and the mic input picker. The
// native side is a mock of the 'mira/media' channel; nothing goes to a PC.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/media.dart';
import 'package:mira/phone_media.dart';

const _lenses = [
  CameraLens(id: '0:2', label: 'Ultra-wide 0.5×', facing: 'back'),
  CameraLens(id: '0', label: 'Main 1×', facing: 'back'),
  CameraLens(id: '1', label: 'Front', facing: 'front'),
];

const _inputs = [
  MicInput(id: 'builtin', label: 'Phone mic', kind: 'builtin'),
  MicInput(id: 'wired', label: 'Wired headset', kind: 'wired'),
  MicInput(id: 'bt:Buds', label: 'Buds', kind: 'bt'),
];

TileDef _tile(String kind) => TileDef.fromJson({
  'id': kind, 'x': 0, 'y': 0, 'w': 1, 'h': 1, 'label': kind == 'PhoneMic' ? 'Phone mic' : 'Camera',
  'icon': kind == 'PhoneMic' ? 'mic' : 'videocam', 'kind': kind,
});

Widget _host(Widget child) => MaterialApp(
  home: Scaffold(backgroundColor: Colors.black, body: Center(child: SizedBox.square(dimension: 96, child: child))),
);

/// The native calls the app made, by name.
final _calls = <MethodCall>[];

void _mockNative() {
  _calls.clear();
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/media'), (c) async {
    _calls.add(c);
    return switch (c.method) {
      'startCamera' => {'texture': 7},
      'setPreview' => (c.arguments as Map)['on'] == true ? {'width': 640, 'height': 360, 'turns': 3, 'mirror': true} : null,
      'setMicSource' => (c.arguments as Map)['source'],
      _ => true,
    };
  });
}

DeckState _deck() {
  final s = DeckState();
  s.phoneMedia.send = (_) {};
  return s;
}

Iterable<String> get _names => _calls.map((c) => c.method);

void main() {
  setUp(_mockNative);

  group('lens chips', () {
    testWidgets('one camera: no switcher at all', (t) async {
      await t.pumpWidget(_host(LensChips(lenses: const [CameraLens(id: '1', label: 'Front', facing: 'front')], current: '1', onPick: (_) {})));
      expect(find.text('Front'), findsNothing);
    });

    testWidgets('every lens is a pill; a tap picks it', (t) async {
      String? picked;
      await t.pumpWidget(MaterialApp(home: Scaffold(body: LensChips(lenses: _lenses, current: '0', onPick: (id) => picked = id))));
      for (final l in ['Ultra-wide 0.5×', 'Main 1×', 'Front']) {
        expect(find.text(l), findsOneWidget);
      }
      await t.tap(find.text('Ultra-wide 0.5×'));
      expect(picked, '0:2');
    });

    testWidgets('compact pills show the zoom', (t) async {
      await t.pumpWidget(MaterialApp(home: Scaffold(body: LensChips(lenses: _lenses, current: '0', compact: true, onPick: (_) {}))));
      expect(find.text('0.5×'), findsOneWidget);
      expect(find.text('1×'), findsOneWidget);
      expect(find.text('Front'), findsOneWidget);
    });
  });

  group('mic inputs', () {
    test('a picked input that is gone falls back to the phone mic', () {
      final m = MediaController()..micInputs = _inputs;
      m.micSource = 'bt:Buds';
      expect(m.micActive, 'bt:Buds');
      m.micInputs = _inputs.take(2).toList();
      expect(m.micActive, 'builtin');
      expect(m.micSource, 'bt:Buds', reason: 'the pick is kept for when it comes back');
    });

    testWidgets('lists what is there and ticks the one in use', (t) async {
      String? picked;
      await t.pumpWidget(MaterialApp(home: Scaffold(body: MicSourceList(inputs: _inputs, active: 'wired', onPick: (id) => picked = id))));
      expect(find.text('Phone mic'), findsOneWidget);
      expect(find.text('Buds'), findsOneWidget);
      expect(find.descendant(of: find.byKey(const ValueKey('mic-wired')), matching: find.byIcon(Icons.check_rounded)), findsOneWidget);
      expect(find.byIcon(Icons.check_rounded), findsOneWidget);
      await t.tap(find.text('Buds'));
      expect(picked, 'bt:Buds');
    });

    testWidgets('hold the mic tile: the sheet picks the input, live', (t) async {
      final s = _deck();
      s.phoneMedia
        ..micInputs = _inputs
        ..mic = true;
      await t.pumpWidget(_host(PhoneMediaTile(tile: _tile('PhoneMic'), state: s)));
      final g = await t.startGesture(t.getCenter(find.byType(PhoneMediaTile)));
      await t.pump(const Duration(milliseconds: 500));
      await g.up();
      await t.pumpAndSettle();
      expect(find.byType(MicSheet), findsOneWidget);
      expect(_names, isNot(contains('stopMic')), reason: 'a hold is not a tap');
      await t.tap(find.text('Wired headset'));
      await t.pump();
      expect(s.phoneMedia.micSource, 'wired');
      expect(_calls.last.method, 'setMicSource');
      expect((_calls.last.arguments as Map)['source'], 'wired');
    });
  });

  group('camera tile', () {
    testWidgets('starting shows the live picture for 5 s; a tap shows it again; a tap on it stops', (t) async {
      final s = _deck();
      await t.pumpWidget(_host(PhoneMediaTile(tile: _tile('PhoneCamera'), state: s)));
      expect(find.byType(Texture), findsNothing);

      await t.tap(find.byType(PhoneMediaTile));
      await t.pump();
      expect(s.phoneMedia.camera, isTrue);
      expect(find.byType(Texture), findsOneWidget);
      expect(_names, containsAllInOrder(['startCamera', 'setPreview']));
      // The native side said how to turn it upright.
      final rot = t.widget<RotatedBox>(find.descendant(of: find.byType(CameraPreviewView), matching: find.byType(RotatedBox)));
      expect(rot.quarterTurns, 3);

      await t.pump(const Duration(seconds: 5));
      await t.pumpAndSettle();
      expect(s.phoneMedia.previewVisible, isFalse);
      expect(find.byType(Texture), findsNothing, reason: 'back to the plain tile');
      expect((_calls.last.arguments as Map)['on'], isFalse, reason: 'the camera stops feeding the preview');
      expect(s.phoneMedia.camera, isTrue, reason: 'still streaming to the PC');

      await t.tap(find.byType(PhoneMediaTile));
      await t.pump();
      expect(find.byType(Texture), findsOneWidget, reason: 'a tap shows it again');
      expect(s.phoneMedia.camera, isTrue);

      await t.tap(find.byType(PhoneMediaTile));
      await t.pumpAndSettle();
      expect(s.phoneMedia.camera, isFalse);
      expect(_names, contains('stopCamera'));
      expect(find.byType(Texture), findsNothing);
    });

    testWidgets('hold: the sheet switches lenses live and keeps the picture on', (t) async {
      final s = _deck();
      s.phoneMedia.lenses = _lenses;
      await t.pumpWidget(_host(PhoneMediaTile(tile: _tile('PhoneCamera'), state: s)));
      await t.tap(find.byType(PhoneMediaTile));
      await t.pump();
      expect((_calls.firstWhere((c) => c.method == 'startCamera').arguments as Map)['lens'], isNull);

      final g = await t.startGesture(t.getCenter(find.byType(PhoneMediaTile)));
      await t.pump(const Duration(milliseconds: 500));
      await g.up();
      await t.pumpAndSettle();
      expect(find.byType(CameraSheet), findsOneWidget);
      expect(s.phoneMedia.camera, isTrue, reason: 'a hold is not a tap');
      expect(find.descendant(of: find.byType(CameraSheet), matching: find.text('Front')), findsOneWidget);

      await t.tap(find.text('Main 1×'));
      await t.pump();
      final sw = _calls.lastWhere((c) => c.method == 'switchCamera');
      expect((sw.arguments as Map)['lens'], '0');
      expect(s.phoneMedia.currentLens?.id, '0');

      // Well past 5 s: the sheet holds the picture on.
      await t.pump(const Duration(seconds: 8));
      expect(s.phoneMedia.previewVisible, isTrue);

      Navigator.of(t.element(find.byType(CameraSheet))).pop();
      await t.pumpAndSettle();
      await t.pump(const Duration(seconds: 1));
      expect(s.phoneMedia.previewVisible, isFalse, reason: 'closing the sheet lets it go');
    });

    testWidgets('"Show the whole picture" goes to the phone live and on the next start', (t) async {
      final s = _deck();
      s.phoneMedia.lenses = _lenses;
      await t.pumpWidget(_host(PhoneMediaTile(tile: _tile('PhoneCamera'), state: s)));
      await t.tap(find.byType(PhoneMediaTile));
      await t.pump();
      expect((_calls.firstWhere((c) => c.method == 'startCamera').arguments as Map)['fit'], isFalse);

      final g = await t.startGesture(t.getCenter(find.byType(PhoneMediaTile)));
      await t.pump(const Duration(milliseconds: 500));
      await g.up();
      await t.pumpAndSettle();
      expect(find.text('Show the whole picture'), findsOneWidget);
      await t.tap(find.byKey(const ValueKey('camera-fit')));
      await t.pump();
      expect(s.phoneMedia.cameraFit, isTrue);
      expect((_calls.lastWhere((c) => c.method == 'setCameraFit').arguments as Map)['fit'], isTrue);

      // Off and on again: the choice rides along.
      await t.tap(find.byKey(const ValueKey('sheet-toggle')));
      await t.pump();
      await t.tap(find.byKey(const ValueKey('sheet-toggle')));
      await t.pump();
      expect((_calls.lastWhere((c) => c.method == 'startCamera').arguments as Map)['fit'], isTrue);
      Navigator.of(t.element(find.byType(CameraSheet))).pop();
      await t.pumpAndSettle();
      await t.pump(const Duration(seconds: 6));
    });

    testWidgets('one camera: the sheet has no lens row', (t) async {
      final s = _deck();
      s.phoneMedia.lenses = const [CameraLens(id: '1', label: 'Front', facing: 'front')];
      await t.pumpWidget(_host(PhoneMediaTile(tile: _tile('PhoneCamera'), state: s)));
      final g = await t.startGesture(t.getCenter(find.byType(PhoneMediaTile)));
      await t.pump(const Duration(milliseconds: 500));
      await g.up();
      await t.pumpAndSettle();
      expect(find.byType(CameraSheet), findsOneWidget);
      expect(find.text('LENS'), findsNothing);
      expect(find.byType(LensChips), findsNothing);
    });
  });
}
