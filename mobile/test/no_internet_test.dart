// The phone never goes online: covers come from the PC (asked for with
// WantArt when missing), never from the web, and no code here can open an
// internet connection of its own.
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/painting.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';

void main() {
  test('cover() never makes a NetworkImage: placeholder, then the PC\'s bytes', () {
    final sent = <String>[];
    final s = DeckState()..pressSink = sent.add;
    const url = 'https://i.scdn.co/image/abc';
    // Not here yet: nothing to draw (the caller shows a placeholder), and
    // the PC is asked for it, once.
    expect(s.cover(url), isNull);
    expect(s.cover(url), isNull);
    expect([for (final m in sent) jsonDecode(m.substring(4))], [
      {'WantArt': {'key': url}},
    ]);
    // The PC sent it: memory only.
    s.art.put(url, Uint8List.fromList(List.filled(16, 1)));
    final img = s.cover(url);
    expect(img, isNotNull);
    expect(img, isNot(isA<NetworkImage>()));
    expect(img, isA<ResizeImage>());
    expect((img as ResizeImage).imageProvider, isA<MemoryImage>());
  });

  test('no web access anywhere in the app code', () {
    final banned = RegExp(r'NetworkImage|Image\.network|HttpClient|package:http/|WebSocket\.connect|Socket\.connect|launchUrl|url_launcher|google_fonts|InternetAddress\.lookup');
    final hits = <String>[];
    for (final f in Directory('lib').listSync(recursive: true).whereType<File>()) {
      if (!f.path.endsWith('.dart') || f.path.contains('/src/rust/')) continue;
      final lines = f.readAsLinesSync();
      for (var i = 0; i < lines.length; i++) {
        if (banned.hasMatch(lines[i])) hits.add('${f.path}:${i + 1}: ${lines[i].trim()}');
      }
    }
    expect(hits, isEmpty);
  });
}
