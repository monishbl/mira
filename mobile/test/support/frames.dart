// Frame capture for the motion tests: grabs what's on screen as pixels,
// compares two frames, and (optionally) writes PNGs for a person to look at.
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// One frame: its RGBA pixels and size.
class Frame {
  Frame(this.rgba, this.width, this.height, this.image);
  final Uint8List rgba;
  final int width, height;
  final ui.Image image;

  /// Mean absolute difference per channel (0..255) against [o].
  double diff(Frame o) {
    assert(o.width == width && o.height == height);
    var sum = 0;
    final a = rgba, b = o.rgba;
    for (var i = 0; i < a.length; i += 4) {
      sum += (a[i] - b[i]).abs() + (a[i + 1] - b[i + 1]).abs() + (a[i + 2] - b[i + 2]).abs();
    }
    return sum / (a.length / 4 * 3);
  }

  /// Share of pixels that changed by more than [tol] in any channel.
  double changed(Frame o, {int tol = 24}) {
    final a = rgba, b = o.rgba;
    var n = 0;
    for (var i = 0; i < a.length; i += 4) {
      if ((a[i] - b[i]).abs() > tol || (a[i + 1] - b[i + 1]).abs() > tol || (a[i + 2] - b[i + 2]).abs() > tol) n++;
    }
    return n / (a.length / 4);
  }

  Future<void> savePng(String path) async {
    final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
    File(path)
      ..createSync(recursive: true)
      ..writeAsBytesSync(bytes!.buffer.asUint8List());
  }
}

/// The whole screen as it is now.
Future<Frame> grab(WidgetTester tester) async {
  final el = find.byType(MaterialApp).evaluate().first;
  return (await tester.runAsync(() async {
    final img = await captureImage(el);
    final data = await img.toByteData(format: ui.ImageByteFormat.rawRgba);
    return Frame(data!.buffer.asUint8List(), img.width, img.height, img);
  }))!;
}

/// Frames side by side, [cols] across at [scale], each labelled by its
/// index, as one PNG (a contact sheet to look through a whole motion).
Future<void> saveSheet(List<Frame> frames, String path, {int cols = 4, double scale = 0.5}) async {
  if (frames.isEmpty) return;
  final w = frames.first.width * scale, h = frames.first.height * scale;
  final rows = (frames.length / cols).ceil();
  final rec = ui.PictureRecorder();
  final c = Canvas(rec);
  c.drawRect(Rect.fromLTWH(0, 0, w * cols + 4 * (cols + 1), h * rows + 4 * (rows + 1)), Paint()..color = const Color(0xFF404040));
  for (final (i, f) in frames.indexed) {
    final dst = Rect.fromLTWH(4 + (i % cols) * (w + 4), 4 + (i ~/ cols) * (h + 4), w, h);
    c.drawImageRect(f.image, Rect.fromLTWH(0, 0, f.width.toDouble(), f.height.toDouble()), dst, Paint()..filterQuality = FilterQuality.medium);
    final tp = TextPainter(text: TextSpan(text: '$i', style: const TextStyle(color: Color(0xFFFFFF00), fontSize: 14, fontFamily: 'Roboto')), textDirection: TextDirection.ltr)..layout();
    tp.paint(c, dst.topLeft + const Offset(4, 2));
  }
  final img = await rec.endRecording().toImage((w * cols + 4 * (cols + 1)).ceil(), (h * rows + 4 * (rows + 1)).ceil());
  final bytes = await img.toByteData(format: ui.ImageByteFormat.png);
  File(path)
    ..createSync(recursive: true)
    ..writeAsBytesSync(bytes!.buffer.asUint8List());
}

/// Where frames for people go (MIRA_FRAMES=dir), else nowhere.
String? get frameDir => Platform.environment['MIRA_FRAMES'];
