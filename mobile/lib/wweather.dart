// Weather widgets (Widget style): an animated sky, the sun's arc, an
// hourly temperature graph and the week. The sky's effects (rain, snow,
// clouds, stars, sun rays, lightning) run on one shared clock at ~30 fps,
// only while "Widget effects" is on and such a widget is on screen.

import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'theme.dart';
import 'tiles.dart' show wmo;
import 'zoom_morph.dart';

// ---- the effects clock ------------------------------------------------------------------------

/// Seconds, advancing ~30 times a second while any effect widget is shown
/// and Widget effects are on (DeckScreen drives it).
final fxClock = ValueNotifier<double>(0);

/// How many effect widgets are on screen (the clock runs only when > 0).
final fxUsers = ValueNotifier<int>(0);

/// False after 15 s without a touch: animated effects (sky, vinyl,
/// visualizer, gentle living) freeze until the next touch.
final fxAwake = ValueNotifier<bool>(true);

/// Registers an effect widget while it's mounted.
mixin FxUser<T extends StatefulWidget> on State<T> {
  // Counted only while its animations may run (not when hidden in a
  // TickerMode-off subtree, e.g. the closed menu's screen thumbnails).
  bool _counted = false;

  void _count(bool on) {
    if (on == _counted) return;
    _counted = on;
    WidgetsBinding.instance.addPostFrameCallback((_) => fxUsers.value += on ? 1 : -1);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _count(TickerMode.valuesOf(context).enabled);
  }

  @override
  void dispose() {
    _count(false);
    super.dispose();
  }
}

// ---- shared bits -----------------------------------------------------------------------------

String _deg(Map<String, dynamic> w, num v) => '${v.round()}${((w['unit'] as String?) ?? '°').replaceAll('C', '').replaceAll('F', '')}';

enum _Sky { clear, cloudy, fog, rain, snow, storm }

_Sky _skyOf(int code) => switch (code) {
  0 || 1 => _Sky.clear,
  2 || 3 => _Sky.cloudy,
  45 || 48 => _Sky.fog,
  >= 51 && <= 67 || >= 80 && <= 82 => _Sky.rain,
  >= 71 && <= 77 || 85 || 86 => _Sky.snow,
  >= 95 => _Sky.storm,
  _ => _Sky.cloudy,
};

Widget _noWeather(DeckState s) => Surface(
  glow: W.teal,
  padding: const EdgeInsets.all(16),
  child: Center(child: Text('Add your city in the admin panel', textAlign: TextAlign.center, style: W.body(13))),
);

/// The widget for a WeatherView tile.
Widget weatherView(String view, DeckState s) => switch (view) {
  'sun' => WSunArc(state: s),
  'hourly' => WHourly(state: s),
  'week' => WWeek(state: s),
  'text' => WWords(state: s),
  _ => WSky(state: s),
};

// ---- animated sky ----------------------------------------------------------------------------

/// The scene for a weather code: what the art shows.
class _Scene {
  _Scene(int code, this.day) : kind = _skyOf(code), partly = code == 1 || code == 2;
  final _Sky kind;
  final bool day, partly;

  /// The card's tint (a soft glow on a dark surface, like the references).
  Color get tint => switch (kind) {
    _Sky.clear => day ? const Color(0xFF3B82D6) : const Color(0xFF3A4A8C),
    _Sky.rain || _Sky.storm => const Color(0xFF39506E),
    _Sky.snow => const Color(0xFF8FA6C8),
    _ => day ? const Color(0xFF4A6A96) : const Color(0xFF34406A),
  };
}

class WSky extends StatefulWidget implements SelfZooming {
  const WSky({super.key, required this.state});
  final DeckState state;
  @override
  State<WSky> createState() => _WSkyState();
}

/// Where the sky's parts go in a box of [size] (Home's widget at its size,
/// or the full view). A zoom draws between two of these (see [ZoomMorph]).
class _SkyLay {
  _SkyLay(this.size)
    : pad = size.shortestSide * 0.11,
      wide = size.width > size.height * 1.45,
      tall = size.height > 300 || size.height > size.width * 1.3;
  final Size size;
  final double pad;
  final bool wide, tall;

  double get tempSize => math.min(size.height * (tall ? 0.2 : 0.34), size.width * 0.32);

  /// The art: bottom-right when small, the right half when wide, the
  /// middle when tall.
  Alignment get focus => tall ? const Alignment(0, 0.05) : (wide ? const Alignment(0.55, 0.05) : const Alignment(0.62, 0.62));
  Offset get artAt => focus.alongSize(size);
  double get artSize => size.shortestSide * (tall || wide ? 0.62 : 0.5);
  Alignment get glowAt => wide ? const Alignment(0.9, -0.2) : const Alignment(0.8, 0.9);

  /// The line under the temperature: with the place when there's room.
  bool get place => wide || tall;
  double get descSize => place ? 13.5 : 13;
  int get descLines => wide && !tall ? 1 : 2;
  double get descWidth => tall ? size.width - pad * 2 : size.width * (wide ? 0.5 : 0.62);
  double get gap => tall ? 0 : 2;

  /// High/low at the foot when short; the next hours when tall.
  bool get highLow => !tall;
  bool get hourRow => tall;
  int get hours => size.width > 300 ? 5 : 4;
}

