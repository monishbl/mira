// The Pebble style: the same screens and widgets as the Widget style, drawn
// as flat pebbles on pure black (today's Pebble Home, everywhere).
//
//   Shapes   square widgets are circles, long ones pills, big ones very
//            round squares. Settings → Pebble picks another shape for all
//            (or one widget, from its long-press menu): cookie, clover,
//            flower, soft square.
//   Colour   black, greys and white; one accent from what's showing (art,
//            weather, Claude needs you). Strictly flat: no glows or blur.
//   Motion   springy: a press squashes the pebble and morphs it a little
//            squarer, and it bounces back.

import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';

import 'theme.dart';

/// The global shape style (Settings → Pebble).
const pebbleStyles = {
  'auto': 'Pills & circles',
  'mix': 'Expressive mix',
  'soft': 'Rounded squares',
};

/// Expressive mix: some round widgets become playful shapes (always the same
/// one for a widget).
String mixShape(String tileId) => const ['circle', 'cookie', 'circle', 'clover', 'flower', 'circle'][tileId.hashCode.abs() % 6];

/// Shapes one widget can pick (long-press menu; 'auto' = the global style).
const pebbleShapes = {
  'auto': 'Auto',
  'circle': 'Circle',
  'pill': 'Pill',
  'soft': 'Soft square',
  'cookie': 'Cookie',
  'clover': 'Clover',
  'flower': 'Flower',
};

/// Pebble looks a widget can pick (long-press menu), by kind:
/// (id, name, icon). The first is what it shows by default for its shape.
List<(String, String, IconData)> pebbleLooks(String kind) => switch (kind) {
  'Clock' => const [('numerals', 'Numerals', Icons.schedule_rounded), ('analog', 'Analog', Icons.access_time_filled_rounded)],
  'NowPlaying' => const [
    ('art', 'Art', Icons.image_rounded),
    ('round', 'Round art', Icons.album_rounded),
    ('card', 'Media card', Icons.featured_play_list_rounded),
  ],
  _ => const [],
};

/// A clock's or music widget's look in Pebble: its pick, else the one that
/// suits its shape.
String pebbleLookOf(String kind, String? pick, String shape, Size size) {
  final ids = pebbleLooks(kind).map((e) => e.$1);
  if (pick != null && ids.contains(pick)) return pick;
  final round = shape != 'pill' && shape != 'soft';
  return switch (kind) {
    'Clock' => round && size.shortestSide < 260 ? 'analog' : 'numerals',
    'NowPlaying' => shape == 'soft' ? 'card' : (shape == 'pill' && size.width > size.height * 1.3 ? 'round' : 'art'),
    _ => '',
  };
}

/// Pebble tokens (flat, mono).
abstract final class P {
  static const canvas = Color(0xFF000000);
  static const surface = Color(0xFF1E1E20);
  static const surfaceHi = Color(0xFF2A2A2D);
  static const on = Color(0xFFF4EDE6); // pale warm white: on / primary
  static const ink = Color(0xFFFFFFFF);
  static const ink2 = Color(0xB3FFFFFF);
  static const ink3 = Color(0x73FFFFFF);
  static const accent = Color(0xFFFF9F0A);

  /// The warm weather pebble by day (dark ink on it) and its night slate.
  static const warm = Color(0xFFD3A274);
  static const warmInk = Color(0xFF2E1F12);
  static const night = Color(0xFF34404F);

  /// A dark, calm version of a content colour, as a flat pebble fill
  /// (white text must still read on it).
  static Color tint(Color c) {
    var h = HSLColor.fromColor(c);
    // Dark yellows read as olive: lean them amber.
    if (h.hue > 38 && h.hue < 78) h = h.withHue(34);
    return h.withSaturation((h.saturation * 0.8).clamp(0.0, 0.6)).withLightness(h.lightness.clamp(0.2, 0.3)).toColor();
  }
}

