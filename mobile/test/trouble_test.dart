// Why the PC can't be reached (the link says so in LinkTrouble messages),
// what to do about it, and waking the PC (Wake-on-LAN).
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/away.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/main.dart';
import 'package:mira/src/rust/api/client.dart' as link;
import 'package:shared_preferences/shared_preferences.dart';

final _layout = {
  'Layout': {'form': 'phone', 'cols': 8, 'rows': 4, 'pages': [{'id': 'one', 'name': 'One', 'tiles': <Object>[]}]},
};
const _welcome = {'Welcome': {'daemon_version': '0', 'host': 'desk', 'os': 'linux', 'lan_urls': <String>[]}};

link.LinkEvent _status(String? active) =>
    link.LinkEvent.status(active: active, usb: false, lan: active == 'lan', host: null, tether: false, lanVia: active == 'lan' ? 'wifi' : '');
link.LinkEvent _msg(Map<String, Object?> m) => link.LinkEvent.message(json: jsonEncode(m));
link.LinkEvent _trouble(String why) => _msg({'LinkTrouble': {'why': why}});

void main() {
  final key = base64Encode(List.filled(32, 1));
  setUp(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(const MethodChannel('mira/native'), (_) async => null));
  tearDown(() => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(const MethodChannel('mira/native'), null));

  /// A paired PC, as an older app saved it (no 'macs').
  Future<DeckState> paired({List<String> urls = const []}) async {
    SharedPreferences.setMockInitialValues({
      'pcs': jsonEncode([{'key': key, 'name': 'desk', 'urls': urls}]),
      'active_pc': key,
    });
    final s = DeckState()..pressSink = (_) {};
    await s.loadPcsForTest();
    return s;
  }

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

  Future<void> done(WidgetTester tester, DeckState s) async {
    s.applyEvent(_status('lan'));
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 25));
  }

  testWidgets('the connect screen says why', (tester) async {
    final s = await paired();
    await show(tester, s);
    for (final (why, text) in [('no_network', 'isn’t on Wi‑Fi'), ('not_found', 'didn’t answer'), ('refused', 'doesn’t know this phone')]) {
      s.applyEvent(_trouble(why));
      await tester.pump();
      expect(find.textContaining(text), findsOneWidget, reason: why);
      expect(find.text('Pair again'), why == 'refused' ? findsOneWidget : findsNothing, reason: why);
    }
    s.applyEvent(_trouble(''));
    await tester.pump();
    expect(find.textContaining('doesn’t know this phone'), findsNothing);
    s.applyEvent(_trouble('something new'));
    expect(troubleText(s), isNull);
    await done(tester, s);
  });

  testWidgets('over a deck: refused, pair again', (tester) async {
    final s = await paired(urls: ['ws://192.168.1.20:7701/link']);
    s.lanUrls = s.pcs.first.urls;
    s.applyEvent(_status('lan'));
    s.applyEvent(_msg(_layout));
    await show(tester, s);
    s.applyEvent(_status(null));
    s.applyEvent(_trouble('refused'));
    await tester.pump(const Duration(milliseconds: 1200));
    await tester.tap(find.textContaining('doesn’t know this phone'));
    await frames(tester);
    await tester.tap(find.text('Pair again'));
    await frames(tester);
    expect(find.text('Pair again'), findsNothing, reason: 'the sheet made way for the code');
    expect(s.pairBlocked, isFalse, reason: 'the link may pair, once');
    await done(tester, s);
  });

  testWidgets('a Welcome clears it, except a deck this app can\'t read', (tester) async {
    final s = await paired();
    s.applyEvent(_status('lan'));
    s.applyEvent(_msg(_layout));
    await show(tester, s);
    s.applyEvent(_trouble('not_found'));
    s.applyEvent(_msg(_welcome));
    expect(s.trouble, '');
    s.applyEvent(_trouble('update_app'));
    await tester.pump();
    expect(find.text('Update Mira on this phone'), findsOneWidget);
    s.applyEvent(_msg(_welcome));
    s.applyEvent(_trouble(''));
    await tester.pump();
    expect(find.text('Update Mira on this phone'), findsOneWidget);
    s.applyEvent(_msg(_layout));
    await tester.pump();
    expect(find.text('Update Mira on this phone'), findsNothing);
    await done(tester, s);
  });

  testWidgets('Wake PC: offered away, on a network, once the PC gave its addresses', (tester) async {
    final s = await paired();
    final woken = <List<String>>[];
    var packets = 2;
    s.wakeSender = (m) {
      woken.add(m);
      return packets;
    };
    Object wifi(String transport) => [{'name': 'x0', 'address': '192.168.1.5', 'prefix': 24, 'transport': transport}];
    await show(tester, s);
    s.onInterfaces(wifi('wifi'));
    await tester.pump();
    expect(find.text('Wake PC'), findsNothing, reason: 'no addresses yet');

    s.applyEvent(_status('lan'));
    s.applyEvent(_msg({'Wake': {'macs': ['aa:bb:cc:dd:ee:ff', '11:22:33:44:55:66']}}));
    expect(s.canWakePc, isFalse, reason: 'connected');
    s.applyEvent(_status(null));
    await tester.pump();
    await tester.ensureVisible(find.text('Wake PC'));
    await tester.tap(find.text('Wake PC'));
    await tester.pump();
    expect(woken, [['aa:bb:cc:dd:ee:ff', '11:22:33:44:55:66']]);
    expect(find.text('Sent. It can take a minute.'), findsOneWidget);
    packets = 0;
    await tester.tap(find.text('Wake PC'));
    await tester.pump();
    expect(find.textContaining('Couldn’t send it'), findsOneWidget);

    s.onInterfaces(wifi('cellular'));
    await tester.pump();
    expect(find.text('Wake PC'), findsNothing);

    // Kept for the next start.
    final again = DeckState()..pressSink = (_) {};
    await again.loadPcsForTest();
    expect(again.pcs.single.macs, ['aa:bb:cc:dd:ee:ff', '11:22:33:44:55:66']);
    s.applyEvent(_status('lan'));
    s.applyEvent(_msg({'Wake': {'macs': <String>[]}}));
    s.applyEvent(_status(null));
    expect(s.canWakePc, isFalse);
    await done(tester, s);
  });
}