class _WSkyState extends State<WSky> with FxUser {
  // The art's blurred shapes, drawn once as images (released with the
  // widget: a full view's big cloud goes when the view closes).
  final _sprites = _Sprites();

  @override
  void dispose() {
    _sprites.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final zoom = ZoomMorph.of(context);
    final w = widget.state.weather;
    if (w == null) return _noWeather(widget.state);
    final code = (w['code'] as num).toInt();
    final day = w['is_day'] == true;
    final (_, desc) = wmo(code, day);
    final scene = _Scene(code, day);
    final place = '${w['place']}'.split(',').first;
    final animate = look.effects && look.gradient != 'off';
    final hours = ((widget.state.forecast?['hourly'] as List?) ?? const []).cast<Map>();
    return LayoutBuilder(
      builder: (context, c) {
        // At rest: one layout. Zooming: the Home layout and the full one,
        // and every part placed between them. The temperature and the art
        // are the same ones all the way (moving, growing); what only one
        // layout has fades where it sits.
        final l = zoom == null ? Between.rest(_SkyLay(c.biggest)) : Between(_SkyLay(zoom.from), _SkyLay(zoom.to), zoom.t.clamp(0.0, 1.0));
        final pad = l.d((l) => l.pad);
        final artAt = l.o((l) => l.artAt), artSize = l.d((l) => l.artSize);
        // Zooming: the art's shapes drawn once at the larger size and
        // scaled (not redrawn every few frames as it grows).
        final raster = zoom == null ? null : math.max(l.a.artSize, l.b.artSize);
        Widget art() => RepaintBoundary(
          child: animate
              ? ValueListenableBuilder<double>(valueListenable: fxClock, builder: (context, t, _) => CustomPaint(painter: _ArtPainter(scene, t, Alignment.center, 0.62, _sprites, dpr, artAt, artSize, raster)))
              : CustomPaint(painter: _ArtPainter(scene, 3.3, Alignment.center, 0.62, _sprites, dpr, artAt, artSize, raster)),
        );
        final temp = Text(_deg(w, w['temp'] as num), style: W.display(l.d((l) => l.tempSize), weight: FontWeight.w300));
        Text descOf(_SkyLay l) => Text(l.place ? '$desc – $place' : desc, maxLines: l.descLines, overflow: TextOverflow.ellipsis, style: W.body(l.descSize, color: W.ink2));
        // The same line in both layouts: one line, moving. Otherwise the
        // two hand over where they sit.
        final Widget line = l.a.place == l.b.place
            ? descOf(l.t < 0.5 ? l.a : l.b)
            : Stack(
                children: [
                  Opacity(opacity: 1 - smoothStep(0.15, 0.55, l.t), child: descOf(l.a)),
                  Opacity(opacity: smoothStep(0.45, 0.85, l.t), child: descOf(l.b)),
                ],
              );
        final rain = scene.kind == _Sky.rain || scene.kind == _Sky.storm;
        final hl = l.shown((l) => l.highLow);
        final row = hours.isEmpty ? 0.0 : l.shown((l) => l.hourRow);
        return Surface(
          glow: scene.tint,
          glowAt: l.al((l) => l.glowAt),
          glowSize: 1.3,
          glowStrength: 0.75,
          child: Stack(
            fit: StackFit.expand,
            children: [
              Positioned.fill(child: art()),
              // Rain on the glass, over everything.
              if (rain)
                Positioned.fill(
                  child: IgnorePointer(
                    child: RepaintBoundary(
                      child: animate
                          ? ValueListenableBuilder<double>(valueListenable: fxClock, builder: (context, t, _) => CustomPaint(painter: _GlassDrops(t)))
                          : CustomPaint(painter: _GlassDrops(3.3)),
                    ),
                  ),
                ),
              Positioned(
                left: pad,
                top: pad,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    temp,
                    SizedBox(height: l.d((l) => l.gap)),
                    SizedBox(width: l.d((l) => l.descWidth), child: line),
                  ],
                ),
              ),
              if (hl > 0.001)
                Positioned(
                  left: pad,
                  bottom: pad,
                  child: Opacity(opacity: hl, child: Text('H:${_deg(w, w['high'] as num)}  L:${_deg(w, w['low'] as num)}', style: W.body(12.5, color: W.ink3))),
                ),
              if (row > 0.001)
                Positioned(
                  left: pad,
                  right: pad,
                  bottom: pad,
                  child: Opacity(
                    opacity: row,
                    child: _HourRow(hours: hours.take((l.b.hourRow ? l.b : l.a).hours).toList(), deg: (v) => _deg(w, v)),
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}

/// A row of hours with thin dividers (the '16° expected sunny' card).
class _HourRow extends StatelessWidget {
  const _HourRow({required this.hours, required this.deg});
  final List<Map> hours;
  final String Function(num) deg;

  @override
  Widget build(BuildContext context) => SizedBox(
    height: 52,
    child: Row(
      children: [
        for (final (i, h) in hours.indexed) ...[
          if (i > 0) const VerticalDivider(width: 1, thickness: 0.6, color: W.hairline),
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Text('${h['hour']}'.padLeft(2, '0') + ':00', style: W.body(12, color: W.ink3)),
                const SizedBox(height: 4),
                Text(deg(h['temp'] as num), style: W.display(18, weight: FontWeight.w400)),
              ],
            ),
          ),
        ],
      ],
    ),
  );
}

/// Soft, volumetric weather art: clouds from many shaded puffs, a glowing
/// sun with thin rays, a soft moon, falling rain and snow, lightning that
/// lights the cloud from inside. No hard edges. [focus] places the art.
class _ArtPainter extends CustomPainter {
  _ArtPainter(this.scene, this.t, this.focus, [this.scale = 0.62, this.sprites, this.dpr = 2, this.at, this.size, this.rasterSize]);
  final _Scene scene;

  /// Placed exactly (a zoom between two layouts): the art's centre and
  /// size, instead of [focus] and [scale]. [rasterSize]: drawn at that size
  /// and scaled to [size], so its shapes aren't redrawn as it grows.
  final Offset? at;
  final double? size, rasterSize;
  final double t;
  final Alignment focus;
  final double scale;

  /// Where the blurred shapes are kept as images (null: drawn directly).
  final _Sprites? sprites;
  final double dpr;

  static double _r(int i, int salt) {
    final x = math.sin(i * 12.9898 + salt * 78.233) * 43758.5453;
    return x - x.floorToDouble();
  }

  /// The cloud's puffs: (x, y, r) in units of the cloud's size, back to front.
  static const _puffs = [
    (-0.42, 0.10, 0.26), (0.40, 0.12, 0.27), (-0.15, -0.12, 0.33), (0.18, -0.20, 0.36), (0.02, 0.06, 0.36),
    (-0.58, 0.20, 0.20), (0.60, 0.22, 0.21), (-0.30, 0.22, 0.26), (0.30, 0.24, 0.27), (0.0, 0.26, 0.28),
  ];

  /// Draws [shape] (centred on the origin, [half] its half-size with the
  /// blur) at [c], scaled by [k]: from [sprites] as an image when there is
  /// one. Every puff is a radial gradient under a blur, which the GPU redid
  /// at every frame of the sky (a big cloud in the full view: 11 large
  /// blurs, 15 times a second); as an image it's one textured quad. A
  /// shape whose blur scales with it scales exactly, so the breathing looks
  /// the same.
  void _shape(Canvas canvas, String id, Offset c, Size half, double k, void Function(Canvas) shape) {
    final sp = sprites;
    if (sp == null) {
      canvas.save();
      canvas.translate(c.dx, c.dy);
      canvas.scale(k);
      shape(canvas);
      canvas.restore();
      return;
    }
    sp.draw(canvas, id, c, half, k, dpr, shape);
  }

  void _cloud(Canvas canvas, Offset c, double s, {required Color lit, required Color shade, double inner = 0}) {
    final tone = '${lit.toARGB32()}/${shade.toARGB32()}';
    for (final (i, (x, y, r)) in _puffs.indexed) {
      final breathe = 1 + 0.018 * math.sin(t * 0.6 + i * 1.7);
      final center = c + Offset(x * s, y * s);
      final rad = r * s;
      final ext = rad * 1.2; // the blur (3 sigma) reaches 18 % past the edge
      // Each puff: lit at the top-left, falling into shadow underneath.
      _shape(canvas, 'puff$i/$tone', center, Size(ext, ext), breathe, (canvas) {
        final paint = Paint()
          ..shader = RadialGradient(
            center: const Alignment(-0.35, -0.55),
            radius: 1.05,
            colors: [lit, Color.lerp(lit, shade, 0.55)!, shade],
            stops: const [0, 0.55, 1],
          ).createShader(Rect.fromCircle(center: Offset.zero, radius: rad))
          ..maskFilter = MaskFilter.blur(BlurStyle.normal, rad * 0.06);
        canvas.drawCircle(Offset.zero, rad, paint);
      });
    }
    // A soft shadow along the base ties the puffs together.
    _shape(canvas, 'base/$tone', c + Offset(0, s * 0.34), Size(s * 0.75 + s * 0.26, s * 0.11 + s * 0.26), 1, (canvas) {
      canvas.drawOval(Rect.fromCenter(center: Offset.zero, width: s * 1.5, height: s * 0.22), Paint()
        ..color = shade.withValues(alpha: 0.55)
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, s * 0.08));
    });
    if (inner > 0) {
      // Lightning: the cloud lit from inside.
      canvas.drawCircle(c, s * 0.6, Paint()
        ..shader = RadialGradient(colors: [const Color(0xFFFFF4D6).withValues(alpha: 0.85 * inner), const Color(0x00FFF4D6)]).createShader(Rect.fromCircle(center: c, radius: s * 0.6))
        ..blendMode = BlendMode.plus);
    }
  }

  void _sun(Canvas canvas, Offset c, double r) {
    canvas.drawCircle(c, r * 3.4, Paint()..shader = RadialGradient(colors: [const Color(0x66FFC46B), const Color(0x00FFC46B)]).createShader(Rect.fromCircle(center: c, radius: r * 3.4)));
    // Thin line rays (the sunset reference), slowly breathing.
    final ray = Paint()
      ..strokeWidth = 1.3
      ..strokeCap = StrokeCap.round
      ..color = const Color(0x99FFE1A8);
    for (var i = 0; i < 16; i++) {
      final a = i * math.pi / 8 + t * 0.04;
      final d = Offset(math.cos(a), math.sin(a));
      final len = (i.isEven ? 0.75 : 0.45) + 0.12 * math.sin(t * 0.9 + i);
      canvas.drawLine(c + d * r * 1.45, c + d * r * (1.45 + len), ray);
    }
    _shape(canvas, 'sun', c, Size(r * 1.25, r * 1.25), 1, (canvas) {
      canvas.drawCircle(Offset.zero, r, Paint()
        ..shader = RadialGradient(center: const Alignment(-0.3, -0.3), colors: const [Color(0xFFFFF6D8), Color(0xFFFFC85A), Color(0xFFFF9F2E)], stops: const [0, 0.6, 1]).createShader(Rect.fromCircle(center: Offset.zero, radius: r))
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, r * 0.08));
    });
  }

  void _moon(Canvas canvas, Offset c, double r) {
    canvas.drawCircle(c, r * 3, Paint()..shader = RadialGradient(colors: [const Color(0x33C9D6FF), const Color(0x00C9D6FF)]).createShader(Rect.fromCircle(center: c, radius: r * 3)));
    // The crescent (a layer and two blurs): one image.
    _shape(canvas, 'moon', c, Size(r * 1.3, r * 1.3), 1, (canvas) {
      canvas.saveLayer(Rect.fromCircle(center: Offset.zero, radius: r * 1.3), Paint());
      canvas.drawCircle(Offset.zero, r, Paint()
        ..shader = RadialGradient(center: const Alignment(-0.4, -0.4), colors: const [Color(0xFFF4F6FF), Color(0xFFB9C3DE)]).createShader(Rect.fromCircle(center: Offset.zero, radius: r))
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, r * 0.05));
      canvas.drawCircle(Offset(r * 0.5, -r * 0.28), r * 0.92, Paint()
        ..blendMode = BlendMode.dstOut
        ..maskFilter = MaskFilter.blur(BlurStyle.normal, r * 0.12));
      canvas.restore();
    });
  }

