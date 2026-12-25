// The first-launch setup: each permission's card shows what Android says,
// Allow asks for it, Skip sets it aside, and Done / Skip setup is
// remembered so it never comes up by itself again.
// ignore: deprecated_member_use (as every test here, until the move to material_ui)
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/ask_layer.dart' show askHost;
import 'package:mira/deck_state.dart';
import 'package:mira/setup.dart';
import 'package:mira/wsheets.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  late List<MethodCall> calls;
  late Map<String, bool> granted;

  setUp(() {
    calls = [];
    granted = {'notifications': true, 'battery': false, 'overlay': false, 'writeSettings': false};
    SharedPreferences.setMockInitialValues({});
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), (c) async {
      calls.add(c);
      if (c.method == 'perms') return Map.of(granted);
      if (c.method == 'askPerm') granted[(c.arguments as Map)['id'] as String] = true; // the user said yes
      return null;
    });
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(const MethodChannel('mira/native'), null);
    askHost.value = null;
  });

  Future<DeckState> pumpSetup(WidgetTester tester) async {
    tester.view.physicalSize = const Size(2400, 1080);
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = DeckState()..pressSink = (_) {};
    askHost.value = s;
    s.setupShowing.value = true;
    await tester.pumpWidget(const MaterialApp(home: Stack(children: [Positioned.fill(child: SetupLayer())])));
    await tester.pumpAndSettle();
    return s;
  }

  /// The cards scroll (landscape phone): bring one into view, then tap.
  Future<void> tap(WidgetTester tester, Finder f) async {
    await tester.ensureVisible(f);
    await tester.pumpAndSettle();
    await tester.tap(f);
    await tester.pumpAndSettle();
  }

  String status(WidgetTester tester, String id) => tester.widget<Text>(find.byKey(ValueKey('perm-$id-status'))).data!;

  testWidgets('each card shows what Android says, Allow only where needed', (tester) async {
    await pumpSetup(tester);
    expect(find.text('Set up Mira'), findsOneWidget);
    for (final p in setupPerms) {
      expect(find.byKey(ValueKey('perm-${p.id}')), findsOneWidget, reason: p.id);
    }
    expect(status(tester, 'notifications'), 'Allowed');
    expect(status(tester, 'battery'), 'Not allowed yet');
    expect(find.byKey(const ValueKey('perm-notifications-allow')), findsNothing);
    expect(find.byKey(const ValueKey('perm-battery-allow')), findsOneWidget);
    expect(find.byKey(const ValueKey('perm-app-details')), findsOneWidget, reason: 'OEM background activity');
    expect(find.text('Skip setup'), findsOneWidget);
    expect(find.textContaining('Camera'), findsNothing, reason: 'asked when first used');
  });

  testWidgets('Allow asks Android, and the card shows the answer', (tester) async {
    await pumpSetup(tester);
    await tap(tester, find.byKey(const ValueKey('perm-writeSettings-allow')));
    expect([for (final c in calls) if (c.method == 'askPerm') (c.arguments as Map)['id']], ['writeSettings']);
    expect(status(tester, 'writeSettings'), 'Allowed');
    // Granted on a system page while Mira was away: seen on resume.
    granted['overlay'] = true;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(status(tester, 'overlay'), 'Allowed');
  });

  testWidgets('Skip sets one aside; all settled → Done, and that is remembered', (tester) async {
    final s = await pumpSetup(tester);
    for (final id in ['battery', 'overlay', 'writeSettings']) {
      await tap(tester, find.byKey(ValueKey('perm-$id-skip')));
      expect(status(tester, id), 'Skipped');
    }
    expect(find.byKey(const ValueKey('perm-battery-allow')), findsOneWidget, reason: 'still possible after a skip');
    expect(find.text('Done'), findsOneWidget);
    await tap(tester, find.byKey(const ValueKey('setup-done')));
    expect(s.setupShowing.value, isFalse);
    expect(find.text('Set up Mira'), findsNothing);
    expect((await SharedPreferences.getInstance()).getBool('setup_done'), isTrue);
  });

  testWidgets('Skip setup also counts as done', (tester) async {
    final s = await pumpSetup(tester);
    await tap(tester, find.text('Skip setup'));
    expect(s.setupShowing.value, isFalse);
    expect((await SharedPreferences.getInstance()).getBool('setup_done'), isTrue);
  });

  Future<DeckState> openSettings(WidgetTester tester, String page) async {
    tester.view.physicalSize = const Size(915, 412) * 2.5;
    tester.view.devicePixelRatio = 2.5;
    addTearDown(tester.view.reset);
    final s = DeckState()..pressSink = (_) {};
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData(brightness: Brightness.dark),
      home: Builder(builder: (context) => Scaffold(body: TextButton(onPressed: () => showWidgetSettings(context, s, onPortrait: (_) {}), child: const Text('open')))),
    ));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    // The category list scrolls on a phone; what's below isn't built yet.
    await tester.scrollUntilVisible(find.text(page), 60, scrollable: find.byType(Scrollable).first);
    await tap(tester, find.text(page));
    return s;
  }

  testWidgets('Settings → Screen & power: the timeout choice, and a hint without the permission', (tester) async {
    final s = await openSettings(tester, 'Screen & power');
    final hint = find.byKey(const ValueKey('screen-off-allow'), skipOffstage: false);
    expect(find.byKey(const ValueKey('screen-off-after'), skipOffstage: false), findsOneWidget);
    expect(find.text('Turn off at once', skipOffstage: false), findsNothing, reason: 'no device admin any more');
    expect(hint, findsOneWidget);
    await tap(tester, hint);
    expect([for (final c in calls) if (c.method == 'askPerm') (c.arguments as Map)['id']], ['writeSettings']);
    expect(s.canWriteSettings, isTrue);
    expect(hint, findsNothing, reason: 'allowed: the hint goes');
  });

  testWidgets('Settings → Permissions: the same four, and the setup again', (tester) async {
    final s = await openSettings(tester, 'Permissions');
    for (final p in setupPerms) {
      expect(find.byKey(ValueKey('perm-row-${p.id}')), findsOneWidget, reason: p.id);
    }
    expect(find.text('Allowed'), findsOneWidget, reason: 'notifications');
    await tester.dragUntilVisible(find.byKey(const ValueKey('setup-again')), find.byKey(const ValueKey('permissions')), const Offset(0, -200));
    await tap(tester, find.byKey(const ValueKey('setup-again')));
    expect(s.setupShowing.value, isTrue);
  });

  test('shown on the first launch with a paired PC only', () async {
    // No PC yet: pairing comes first (see connect_screen_test).
    final unpaired = DeckState();
    await unpaired.loadPrefs();
    expect(unpaired.setupShowing.value, isFalse);
    SharedPreferences.setMockInitialValues({'pcs': '[{"key":"AAAA","name":"PC","urls":[]}]'});
    final first = DeckState();
    await first.loadPrefs();
    expect(first.setupShowing.value, isTrue);
    await first.finishSetup();
    final next = DeckState();
    await next.loadPrefs();
    expect(next.setupShowing.value, isFalse);
  });
}