/// Square enough to be a round shape (else it's a pill).
bool _squarish(Size s, [double k = 1.22]) => s.longestSide <= s.shortestSide * k;

/// The grid's square module (px), set by the grid as it lays out; shapes
/// with a short side of 3+ modules are rounded squares.
double pebbleUnit = 0;

/// The shape [key] resolves to for a widget of [size].
String resolveShape(String key, Size size) {
  final sq = _squarish(size);
  final playful = _squarish(size, 1.4);
  return switch (key) {
    'pill' => 'pill',
    'circle' => sq ? 'circle' : 'pill',
    'soft' => 'soft',
    'cookie' || 'clover' || 'flower' => playful ? key : 'pill',
    // auto
    // Big widgets (lists, the big player) are very round squares: a circle
    // or pill that big would cut off too much of what's inside.
    _ => size.shortestSide > (pebbleUnit > 0 ? pebbleUnit * 2.6 : 230) ? 'soft' : (sq ? 'circle' : 'pill'),
  };
}

/// How far content must stay in from the edges of [shape] so nothing is cut
/// (a circle keeps its corners empty).
EdgeInsets pebbleInset(String shape, Size s) {
  final d = s.shortestSide;
  return switch (shape) {
    'circle' => EdgeInsets.all(d * 0.15),
    'cookie' || 'flower' => EdgeInsets.all(d * 0.14),
    'clover' => EdgeInsets.all(d * 0.17),
    'pill' => _squarish(s, 1.6)
        ? EdgeInsets.all(d * 0.1)
        : (s.width > s.height ? EdgeInsets.symmetric(horizontal: d * 0.16) : EdgeInsets.symmetric(vertical: d * 0.16)),
    'soft' => EdgeInsets.all(d * 0.05),
    _ => EdgeInsets.zero,
  };
}

/// A pebble outline: circle, pill, soft square or a playful scalloped one.
/// [press] (0..1) morphs it a little squarer (Android 16 quick settings).
class PebbleBorder extends OutlinedBorder {
  const PebbleBorder({this.shape = 'auto', this.roundness = 1, this.press = 0, this.open = 0, super.side});

  final String shape;
  final double roundness, press;

  /// 0 at rest … 1 fully open: the pebble flattens into the full-screen
  /// rectangle as a view grows out of it.
  final double open;

  /// The radius factor (of half the short side): circles and pills stay
  /// fully round (only a press squares them a little); roundness sets the
  /// corners of rounded squares.
  double get _k => (1 - 0.38 * press.clamp(0.0, 1.0)) * (1 - open.clamp(0.0, 1.0));
  double get _soft => 0.3 + 0.4 * roundness.clamp(0.0, 1.0);

  @override
  EdgeInsetsGeometry get dimensions => EdgeInsets.all(side.strokeInset);

  Path _path(Rect r) {
    final s = r.size;
    final key = resolveShape(shape, s);
    final half = s.shortestSide / 2;
    switch (key) {
      case 'circle':
      case 'pill':
        return Path()..addRRect(RRect.fromRectAndRadius(r, Radius.circular(half * _k)));
      case 'soft':
        return Path()..addRRect(RRect.fromRectAndRadius(r, Radius.circular(half * _soft * _k)));
      default:
        // Polar scallops: n lobes of depth a, eased by press/roundness.
        final (n, a) = switch (key) {
          'cookie' => (9, 0.055),
          'clover' => (4, 0.16),
          _ => (8, 0.1), // flower
        };
        final o = open.clamp(0.0, 1.0);
        final depth = a * (1 - 0.7 * press) * (0.6 + 0.4 * roundness) * (1 - o);
        final p = Path();
        const steps = 180;
        final c = r.center;
        final rx = r.width / 2 / (1 + depth), ry = r.height / 2 / (1 + depth);
        for (var i = 0; i <= steps; i++) {
          final t = i / steps * 2 * math.pi;
          // A rounded bump (|cos|^0.8 keeps the valleys soft, not pinched).
          final w = math.cos(n * t);
          final m = 1 + depth * (w.sign * math.pow(w.abs(), 0.8));
          var pt = Offset(c.dx + rx * m * math.cos(t), c.dy + ry * m * math.sin(t));
          if (o > 0) {
            // Opening: each point slides out to the rectangle's edge.
            final ct = math.cos(t), st = math.sin(t);
            final k = 1 / math.max(ct.abs() / (r.width / 2), st.abs() / (r.height / 2));
            pt = Offset.lerp(pt, Offset(c.dx + ct * k, c.dy + st * k), o)!;
          }
          i == 0 ? p.moveTo(pt.dx, pt.dy) : p.lineTo(pt.dx, pt.dy);
        }
        return p..close();
    }
  }

