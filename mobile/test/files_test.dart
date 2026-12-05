// File sharing on the phone: the transfer list, the PC's offers (asked
// first or not), what the share sheet hands over, and the Files sheet.
// The native and Rust sides are a fake here.
import 'dart:convert';

import 'package:flutter/cupertino.dart' show CupertinoSwitch;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/files.dart';
import 'package:mira/files_sheet.dart';
import 'package:mira/src/rust/api/client.dart' as link;

class FakeBackend extends FilesBackend {
  final calls = <String>[];
  List<Map> picked = [];
  Object? createError;
  int nextId = 100;

  @override
  Future<List<Map>> pickMedia() async => picked;
  @override
  Future<List<Map>> pickFiles() async => picked;
  @override
  Future<List<Map>> takeShared() async => [];
  @override
  void onShared(void Function(List<Map>) f) {}
  @override
  Future<Map> create(String name, String mime, int size) async {
    calls.add('create $name $mime $size');
    if (createError != null) throw createError!;
    return {'fd': 42, 'uri': 'content://media/external/downloads/7'};
  }

  @override
  Future<void> publish(String uri, String name, String mime, String from) async => calls.add('publish $uri $name $from');
  @override
  Future<void> discard(String uri) async => calls.add('discard $uri');
  @override
  Future<bool> open(String uri, String mime) async {
    calls.add('open $uri');
    return true;
  }

  @override
  Future<bool> share(String uri, String mime) async {
    calls.add('share $uri');
    return true;
  }

  @override
  int send(int fd, String name, int size, String mime, String path, String? cleanup) {
    calls.add('send $fd $name $size $mime');
    return nextId++;
  }

  @override
  int sendText(String text) {
    calls.add('text $text');
    return nextId++;
  }

  @override
  void accept(int id, int fd, String path) => calls.add('accept $id $fd $path');
  @override
  void decline(int id, String reason) => calls.add('decline $id $reason');
  @override
  void cancel(int id) => calls.add('cancel $id');
  @override
  void clear() => calls.add('clear');
  @override
  String snapshot() => '';
}

String snap({bool ready = true, List<Map<String, dynamic>> transfers = const []}) =>
    jsonEncode({'ready': ready, 'peer_max': 4 << 30, 'transfers': transfers});

Map<String, dynamic> xfer(int id, String name, String status, {bool outgoing = true, int size = 10 << 20, int done = 0, String note = '', String mime = 'image/jpeg', String path = '', int rate = 0}) => {
  'id': id,
  'outgoing': outgoing,
  'name': name,
  'size': size,
  'mime': mime,
  'done': done,
  'status': status,
  'note': note,
  'path': path,
  'at': 1,
  'rate': rate,
};

Widget host(Widget child) => MaterialApp(home: Scaffold(body: SizedBox(width: 520, height: 900, child: child)));

