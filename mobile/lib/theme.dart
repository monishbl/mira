// The Widget style (Apple-like): one set of design tokens and the surfaces
// every widget is built from. Calm, true-black canvas; widgets are
// continuous-corner "squircles" whose colour comes from what they show
// (sky for weather, album art for music, a soft edge glow for the rest).
// Colour only carries meaning: white = on, orange = mic muted, red = alert,
// green = good.

import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import 'pebble.dart';

/// Look preferences the whole app reads (kept in sync by DeckState).
class LookPrefs {
  String style = 'widget';
  String motion = 'static';
  String canvas = 'black';
  String glass = 'never';

  /// Colour strength of widget surfaces: 'off' (flat, cheapest), 'subtle',
  /// 'vivid' or 'full'.
  String gradient = 'vivid';

  /// 'uniform' (every widget treated alike) or 'dynamic' (content widgets
  /// like weather and music get richer colour than clocks and lists).
  String gradientMode = 'dynamic';

  /// Widget effects: animated sky, rain, stars, spinning vinyl, visualizer.
  bool effects = true;

  /// The deck of widgets (Home is your first screen). Both styles are this
  /// deck now; Pebble only draws it differently.
  bool get widget => true;

  /// The Pebble skin: flat pebbles on black (see pebble.dart).
  bool get pebble => style == 'pebble';

  /// Pebble: the shape of every widget ('auto', 'circle', 'pill', 'soft',
  /// 'cookie', 'clover', 'flower'), how round (0..1), and the press morph.
  String pebbleShape = 'auto';
  double roundness = 1;
  bool morphPress = true;
  bool get living => motion == 'living';
}

final look = LookPrefs();

/// `clamp` that never throws: if the bounds cross (an empty list, a box
/// smaller than its content…) it gives [lo]. Plain clamp throws there, and a
/// throw during build is a grey screen.
extension SafeClamp<T extends num> on T {
  T within(T lo, T hi) => (hi < lo ? lo : clamp(lo, hi)) as T;
}

/// Settings → Screen → "Use the area by the camera": true lets the deck run
/// edge to edge, past the camera cutout (per style).
final cutoutArea = ValueNotifier<bool>(false);

/// Settings → About → Frame meter.
final fpsMeter = ValueNotifier<bool>(false);

/// Design tokens for the Widget style.
abstract final class W {
  // Canvas and surfaces (dark, from deepest to raised).
  static const canvas = Color(0xFF000000);
  static const surfaceTop = Color(0xFF1B1B1E);
  static const surface = Color(0xFF141416);
  static const surfaceLow = Color(0xFF0E0E10);
  static const control = Color(0xFF232326); // a control that's off
  static const raised = Color(0xFF2C2C30);
  static const hairline = Color(0x17FFFFFF);
  static const sheen = Color(0x0DFFFFFF);
  static const row = Color(0x12FFFFFF); // a list row inside a widget
  static const rowHi = Color(0x24FFFFFF); // the selected / current row

  // Ink.
  static const ink = Color(0xFFFFFFFF);
  static const ink2 = Color(0xB8FFFFFF);
  static const ink3 = Color(0x7AFFFFFF);
  static const ink4 = Color(0x40FFFFFF);

  // Meaning (iOS dark palette).
  static const orange = Color(0xFFFF9F0A);
  static const red = Color(0xFFFF453A);
  static const green = Color(0xFF30D158);
  static const blue = Color(0xFF0A84FF);
  static const teal = Color(0xFF64D2FF);
  static const yellow = Color(0xFFFFD60A);
  static const purple = Color(0xFFBF5AF2);
  static const indigo = Color(0xFF5E5CE6);

  static const sans = 'Inter';
  static const mono = 'JetBrainsMono';

  /// Continuous-corner radius for a widget of [s].
  static double radius(Size s) =>
      look.pebble ? s.shortestSide / 2 * (0.42 + 0.58 * look.roundness) : (s.shortestSide * 0.19).clamp(14.0, 34.0);

  /// Big light numerals (time, temperature, percentages).
  static TextStyle display(double size, {Color color = ink, FontWeight weight = FontWeight.w300}) => TextStyle(
    fontFamily: sans,
    fontSize: size,
    fontWeight: weight,
    color: color,
    height: 1,
    letterSpacing: -size * 0.035,
    fontFeatures: const [FontFeature.tabularFigures()],
  );

