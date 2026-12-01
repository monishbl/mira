// The Speaker / Microphone rail slides relative to the PC's volume: before
// the PC has said what that is, a slide must not send anything (it would
// start from 0 and silence the device).
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/wtiles.dart';

Widget _host(DeckState s) => MaterialApp(
  home: Scaffold(
    body: Center(
      child: SizedBox(width: 90, height: 200, child: WAudioControl(state: s, target: 'out:default', label: 'Speakers', round: false)),
    ),
  ),
);

Future<void> _slideDown(WidgetTester t) async {
  final g = await t.startGesture(t.getCenter(find.byType(WAudioControl)) - const Offset(0, 60));
  for (var i = 0; i < 12; i++) {
    await g.moveBy(const Offset(0, 10));
    await t.pump(const Duration(milliseconds: 50));
  }
  await g.up();
  await t.pump(const Duration(seconds: 4));
}

void main() {
  testWidgets('no PC volume yet: a slide sends nothing', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    await t.pumpWidget(_host(s));
    await _slideDown(t);
    expect(sent.where((m) => m.startsWith('volume:')), isEmpty);
  });

  testWidgets('with the PC volume: a slide sets it', (t) async {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    s.audio = Audio([AudioStream('out:x', 'Speakers', 0.5, false, true)], [], []);
    await t.pumpWidget(_host(s));
    await _slideDown(t);
    expect(sent.where((m) => m == 'volume:out:default'), isNotEmpty);
  });
}
