// One element between two layouts. A look that opens full screen (the
// sky, the vinyl) draws itself at every step between its Home layout and
// its full layout: what both layouts share (the temperature, the sky, the
// record) is one thing moving and growing, never two pictures
// cross-fading; what only one of them has fades in or out where it sits.

import 'dart:ui' show lerpDouble;

import 'package:flutter/widgets.dart';

import 'away.dart' show AwayTile;

/// Set by the open view around a look that draws its own zoom: [t] runs
/// from 0 (laid out as on Home, at [from]) to 1 (the full view, at [to]).
/// The box it is given at [t] is (very nearly) the lerp of the two.
class ZoomMorph extends InheritedWidget {
  const ZoomMorph({super.key, required this.t, required this.from, required this.to, required super.child});
  final double t;
  final Size from, to;

  static ZoomMorph? of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<ZoomMorph>();

  @override
  bool updateShouldNotify(ZoomMorph old) => old.t != t || old.from != from || old.to != to;
}

/// A card growing open (or closing) is laid out at every size on the way,
/// but takes its layout *steps* (one column or two, a row shown or not, a
/// short or a tall face) as if it were [lock] large, not [actual]: they
/// never flip mid-way (the open view hands over between the two locked
/// layouts in place). Widgets ask through [laidFor].
class LayoutLock extends InheritedWidget {
  const LayoutLock({super.key, required this.lock, required this.actual, required super.child});
  final Size lock, actual;

  @override
  bool updateShouldNotify(LayoutLock old) => old.lock != lock || old.actual != actual;
}

/// The size to take layout steps by, for a box with constraints [c]: its
/// own, or under a [LayoutLock], scaled as the lock says (a part of the
/// card keeps its share of the locked size).
Size laidFor(BuildContext context, BoxConstraints c) {
  final l = context.dependOnInheritedWidgetOfExactType<LayoutLock>();
  final s = c.biggest;
  if (l == null || l.actual.isEmpty) return s;
  return Size(
    s.width.isFinite ? s.width * l.lock.width / l.actual.width : s.width,
    s.height.isFinite ? s.height * l.lock.height / l.actual.height : s.height,
  );
}

/// A look that draws its own zoom (see [ZoomMorph]).
abstract interface class SelfZooming {}

/// Whether [w] (under the tile's own wrappers) draws its own zoom.
bool selfZooms(Widget? w) {
  for (var i = 0; i < 6 && w != null; i++) {
    if (w is SelfZooming) return true;
    w = switch (w) {
      MetaData m => m.child,
      AwayTile a => a.child,
      KeyedSubtree k => k.child,
      RepaintBoundary r => r.child,
      _ => null,
    };
  }
  return false;
}

/// Hermite ease of [x] from [a] to [b] (0 before, 1 after).
double smoothStep(double a, double b, double x) {
  final t = ((x - a) / (b - a)).clamp(0.0, 1.0);
  return t * t * (3 - 2 * t);
}

/// The two layouts of a morph and where it is between them.
class Between<L> {
  Between(this.a, this.b, this.t);

  /// At rest (no morph): one layout.
  Between.rest(L l) : a = l, b = l, t = 0;
  final L a, b;
  final double t;

  double d(double Function(L) f) => lerpDouble(f(a), f(b), t)!;
  Offset o(Offset Function(L) f) => Offset.lerp(f(a), f(b), t)!;
  Rect r(Rect Function(L) f) => Rect.lerp(f(a), f(b), t)!;
  Alignment al(Alignment Function(L) f) => Alignment.lerp(f(a), f(b), t)!;

  /// How much of something only some layouts have shows: it leaves in the
  /// first part of the way and arrives in the last (never both half-there
  /// with its stand-in).
  double shown(bool Function(L) has) {
    final inA = has(a), inB = has(b);
    if (inA == inB) return inA ? 1 : 0;
    return inB ? smoothStep(0.55, 0.95, t) : 1 - smoothStep(0.05, 0.45, t);
  }
}

// ---- shared parts of a card's two layouts ----------------------------------------------------

/// While a card hands over from Home's layout to the open one's (see
/// [LayoutLock]), a part both show but in different places (a short stat's
/// number sits at the right, a tall one's at the foot) would be on screen
/// twice. Marked as a [SharedSlot], both copies hide and [FlightPainter]
/// draws it once, gliding from where Home's layout has it to where the
/// open one has it (measured after layout, every frame).
class Flight {
  final _slots = <String, Map<bool, _SharedSlotState>>{};
}

/// Which of the card's two layouts this is (open or Home's), and whether
/// the hand-over is on (the slots hide; the painter draws them).
class FlightScope extends InheritedWidget {
  const FlightScope({super.key, required this.flight, required this.open, required this.flying, required super.child});
  final Flight flight;
  final bool open, flying;

  @override
  bool updateShouldNotify(FlightScope old) => old.flight != flight || old.open != open || old.flying != flying;
}

/// A text both of a card's layouts show (its [span], as drawn here).
class SharedSlot extends StatefulWidget {
  const SharedSlot({super.key, required this.tag, required this.span, required this.child});
  final String tag;
  final InlineSpan span;
  final Widget child;

  @override
  State<SharedSlot> createState() => _SharedSlotState();
}

class _SharedSlotState extends State<SharedSlot> {
  FlightScope? _scope;
  TextScaler _scaler = TextScaler.noScaling;

  void _leave() {
    final s = _scope;
    if (s == null) return;
    final m = s.flight._slots[widget.tag];
    if (m != null && m[s.open] == this) m.remove(s.open);
  }

  @override
  void dispose() {
    _leave();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final scope = context.dependOnInheritedWidgetOfExactType<FlightScope>();
    if (!identical(scope, _scope)) {
      _leave();
      _scope = scope;
    }
    _scaler = MediaQuery.textScalerOf(context);
    if (scope != null) (scope.flight._slots[widget.tag] ??= {})[scope.open] = this;
    return Opacity(opacity: scope?.flying ?? false ? 0 : 1, child: widget.child);
  }
}

/// Draws each [SharedSlot] both layouts have, once, between its two
/// places ([t] 0: Home's, 1: the open one's). Painted in the box of [host].
class FlightPainter extends CustomPainter {
  FlightPainter(this.flight, this.t, this.host);
  final Flight flight;
  final double t;
  final GlobalKey host;

  static Rect? _rect(_SharedSlotState s, RenderBox host) {
    final box = s.mounted ? s.context.findRenderObject() : null;
    if (box is! RenderBox || !box.attached || !box.hasSize) return null;
    return MatrixUtils.transformRect(box.getTransformTo(host), Offset.zero & box.size);
  }

  @override
  void paint(Canvas canvas, Size size) {
    final h = host.currentContext?.findRenderObject();
    if (h is! RenderBox || !h.attached) return;
    for (final m in flight._slots.values) {
      final a = m[false], b = m[true];
      if (a == null || b == null) continue;
      final ra = _rect(a, h), rb = _rect(b, h);
      if (ra == null || rb == null) continue;
      final r = Rect.lerp(ra, rb, t)!;
      final from = t < 0.5 ? a : b;
      final tp = TextPainter(text: from.widget.span, textDirection: TextDirection.ltr, textScaler: from._scaler)..layout();
      if (tp.height <= 0) continue;
      final k = r.height / tp.height;
      canvas.save();
      canvas.translate(r.left, r.top);
      canvas.scale(k);
      tp.paint(canvas, Offset.zero);
      canvas.restore();
      tp.dispose();
    }
  }

  @override
  bool shouldRepaint(FlightPainter old) => true;
}