  @override
  void paint(Canvas canvas, Size size) {
    final at = this.at, want = this.size, raster = rasterSize;
    if (at != null && want != null && raster != null && (raster - want).abs() > 0.01) {
      canvas.save();
      canvas.translate(at.dx, at.dy);
      canvas.scale(want / raster);
      canvas.translate(-at.dx, -at.dy);
      _paint(canvas, size, at, raster, raster / want);
      canvas.restore();
      return;
    }
    _paint(canvas, size, at ?? focus.alongSize(size), want ?? math.min(size.width, size.height) * scale);
  }

  /// [unscale]: the canvas is scaled about [at] by 1 / this (the stars
  /// stay put on the screen all the same).
  void _paint(Canvas canvas, Size size, Offset at, double s, [double unscale = 1]) {
    final c = at + Offset(math.sin(t * 0.15) * s * 0.03, 0);
    final k = scene.kind;
    final day = scene.day;
    if (k == _Sky.clear && !scene.partly) {
      if (day) {
        _sun(canvas, c, s * 0.24);
      } else {
        for (var i = 0; i < 34; i++) {
          final p = at + (Offset(_r(i, 1) * size.width, _r(i, 2) * size.height * 0.8) - at) * unscale;
          final tw = 0.3 + 0.7 * (0.5 + 0.5 * math.sin(t * (0.6 + _r(i, 3) * 1.4) + i));
          canvas.drawCircle(p, (0.5 + _r(i, 4)) * unscale, Paint()
            ..color = Colors.white.withValues(alpha: 0.7 * tw)
            ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 0.6));
        }
        _moon(canvas, c, s * 0.22);
      }
      return;
    }
    // Sun or moon peeking out behind the cloud.
    if (scene.partly || k == _Sky.clear) {
      final behind = c + Offset(-s * 0.32, -s * 0.3);
      day ? _sun(canvas, behind, s * 0.2) : _moon(canvas, behind, s * 0.17);
    }
    final dark = k == _Sky.rain || k == _Sky.storm;
    final (lit, shade) = switch ((dark, day)) {
      (true, _) => (const Color(0xFFC3CAD6), const Color(0xFF3E4756)),
      (false, true) => (const Color(0xFFF7F8FB), const Color(0xFF8C97AA)),
      (false, false) => (const Color(0xFFA9B2C6), const Color(0xFF2C3346)),
    };
    // Rain and snow fall from under the cloud, softly.
    if (dark || k == _Sky.snow) {
      for (var i = 0; i < 28; i++) {
        final x = c.dx + (_r(i, 7) - 0.5) * s * 1.3;
        final speed = k == _Sky.snow ? s * 0.25 : s * 1.6;
        final fall = (t * speed * (0.8 + _r(i, 8) * 0.4) + _r(i, 9) * s) % (s * 0.9);
        final y = c.dy + s * 0.32 + fall;
        final fade = (1 - fall / (s * 0.9)).clamp(0.0, 1.0);
        if (k == _Sky.snow) {
          canvas.drawCircle(Offset(x + math.sin(t + i) * 4, y), 1.4 + _r(i, 10) * 1.4, Paint()
            ..color = Colors.white.withValues(alpha: 0.85 * fade)
            ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 0.8));
        } else {
          canvas.drawLine(Offset(x, y), Offset(x - 2, y + 9), Paint()
            ..color = const Color(0xFFB9D3F2).withValues(alpha: 0.6 * fade)
            ..strokeWidth = 1.2
            ..strokeCap = StrokeCap.round
            ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 0.5));
        }
      }
    }
    if (k == _Sky.fog) {
      for (var i = 0; i < 4; i++) {
        final y = c.dy - s * 0.2 + i * s * 0.16;
        final dx = math.sin(t * 0.2 + i) * s * 0.08;
        canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromCenter(center: Offset(c.dx + dx, y), width: s * 1.6, height: s * 0.07), Radius.circular(s)), Paint()
          ..color = Colors.white.withValues(alpha: 0.22)
          ..maskFilter = MaskFilter.blur(BlurStyle.normal, s * 0.04));
      }
      return;
    }
    final phase = t % 5.7;
    final flash = k == _Sky.storm && phase < 0.35 ? (phase < 0.08 ? phase / 0.08 : 1 - (phase - 0.08) / 0.27) : 0.0;
    _cloud(canvas, c, s, lit: lit, shade: shade, inner: flash);
  }

  @override
  bool shouldRepaint(_ArtPainter old) => old.t != t || old.scene.kind != scene.kind || old.scene.day != scene.day || old.focus != focus || old.at != at || old.size != size || old.rasterSize != rasterSize || old.scale != scale;
}

