// Widget-style tiles: the Apple-like faces of now playing, clock, weather
// and Control Center controls. Each adapts to its size class:
//   S = about 2×2 cells, M = wide (4×2), L = big (4×4).

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'expand.dart' show Look, MorphView;
import 'fullscreen.dart' show skyFor;
import 'home.dart' show playerKey;
import 'theme.dart';

enum Size3 { s, m, l }

/// The size class of a widget laid out at [c].
Size3 sizeOf(BoxConstraints c) {
  final w = c.maxWidth, h = c.maxHeight;
  if (w > h * 1.45) return Size3.m;
  if (math.min(w, h) > 260) return Size3.l;
  return Size3.s;
}

/// Rebuilds [builder] at every minute boundary (or second, if [seconds]).
class Ticker extends StatefulWidget {
  const Ticker({super.key, required this.builder, this.seconds = false});
  final Widget Function(BuildContext, DateTime) builder;
  final bool seconds;
  @override
  State<Ticker> createState() => _TickerState();
}

class _TickerState extends State<Ticker> {
  Timer? _t;
  late DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _schedule();
  }

  void _schedule() {
    final n = clockNow();
    final wait = widget.seconds ? Duration(milliseconds: 1000 - n.millisecond) : Duration(seconds: 60 - n.second, milliseconds: -n.millisecond);
    _t = Timer(wait < const Duration(milliseconds: 20) ? const Duration(milliseconds: 20) : wait, () {
      if (!mounted) return;
      setState(() => _now = clockNow());
      _schedule();
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.builder(context, _now);
}


// ---- clock ----------------------------------------------------------------------------------

class WClock extends StatelessWidget {
  const WClock({super.key, required this.state});
  final DeckState state;

  /// The clock widget is the first frame of its own opening morph
  /// (digital when medium/large, analog when small).
  @override
  Widget build(BuildContext context) =>
      LayoutBuilder(builder: (context, c) => MorphView.rest(kind: 'clock', state: state, look: Look.widget, size: c.biggest));
}

// ---- weather ------------------------------------------------------------------------------

class WWeather extends StatelessWidget {
  const WWeather({super.key, required this.state});
  final DeckState state;

  /// The weather widget is the first frame of its own opening morph.
  @override
  Widget build(BuildContext context) =>
      LayoutBuilder(builder: (context, c) => MorphView.rest(kind: 'weather', state: state, look: Look.widget, size: c.biggest));
}

// ---- now playing ---------------------------------------------------------------------------

String playerName(String raw) => switch (playerKey(raw).toLowerCase()) {
  'cider' => 'Apple Music',
  'spotify' => 'Spotify',
  'firefox' => 'Firefox',
  'chromium' || 'chrome' => 'Chrome',
  'zen' => 'Zen',
  'brave' => 'Brave',
  'vlc' => 'VLC',
  'mpv' => 'mpv',
  _ => raw.isEmpty ? 'Player' : playerKey(raw)[0].toUpperCase() + playerKey(raw).substring(1),
};

String _t(int ms) {
  final s = ms ~/ 1000;
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

class WMusic extends StatefulWidget {
  const WMusic({super.key, required this.state, this.onSound, this.onQueue, this.artless = false});
  final DeckState state;
  final VoidCallback? onSound, onQueue;

  /// Everything but the album art (the opening morph moves the art itself).
  final bool artless;
  @override
  State<WMusic> createState() => _WMusicState();
}

class _WMusicState extends State<WMusic> {
  Color? _tint;
  String? _tintKey;

  DeckState get s => widget.state;

  void _sampleArt() {
    final key = s.nowPlaying?.artKey;
    if (key == _tintKey) return;
    _tintKey = key;
    final bytes = key == null ? null : s.art[key];
    if (bytes == null) {
      _tint = null;
      return;
    }
    artColor(key!, bytes).then((c) {
      if (mounted && _tintKey == key) setState(() => _tint = c);
    });
  }

  Widget _btn(IconData icon, VoidCallback onTap, double d, {double iconScale = 0.5, bool solid = false}) => _Press(
    onTap: () {
      HapticFeedback.selectionClick();
      onTap();
    },
    child: SizedBox.square(
      dimension: d,
      child: solid
          ? DecoratedBox(
              decoration: const BoxDecoration(color: Colors.white, shape: BoxShape.circle),
              child: Icon(icon, color: Colors.black, size: d * iconScale),
            )
          : Glass(
              shape: const CircleBorder(),
              child: Icon(icon, color: Colors.white, size: d * iconScale),
            ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    _sampleArt();
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    final img = bytes == null ? null : MemoryImage(bytes);
    // Artless: leave the art's place empty (only when there is art to move).
    final bare = widget.artless && img != null;
    final playing = np?.playing ?? false;
    return LayoutBuilder(
      builder: (context, c) {
        final size = sizeOf(c);
        final pad = math.min(c.maxWidth, c.maxHeight) * (size == Size3.l ? 0.055 : 0.09);
        Widget transport(double d) => Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            _btn(Icons.skip_previous_rounded, () => s.media('Previous'), d * 0.82),
            SizedBox(width: d * 0.28),
            _btn(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), d, iconScale: 0.52, solid: true),
            SizedBox(width: d * 0.28),
            _btn(Icons.skip_next_rounded, () => s.media('Next'), d * 0.82),
          ],
        );
        final title = np?.title ?? 'Not playing';
        final artist = np == null ? 'Play something on your PC' : np.artist;
        switch (size) {
          case Size3.l:
            return Surface(
              image: bare ? null : img,
              bare: bare,
              rich: true,
              glow: img == null ? (_tint ?? W.indigo) : null,
              glowAt: const Alignment(-0.6, -1.2),
              glowSize: 1.4,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  if (img == null) Center(child: Icon(Icons.music_note_rounded, color: W.ink4, size: c.maxHeight * 0.2)),
                  // Legibility: shade at the top, deeper at the bottom.
                  const IgnorePointer(
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        gradient: LinearGradient(
                          begin: Alignment.topCenter,
                          end: Alignment.bottomCenter,
                          stops: [0, 0.28, 0.55, 1],
                          colors: [Color(0x66000000), Color(0x00000000), Color(0x1A000000), Color(0xD9000000)],
                        ),
                      ),
                    ),
                  ),
                  Padding(
                    padding: EdgeInsets.all(pad),
                    child: Column(
                      children: [
                        Row(
                          children: [
                            Flexible(
                              child: Glass(
                                child: Padding(
                                  padding: const EdgeInsets.fromLTRB(5, 5, 16, 5),
                                  child: Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      ClipOval(
                                        child: SizedBox.square(
                                          dimension: 34,
                                          child: img == null ? const ColoredBox(color: W.raised) : Image(image: img, fit: BoxFit.cover, gaplessPlayback: true),
                                        ),
                                      ),
                                      const SizedBox(width: 10),
                                      Flexible(
                                        child: Column(
                                          mainAxisSize: MainAxisSize.min,
                                          crossAxisAlignment: CrossAxisAlignment.start,
                                          children: [
                                            Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                                            Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: Colors.white70)),
                                          ],
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                              ),
                            ),
                            if (widget.onSound != null) ...[const SizedBox(width: 8), _btn(Icons.speaker_group_rounded, widget.onSound!, 44, iconScale: 0.44)],
                            if (widget.onQueue != null) ...[const SizedBox(width: 8), _btn(Icons.queue_music_rounded, widget.onQueue!, 44, iconScale: 0.46)],
                          ],
                        ),
                        const Spacer(),
                        if (np != null) ...[_Progress(state: s), SizedBox(height: pad * 0.9)],
                        transport(math.min(58, c.maxHeight * 0.16)),
                      ],
                    ),
                  ),
                ],
              ),
            );
          case Size3.m:
            return Surface(
              rich: true,
              glow: _tint ?? W.indigo,
              glowAt: const Alignment(-1.2, 0),
              glowSize: 1.5,
              padding: EdgeInsets.all(pad),
              child: Row(
                children: [
                  AspectRatio(
                    aspectRatio: 1,
                    child: bare
                        ? const SizedBox.shrink()
                        : ClipRSuperellipse(
                      borderRadius: BorderRadius.circular(16),
                      child: img == null
                          ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
                          : Image(image: img, fit: BoxFit.cover, gaplessPlayback: true),
                    ),
                  ),
                  SizedBox(width: pad * 1.1),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        if (np != null) Text(playerName(np.player).toUpperCase(), style: W.eyebrow(10.5)),
                        const SizedBox(height: 4),
                        Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(16)),
                        Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(13)),
                        const Spacer(),
                        if (np != null) _Progress(state: s, times: false),
                        const SizedBox(height: 8),
                        transport(math.min(44, c.maxHeight * 0.24)),
                      ],
                    ),
                  ),
                ],
              ),
            );
          case Size3.s:
            return Surface(
              image: bare ? null : img,
              bare: bare,
              rich: true,
              glow: img == null ? (_tint ?? W.indigo) : null,
              shade: img == null ? 0 : 0.25,
              padding: EdgeInsets.all(pad),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Align(alignment: Alignment.topRight, child: _btn(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), 36, solid: true)),
                  const Spacer(),
                  Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(13.5)),
                  Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: Colors.white70)),
                ],
              ),
            );
        }
      },
    );
  }
}

