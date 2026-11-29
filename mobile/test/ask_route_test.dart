// "AI questions go to" (Settings → Widgets → AI agent questions): the PC
// stores it (a default, and each Claude Code profile's own); the rows show
// what it said and send SetAskRoute.
import 'dart:convert';

// ignore: deprecated_member_use (as every test here, until the move to material_ui)
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/wsheets.dart';

List<Object?> _msgs(List<String> sent) => [for (final m in sent) jsonDecode(m.substring(4))];

Future<void> _openSettings(WidgetTester tester, DeckState s) async {
  tester.view.physicalSize = const Size(915, 412) * 2.5;
  tester.view.devicePixelRatio = 2.5;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    theme: ThemeData(brightness: Brightness.dark),
    home: Builder(builder: (context) => Scaffold(body: TextButton(onPressed: () => showWidgetSettings(context, s, onPortrait: (_) {}), child: const Text('open')))),
  ));
  await tester.tap(find.text('open'));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Widgets'));
  await tester.pumpAndSettle();
}

const _routes = {
  'AskRoutes': {
    'route': 'both',
    'profiles': [
      ['default', ''],
      ['sol', 'terminal'],
      ['mov', ''],
    ],
  },
};

void main() {
  test('AskRoutes is kept; setAskRoute sends it and shows it at once', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    expect(s.askRoute, isNull, reason: 'an older PC: no rows');
    s.applyMessage(_routes);
    expect(s.askRoute, 'both');
    expect(s.askRouteProfiles, [('default', ''), ('sol', 'terminal'), ('mov', '')]);
    s.setAskRoute('phone_first');
    s.setAskRoute('', profile: 'sol');
    expect((s.askRoute, s.askRouteProfiles[1]), ('phone_first', ('sol', '')));
    expect(_msgs(sent), [
      {'SetAskRoute': {'profile': '', 'route': 'phone_first'}},
      {'SetAskRoute': {'profile': 'sol', 'route': ''}},
    ]);
  });

  testWidgets('the rows: a default and one per profile; Both says what it means', (tester) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.applyMessage(_routes);
    await _openSettings(tester, s);
    await tester.ensureVisible(find.byKey(const ValueKey('ask-route-mov')));
    await tester.pumpAndSettle();
    expect(find.text('AI questions go to'), findsOneWidget);
    expect(find.text('Both: the terminal and the phone at once (answer either). Permission prompts and plans: phone first.'), findsOneWidget);
    expect(find.text('Profile sol'), findsOneWidget);
    expect(find.text('Only the terminal; the phone shows a short note'), findsOneWidget, reason: "sol's own");
    expect(find.text('Default: Both'), findsNWidgets(2), reason: 'default and mov follow it');
    // A profile's own choice.
    await tester.tap(find.descendant(of: find.byKey(const ValueKey('ask-route-mov')), matching: find.text('Phone first')));
    await tester.pump();
    expect(_msgs(sent), [
      {'SetAskRoute': {'profile': 'mov', 'route': 'phone_first'}},
    ]);
    // The default.
    await tester.ensureVisible(find.byKey(const ValueKey('ask-route')));
    await tester.pumpAndSettle();
    await tester.tap(find.descendant(of: find.byKey(const ValueKey('ask-route')), matching: find.text('Terminal')));
    await tester.pump();
    expect(_msgs(sent).last, {'SetAskRoute': {'profile': '', 'route': 'terminal'}});
    expect(find.text('Both: the terminal and the phone at once (answer either). Permission prompts and plans: phone first.'), findsNothing);
    expect(find.text('Default: Terminal'), findsOneWidget, reason: 'only default follows it now');
  });

  testWidgets('an older PC: no route rows', (tester) async {
    await _openSettings(tester, DeckState());
    expect(find.text('AI questions go to'), findsNothing);
  });
}