  static TextStyle title(double size, {Color color = ink, FontWeight weight = FontWeight.w600}) =>
      TextStyle(fontFamily: sans, fontSize: size, fontWeight: weight, color: color, height: 1.2, letterSpacing: -size * 0.01);

  static TextStyle body(double size, {Color color = ink2, FontWeight weight = FontWeight.w400}) =>
      TextStyle(fontFamily: sans, fontSize: size, fontWeight: weight, color: color, height: 1.3);

  /// Small monospace caps for labels ("TODAY'S SUNSET").
  static TextStyle eyebrow(double size, {Color color = ink3}) =>
      TextStyle(fontFamily: mono, fontSize: size, fontWeight: FontWeight.w500, color: color, letterSpacing: size * 0.12, height: 1.2);

  // Motion.
  static const quick = Duration(milliseconds: 180);
  static const medium = Duration(milliseconds: 320);
  static const ease = Cubic(0.2, 0.8, 0.2, 1); // decelerating, iOS-like
  static const spring = Cubic(0.34, 1.36, 0.64, 1); // a little overshoot
}

/// A widget's dark base fill.
const surfaceFill = LinearGradient(
  begin: Alignment.topCenter,
  end: Alignment.bottomCenter,
  colors: [W.surfaceTop, W.surface, W.surfaceLow],
  stops: [0, 0.45, 1],
);

/// The squircle shape of a widget of size [s].
ShapeBorder widgetShape(Size s, {double? radius}) => look.pebble && radius == null
    ? PebbleBorder(shape: look.pebbleShape, roundness: look.roundness)
    : RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(radius ?? W.radius(s)));

/// Clips [child] to the widget squircle at its laid-out size.
class Squircle extends StatelessWidget {
  const Squircle({super.key, required this.child, this.radius});
  final Widget child;
  final double? radius;

  @override
  Widget build(BuildContext context) => look.pebble && radius == null ? PebbleClip(child: child) : LayoutBuilder(
    builder: (context, c) =>
        ClipRSuperellipse(borderRadius: BorderRadius.circular(radius ?? W.radius(c.biggest)), child: child),
  );
}

/// A widget's surface: a near-black squircle with a faint top sheen and
/// hairline, optionally lit by a soft glow from one edge, or filled with a
/// gradient (sky) or an image (album art).
class Surface extends StatelessWidget {
  const Surface({
    super.key,
    this.child,
    this.glow,
    this.glowAt = const Alignment(0, 1.25),
    this.glowSize = 1.0,
    this.gradient,
    this.image,
    this.padding = EdgeInsets.zero,
    this.radius,
    this.shade = 0,
    this.glowStrength = 1,
    this.bare = false,
    this.edge = 1,
    this.rich = false,
    this.flat,
  });

  /// Pebble: this exact flat fill (else one is derived from the colours).
  final Color? flat;

  /// A content widget (weather, music): with the Dynamic colour mode its
  /// colour is a full mesh, not an edge glow.
  final bool rich;

  final Widget? child;

  /// Colour of the edge glow (null = none).
  final Color? glow;
  final Alignment glowAt;
  final double glowSize;

  /// A full fill instead of the dark base (e.g. the sky).
  final Gradient? gradient;

  /// A full-bleed picture (e.g. album art), under everything else.
  final ImageProvider? image;
  final EdgeInsets padding;
  final double? radius;

  /// 0..1 darkening over the fill (legibility over art).
  final double shade;

  /// How bright the glow is (1 = full).
  final double glowStrength;

  /// No fill at all (something else draws what's behind, e.g. moving art).
  final bool bare;

  /// Opacity of the top sheen and hairline edge (fades out as it grows).
  final double edge;