  @override
  Path getOuterPath(Rect rect, {TextDirection? textDirection}) => _path(rect);

  @override
  Path getInnerPath(Rect rect, {TextDirection? textDirection}) => _path(rect.deflate(side.strokeInset));

  @override
  void paint(Canvas canvas, Rect rect, {TextDirection? textDirection}) {
    if (side.style == BorderStyle.none || side.width == 0) return;
    canvas.drawPath(_path(rect.deflate(side.width / 2)), side.toPaint());
  }

  @override
  ShapeBorder scale(double t) => PebbleBorder(shape: shape, roundness: roundness, press: press, open: open, side: side.scale(t));

  @override
  PebbleBorder copyWith({BorderSide? side, String? shape, double? roundness, double? press, double? open}) => PebbleBorder(
    shape: shape ?? this.shape,
    roundness: roundness ?? this.roundness,
    press: press ?? this.press,
    open: open ?? this.open,
    side: side ?? this.side,
  );

  @override
  ShapeBorder? lerpFrom(ShapeBorder? a, double t) =>
      a is PebbleBorder && a.shape == shape
      ? copyWith(roundness: lerpDouble(a.roundness, roundness, t), press: lerpDouble(a.press, press, t), open: lerpDouble(a.open, open, t))
      : super.lerpFrom(a, t);

  @override
  bool operator ==(Object other) =>
      other is PebbleBorder && other.shape == shape && other.roundness == roundness && other.press == press && other.open == open && other.side == side;

  @override
  int get hashCode => Object.hash(shape, roundness, press, open, side);
}

/// Which shape the widgets below draw as (a widget's own pick, or the
/// global one), and how pressed they are.
class PebbleScope extends InheritedWidget {
  const PebbleScope({super.key, required this.shape, this.press, this.tileId, required super.child});
  final String? shape;
  final ValueListenable<double>? press;

  /// The widget on the grid this is (its own look choices are kept by id).
  final String? tileId;

  static PebbleScope? _of(BuildContext c) => c.dependOnInheritedWidgetOfExactType<PebbleScope>();

  /// The shape key in effect here ('auto' unless something picked one).
  static String shapeOf(BuildContext c) => _of(c)?.shape ?? look.pebbleShape;
  static ValueListenable<double>? pressOf(BuildContext c) => _of(c)?.press;
  static String? tileOf(BuildContext c) => _of(c)?.tileId;

  @override
  bool updateShouldNotify(PebbleScope old) => old.shape != shape || old.press != press || old.tileId != tileId;
}

/// The pebble outline for a widget here.
PebbleBorder pebbleBorderOf(BuildContext c, {double press = 0, double open = 0, BorderSide side = BorderSide.none}) =>
    PebbleBorder(shape: PebbleScope.shapeOf(c), roundness: look.roundness, press: press, open: open, side: side);