/// Position and progress, advancing each second while playing (only this
/// repaints).
class _Progress extends StatefulWidget {
  const _Progress({required this.state, this.times = true});
  final DeckState state;
  final bool times;
  @override
  State<_Progress> createState() => _ProgressState();
}

class _ProgressState extends State<_Progress> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && (widget.state.nowPlaying?.playing ?? false)) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final np = widget.state.nowPlaying;
    final pos = np?.positionMs ?? 0, len = np?.lengthMs ?? 0;
    final f = len > 0 ? (pos / len).clamp(0.0, 1.0) : 0.0;
    final style = W.body(11.5, color: Colors.white70, weight: FontWeight.w500).copyWith(fontFeatures: const [FontFeature.tabularFigures()]);
    return RepaintBoundary(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.times) ...[
            Row(children: [Text(_t(pos), style: style), const Spacer(), Text('-${_t(math.max(0, len - pos))}', style: style)]),
            const SizedBox(height: 7),
          ],
          SizedBox(
            height: 4,
            child: LayoutBuilder(
              builder: (context, c) => Stack(
                children: [
                  Container(decoration: BoxDecoration(color: Colors.white24, borderRadius: BorderRadius.circular(2))),
                  AnimatedContainer(
                    duration: const Duration(milliseconds: 950),
                    width: c.maxWidth * f,
                    decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(2)),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

// ---- controls -------------------------------------------------------------------------------

/// Scales down under the finger with a soft spring back.
class _Press extends StatefulWidget {
  const _Press({required this.child, this.onTap});
  final Widget child;
  final VoidCallback? onTap;
  @override
  State<_Press> createState() => _PressState();
}

class _PressState extends State<_Press> {
  bool _down = false;
  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTapDown: (_) => setState(() => _down = true),
    onTapUp: (_) => setState(() => _down = false),
    onTapCancel: () => setState(() => _down = false),
    onTap: widget.onTap,
    child: AnimatedScale(
      scale: _down ? 0.88 : 1,
      duration: _down ? W.quick : W.medium,
      curve: _down ? Curves.easeOut : W.spring,
      child: widget.child,
    ),
  );
}

/// A Control Center control: a circle (1×1) or a pill (wider), white when on.
/// [onColor] tints the icon when on (orange mic, red speaker…).
class WControl extends StatelessWidget {
  const WControl({super.key, required this.icon, required this.label, required this.on, required this.pressed, this.onColor = Colors.black, this.sub, this.round});
  final IconData icon;
  final String label;
  final String? sub;
  final bool on, pressed;
  final Color onColor;

  /// A circle (a 1×1 control); null = when the space is square.
  final bool? round;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final d = math.min(c.maxWidth, c.maxHeight);
      final round = this.round ?? (c.maxWidth - c.maxHeight).abs() < 4;
      final fg = on ? onColor : Colors.white;
      final body = AnimatedContainer(
        duration: W.medium,
        curve: W.ease,
        decoration: ShapeDecoration(
          shape: round ? const CircleBorder() : RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(d / 2)),
          gradient: on
              ? const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Colors.white, Color(0xFFE9E9EE)])
              : const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)]),
          shadows: on ? [BoxShadow(color: Colors.white.withValues(alpha: 0.18), blurRadius: 18)] : const [],
        ),
        child: round
            ? Center(child: Icon(icon, color: fg, size: (d * 0.4).clamp(18, 40)))
            : Padding(
                padding: EdgeInsets.symmetric(horizontal: d * 0.18),
                child: Row(
                  children: [
                    Icon(icon, color: fg, size: (d * 0.38).clamp(18, 34)),
                    SizedBox(width: d * 0.16),
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14, color: on ? Colors.black : W.ink)),
                          if (sub != null) Text(sub!, maxLines: 1, style: W.body(12, color: on ? Colors.black54 : W.ink3)),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
      );
      return AnimatedScale(
        scale: pressed ? 0.9 : 1,
        duration: pressed ? W.quick : W.medium,
        curve: pressed ? Curves.easeOut : W.spring,
        child: round ? Center(child: SizedBox.square(dimension: d, child: body)) : body,
      );
    },
  );
}