  /// Gradients off: one flat fill and a hairline, no layers. Pictures (art)
  /// are still clipped; nothing else is.
  Widget _flat(Size size) {
    final r = radius ?? W.radius(size);
    // A picture is the fill (the flat colour used to be painted over the art).
    final fill = bare || image != null
        ? Colors.transparent
        : switch (gradient) {
            LinearGradient g => Color.lerp(g.colors.first, g.colors.last, 0.5)!,
            _ => W.surface,
          };
    final shape = RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(r), side: BorderSide(color: W.hairline.withValues(alpha: W.hairline.a * edge)));
    Widget body = DecoratedBox(decoration: ShapeDecoration(color: fill, shape: shape), child: child == null ? null : Padding(padding: padding, child: child));
    if (image != null) {
      body = ClipRSuperellipse(
        borderRadius: BorderRadius.circular(r),
        child: Stack(
          fit: StackFit.expand,
          children: [
            Image(image: image!, fit: BoxFit.cover, gaplessPlayback: true),
            if (shade > 0) ColoredBox(color: Colors.black.withValues(alpha: shade.clamp(0.0, 1.0))),
            body,
          ],
        ),
      );
    }
    return body;
  }

  /// Pebble: one flat fill in the widget's pebble shape (art still fills
  /// it); content stays inside the round edge. A coloured widget (weather,
  /// music) gets a dark tint of its colour as its accent.
  Widget _pebble(BuildContext context, Size size) {
    final key = PebbleScope.shapeOf(context);
    final shape = resolveShape(key, size);
    // A morph passes the radius it has shrunk to: the pebble opens as much.
    final open = radius == null ? 0.0 : (1 - radius! / math.max(1, W.radius(size))).clamp(0.0, 1.0);
    Color flat(Color c) {
      // Neutral (the dark base, black as it opens): the pebble grey going to
      // that; a colour (sky): a dark flat tint of it.
      if (HSLColor.fromColor(c).saturation < 0.25 || c.computeLuminance() < 0.01) return Color.lerp(P.surface, c, open)!;
      // Opening, colour gives way to Pebble's black.
      return Color.lerp(P.tint(c), P.canvas, open)!;
    }

    final fill = bare || image != null
        ? Colors.transparent
        : this.flat != null
        ? Color.lerp(this.flat, P.canvas, open)!
        : rich && glow != null && glowStrength > 0.001
        ? Color.lerp(P.tint(glow!), flat(switch (gradient) { LinearGradient g => g.colors.last, _ => W.surface }), open)!
        : switch (gradient) {
            LinearGradient g => flat(Color.lerp(g.colors.first, g.colors.last, 0.5)!),
            _ => P.surface,
          };
    final inset = pebbleInset(shape, size);
    Widget body(double press) {
      final border = pebbleBorderOf(context, press: press, open: open);
      // Padded content keeps inside the round edge; full-bleed layers (art,
      // shades) are clipped to it instead.
      final full = padding == EdgeInsets.zero;
      Widget content = DecoratedBox(
        decoration: ShapeDecoration(color: fill, shape: border),
        child: child == null ? null : (full ? ClipPath(clipper: ShapeBorderClipper(shape: border), child: child) : Padding(padding: padding.add(inset), child: child)),
      );
      if (image != null) {
        content = ClipPath(
          clipper: ShapeBorderClipper(shape: border),
          child: Stack(
            fit: StackFit.expand,
            children: [
              Image(image: image!, fit: BoxFit.cover, gaplessPlayback: true),
              if (shade > 0) ColoredBox(color: Colors.black.withValues(alpha: shade.clamp(0.0, 1.0))),
              content,
            ],
          ),
        );
      }
      return content;
    }

    final press = PebbleScope.pressOf(context);
    if (press == null) return body(0);
    return ValueListenableBuilder<double>(valueListenable: press, builder: (_, p, _) => body(p));
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final size = c.biggest;
      if (look.pebble) return _pebble(context, size);
      if (look.gradient == 'off') return _flat(size);
      final r = radius ?? W.radius(size);
      return ClipRSuperellipse(
        borderRadius: BorderRadius.circular(r),
        child: Stack(
          fit: StackFit.expand,
          children: [
            if (!bare) DecoratedBox(decoration: BoxDecoration(gradient: gradient ?? surfaceFill)),
            if (image != null) Image(image: image!, fit: BoxFit.cover, gaplessPlayback: true),
            if (glow != null && glowStrength > 0.001) _Glow(color: glow!, at: glowAt, size: glowSize, strength: glowStrength, rich: rich),
            if (shade > 0) ColoredBox(color: Colors.black.withValues(alpha: shade.clamp(0.0, 1.0))),
            // Top sheen + hairline: the "glass edge" of the reference cards.
            if (edge > 0.01)
              IgnorePointer(
                child: DecoratedBox(
                  position: DecorationPosition.foreground,
                  decoration: ShapeDecoration(
                    shape: RoundedSuperellipseBorder(
                      borderRadius: BorderRadius.circular(r),
                      side: BorderSide(color: W.hairline.withValues(alpha: W.hairline.a * edge), width: 1),
                    ),
                    gradient: LinearGradient(
                      begin: Alignment.topCenter,
                      end: Alignment.center,
                      colors: [W.sheen.withValues(alpha: W.sheen.a * edge), const Color(0x00FFFFFF)],
                    ),
                  ),
                ),
              ),
            if (child != null) Padding(padding: padding, child: child),
          ],
        ),
      );
    },
  );
}