/// The sky art's blurred shapes as images, drawn once per size and tone.
/// Owned by one widget and disposed with it, so nothing outlives the view.
class _Sprites {
  final _m = <String, (ui.Image, Size)>{};

  /// At most 2 px per logical px: the shapes are soft, and a 3x copy of the
  /// full view's cloud would be ~2x the memory for nothing visible.
  void draw(Canvas canvas, String id, Offset c, Size half, double k, double dpr, void Function(Canvas) shape) {
    var hit = _m[id];
    // Drawn at another size: reuse it within 10 % (scaled), else redraw.
    if (hit != null) {
      final ratio = half.width / hit.$2.width;
      if (ratio < 0.9 || ratio > 1.1) {
        hit.$1.dispose();
        _m.remove(id);
        hit = null;
      }
    }
    if (hit == null) {
      if (_m.length >= 24) dispose(); // tones of past scenes
      final px = math.min(dpr, 2.0);
      final w = (half.width * 2 * px).ceil().clamp(1, 4096), h = (half.height * 2 * px).ceil().clamp(1, 4096);
      final rec = ui.PictureRecorder();
      final pc = Canvas(rec);
      pc.scale(px);
      pc.translate(half.width, half.height);
      shape(pc);
      final pic = rec.endRecording();
      final img = pic.toImageSync(w, h);
      pic.dispose();
      hit = (img, half);
      _m[id] = hit;
    }
    final (img, at) = hit;
    final f = k * half.width / at.width;
    final dst = Rect.fromCenter(center: c, width: at.width * 2 * f, height: at.height * 2 * f);
    canvas.drawImageRect(img, Offset.zero & Size(img.width.toDouble(), img.height.toDouble()), dst, Paint()..filterQuality = FilterQuality.low);
  }