// ---- system stats ---------------------------------------------------------------------------

String _bytes(num n) {
  const u = ['B', 'KB', 'MB', 'GB'];
  var v = n.toDouble();
  var i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return '${v.toStringAsFixed(v < 10 && i > 0 ? 1 : 0)} ${u[i]}';
}

/// CPU / memory / network: a big light number, a caps label, and (when
/// there's room) a sparkline over a glow in the metric's colour.
class WStat extends StatelessWidget {
  const WStat({super.key, required this.metric, required this.label, required this.state});
  final String metric, label;
  final DeckState state;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: state.statsTick,
    builder: (context, _) {
      final st = state.stats;
      var value = '–', unit = '', sub = label;
      var hist = const <double>[];
      double max = 100;
      var color = W.green;
      if (st != null) {
        switch (metric) {
          case 'cpu':
            final pct = (st['cpu_pct'] as num).toDouble();
            value = '${pct.round()}';
            unit = '%';
            final t = st['cpu_temp_c'];
            sub = t == null ? 'CPU' : 'CPU  ${(t as num).round()}°';
            hist = state.cpuHistory;
            color = pct > 80 ? W.red : (pct > 50 ? W.orange : W.green);
          case 'mem':
            value = '${((st['mem_used'] as num) / (st['mem_total'] as num) * 100).round()}';
            unit = '%';
            sub = 'Memory  ${_bytes(st['mem_used'])}';
            color = W.purple;
          case 'net':
            final parts = _bytes((st['net_rx_bps'] as num) + (st['net_tx_bps'] as num)).split(' ');
            value = parts.first;
            unit = ' ${parts.last}/s';
            sub = 'Network';
            hist = state.netHistory;
            max = hist.isEmpty ? 1 : hist.reduce(math.max).clamp(1, double.infinity);
            color = W.teal;
        }
      }
      return LayoutBuilder(
        builder: (context, c) {
          final short = c.maxHeight < 110;
          final pad = math.min(c.maxWidth, c.maxHeight) * (short ? 0.2 : 0.11);
          final number = FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(text: value, style: W.display(short ? 34 : (c.maxHeight * 0.3).clamp(36, 72))),
                  TextSpan(text: unit, style: W.display(short ? 16 : 22, color: W.ink3, weight: FontWeight.w400)),
                ],
              ),
            ),
          );
          if (short) {
            return Surface(
              glow: color,
              glowAt: const Alignment(-1.3, 0),
              glowStrength: 0.45,
              padding: EdgeInsets.symmetric(horizontal: pad, vertical: 8),
              child: Row(
                children: [
                  Expanded(child: Text(sub.split('  ').first.toUpperCase(), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(10.5))),
                  const SizedBox(width: 8),
                  Flexible(child: number),
                ],
              ),
            );
          }
          return Surface(
            glow: color,
            glowAt: const Alignment(0, 1.6),
            glowSize: 1.2,
            glowStrength: 0.55,
            child: Stack(
              children: [
                if (hist.length > 1)
                  Positioned.fill(top: c.maxHeight * 0.2, bottom: c.maxHeight * 0.42, child: CustomPaint(painter: _Spark(hist, max, color))),
                Padding(
                  padding: EdgeInsets.all(pad),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [Text(sub.toUpperCase(), style: W.eyebrow(11)), const Spacer(), number],
                  ),
                ),
              ],
            ),
          );
        },
      );
    },
  );
}

