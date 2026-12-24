// The connect screen's other ways in, and a permission the phone refused.
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/phone_media.dart';
import 'package:mira/src/rust/api/client.dart' as link;
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  final messenger = TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
  tearDown(() {
    for (final c in ['mira/native', 'mira/media']) {
      messenger.setMockMethodCallHandler(MethodChannel(c), null);
    }
    messenger.setMockMethodCallHandler(SystemChannels.platform, null);
  });

  Future<void> show(WidgetTester tester, DeckState s) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(theme: ThemeData(brightness: Brightness.dark), home: DeckScreen(state: s, autoStart: false)));
    await tester.pump(const Duration(milliseconds: 100));
  }

  Future<void> frames(WidgetTester tester, [int ms = 700]) async {
    for (var t = 0; t < ms; t += 50) {
      await tester.pump(const Duration(milliseconds: 50));
    }
  }

  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 25));
  }

  testWidgets('what to check, after ten seconds of nothing', (tester) async {
    await show(tester, DeckState()..pressSink = (_) {});
    expect(find.textContaining('Check that Mira is running'), findsNothing);
    await tester.pump(const Duration(seconds: 10));
    expect(find.textContaining('Check that Mira is running'), findsOneWidget);
    await done(tester);
  });

  testWidgets('where to get the PC app: an address to copy', (tester) async {
    String? copied;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (c) async {
      if (c.method == 'Clipboard.setData') copied = (c.arguments as Map)['text'] as String;
      return null;
    });
    await show(tester, DeckState()..pressSink = (_) {});
    await tester.ensureVisible(find.text('Get Mira for your PC'));
    await tester.tap(find.text('Get Mira for your PC'));
    await frames(tester);
    expect(find.text(kPcDownload), findsOneWidget);
    await tester.tap(find.text('Copy address'));
    await frames(tester);
    expect(copied, 'https://github.com/monishbl/mira/releases/latest');
    await done(tester);
  });

  testWidgets('Enter address asks for one', (tester) async {
    await show(tester, DeckState()..pressSink = (_) {});
    await tester.ensureVisible(find.text('Enter address'));
    await tester.tap(find.text('Enter address'));
    await frames(tester);
    expect(find.text('PC address'), findsOneWidget);
    expect(find.text('Pair'), findsOneWidget);
    await done(tester);
  });

  test('a typed address, as the link dials it', () {
    expect(DeckState.pcUrl(' 192.168.1.20 '), 'ws://192.168.1.20:7701/link');
    expect(DeckState.pcUrl('192.168.1.20:7800'), 'ws://192.168.1.20:7800/link');
    expect(DeckState.pcUrl('ws://pc:7701/link'), 'ws://pc:7701/link');
  });

  testWidgets('the permissions wait until a PC is paired', (tester) async {
    messenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (_) async => null);
    SharedPreferences.setMockInitialValues({});
    final s = DeckState()..pressSink = (_) {};
    await s.loadPrefs();
    expect(s.setupShowing.value, isFalse);
    s.applyEvent(const link.LinkEvent.pairResult(ok: false, reason: 'no'));
    expect(s.setupShowing.value, isFalse);
    s.applyEvent(const link.LinkEvent.pairResult(ok: true, reason: ''));
    expect(s.setupShowing.value, isTrue);
    await tester.pump(const Duration(seconds: 25));
  });

  testWidgets('microphone refused: says so plainly, with a way to the settings', (tester) async {
    final native = <String>[];
    messenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (c) async {
      native.add(c.method);
      return null;
    });
    messenger.setMockMethodCallHandler(const MethodChannel('mira/media'), (c) async {
      if (c.method == 'startMic') throw PlatformException(code: 'permission', message: 'RECORD_AUDIO denied');
      return null;
    });
    final s = DeckState();
    s.phoneMedia.send = (_) {};
    s.applyMessage({'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [{'id': 'one', 'name': 'One', 'tiles': []}]}});
    await show(tester, s);
    await s.phoneMedia.toggleMic();
    await frames(tester);
    expect(find.textContaining('isn’t allowed to use the microphone'), findsOneWidget);
    expect(find.textContaining('RECORD_AUDIO'), findsNothing);
    await tester.tap(find.text('Open settings'));
    await tester.pump();
    expect(native, contains('appDetails'));
    expect(s.phoneMedia.micDenied, isTrue);
    await done(tester);
  });

  testWidgets('the mic\'s sheet says it too', (tester) async {
    final s = DeckState();
    s.phoneMedia.micDenied = true;
    var opened = 0;
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SingleChildScrollView(child: MicSheet(media: s.phoneMedia, onSettings: () => opened++)))));
    await tester.tap(find.byKey(const ValueKey('open-settings')));
    expect(opened, 1);
    await tester.pumpWidget(const SizedBox());
  });

  test('the phone\'s mic and camera are listened to once, however often the link starts', () async {
    SharedPreferences.setMockInitialValues({});
    final s = DeckState()..pressSink = (_) {};
    await s.start(screenW: 1, screenH: 1, form: 'phone');
    await s.start(screenW: 1, screenH: 1, form: 'phone');
    var n = 0;
    s.addListener(() => n++);
    s.phoneMedia.notifyListeners();
    expect(n, 1);
  });
}