/// Clips [child] to the pebble shape (with press morph), at its laid-out size.
class PebbleClip extends StatelessWidget {
  const PebbleClip({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final press = PebbleScope.pressOf(context);
    Widget clip(double p) => ClipPath(clipper: ShapeBorderClipper(shape: pebbleBorderOf(context, press: p)), child: child);
    if (press == null) return clip(0);
    return ValueListenableBuilder<double>(valueListenable: press, builder: (_, p, _) => clip(p));
  }
}

/// A widget on a Pebble screen: its shape, and the springy press (squash,
/// morph a little squarer, bounce back). Never takes the touch itself.
class PebbleTile extends StatefulWidget {
  const PebbleTile({super.key, required this.shape, this.tileId, required this.child});
  final String? shape, tileId;
  final Widget child;

  @override
  State<PebbleTile> createState() => _PebbleTileState();
}

class _PebbleTileState extends State<PebbleTile> with SingleTickerProviderStateMixin {
  late final AnimationController _c = AnimationController.unbounded(vsync: this);
  final _press = ValueNotifier<double>(0);

  static const _spring = SpringDescription(mass: 1, stiffness: 420, damping: 18); // bouncy

  @override
  void initState() {
    super.initState();
    _c.addListener(() => _press.value = _c.value.clamp(-0.4, 1.2));
  }

  void _to(double v) {
    if (!look.morphPress) return;
    _c.animateWith(SpringSimulation(_spring, _c.value, v, _c.velocity));
  }

  @override
  void dispose() {
    _c.dispose();
    _press.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    // Already inside this widget's own pebble (an opener wraps the tile).
    final outer = PebbleScope.tileOf(context);
    if (outer != null && outer == widget.tileId) return widget.child;
    return _pebble();
  }

  Widget _pebble() => Listener(
    behavior: HitTestBehavior.translucent,
    onPointerDown: (_) => _to(1),
    onPointerUp: (_) => _to(0),
    onPointerCancel: (_) => _to(0),
    child: PebbleScope(
      shape: widget.shape,
      press: _press,
      tileId: widget.tileId,
      child: AnimatedBuilder(
        animation: _c,
        builder: (_, child) => Transform.scale(scale: 1 - 0.07 * _c.value.clamp(-0.4, 1.2), child: child),
        child: widget.child,
      ),
    ),
  );
}

/// Pebble screensaver / decoration art: a soft monochrome 3D-looking blob
/// (lit from the top left, a warm rim of [accent]). [t] turns it slowly.
class BlobArt extends StatelessWidget {
  const BlobArt({super.key, this.t = 0, this.accent = P.accent, this.shape = 'cookie'});
  final double t;
  final Color accent;
  final String shape;

  @override
  Widget build(BuildContext context) => CustomPaint(painter: _Blob(t, accent, shape), child: const SizedBox.expand());
}

class _Blob extends CustomPainter {
  _Blob(this.t, this.accent, this.shape);
  final double t;
  final Color accent;
  final String shape;

  @override
  void paint(Canvas canvas, Size size) {
    final d = size.shortestSide;
    final r = Rect.fromCenter(center: size.center(Offset.zero), width: d, height: d);
    canvas.save();
    canvas.translate(r.center.dx, r.center.dy);
    canvas.rotate(t * 0.15);
    canvas.translate(-r.center.dx, -r.center.dy);
    final path = PebbleBorder(shape: shape).getOuterPath(r);
    // Body: grey sphere shading (flat pebble look, but round).
    canvas.drawPath(
      path,
      Paint()
        ..shader = RadialGradient(
          center: const Alignment(-0.35, -0.4),
          radius: 0.95,
          colors: const [Color(0xFF6A6A70), Color(0xFF2A2A2E), Color(0xFF101012)],
          stops: const [0, 0.55, 1],
        ).createShader(r),
    );
    // Warm rim light from the bottom right.
    canvas.drawPath(
      path,
      Paint()
        ..shader = RadialGradient(
          center: const Alignment(0.7, 0.8),
          radius: 0.8,
          colors: [accent.withValues(alpha: 0.55), accent.withValues(alpha: 0)],
        ).createShader(r),
    );
    canvas.restore();
  }

  @override
  bool shouldRepaint(_Blob o) => o.t != t || o.accent != accent || o.shape != shape;
}