void main() {
  group('the list', () {
    test('parses the Rust snapshot and says what is going on', () {
      final f = FileShare(backend: FakeBackend());
      f.apply(snap(transfers: [
        xfer(1, 'IMG_1.jpg', 'active', done: 4 << 20, rate: 2 << 20),
        xfer(2, 'clip.mp4', 'queued', mime: 'video/mp4'),
        xfer(3, 'doc.pdf', 'done', outgoing: false, path: 'content://x/3', mime: 'application/pdf'),
        xfer(4, 'big.iso', 'failed', note: 'Too big for desk: the limit there is 4 GB'),
      ]));
      expect(f.ready, isTrue);
      expect(f.transfers.map((t) => t.id), [1, 2, 3, 4]);
      expect(statusLine(f.transfers[0], 'desk'), '40% of 10.0 MB · 2.0 MB/s');
      expect(statusLine(f.transfers[1], 'desk'), 'Queued · 10.0 MB');
      expect(statusLine(f.transfers[2], 'desk'), 'Saved · 10.0 MB');
      expect(statusLine(f.transfers[3], 'desk'), contains('Too big'));
      expect(humanSize(4 << 30), '4 GB');
    });

    test('sends what the pickers and the share sheet hand over', () async {
      final b = FakeBackend()
        ..picked = [
          {'fd': 7, 'name': 'a.jpg', 'size': 1234, 'mime': 'image/jpeg', 'path': 'content://a'},
          {'fd': -1, 'name': 'broken'},
          {'text': 'https://example.com'},
        ];
      final f = FileShare(backend: b);
      expect(await f.pickMedia(), 2);
      expect(b.calls, ['send 7 a.jpg 1234 image/jpeg', 'text https://example.com']);
    });
  });

  group('files from the PC', () {
    test('arrive without asking by default: a MediaStore item, published once verified', () async {
      final b = FakeBackend();
      final f = FileShare(backend: b)..pcName = 'desk';
      final toasts = <String>[];
      f.toast = toasts.add;
      expect(f.onEvent(const link.LinkEvent.fileOffer(id: 9, name: 'photo.jpg', size: 2048, mime: 'image/jpeg')), isTrue);
      await Future<void>.delayed(Duration.zero);
      expect(b.calls, ['create photo.jpg image/jpeg 2048', 'accept 9 42 content://media/external/downloads/7']);
      f.onEvent(const link.LinkEvent.fileReceived(id: 9, name: 'photo.jpg', mime: 'image/jpeg', size: 2048, path: 'content://media/external/downloads/7'));
      expect(b.calls.last, 'publish content://media/external/downloads/7 photo.jpg desk');
      expect(toasts.last, 'Photo from desk: photo.jpg');
      f.onEvent(const link.LinkEvent.fileDiscard(id: 10, path: 'content://media/x/10'));
      expect(b.calls.last, 'discard content://media/x/10');
    });

    test('no room on the phone: declined with the reason', () async {
      final b = FakeBackend()..createError = PlatformException(code: 'files', message: 'Not enough space on the phone (12 MB free)');
      final f = FileShare(backend: b);
      f.onEvent(const link.LinkEvent.fileOffer(id: 5, name: 'x.mkv', size: 1 << 30, mime: 'video/x-matroska'));
      await Future<void>.delayed(Duration.zero);
      expect(b.calls.last, 'decline 5 Not enough space on the phone (12 MB free)');
    });

    testWidgets('asking first: the sheet offers Accept / Decline', (tester) async {
      final b = FakeBackend();
      final f = FileShare(backend: b)..askFirst = true;
      var opened = 0;
      f.wantSheet = () => opened++;
      f.onEvent(const link.LinkEvent.fileOffer(id: 1, name: 'report.pdf', size: 3 << 20, mime: 'application/pdf'));
      f.onEvent(const link.LinkEvent.fileOffer(id: 2, name: 'spam.exe', size: 10, mime: 'application/octet-stream'));
      f.apply(snap(transfers: [xfer(1, 'report.pdf', 'asking', outgoing: false), xfer(2, 'spam.exe', 'asking', outgoing: false)]));
      expect(opened, 2);
      expect(b.calls, isEmpty, reason: 'nothing accepted on its own');
      await tester.pumpWidget(host(FilesSheet(files: f, pc: 'desk')));
      expect(find.text('desk wants to send'.toUpperCase()), findsOneWidget);
      expect(find.text('report.pdf'), findsOneWidget);
      await tester.tap(find.text('Decline').last);
      await tester.pump();
      expect(b.calls, ['decline 2 Declined on the phone']);
      await tester.tap(find.text('Accept'));
      await tester.pumpAndSettle();
      expect(b.calls.skip(1), ['create report.pdf application/pdf 3145728', 'accept 1 42 content://media/external/downloads/7']);
      expect(find.text('Accept'), findsNothing);
    });
  });

  group('the Files sheet', () {
    testWidgets('offline: things wait for the PC; progress, cancel, share', (tester) async {
      final b = FakeBackend();
      final f = FileShare(backend: b);
      f.apply(snap(ready: false, transfers: [
        xfer(1, 'IMG_2.jpg', 'waiting', note: 'Waiting for desk'),
        xfer(2, 'notes.txt', 'done', outgoing: false, mime: 'text/plain', path: 'content://media/external/downloads/3'),
      ]));
      await tester.pumpWidget(host(FilesSheet(files: f, pc: 'desk')));
      expect(find.text('Not connected: files wait for desk'), findsOneWidget);
      expect(find.textContaining('goes as soon as desk is back'), findsOneWidget);
      expect(find.text('Waiting for desk'), findsOneWidget);
      await tester.tap(find.descendant(of: find.byType(TransferRow), matching: find.byIcon(Icons.close_rounded)));
      expect(b.calls, ['cancel 1']);
      await tester.tap(find.descendant(of: find.byType(TransferRow), matching: find.byIcon(Icons.ios_share_rounded)));
      await tester.pump();
      expect(b.calls.last, 'share content://media/external/downloads/3');
      await tester.tap(find.text('notes.txt'));
      await tester.pump();
      expect(b.calls.last, 'open content://media/external/downloads/3');

      // Connected, sending: a progress bar.
      f.apply(snap(transfers: [xfer(1, 'IMG_2.jpg', 'active', done: 5 << 20)]));
      await tester.pump();
      expect(find.text('Connected to desk'), findsOneWidget);
      expect(find.text('50% of 10.0 MB'), findsOneWidget);
      expect(find.byType(LinearProgressIndicator), findsOneWidget);
    });

    testWidgets('send buttons and the ask switch', (tester) async {
      final b = FakeBackend()..picked = [{'fd': 3, 'name': 'v.mp4', 'size': 99, 'mime': 'video/mp4', 'path': 'content://v'}];
      final f = FileShare(backend: b);
      f.apply(snap());
      await tester.pumpWidget(host(FilesSheet(files: f, pc: 'desk')));
      await tester.tap(find.text('Photos & videos'));
      await tester.pump();
      expect(b.calls, ['send 3 v.mp4 99 video/mp4']);
      expect(f.askFirst, isFalse);
      await tester.tap(find.byType(CupertinoSwitch));
      await tester.pump();
      expect(f.askFirst, isTrue);
      expect(find.text('You answer each file here'), findsOneWidget);
    });
  });
}
