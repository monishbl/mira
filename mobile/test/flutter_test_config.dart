import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

/// Screenshots may differ in a few pixels: other processors round an edge's
/// colour differently. More than 1 in 100 000 (some 25 of a phone's screen)
/// is a change.
class _Goldens extends LocalFileComparator {
  _Goldens(super.testFile);

  @override
  Future<bool> compare(Uint8List imageBytes, Uri golden) async {
    final r = await GoldenFileComparator.compareLists(imageBytes, await getGoldenBytes(golden));
    if (r.passed || r.diffPercent <= 0.00001) {
      r.dispose();
      return true;
    }
    final error = await generateFailureOutput(r, golden, basedir);
    r.dispose();
    throw FlutterError(error);
  }
}

Future<void> testExecutable(FutureOr<void> Function() testMain) async {
  final c = goldenFileComparator;
  if (c is LocalFileComparator) goldenFileComparator = _Goldens(c.basedir.resolve('any_test.dart'));
  await testMain();
}
