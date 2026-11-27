// Mira's look: two styles over an art-first StandBy base.
//
// * Material — Material You: tonal tiles from a seed colour taken from what's
//   playing (album art), springy, opaque.
// * Glass — frosted translucent tiles over the blurred now-playing art (or a
//   soft gradient when nothing plays).

import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

enum MiraStyle { material, glass }

/// Lime marker from the ruler sliders.
const kLime = Color(0xFFE7FE55);

/// Calm default seed when nothing is playing.
const kDefaultSeed = Color(0xFF7C6CF2);

class Look {
  const Look(this.style, this.scheme, this.seed);
  final MiraStyle style;
  final ColorScheme scheme;
  final Color seed;

  bool get glass => style == MiraStyle.glass;

  static final fallback = Look(MiraStyle.material, ColorScheme.fromSeed(seedColor: kDefaultSeed, brightness: Brightness.dark), kDefaultSeed);

  factory Look.of(MiraStyle style, Color seed) => Look(
    style,
    ColorScheme.fromSeed(seedColor: seed, brightness: Brightness.dark, dynamicSchemeVariant: DynamicSchemeVariant.tonalSpot),
    seed,
  );

  /// Tile background.
  Color tile({bool on = false, bool pressed = false, Color? tint}) {
    if (on) return glass ? Colors.white.withValues(alpha: 0.92) : scheme.primary;
    if (glass) return Colors.white.withValues(alpha: pressed ? 0.20 : 0.10);
    final base = scheme.surfaceContainerHigh;
    final t = tint == null ? base : Color.alphaBlend(tint.withValues(alpha: 0.22), base);
    return pressed ? Color.alphaBlend(Colors.white.withValues(alpha: 0.08), t) : t;
  }

  /// A slightly raised surface inside a tile (rows, chips).
  Color inner({bool on = false}) => glass
      ? Colors.white.withValues(alpha: on ? 0.9 : 0.08)
      : (on ? scheme.primaryContainer : scheme.surfaceContainerHighest);

  /// Foreground on a tile.
  Color fg({bool on = false}) => on ? (glass ? Colors.black : scheme.onPrimary) : Colors.white;
  Color muted({bool on = false}) => on ? fg(on: true).withValues(alpha: 0.6) : const Color(0x99EBEBF5);

  /// Hairline that makes glass read as glass.
  BoxBorder? border({bool on = false}) =>
      glass && !on ? Border.all(color: Colors.white.withValues(alpha: 0.14), width: 1) : null;

  /// Accent for progress, live dots, selection.
  Color get accent => glass ? Colors.white : scheme.primary;
}

class MiraLook extends InheritedWidget {
  const MiraLook({super.key, required this.look, required super.child});
  final Look look;

  static Look of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<MiraLook>()?.look ?? Look.fallback;

  @override
  bool updateShouldNotify(MiraLook old) =>
      old.look.style != look.style || old.look.seed != look.seed;
}

/// Dominant, reasonably colourful colour of an image (for the seed).
Future<Color?> seedFromImage(Uint8List bytes) async {
  try {
    final codec = await ui.instantiateImageCodec(bytes, targetWidth: 32, targetHeight: 32);
    final frame = await codec.getNextFrame();
    final data = await frame.image.toByteData(format: ui.ImageByteFormat.rawRgba);
    if (data == null) return null;
    // Hue buckets weighted by saturation × brightness: the colour you notice.
    final weight = List.filled(12, 0.0);
    final sum = List.generate(12, (_) => [0.0, 0.0, 0.0]);
    var grey = [0.0, 0.0, 0.0];
    var greyN = 0;
    for (var i = 0; i + 3 < data.lengthInBytes; i += 4) {
      final r = data.getUint8(i) / 255, g = data.getUint8(i + 1) / 255, b = data.getUint8(i + 2) / 255;
      final hsv = HSVColor.fromColor(Color.from(alpha: 1, red: r, green: g, blue: b));
      final w = hsv.saturation * hsv.value;
      if (hsv.saturation < 0.18 || hsv.value < 0.15) {
        grey = [grey[0] + r, grey[1] + g, grey[2] + b];
        greyN++;
        continue;
      }
      final bin = (hsv.hue / 30).floor() % 12;
      weight[bin] += w;
      sum[bin] = [sum[bin][0] + r * w, sum[bin][1] + g * w, sum[bin][2] + b * w];
    }
    final best = List.generate(12, (i) => i).reduce((a, b) => weight[a] >= weight[b] ? a : b);
    if (weight[best] < 2) {
      // Black-and-white art: a gentle neutral seed.
      return greyN == 0 ? null : const Color(0xFF8E8E9A);
    }
    final w = weight[best];
    return Color.from(alpha: 1, red: sum[best][0] / w, green: sum[best][1] / w, blue: sum[best][2] / w);
  } catch (_) {
    return null;
  }
}

