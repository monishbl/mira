// Turned either way round, the deck keeps clear of the camera; the system bars
// coming and going never move it.
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/main.dart';
import 'package:mira/theme.dart';

void main() {
  const size = Size(915, 412);
  EdgeInsets? got;
  Future<void> show(WidgetTester tester, {required bool cameraLeft, double bar = 0}) async {
    final camera = ui.DisplayFeature(
      bounds: cameraLeft ? const Rect.fromLTWH(0, 190, 40, 32) : const Rect.fromLTWH(875, 190, 40, 32),
      type: ui.DisplayFeatureType.cutout,
      state: ui.DisplayFeatureState.unknown,
    );
    final pad = EdgeInsets.fromLTRB(cameraLeft ? 40 : 0, 0, cameraLeft ? 0 : 40, bar);
    await tester.pumpWidget(MediaQuery(
      data: MediaQueryData(size: size, padding: pad, viewPadding: pad, displayFeatures: [camera]),
      child: StableInsets(child: Builder(builder: (c) {
        got = MediaQuery.paddingOf(c);
        return const SizedBox();
      })),
    ));
  }

  testWidgets('both ways round, again and again', (tester) async {
    for (var i = 0; i < 3; i++) {
      await show(tester, cameraLeft: true);
      expect(got, const EdgeInsets.only(left: 40));
      await show(tester, cameraLeft: false);
      expect(got, const EdgeInsets.only(right: 40));
    }
  });

  testWidgets('the bars do not move it; edge to edge uses it all', (tester) async {
    await show(tester, cameraLeft: true);
    await show(tester, cameraLeft: true, bar: 24);
    expect(got, const EdgeInsets.only(left: 40));
    cutoutArea.value = true;
    addTearDown(() => cutoutArea.value = false);
    await tester.pump();
    expect(got, EdgeInsets.zero);
  });
}
