import 'package:flutter/services.dart';

/// Touch feedback for every interaction: a vibration and/or a soft click,
/// each with its own strength (Settings → Screen & power → Feedback).
abstract final class Fb {
  /// 0 = off … 1 = strongest.
  static double haptic = 0.6, sound = 0;

  static const _ch = MethodChannel('mira/feedback');

  /// Small: selection changes, screen swipes, slider detents.
  static void tick() => _play('tick');

  /// A tap on a control or widget, opening something.
  static void click() => _play('click');

  /// Firm: limits (a slider's ends), refusals, removing things.
  static void bump() => _play('bump');

  /// Something wants you (an AI agent's question): a soft chime and a
  /// nudge, even with tap sounds off ([sound] = the pop-up's own switch).
  static void chime({required bool sound}) => _ch
      .invokeMethod('play', {'kind': 'chime', 'haptic': haptic > 0 ? 0.7 : 0.0, 'sound': sound ? 0.45 : 0.0})
      .catchError((_) => null);

  /// A timer ran out: the chime and a firm nudge, whatever the tap
  /// feedback is set to.
  static void alarm() => _ch.invokeMethod('play', {'kind': 'alarm', 'haptic': 1.0, 'sound': 1.0}).catchError((_) => null);

  static void _play(String kind) {
    if (haptic <= 0 && sound <= 0) return;
    _ch.invokeMethod('play', {'kind': kind, 'haptic': haptic, 'sound': sound}).catchError((_) => null);
  }

  static int? _step;

  /// A slider moved to [v] (0..1): a tick every 5 %, a bump at 0 and 100 %.
  static void slide(double v) {
    final step = (v.clamp(0.0, 1.0) * 20).round();
    if (step == _step) return;
    _step = step;
    step == 0 || step == 20 ? bump() : tick();
  }

  /// The feedback settings sliders: the normal tap feel at each step, so
  /// you feel the strength you're choosing (no end-of-range bump).
  static void preview(double v) {
    final step = (v.clamp(0.0, 1.0) * 20).round();
    if (step == _step) return;
    _step = step;
    click();
  }

  /// A slider was let go (the next drag starts fresh).
  static void slideEnd() => _step = null;
}