  void dispose() {
    for (final (img, _) in _m.values) {
      img.dispose();
    }
    _m.clear();
  }
}

/// Drops on the glass: soft lenses with a highlight; a few run down.
class _GlassDrops extends CustomPainter {
  _GlassDrops(this.t);
  final double t;

  static double _r(int i, int salt) => _ArtPainter._r(i, salt);

  @override
  void paint(Canvas canvas, Size size) {
    for (var i = 0; i < 26; i++) {
      final r = 1.6 + _r(i, 20) * 3.6;
      var y = _r(i, 21) * size.height;
      // Every fifth drop slides down, then starts again.
      if (i % 5 == 0) y = (y + t * (14 + r * 4)) % (size.height + 20) - 10;
      final p = Offset(_r(i, 22) * size.width, y);
      canvas.drawCircle(p, r, Paint()
        ..shader = RadialGradient(center: const Alignment(0.3, 0.5), colors: const [Color(0x22FFFFFF), Color(0x08FFFFFF), Color(0x33000000)], stops: const [0, 0.7, 1])
            .createShader(Rect.fromCircle(center: p, radius: r)));
      canvas.drawCircle(p + Offset(-r * 0.35, -r * 0.35), r * 0.28, Paint()..color = Colors.white.withValues(alpha: 0.55));
    }
  }

  @override
  bool shouldRepaint(_GlassDrops old) => old.t != t;
}

// ---- words ---------------------------------------------------------------------------------------