/// The soft light bleeding in from a widget's edge. With "Gentle living"
/// motion it drifts and breathes very slowly.
class _Glow extends StatelessWidget {
  const _Glow({required this.color, required this.at, required this.size, required this.strength, this.rich = false});
  final Color color;
  final Alignment at;
  final double size, strength;
  final bool rich;

  /// How strongly colour shows, by the Gradients setting.
  static double get _k => switch (look.gradient) {
    'subtle' => 0.62,
    'full' => 1.0,
    _ => 0.92,
  };

  bool get _mesh => look.gradient == 'full' && look.gradientMode == 'uniform' || (look.gradientMode == 'dynamic' && rich) || look.gradient == 'full' && rich;

  /// Brighter, more saturated light for Vivid and Full (Subtle keeps the
  /// colour as given).
  Color get _lit {
    if (look.gradient == 'subtle') return color;
    final h = HSLColor.fromColor(color);
    return h.withSaturation(math.max(h.saturation, 0.72)).withLightness(h.lightness.clamp(0.48, 0.66)).toColor();
  }

  Color _hue(Color c, double deg) {
    final h = HSLColor.fromColor(c);
    return h.withHue((h.hue + deg) % 360).toColor();
  }

  RadialGradient _blob(Color c, Alignment center, double radius, double a) => RadialGradient(
    center: center,
    radius: radius,
    colors: [c.withValues(alpha: a.clamp(0.0, 1.0)), c.withValues(alpha: (a * 0.35).clamp(0.0, 1.0)), c.withValues(alpha: 0)],
    stops: const [0, 0.5, 1],
  );

  Widget _paint(double dx, double dy, double breathe) {
    final k = _k * strength;
    final c = _lit;
    if (_mesh) {
      // Three soft colour fields, hue-shifted from the widget's colour.
      final a2 = Alignment(-at.x * 0.8 + dy, -at.y * 0.7 - dx), a3 = Alignment(at.y * 0.7 - dx, at.x * 0.7 + dy);
      final m = look.gradient == 'subtle' ? 0.5 : (look.gradient == 'full' ? 0.95 : 0.8);
      return Stack(
        fit: StackFit.expand,
        children: [
          DecoratedBox(decoration: BoxDecoration(gradient: _blob(c, Alignment(at.x + dx, at.y + dy), 1.25 * size * (1 + 0.05 * breathe), m * k))),
          DecoratedBox(decoration: BoxDecoration(gradient: _blob(_hue(c, 38), a2, 1.05, 0.75 * m * k))),
          DecoratedBox(decoration: BoxDecoration(gradient: _blob(_hue(c, -32), a3, 0.9, 0.6 * m * k))),
        ],
      );
    }
    final reach = look.gradient == 'subtle' ? 0.95 : 1.4;
    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: RadialGradient(
          center: Alignment(at.x + dx, at.y + dy),
          radius: reach * size * (1 + 0.06 * breathe),
          colors: [
            c.withValues(alpha: (0.68 * k * (0.9 + 0.1 * breathe)).clamp(0.0, 1.0)),
            c.withValues(alpha: (0.24 * k).clamp(0.0, 1.0)),
            c.withValues(alpha: 0),
          ],
          stops: const [0, 0.45, 1],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (!look.living) return _paint(0, 0, 0);
    // Each glow gets its own phase, so they don't pulse in step.
    final phase = (at.x * 3.1 + at.y * 1.7 + color.r * 5).abs();
    return RepaintBoundary(
      child: ValueListenableBuilder<double>(
        valueListenable: ambient,
        builder: (context, t, _) {
          final a = t / 14 + phase; // one slow loop every ~90 s
          return _paint(math.sin(a) * 0.18, math.cos(a * 0.8) * 0.12, math.sin(a * 2.3));
        },
      ),
    );
  }
}

/// Seconds since the app started, advancing ~20 times a second while the
/// "Gentle living" motion is on (one clock for every ambient animation).
final ambient = ValueNotifier<double>(0);

/// A widget's header: icon + monospace caps title, and a quiet note on the right.
class WHeader extends StatelessWidget {
  const WHeader({super.key, required this.title, this.icon, this.iconColor = W.ink2, this.trailing, this.action});
  final String title;
  final IconData? icon;
  final Color iconColor;
  final String? trailing;
  final Widget? action;