class _Spark extends CustomPainter {
  _Spark(this.values, this.max, this.color);
  final List<double> values;
  final double max;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    // A smooth curve (midpoint quadratic), not a zig-zag.
    Offset at(int i) => Offset(size.width * i / (values.length - 1), size.height * (1 - (values[i] / max).clamp(0.0, 1.0) * 0.8));
    final path = Path()..moveTo(at(0).dx, at(0).dy);
    for (var i = 1; i < values.length; i++) {
      final a = at(i - 1), b = at(i);
      final m = (a + b) / 2;
      path.quadraticBezierTo(a.dx, a.dy, m.dx, m.dy);
      if (i == values.length - 1) path.lineTo(b.dx, b.dy);
    }
    final fill = Path.from(path)
      ..lineTo(size.width, size.height)
      ..lineTo(0, size.height)
      ..close();
    canvas.drawPath(
      fill,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [color.withValues(alpha: 0.32), color.withValues(alpha: 0)],
        ).createShader(Offset.zero & size),
    );
    canvas.drawPath(
      path,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..strokeCap = StrokeCap.round,
    );
    final end = at(values.length - 1);
    canvas.drawCircle(end, 3.5, Paint()..color = color);
    canvas.drawCircle(end, 7, Paint()..color = color.withValues(alpha: 0.25));
  }

  @override
  bool shouldRepaint(covariant _Spark old) => true;
}