/// Typographic weather: "28° now in Bengaluru feels 29° rain next 2 hrs",
/// key words white, the rest grey.
class WWords extends StatelessWidget {
  const WWords({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    if (w == null) return _noWeather(state);
    final code = (w['code'] as num).toInt();
    final (icon, desc) = wmo(code, w['is_day'] == true);
    final hours = ((state.forecast?['hourly'] as List?) ?? const []).cast<Map>();
    // When it'll rain (or stop), from the hourly chance.
    final wet = _skyOf(code) == _Sky.rain || _skyOf(code) == _Sky.storm;
    var n = 0;
    for (final h in hours) {
      if (((h['rain_pct'] as num) >= 50) != wet) break;
      n++;
    }
    final firstRain = hours.indexWhere((h) => (h['rain_pct'] as num) >= 50);
    final List<String> next = wet
        ? (n >= 24 ? ['rain', 'all day'] : ['rain', 'for ${n + 1} hr${n == 0 ? '' : 's'}'])
        : (firstRain >= 0 ? ['rain', 'in ${firstRain + 1} hr${firstRain == 0 ? '' : 's'}'] : [desc.toLowerCase(), 'all day']);
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.12;
        final size = math.min(c.maxHeight / 6.2, c.maxWidth / 7.5);
        final on = W.title(size, weight: FontWeight.w600).copyWith(height: 1.12);
        final off = on.copyWith(color: const Color(0xFF7A7A80));
        return Surface(
          padding: EdgeInsets.all(pad),
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(text: '${_deg(w, w['temp'] as num)} ', style: on),
                  TextSpan(text: 'now\n', style: off),
                  TextSpan(text: 'in ', style: off),
                  TextSpan(text: '${'${w['place']}'.split(',').first}\n', style: on),
                  TextSpan(text: 'feels ', style: off),
                  TextSpan(text: '${_deg(w, w['feels'] as num)}\n', style: on),
                  WidgetSpan(alignment: PlaceholderAlignment.middle, child: Padding(padding: const EdgeInsets.only(right: 6), child: Icon(icon, size: size * 0.9, color: Colors.white))),
                  TextSpan(text: '${next[0]} ', style: on),
                  TextSpan(text: next[1], style: off),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

// ---- sunrise / sunset ----------------------------------------------------------------------------

int? _mins(String? hhmm) {
  if (hhmm == null || hhmm.length < 5) return null;
  return int.tryParse(hhmm.substring(0, 2))! * 60 + int.tryParse(hhmm.substring(3, 5))!;
}

/// Today's sunset (or sunrise) on a soft dusk gradient, with line-art rays.
class WSunArc extends StatelessWidget {
  const WSunArc({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    final rise = _mins(w?['sunrise'] as String?), set = _mins(w?['sunset'] as String?);
    if (w == null || rise == null || set == null) return _noWeather(state);
    final now = clockNow();
    final m = now.hour * 60 + now.minute;
    final up = m >= rise && m <= set;
    final at = up ? w['sunset'] as String : w['sunrise'] as String;
    final left = up ? set - m : ((rise - m) % 1440 + 1440) % 1440;
    final dayLen = set - rise;
    // Dusk palette by day, deep blue to violet before dawn.
    final colors = up ? const [Color(0xFF9EA8D6), Color(0xFFE9C4B4), Color(0xFFFFA25A), Color(0xFFFF7A2E)] : const [Color(0xFF1A2244), Color(0xFF2E3466), Color(0xFF5A4A8A), Color(0xFF8A5F9A)];
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.12;
        final ink = Colors.white;
        return Surface(
          gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: colors, stops: const [0, 0.45, 0.8, 1]),
          rich: true,
          glow: up ? const Color(0xFFFF8A3D) : const Color(0xFFB07CFF),
          glowAt: const Alignment(0, 1.5),
          glowSize: 1.2,
          glowStrength: 0.6,
          padding: EdgeInsets.all(pad),
          child: Stack(
            children: [
              // The three dots of the reference: dusk, sunset, night.
              Positioned(
                right: 0,
                top: 2,
                child: Column(
                  children: [
                    for (final col in const [Color(0xFFFF7A3D), Color(0xFFFFB45A), Color(0xFF9AB4FF)])
                      Container(margin: const EdgeInsets.only(bottom: 6), width: 7, height: 7, decoration: BoxDecoration(color: col, shape: BoxShape.circle)),
                  ],
                ),
              ),
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(up ? "TODAY'S SUNSET" : 'SUNRISE', style: W.eyebrow(11, color: ink.withValues(alpha: 0.9))),
                  FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.centerLeft, child: Text(at, style: W.display(c.maxHeight * 0.26, color: ink, weight: FontWeight.w400))),
                  const Spacer(),
                  Text(up ? 'DAYLIGHT\nLEFT' : 'UNTIL\nSUNRISE', style: W.eyebrow(10.5, color: ink.withValues(alpha: 0.85))),
                  const SizedBox(height: 2),
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      Flexible(child: FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.bottomLeft, child: Text.rich(
                        TextSpan(
                          children: [
                            TextSpan(text: '${left ~/ 60}', style: W.display(c.maxHeight * 0.17, color: ink, weight: FontWeight.w400)),
                            TextSpan(text: 'h ', style: W.display(c.maxHeight * 0.1, color: ink.withValues(alpha: 0.7), weight: FontWeight.w400)),
                            TextSpan(text: '${left % 60}', style: W.display(c.maxHeight * 0.17, color: ink, weight: FontWeight.w400)),
                            TextSpan(text: 'm', style: W.display(c.maxHeight * 0.1, color: ink.withValues(alpha: 0.7), weight: FontWeight.w400)),
                          ],
                        ),
                      ))),
                      const SizedBox(width: 6),
                      SizedBox(
                        width: c.maxWidth * 0.36,
                        height: c.maxHeight * 0.2,
                        child: CustomPaint(painter: _RaysPainter(up ? (m - rise) / math.max(1, dayLen) : 0)),
                      ),
                    ],
                  ),
                ],
              ),
            ],
          ),
        );
      },
    );
  }
}