  @override
  Widget build(BuildContext context) => SizedBox(
    height: 24,
    child: LayoutBuilder(
      builder: (context, c) => Row(
        children: [
          if (icon != null) ...[Icon(icon, size: 15, color: iconColor), const SizedBox(width: 7)],
          // The title wins the space (up to 70%); the note takes the rest, on the right.
          ConstrainedBox(
            constraints: BoxConstraints(maxWidth: c.maxWidth * 0.7),
            child: Text(title.toUpperCase(), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(11, color: W.ink2)),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: trailing != null && trailing!.isNotEmpty
                ? Text(trailing!, maxLines: 1, overflow: TextOverflow.ellipsis, textAlign: TextAlign.right, style: W.body(12, color: W.ink3))
                : const SizedBox.shrink(),
          ),
          ?action,
        ],
      ),
    ),
  );
}

/// A translucent "glass" fill: real blur when the Glass setting allows it
/// ([overImagery] = this sits on art or a gradient), else a tint.
class Glass extends StatelessWidget {
  const Glass({super.key, required this.child, this.tint = const Color(0x5C000000), this.overImagery = true, this.shape});
  final Widget child;
  final Color tint;
  final bool overImagery;
  final ShapeBorder? shape;

  @override
  Widget build(BuildContext context) {
    final blur = !look.pebble && look.gradient != 'off' && (look.glass == 'all' || (look.glass == 'imagery' && overImagery));
    final body = DecoratedBox(decoration: ShapeDecoration(color: tint, shape: shape ?? const StadiumBorder()), child: child);
    if (!blur) return body;
    return ClipPath(
      clipper: ShapeBorderClipper(shape: shape ?? const StadiumBorder()),
      child: BackdropFilter(filter: ui.ImageFilter.blur(sigmaX: 18, sigmaY: 18), child: body),
    );
  }
}

/// The average colour of some image bytes (album art), cached per key.
final Map<String, Color> _artColors = {};

Future<Color?> artColor(String key, Uint8List bytes) async {
  final hit = _artColors[key];
  if (hit != null) return hit;
  try {
    final codec = await ui.instantiateImageCodec(bytes, targetWidth: 12, targetHeight: 12);
    final frame = await codec.getNextFrame();
    final data = await frame.image.toByteData(format: ui.ImageByteFormat.rawRgba);
    frame.image.dispose();
    if (data == null) return null;
    // Weighted towards saturated pixels so a grey border doesn't win.
    double r = 0, g = 0, b = 0, wsum = 0;
    for (var i = 0; i < data.lengthInBytes; i += 4) {
      final pr = data.getUint8(i) / 255, pg = data.getUint8(i + 1) / 255, pb = data.getUint8(i + 2) / 255;
      final mx = math.max(pr, math.max(pg, pb)), mn = math.min(pr, math.min(pg, pb));
      final w = 0.15 + (mx - mn) * 2 + mx * 0.3;
      r += pr * w;
      g += pg * w;
      b += pb * w;
      wsum += w;
    }
    final c = HSLColor.fromColor(Color.fromARGB(255, (r / wsum * 255).round(), (g / wsum * 255).round(), (b / wsum * 255).round()));
    // Calm it down: not too bright, a little more saturated.
    final out = c.withLightness(c.lightness.clamp(0.28, 0.5)).withSaturation((c.saturation * 1.15).clamp(0.0, 0.85)).toColor();
    _artColors[key] = out;
    return out;
  } catch (_) {
    return null;
  }
}