/// What's behind the tiles. Glass: the blurred, slowly drifting album art
/// (or soft colour blobs). Material: StandBy black.
class MiraBackdrop extends StatefulWidget {
  const MiraBackdrop({super.key, required this.look, this.art});
  final Look look;
  final Uint8List? art;
  @override
  State<MiraBackdrop> createState() => _MiraBackdropState();
}

class _MiraBackdropState extends State<MiraBackdrop> with SingleTickerProviderStateMixin {
  late final AnimationController _drift = AnimationController(vsync: this, duration: const Duration(seconds: 40));

  @override
  void initState() {
    super.initState();
    if (widget.look.glass) _drift.repeat(reverse: true);
  }

  @override
  void didUpdateWidget(MiraBackdrop old) {
    super.didUpdateWidget(old);
    if (widget.look.glass && !_drift.isAnimating) _drift.repeat(reverse: true);
    if (!widget.look.glass && _drift.isAnimating) _drift.stop();
  }

  @override
  void dispose() {
    _drift.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.look.glass) return const ColoredBox(color: Colors.black);
    final seed = widget.look.seed;
    final hsl = HSLColor.fromColor(seed);
    final second = hsl.withHue((hsl.hue + 40) % 360).withLightness(0.35).toColor();
    return AnimatedSwitcher(
      duration: const Duration(milliseconds: 900),
      child: AnimatedBuilder(
        key: ValueKey(widget.art?.length ?? seed.toARGB32()),
        animation: _drift,
        builder: (context, _) {
          final t = Curves.easeInOut.transform(_drift.value);
          return Stack(fit: StackFit.expand, children: [
            const ColoredBox(color: Colors.black),
            if (widget.art != null)
              Transform.scale(
                scale: 1.35 + 0.1 * t,
                child: Transform.translate(
                  offset: Offset(30 * math.sin(t * math.pi), 20 * math.cos(t * math.pi)),
                  child: ImageFiltered(
                    imageFilter: ui.ImageFilter.blur(sigmaX: 60, sigmaY: 60, tileMode: TileMode.decal),
                    child: Image.memory(widget.art!, fit: BoxFit.cover, gaplessPlayback: true),
                  ),
                ),
              )
            else ...[
              _blob(Alignment(-0.7 + 0.3 * t, -0.6), seed.withValues(alpha: 0.55)),
              _blob(Alignment(0.8 - 0.2 * t, 0.7), second.withValues(alpha: 0.45)),
            ],
            // Keep text readable on any art.
            ColoredBox(color: Colors.black.withValues(alpha: widget.art != null ? 0.42 : 0.25)),
          ]);
        },
      ),
    );
  }

  Widget _blob(Alignment at, Color c) => Container(
    decoration: BoxDecoration(gradient: RadialGradient(center: at, radius: 1.1, colors: [c, Colors.transparent])),
  );
}

/// Frosted / tonal capsule for small controls and chips.
class Pill extends StatelessWidget {
  const Pill({super.key, required this.child, this.onTap, this.padding = const EdgeInsets.symmetric(horizontal: 12, vertical: 6), this.on = false});
  final Widget child;
  final VoidCallback? onTap;
  final EdgeInsets padding;
  final bool on;

  @override
  Widget build(BuildContext context) {
    final look = MiraLook.of(context);
    return Material(
      color: look.inner(on: on),
      shape: StadiumBorder(side: look.glass && !on ? BorderSide(color: Colors.white.withValues(alpha: 0.14)) : BorderSide.none),
      child: InkWell(
        customBorder: const StadiumBorder(),
        onTap: onTap,
        child: Padding(
          padding: padding,
          child: IconTheme.merge(
            data: IconThemeData(color: look.fg(on: on), size: 18),
            child: DefaultTextStyle.merge(style: TextStyle(color: look.fg(on: on), fontWeight: FontWeight.w600, fontSize: 13), child: child),
          ),
        ),
      ),
    );
  }
}

/// Bottom sheet in Mira's look: deep tonal surface (Material) or smoked
/// glass (Glass), full width in landscape.
Future<T?> showMiraSheet<T>(BuildContext context, WidgetBuilder builder, {bool wide = false}) {
  final look = MiraLook.of(context);
  return showModalBottomSheet<T>(
    context: context,
    backgroundColor: look.glass ? const Color(0xE61A1A1F) : look.scheme.surfaceContainerLow,
    barrierColor: Colors.black.withValues(alpha: look.glass ? 0.35 : 0.55),
    isScrollControlled: true,
    showDragHandle: true,
    shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(32))),
    constraints: wide ? const BoxConstraints(maxWidth: double.infinity) : const BoxConstraints(maxWidth: 760),
    builder: (c) => MiraLook(look: look, child: Builder(builder: builder)),
  );
}