/// Line-art sun on the horizon: thin rays fanning up, dashed horizon.
class _RaysPainter extends CustomPainter {
  _RaysPainter(this.f);
  final double f; // how far through the day (rays shorten toward sunset)

  @override
  void paint(Canvas canvas, Size size) {
    final base = Offset(size.width / 2, size.height * 0.92);
    final p = Paint()
      ..color = Colors.white.withValues(alpha: 0.92)
      ..strokeWidth = 1.4
      ..strokeCap = StrokeCap.round;
    for (var i = 0; i <= 10; i++) {
      final a = math.pi + math.pi * i / 10;
      final d = Offset(math.cos(a), math.sin(a));
      final long = i.isEven ? 1.0 : 0.7;
      canvas.drawLine(base + d * size.height * 0.32, base + d * size.height * (0.32 + 0.55 * long * (1 - 0.3 * f)), p);
    }
    // Dashed horizon.
    for (var x = 0.0; x < size.width; x += 9) {
      canvas.drawLine(Offset(x, base.dy), Offset(math.min(size.width, x + 5), base.dy), p);
    }
  }

  @override
  bool shouldRepaint(_RaysPainter old) => old.f != f;
}

// ---- hourly graph ------------------------------------------------------------------------------

class WHourly extends StatelessWidget {
  const WHourly({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    final hours = ((state.forecast?['hourly'] as List?) ?? const []).cast<Map>();
    if (w == null || hours.isEmpty) return _noWeather(state);
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.1;
        final n = c.maxWidth > 500 ? 24 : 12;
        final shown = hours.take(n).toList();
        return Surface(
          glow: const Color(0xFF4A90E2),
          glowAt: const Alignment(-1, -1.3),
          glowSize: 1.3,
          padding: EdgeInsets.fromLTRB(pad, pad * 0.9, pad, pad * 0.7),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Text('NEXT $n HOURS', style: W.eyebrow(11)),
                  const Spacer(),
                  Text('${w['place']}'.split(',').first, style: W.body(12, color: W.ink3)),
                ],
              ),
              const SizedBox(height: 6),
              Expanded(child: CustomPaint(painter: _HourlyPainter(shown, (v) => _deg(w, v)), child: const SizedBox.expand())),
            ],
          ),
        );
      },
    );
  }
}

class _HourlyPainter extends CustomPainter {
  _HourlyPainter(this.hours, this.deg);
  final List<Map> hours;
  final String Function(num) deg;

  @override
  void paint(Canvas canvas, Size size) {
    final temps = [for (final h in hours) (h['temp'] as num).toDouble()];
    final lo = temps.reduce(math.min) - 1, hi = temps.reduce(math.max) + 1;
    const top = 30.0, rainH = 14.0, labelH = 16.0;
    final chartH = size.height - top - rainH - labelH - 6;
    final step = size.width / hours.length;
    Offset at(int i) => Offset(step * (i + 0.5), top + chartH * (1 - (temps[i] - lo) / (hi - lo)));
    // Curve with a soft fill under it.
    final path = Path()..moveTo(at(0).dx, at(0).dy);
    for (var i = 1; i < hours.length; i++) {
      final a = at(i - 1), b = at(i);
      path.cubicTo((a.dx + b.dx) / 2, a.dy, (a.dx + b.dx) / 2, b.dy, b.dx, b.dy);
    }
    final fill = Path.from(path)
      ..lineTo(at(hours.length - 1).dx, top + chartH)
      ..lineTo(at(0).dx, top + chartH)
      ..close();
    canvas.drawPath(fill, Paint()..shader = const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x55FFB45A), Color(0x00FFB45A)]).createShader(Rect.fromLTWH(0, top, size.width, chartH)));
    canvas.drawPath(path, Paint()
      ..shader = const LinearGradient(colors: [Color(0xFFFFD27A), Color(0xFFFF8A4C)]).createShader(Offset.zero & size)
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2.4
      ..strokeCap = StrokeCap.round);
    final every = hours.length > 12 ? 3 : 2;
    for (var i = 0; i < hours.length; i++) {
      final p = at(i);
      final rain = (hours[i]['rain_pct'] as num).toDouble();
      // Rain chance as a short blue bar at the bottom.
      final rh = rainH * rain / 100;
      canvas.drawRRect(
        RRect.fromRectAndRadius(Rect.fromLTWH(p.dx - step * 0.28, top + chartH + 6 + rainH - rh, step * 0.56, math.max(1.5, rh)), const Radius.circular(2)),
        Paint()..color = (rain > 0 ? W.blue : Colors.white).withValues(alpha: rain > 0 ? 0.25 + rain / 160 : 0.08),
      );
      if (i % every != 0) continue;
      canvas.drawCircle(p, 3, Paint()..color = Colors.white);
      _text(canvas, deg(temps[i]), Offset(p.dx, p.dy - 20), W.body(11.5, color: W.ink, weight: FontWeight.w600));
      final hh = (hours[i]['hour'] as num).toInt();
      _text(canvas, i == 0 ? 'Now' : hh.toString().padLeft(2, '0'), Offset(p.dx, size.height - labelH), W.body(11, color: W.ink3));
      final icon = wmo((hours[i]['code'] as num).toInt(), hours[i]['is_day'] == true).$1;
      final tp = TextPainter(
        text: TextSpan(text: String.fromCharCode(icon.codePoint), style: TextStyle(fontFamily: icon.fontFamily, package: icon.fontPackage, fontSize: 15, color: Colors.white70)),
        textDirection: TextDirection.ltr,
      )..layout();
      tp.paint(canvas, Offset(p.dx - tp.width / 2, 0));
      tp.dispose();
    }
  }

  void _text(Canvas c, String s, Offset center, TextStyle style) {
    final tp = TextPainter(text: TextSpan(text: s, style: style), textDirection: TextDirection.ltr)..layout();
    tp.paint(c, center - Offset(tp.width / 2, 0));
    tp.dispose();
  }

  @override
  bool shouldRepaint(_HourlyPainter old) => old.hours != hours;
}

