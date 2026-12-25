// Pairing on the phone: the code panel, and PCs found on the network. A
// found PC is only a hint: one with a known name but another key is
// "changed" and must be paired again; nothing is trusted by being found.
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/pairing.dart';
import 'package:mira/src/rust/api/client.dart' as link;
import 'package:mira/wsheets.dart' show showWidgetSettings;

void main() {
  // No native library in tests: a stand-in fingerprint (first 8 bytes, hex).
  PcEntry.fingerprintOf = (Uint8List k) => k.take(8).map((b) => b.toRadixString(16).padLeft(2, '0')).join();
  final deskKey = base64Encode(List.filled(32, 1));
  const deskFp = '0101010101010101';

  FoundPc found(String host, String fp, {String addr = '192.168.1.20'}) =>
      FoundPc.fromMap({'name': host, 'address': addr, 'port': 7701, 'host': host, 'os': 'linux', 'fp': fp})!;

  group('PCs on this network', () {
    test('only well-formed adverts are listed', () {
      expect(FoundPc.fromMap({'name': 'x', 'port': 7701}), isNull, reason: 'no address');
      expect(FoundPc.fromMap({'name': 'x', 'address': '10.0.0.2', 'port': 0}), isNull);
      final f = FoundPc.fromMap({'name': 'x', 'address': '10.0.0.2', 'port': 7701, 'fp': 'not-hex!'})!;
      expect(f.fp, '', reason: 'a malformed fingerprint matches nothing');
      expect(f.url, 'ws://10.0.0.2:7701/link');
    });

    test('paired by key fingerprint, never by name', () {
      final s = DeckState()..pcs = [PcEntry(deskKey, 'desk', [])];
      expect(s.statusOf(found('desk', deskFp)).$1, FoundStatus.paired);
      // Same fingerprint under another name: still the PC we paired with.
      expect(s.statusOf(found('renamed', deskFp)).$1, FoundStatus.paired);
      // Same name, another key: changed, so it must be paired again.
      final (st, e) = s.statusOf(found('desk', 'ffffffffffffffff'));
      expect(st, FoundStatus.changed);
      expect(e!.key, deskKey);
      // No fingerprint at all can't claim a paired PC either.
      expect(s.statusOf(found('desk', '')).$1, FoundStatus.changed);
      expect(s.statusOf(found('laptop', 'aaaaaaaaaaaaaaaa')).$1, FoundStatus.unpaired);
    });
  });

  group('pairing panel', () {
    testWidgets('shows the code; a failure blocks new pairings until retry', (tester) async {
      final s = DeckState();
      s.applyEvent(const link.LinkEvent.pairing(code: '123 456', host: 'desk', os: 'linux', fingerprint: deskFp, path: 'usb', expiresIn: 120));
      expect(s.pairing!.code, '123 456');
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: PairingPanel(state: s))));
      expect(find.text('123 456'), findsOneWidget);
      expect(find.text('Pair with desk'), findsOneWidget);
      expect(find.textContaining('Over USB'), findsOneWidget);

      s.applyEvent(const link.LinkEvent.pairResult(ok: false, reason: 'The code was typed wrong on the PC too many times'));
      expect(s.pairFailed, contains('wrong'));
      expect(s.pairBlocked, isTrue);
      await tester.pumpWidget(MaterialApp(home: Scaffold(body: PairingPanel(state: s))));
      expect(find.text('Try again'), findsOneWidget);
      expect(find.text('123 456'), findsNothing);
    });

    test('success: the PC the link reports becomes a known PC', () {
      final s = DeckState();
      s.applyEvent(const link.LinkEvent.pairing(code: '000 001', host: 'desk', os: 'linux', fingerprint: deskFp, path: 'wifi', expiresIn: 120));
      expect(s.pcs, isEmpty, reason: 'nothing is remembered while pending');
      s.applyEvent(link.LinkEvent.pcKey(key: Uint8List.fromList(List.filled(32, 1))));
      s.applyEvent(const link.LinkEvent.pairResult(ok: true, reason: ''));
      expect(s.pairing, isNull);
      expect(s.pairedWith, 'desk');
      expect(s.pcs.single.key, deskKey);
      expect(s.pcs.single.name, 'desk');
      expect(s.pairBlocked, isTrue, reason: 'one pairing per ask');
    });

    test('nothing pairs until the user asks', () {
      expect(DeckState().pairBlocked, isTrue);
    });

    testWidgets('pairing over USB with a PC already paired asks first', (tester) async {
      final s = DeckState()
        ..pcs = [PcEntry(deskKey, 'desk', [])]
        ..activePc = deskKey;
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          body: Builder(builder: (c) => TextButton(onPressed: () => askPairOverUsb(c, s), child: const Text('go'))),
        ),
      ));
      await tester.tap(find.text('go'));
      await tester.pumpAndSettle();
      expect(find.text('Pair the PC on the USB cable?'), findsOneWidget);
      expect(find.textContaining('paired with desk'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(s.pairBlocked, isTrue, reason: 'cancelled: still off');
    });
  });

  // Found on a real phone: the code came up behind Settings, so tapping the
  // PC seemed to do nothing, and a few more taps got the phone refused.
  testWidgets('tapping a found PC in Settings closes it, so the code shows', (tester) async {
    tester.view.physicalSize = const Size(960, 432) * 2;
    tester.view.devicePixelRatio = 2;
    addTearDown(tester.view.reset);
    final s = DeckState()..pressSink = (_) {};
    s.found['system1'] = found('system1', deskFp);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(builder: (c) => TextButton(onPressed: () => showWidgetSettings(c, s, onPortrait: (_) {}), child: const Text('open'))),
      ),
    ));
    await tester.tap(find.text('open'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Connection').first);
    await tester.pump(const Duration(seconds: 1));
    final row = find.textContaining('tap to pair');
    await tester.ensureVisible(row);
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(row);
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Settings'), findsNothing);
    expect(find.text('open'), findsOneWidget);
  });
}