// ---- canvas -----------------------------------------------------------------------------------

/// The "Dynamic wallpaper" canvas: very dark, softly lit by the album art's
/// colour while music plays, else by the sky. Colour changes cross-fade.
class Wallpaper extends StatefulWidget {
  const Wallpaper({super.key, required this.state});
  final DeckState state;
  @override
  State<Wallpaper> createState() => _WallpaperState();
}

class _WallpaperState extends State<Wallpaper> {
  Color? _art;
  String? _key;

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final np = s.nowPlaying;
    final key = (np?.playing ?? false) ? np?.artKey : null;
    if (key != _key) {
      _key = key;
      final bytes = key == null ? null : s.art[key];
      if (bytes == null) {
        _art = null;
      } else {
        artColor(key!, bytes).then((c) {
          if (mounted && _key == key) setState(() => _art = c);
        });
      }
    }
    final sky = skyFor(s.weather);
    final a = _art ?? sky[0], b = _art == null ? sky[1] : HSLColor.fromColor(_art!).withHue((HSLColor.fromColor(_art!).hue + 40) % 360).toColor();
    return TweenAnimationBuilder<Color?>(
      tween: ColorTween(end: a),
      duration: const Duration(milliseconds: 1600),
      curve: Curves.easeInOut,
      builder: (context, ca, _) => TweenAnimationBuilder<Color?>(
        tween: ColorTween(end: b),
        duration: const Duration(milliseconds: 1600),
        curve: Curves.easeInOut,
        builder: (context, cb, _) => DecoratedBox(
          decoration: const BoxDecoration(color: Colors.black),
          child: Stack(
            fit: StackFit.expand,
            children: [
              DecoratedBox(
                decoration: BoxDecoration(
                  gradient: RadialGradient(
                    center: const Alignment(-0.9, -1.1),
                    radius: 1.3,
                    colors: [(ca ?? a).withValues(alpha: 0.34), (ca ?? a).withValues(alpha: 0)],
                  ),
                ),
              ),
              DecoratedBox(
                decoration: BoxDecoration(
                  gradient: RadialGradient(
                    center: const Alignment(1, 1.2),
                    radius: 1.2,
                    colors: [(cb ?? b).withValues(alpha: 0.26), (cb ?? b).withValues(alpha: 0)],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