// ---- week --------------------------------------------------------------------------------------

class WWeek extends StatelessWidget {
  const WWeek({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    final days = ((state.forecast?['daily'] as List?) ?? const []).cast<Map>();
    if (w == null || days.isEmpty) return _noWeather(state);
    final lo = days.map((d) => (d['low'] as num).toDouble()).reduce(math.min);
    final hi = days.map((d) => (d['high'] as num).toDouble()).reduce(math.max);
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.1;
        final tall = c.maxHeight > c.maxWidth;
        final narrow = c.maxWidth < 280;
        final rows = tall ? days : days.take(math.max(3, ((c.maxHeight - pad * 2 - 24) / 26).floor())).toList();
        return Surface(
          glow: const Color(0xFF4A90E2),
          glowAt: const Alignment(1.2, -1.2),
          glowSize: 1.2,
          padding: EdgeInsets.fromLTRB(pad, pad * 0.9, pad, pad * 0.6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text('${rows.length}-DAY FORECAST', style: W.eyebrow(11)),
              const SizedBox(height: 6),
              for (final (i, d) in rows.indexed)
                Expanded(
                  child: Row(
                    children: [
                      SizedBox(width: narrow ? 42 : 48, child: Text(i == 0 ? 'Today' : '${d['day']}', style: W.body(13.5, color: W.ink, weight: FontWeight.w600))),
                      SizedBox(
                        width: narrow ? 28 : 40,
                        child: Column(
                          mainAxisAlignment: MainAxisAlignment.center,
                          children: [
                            Icon(wmo((d['code'] as num).toInt(), true).$1, size: 17, color: Colors.white),
                            if ((d['rain_pct'] as num) >= 20) Text('${d['rain_pct']}%', style: W.body(9.5, color: W.teal, weight: FontWeight.w600)),
                          ],
                        ),
                      ),
                      if (!narrow) ...[
                        SizedBox(width: 34, child: Text(_deg(w, d['low'] as num), textAlign: TextAlign.right, style: W.body(13, color: W.ink3))),
                        const SizedBox(width: 8),
                      ],
                      Expanded(
                        child: CustomPaint(
                          painter: _RangeBar(lo, hi, (d['low'] as num).toDouble(), (d['high'] as num).toDouble(), i == 0 ? (w['temp'] as num).toDouble() : null),
                          child: const SizedBox(height: 6),
                        ),
                      ),
                      const SizedBox(width: 6),
                      SizedBox(width: 30, child: Text(_deg(w, d['high'] as num), textAlign: TextAlign.right, style: W.body(13, color: W.ink, weight: FontWeight.w600))),
                    ],
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}

/// Apple-style range bar: the week's span as a track, this day's low–high
/// as a warm-to-hot gradient, today's temperature as a dot.
class _RangeBar extends CustomPainter {
  _RangeBar(this.lo, this.hi, this.low, this.high, this.now);
  final double lo, hi, low, high;
  final double? now;

  Color _c(double t) {
    const stops = [(10.0, Color(0xFF5AC8FA)), (20.0, Color(0xFF34C759)), (27.0, Color(0xFFFFCC00)), (33.0, Color(0xFFFF9500)), (40.0, Color(0xFFFF3B30))];
    if (t <= stops.first.$1) return stops.first.$2;
    for (var i = 1; i < stops.length; i++) {
      if (t <= stops[i].$1) return Color.lerp(stops[i - 1].$2, stops[i].$2, (t - stops[i - 1].$1) / (stops[i].$1 - stops[i - 1].$1))!;
    }
    return stops.last.$2;
  }

  @override
  void paint(Canvas canvas, Size size) {
    final h = 5.0, y = (size.height - h) / 2;
    final span = math.max(1.0, hi - lo);
    canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(0, y, size.width, h), const Radius.circular(3)), Paint()..color = W.row);
    final x0 = size.width * (low - lo) / span, x1 = size.width * (high - lo) / span;
    final r = Rect.fromLTWH(x0, y, math.max(h, x1 - x0), h);
    canvas.drawRRect(RRect.fromRectAndRadius(r, const Radius.circular(3)), Paint()..shader = LinearGradient(colors: [_c(low), _c(high)]).createShader(r));
    if (now != null) {
      final x = size.width * ((now! - lo) / span).clamp(0.0, 1.0);
      canvas.drawCircle(Offset(x, y + h / 2), 4.5, Paint()..color = Colors.black);
      canvas.drawCircle(Offset(x, y + h / 2), 3.2, Paint()..color = Colors.white);
    }
  }

  @override
  bool shouldRepaint(_RangeBar old) => old.low != low || old.high != high || old.now != now || old.lo != lo || old.hi != hi;
}
