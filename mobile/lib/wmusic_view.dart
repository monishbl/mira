// The Widget style's music view, as one element: the same cover-flow
// stays mounted from the first frame of opening to the last of closing,
// the widget's transport row and progress glide into the full player's
// controls, and lyrics and the queue sit below (swipe up).

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/gestures.dart' show PointerDeviceKind, VelocityTracker;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'fullscreen.dart' show musicStageInsets;
import 'glance.dart' show CoverFlowStage, coverFlowRecall;
import 'theme.dart';
import 'wsheets.dart' show showSoundSheet;
import 'wweather.dart' show fxAwake;
import 'expand.dart' show saverOn;
import 'feedback.dart';
import 'zoom_morph.dart';

/// Any touch on the open music view (the controls show for 4 s after).
final musicTouch = ValueNotifier<int>(0);

/// Builds [build] once and hands back the very same widget until [listen]
/// fires or [deps] change, so a parent that rebuilds every frame of a morph
/// (the music view opening, paging to lyrics) doesn't rebuild this subtree
/// with it: Flutter skips a child whose widget is identical. The cover-flow
/// and the player capsule were rebuilt 60-120 times a second for nothing.
class Steady extends StatefulWidget {
  const Steady({super.key, required this.listen, this.deps, required this.build});
  final Listenable listen;
  final Object? deps;
  final WidgetBuilder build;
  @override
  State<Steady> createState() => _SteadyState();
}

class _SteadyState extends State<Steady> {
  Widget? _child;
  Object? _deps;

  void _changed() => setState(() => _child = null);

  @override
  void initState() {
    super.initState();
    widget.listen.addListener(_changed);
  }

  @override
  void didUpdateWidget(Steady old) {
    super.didUpdateWidget(old);
    if (old.listen != widget.listen) {
      old.listen.removeListener(_changed);
      widget.listen.addListener(_changed);
      _child = null;
    }
  }

  @override
  void dispose() {
    widget.listen.removeListener(_changed);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (_child == null || _deps != widget.deps) {
      _deps = widget.deps;
      _child = widget.build(context);
    }
    return _child!;
  }
}

double _s(double a, double b, double x) {
  final t = ((x - a) / (b - a)).clamp(0.0, 1.0);
  return t * t * (3 - 2 * t);
}

String _mmss(int ms) {
  final s = ms ~/ 1000;
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

// ---- pages ---------------------------------------------------------------------------------

/// Route-level pages under the morph: the cover-flow, then lyrics, then the
/// queue (vertical). Before it's fully open only the cover-flow exists and
/// nothing scrolls; pulling down on the cover-flow closes the view.
class MusicPages extends StatefulWidget {
  const MusicPages({super.key, required this.state, required this.controller, required this.p, required this.settled, required this.saver, required this.onPull, required this.onPullEnd});
  final DeckState state;
  final PageController controller;
  final double p;
  final bool settled, saver;
  final ValueChanged<double> onPull, onPullEnd;
  @override
  State<MusicPages> createState() => _MusicPagesState();
}

class _MusicPagesState extends State<MusicPages> {
  bool _pulling = false;
  double _pulled = 0;
  // The finger's measured speed (Android often reports none when a scroll
  // ends; a guessed speed made the close stall, then surge).
  final _vt = VelocityTracker.withKind(PointerDeviceKind.touch);

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final lyrics = s.currentLyrics;
    // Kept live while a pull is under way (else the drag is cut off mid-pull).
    final live = (widget.settled || _pulling) && !widget.saver;
    final entrance = _s(0.45, 1, widget.p);
    final settled = widget.settled;
    // Rebuilt only when what it shows changes (not every frame of the
    // morph: before 0.45 and once open, nothing here moves).
    final stage = Steady(
      listen: s,
      deps: (entrance, settled, live),
      build: (context) => SafeArea(
        child: Padding(
          padding: musicStageInsets,
          child: RepaintBoundary(
            child: IgnorePointer(
              ignoring: !live,
              // The morph draws the front cover while it flies.
              child: CoverFlowStage(state: s, entrance: entrance, hideFront: !settled, onInteract: () => musicTouch.value++),
            ),
          ),
        ),
      ),
    );
    final pages = <Widget>[
      stage,
      if (live && lyrics.isNotEmpty) LyricsPage(state: s),
      if (live) QueuePage(state: s),
    ];
    return NotificationListener<ScrollNotification>(
      onNotification: (n) {
        if (n.depth != 0) return false;
        if (n is OverscrollNotification && n.dragDetails != null && n.overscroll < 0) {
          _pulling = true;
          final dd = n.dragDetails!;
          if (dd.sourceTimeStamp != null) _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
          _pulled += -n.overscroll;
          widget.onPull(-n.overscroll);
        } else if (n is ScrollUpdateNotification && _pulling && n.dragDetails != null) {
          final dd = n.dragDetails!;
          if (dd.sourceTimeStamp != null) _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
          _pulled += -(n.scrollDelta ?? 0);
          widget.onPull(-(n.scrollDelta ?? 0));
        } else if (n is ScrollEndNotification && _pulling) {
          _pulling = false;
          final v = n.dragDetails?.primaryVelocity ?? (_pulled > 24 ? _vt.getVelocity().pixelsPerSecond.dy : 0.0);
          _pulled = 0;
          widget.onPullEnd(v);
        }
        return false;
      },
      child: PageView(
        controller: widget.controller,
        scrollDirection: Axis.vertical,
        physics: live ? const PageScrollPhysics() : const NeverScrollableScrollPhysics(),
        children: pages,
      ),
    );
  }
}

// ---- lyrics -----------------------------------------------------------------------------------

/// Apple Music-style lyrics: big bold lines over the blurred, darkened art;
/// the current line bright, the others dimmed; follows the song, can be
/// scrolled back, a tap jumps the song there.
class LyricsPage extends StatefulWidget {
  const LyricsPage({super.key, required this.state, this.compact = false});
  final DeckState state;

  /// The widget version: a few lines, no background.
  final bool compact;
  @override
  State<LyricsPage> createState() => _LyricsPageState();
}

class _LyricsPageState extends State<LyricsPage> {
  final _scroll = ScrollController();
  Timer? _tick;
  int _cur = -1;
  DateTime _userUntil = DateTime(0);
  final _keys = <GlobalKey>[];

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(milliseconds: 250), (_) => _follow());
  }

  @override
  void dispose() {
    _tick?.cancel();
    _scroll.dispose();
    super.dispose();
  }

  int _indexAt(List<Map<String, dynamic>> lines, int ms) {
    var i = -1;
    for (var k = 0; k < lines.length; k++) {
      if ((lines[k]['ms'] as num) <= ms + 250) i = k;
    }
    return i;
  }

  void _follow() {
    if (!mounted || !shownAt(context)) return;
    final s = widget.state;
    final lines = s.currentLyrics;
    final np = s.nowPlaying;
    if (lines.isEmpty || np == null) return;
    final pos = np.positionMs ?? 0, len = np.lengthMs ?? 0;
    final i = s.lyricsSynced ? _indexAt(lines, pos) : (len > 0 ? (pos / len * lines.length).floor().within(0, lines.length - 1) : 0);
    if (i == _cur) return;
    setState(() => _cur = i);
    if (DateTime.now().isBefore(_userUntil) || i < 0 || i >= _keys.length) return;
    final ctx = _keys[i].currentContext;
    if (ctx != null) Scrollable.ensureVisible(ctx, alignment: 0.35, duration: const Duration(milliseconds: 600), curve: W.ease);
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final lines = s.currentLyrics;
    final np = s.nowPlaying;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    while (_keys.length < lines.length) {
      _keys.add(GlobalKey());
    }
    final size = widget.compact ? 20.0 : 34.0;
    final list = NotificationListener<UserScrollNotification>(
      onNotification: (_) {
        _userUntil = DateTime.now().add(const Duration(seconds: 4));
        return false;
      },
      child: ListView.builder(
        controller: _scroll,
        padding: EdgeInsets.symmetric(vertical: widget.compact ? 30 : 140, horizontal: widget.compact ? 16 : 56),
        itemCount: lines.length,
        itemBuilder: (context, i) {
          final d = (i - _cur).abs();
          final on = i == _cur;
          final text = lines[i]['text'] as String;
          return GestureDetector(
            key: _keys[i],
            onTap: !s.lyricsSynced
                ? null
                : () {
                    Fb.tick();
                    s.media('Seek:${lines[i]['ms']}');
                  },
            child: Padding(
              padding: EdgeInsets.symmetric(vertical: widget.compact ? 3 : 8),
              child: AnimatedDefaultTextStyle(
                duration: const Duration(milliseconds: 380),
                curve: W.ease,
                style: W.title(size, color: Colors.white.withValues(alpha: on ? 1 : (d == 1 ? 0.42 : 0.26)), weight: FontWeight.w700).copyWith(height: 1.18),
                child: ImageFiltered(
                  // Lines away from the current one soften a little.
                  imageFilter: ui.ImageFilter.blur(sigmaX: on || widget.compact ? 0 : math.min(1.6, d * 0.5), sigmaY: on || widget.compact ? 0 : math.min(1.6, d * 0.5)),
                  child: Text(text.isEmpty ? '♪' : text),
                ),
              ),
            ),
          );
        },
      ),
    );
    if (widget.compact) return list;
    return Stack(
      fit: StackFit.expand,
      children: [
        if (bytes != null) _BlurredArt(bytes: bytes),
        ColoredBox(color: Colors.black.withValues(alpha: bytes == null ? 0.9 : 0.55)),
        list,
      ],
    );
  }
}

/// The cover, heavily blurred, filling the lyrics' background. Blurred once
/// per song into a 64 px image and stretched, instead of a sigma-60 blur
/// over the whole screen redone at every frame the lyrics scrolled or
/// changed line. A blur that wide leaves nothing a 64 px copy can't hold.
class _BlurredArt extends StatefulWidget {
  const _BlurredArt({required this.bytes});
  final Uint8List bytes;
  @override
  State<_BlurredArt> createState() => _BlurredArtState();
}

class _BlurredArtState extends State<_BlurredArt> {
  static const _px = 64;
  ui.Image? _img;
  double _side = 0; // the cover's on-screen side it was blurred for
  int _job = 0;

  @override
  void didUpdateWidget(_BlurredArt old) {
    super.didUpdateWidget(old);
    if (!identical(old.bytes, widget.bytes)) _side = 0; // a new song: again
  }

  Future<void> _make(double side) async {
    final job = ++_job;
    _side = side;
    try {
      final codec = await ui.instantiateImageCodec(widget.bytes, targetWidth: _px, targetHeight: _px);
      final frame = await codec.getNextFrame();
      codec.dispose();
      final src = frame.image;
      if (!mounted || job != _job) {
        src.dispose();
        return;
      }
      // Sigma 60 on screen is 60 / (side / 64) in the small image.
      final sigma = 60 * _px / side;
      final rec = ui.PictureRecorder();
      Canvas(rec).drawImage(src, Offset.zero, Paint()..imageFilter = ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma, tileMode: TileMode.clamp));
      final pic = rec.endRecording();
      final out = pic.toImageSync(_px, _px);
      pic.dispose();
      src.dispose();
      setState(() {
        _img?.dispose();
        _img = out;
      });
    } catch (_) {}
  }

  @override
  void dispose() {
    _job++;
    _img?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      // BoxFit.cover: the square cover's side is the longer screen side.
      final side = math.max(c.maxWidth, c.maxHeight);
      if (side.isFinite && side > 0 && (side - _side).abs() > 1) {
        final s = side;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted && (s - _side).abs() > 1) _make(s);
        });
      }
      final img = _img;
      return img == null ? const SizedBox.expand() : RawImage(image: img, fit: BoxFit.cover, filterQuality: FilterQuality.medium);
    },
  );
}

// ---- queue ------------------------------------------------------------------------------------

class QueuePage extends StatelessWidget {
  const QueuePage({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final items = ((state.feeds['queue']?['items'] as List?) ?? const []).cast<Map>();
    final cur = items.indexWhere((q) => q['accent'] == 'green');
    final next = cur >= 0 ? items.skip(cur + 1).toList() : items;
    return ColoredBox(
      color: Colors.black,
      child: SafeArea(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(48, 28, 48, 16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text('UP NEXT', style: W.eyebrow(12)),
              const SizedBox(height: 12),
              Expanded(
                child: next.isEmpty
                    ? Center(child: Text('Nothing queued', style: W.body(14, color: W.ink3)))
                    : GridView.extent(
                        maxCrossAxisExtent: 420,
                        childAspectRatio: 5,
                        mainAxisSpacing: 10,
                        crossAxisSpacing: 16,
                        children: [
                          for (final q in next)
                            GestureDetector(
                              onTap: q['tap'] == null ? null : () => state.feedTap('queue', q['tap'] as String),
                              child: Row(
                                children: [
                                  ClipRSuperellipse(
                                    borderRadius: BorderRadius.circular(8),
                                    child: SizedBox.square(
                                      dimension: 48,
                                      child: q['image'] == null
                                          ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
                                          : _coverOr(state.cover(q['image'] as String)),
                                    ),
                                  ),
                                  const SizedBox(width: 12),
                                  Expanded(
                                    child: Column(
                                      mainAxisAlignment: MainAxisAlignment.center,
                                      crossAxisAlignment: CrossAxisAlignment.start,
                                      children: [
                                        Text('${q['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(15)),
                                        Text('${q['sub'] ?? ''}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12.5, color: W.ink3)),
                                      ],
                                    ),
                                  ),
                                ],
                              ),
                            ),
                        ],
                      ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Nudge every cover-flow back to the playing song, quickly (on close).
void recallCovers() => coverFlowRecall.fire();

// ---- music widgets ------------------------------------------------------------------------------

/// The widget for a MusicView tile.
Widget musicView(String view, DeckState s) => switch (view) {
  'vinyl' => WVinyl(state: s),
  'visualizer' => WVisualizer(state: s),
  'lyrics' => WLyrics(state: s),
  'upnext' => WUpNext(state: s),
  _ => const SizedBox.shrink(),
};

NowPlaying? _np(DeckState s) => (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;

ImageProvider? _art(DeckState s) {
  final np = _np(s);
  final b = np?.artKey == null ? null : s.art[np!.artKey];
  return b == null ? null : artImage(b);
}

Widget _titleBlock(NowPlaying? np, {double size = 15}) => Column(
  crossAxisAlignment: CrossAxisAlignment.start,
  mainAxisSize: MainAxisSize.min,
  children: [
    Text(np?.title ?? 'Not playing', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(size)),
    Text(np?.artist ?? 'Play something on your PC', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(size - 2.5, color: W.ink3)),
  ],
);

Widget _miniTransport(DeckState s, double d) {
  final playing = s.nowPlaying?.playing ?? false;
  Widget b(IconData i, String cmd, {bool solid = false}) => GestureDetector(
    onTap: () {
      Fb.tick();
      s.media(cmd);
    },
    child: Container(
      width: d,
      height: d,
      decoration: BoxDecoration(shape: BoxShape.circle, color: solid ? Colors.white : W.control),
      child: Icon(i, size: d * 0.5, color: solid ? Colors.black : Colors.white),
    ),
  );
  return Row(
    mainAxisSize: MainAxisSize.min,
    children: [
      b(Icons.skip_previous_rounded, 'Previous'),
      SizedBox(width: d * 0.25),
      b(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, 'PlayPause', solid: true),
      SizedBox(width: d * 0.25),
      b(Icons.skip_next_rounded, 'Next'),
    ],
  );
}

/// A record on a deck: the album art is its label; it spins while playing
/// (Widget effects on) and eases to a stop on pause; the tonearm rests on it.
class WVinyl extends StatefulWidget implements SelfZooming {
  const WVinyl({super.key, required this.state});
  final DeckState state;
  @override
  State<WVinyl> createState() => _WVinylState();
}

class _WVinylState extends State<WVinyl> {
  // Spin with inertia: speeds up to 33⅓ rpm on play, coasts down on pause.
  // A 30 fps timer, not a per-refresh animation (that redrew the whole
  // screen 90+ times a second).
  final _spin = _Spinner();
  double _angle = 0, _speed = 0;

  void _step() {
    final playing = widget.state.nowPlaying?.playing ?? false;
    final target = playing && look.effects && fxAwake.value && !saverOn ? 2 * math.pi * 33.3 / 60 : 0.0;
    const dt = 1 / 30; // one timer tick (deterministic, and what's drawn)
    _speed += (target - _speed) * math.min(1, dt * 2.2);
    _angle = (_angle + _speed * dt) % (2 * math.pi);
    if (target == 0 && _speed < 0.01) {
      _speed = 0;
      _spin.stop();
    }
    setState(() {});
  }

  void _sync() {
    final playing = widget.state.nowPlaying?.playing ?? false;
    if (playing && look.effects && fxAwake.value && !saverOn && !_spin.isAnimating) {
      _spin.start(_step);
    }
  }

  @override
  void initState() {
    super.initState();
    widget.state.addListener(_sync);
    fxAwake.addListener(_sync);
    _sync();
  }

  @override
  void dispose() {
    widget.state.removeListener(_sync);
    fxAwake.removeListener(_sync);
    _spin.stop();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final np = _np(s);
    final art = _art(s);
    final playing = np?.playing ?? false;
    final zoom = ZoomMorph.of(context);
    return LayoutBuilder(
      builder: (context, c) {
        // At rest: one layout. Zooming (see [ZoomMorph]): the record is the
        // same one all the way, moving and growing from its Home place to
        // the full view's; the song and its buttons come in beside it.
        final l = zoom == null ? Between.rest(_VinylLay(c.biggest)) : Between(_VinylLay(zoom.from), _VinylLay(zoom.to), zoom.t.clamp(0.0, 1.0));
        final rec = l.r((l) => l.record);
        final d = rec.width;
        final record = SizedBox.square(
          dimension: d,
          child: Stack(
            children: [
              Transform.rotate(angle: _angle, child: CustomPaint(painter: _Record(), size: Size.square(d), child: Center(
                child: ClipOval(
                  child: SizedBox.square(
                    dimension: d * 0.38,
                    child: art == null ? const ColoredBox(color: Color(0xFF8E2DE2)) : Image(image: art, fit: BoxFit.cover, gaplessPlayback: true),
                  ),
                ),
              ))),
              // The spindle and the tonearm (swings in when playing).
              Center(child: Container(width: d * 0.035, height: d * 0.035, decoration: const BoxDecoration(color: Color(0xFFDADADF), shape: BoxShape.circle))),
              Positioned.fill(
                child: TweenAnimationBuilder<double>(
                  tween: Tween(end: playing ? 1 : 0),
                  duration: const Duration(milliseconds: 900),
                  curve: W.ease,
                  builder: (context, v, _) => CustomPaint(painter: _Tonearm(v)),
                ),
              ),
            ],
          ),
        );
        // The song and its buttons: laid out at the size of the layout that
        // has them (never re-flowed while it moves), beside the record.
        final shown = l.shown((l) => l.wide);
        final side = l.b.wide ? l.b : l.a;
        final both = l.a.wide && l.b.wide;
        final info = shown < 0.001
            ? null
            : Positioned(
                left: rec.right + l.d((l) => l.pad) * 1.2,
                top: 0,
                bottom: 0,
                width: both ? l.d((l) => l.sideWidth) : side.sideWidth,
                child: Opacity(
                  opacity: shown,
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      _titleBlock(np, size: 16),
                      SizedBox(height: both ? l.d((l) => l.pad) : side.pad),
                      _miniTransport(s, both ? l.d((l) => l.button) : side.button),
                    ],
                  ),
                ),
              );
        return Surface(
          rich: true,
          glow: const Color(0xFF8E2DE2),
          glowAt: const Alignment(-0.6, 1.3),
          child: Stack(
            children: [
              Positioned.fromRect(rect: rec, child: record),
              ?info,
            ],
          ),
        );
      },
    );
  }
}

/// Where the vinyl's parts go in a box of [size]: square, the record in
/// the middle; wide, the record at the left with the song beside it.
class _VinylLay {
  _VinylLay(this.size)
    : wide = size.width > size.height * 1.45,
      pad = size.shortestSide * 0.09;
  final Size size;
  final bool wide;
  final double pad;

  Rect get record {
    final d = (wide ? size.height : size.shortestSide) - pad * 2;
    return wide ? Rect.fromLTWH(pad, (size.height - d) / 2, d, d) : Rect.fromCenter(center: size.center(Offset.zero), width: d, height: d);
  }

  double get sideWidth => math.max(0, size.width - record.right - pad * 2.2);
  double get button => math.min(42, size.height * 0.22);
}

class _Record extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero), r = size.shortestSide / 2;
    canvas.drawCircle(c, r, Paint()..shader = const RadialGradient(colors: [Color(0xFF1B1B1E), Color(0xFF0B0B0C), Color(0xFF151517)], stops: [0.2, 0.8, 1]).createShader(Rect.fromCircle(center: c, radius: r)));
    // Grooves.
    for (var k = 0.42; k < 0.98; k += 0.035) {
      canvas.drawCircle(c, r * k, Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 0.6
        ..color = Colors.white.withValues(alpha: 0.05));
    }
    // A sheen that turns with the record (it's drawn rotated).
    canvas.drawArc(Rect.fromCircle(center: c, radius: r * 0.82), -0.9, 0.7, false, Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = r * 0.5
      ..shader = SweepGradient(colors: [Colors.white.withValues(alpha: 0), Colors.white.withValues(alpha: 0.07), Colors.white.withValues(alpha: 0)]).createShader(Rect.fromCircle(center: c, radius: r)));
  }

  @override
  bool shouldRepaint(_Record old) => false;
}

class _Tonearm extends CustomPainter {
  _Tonearm(this.v);
  final double v;

  @override
  void paint(Canvas canvas, Size size) {
    final pivot = Offset(size.width * 0.96, size.height * 0.06);
    // Resting beside the record; playing, on the outer grooves.
    final a = lerp(1.68, 2.02, v);
    final tip = pivot + Offset(math.cos(a), math.sin(a)) * size.width * 0.52;
    final p = Paint()
      ..color = const Color(0xFFCFCFD4)
      ..strokeWidth = size.width * 0.022
      ..strokeCap = StrokeCap.round;
    canvas.drawLine(pivot, tip, p);
    canvas.drawCircle(pivot, size.width * 0.045, Paint()..color = const Color(0xFF8A8A90));
    canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromCenter(center: tip, width: size.width * 0.07, height: size.width * 0.05), const Radius.circular(2)), Paint()..color = const Color(0xFFE8E8EC));
  }

  static double lerp(double a, double b, double t) => a + (b - a) * t;

  @override
  bool shouldRepaint(_Tonearm old) => old.v != v;
}

/// Bars that follow the PC's actual sound (16 bands), tinted by the art.
class WVisualizer extends StatefulWidget {
  const WVisualizer({super.key, required this.state});
  final DeckState state;
  @override
  State<WVisualizer> createState() => _WVisualizerState();
}

class _WVisualizerState extends State<WVisualizer> {
  Color? _tint;
  String? _key;

  @override
  void initState() {
    super.initState();
    widget.state.watchLevels(true);
  }

  @override
  void dispose() {
    widget.state.watchLevels(false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final np = _np(s);
    final key = np?.artKey;
    if (key != _key) {
      _key = key;
      final b = key == null ? null : s.art[key];
      if (b != null) {
        artColor(key!, b).then((c) {
          if (mounted && _key == key) setState(() => _tint = c);
        });
      }
    }
    final tint = _tint ?? W.teal;
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.1;
        return Surface(
          rich: true,
          glow: tint,
          glowAt: const Alignment(0, 1.4),
          glowSize: 1.2,
          padding: EdgeInsets.all(pad),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _titleBlock(np, size: 14.5),
              SizedBox(height: pad * 0.6),
              Expanded(
                child: RepaintBoundary(
                  child: ValueListenableBuilder<List<double>>(
                    valueListenable: s.levels,
                    builder: (context, bands, _) => CustomPaint(painter: _Bars(np?.playing == true ? bands : const [], tint), child: const SizedBox.expand()),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _Bars extends CustomPainter {
  _Bars(this.bands, this.tint);
  final List<double> bands;
  final Color tint;

  @override
  void paint(Canvas canvas, Size size) {
    const n = 16;
    final gap = size.width / n * 0.35;
    final w = (size.width - gap * (n - 1)) / n;
    final top = HSLColor.fromColor(tint).withLightness(0.72).toColor();
    for (var i = 0; i < n; i++) {
      final v = i < bands.length ? bands[i] : 0.0;
      final h = math.max(w, size.height * v);
      final r = RRect.fromRectAndRadius(Rect.fromLTWH(i * (w + gap), size.height - h, w, h), Radius.circular(w / 2));
      canvas.drawRRect(r, Paint()..shader = LinearGradient(begin: Alignment.bottomCenter, end: Alignment.topCenter, colors: [tint, top]).createShader(r.outerRect));
    }
  }

  @override
  bool shouldRepaint(_Bars old) => old.bands != bands || old.tint != tint;
}

/// The current lyric lines; falls back to the now-playing face when the
/// song has no lyrics.
class WLyrics extends StatelessWidget {
  const WLyrics({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    if (state.currentLyrics.isEmpty) {
      return _fallback(state);
    }
    final art = _art(state);
    return Surface(
      rich: true,
      image: art,
      shade: art == null ? 0 : 0.72,
      glow: art == null ? W.purple : null,
      child: Stack(
        fit: StackFit.expand,
        children: [
          Positioned(left: 16, top: 12, right: 16, child: Text('LYRICS', style: W.eyebrow(10.5, color: W.ink3))),
          Padding(padding: const EdgeInsets.only(top: 22), child: LyricsPage(state: state, compact: true)),
        ],
      ),
    );
  }
}

Widget _fallback(DeckState s) => _FallbackFace(state: s);

class _FallbackFace extends StatelessWidget {
  const _FallbackFace({required this.state});
  final DeckState state;
  @override
  Widget build(BuildContext context) {
    final np = _np(state);
    final art = _art(state);
    return Surface(
      rich: true,
      image: art,
      shade: art == null ? 0 : 0.35,
      glow: art == null ? W.indigo : null,
      padding: const EdgeInsets.all(16),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [const Spacer(), _titleBlock(np), const SizedBox(height: 4), Text('No lyrics for this song', style: W.body(11.5, color: W.ink3))]),
    );
  }
}

/// Up next: the queue as covers you can tap to play.
class WUpNext extends StatelessWidget {
  const WUpNext({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final items = ((state.feeds['queue']?['items'] as List?) ?? const []).cast<Map>();
    final cur = items.indexWhere((q) => q['accent'] == 'green');
    final next = (cur >= 0 ? items.skip(cur + 1) : items).toList();
    return LayoutBuilder(
      builder: (context, c) {
        final pad = c.biggest.shortestSide * 0.1;
        final wide = c.maxWidth > c.maxHeight * 1.45;
        Widget cover(Map q, double d) => ClipRSuperellipse(
          borderRadius: BorderRadius.circular(d * 0.16),
          child: SizedBox.square(
            dimension: d,
            child: q['image'] == null
                ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
                : _coverOr(state.cover(q['image'] as String)),
          ),
        );
        return Surface(
          glow: W.purple,
          glowAt: const Alignment(1.2, -1.2),
          padding: EdgeInsets.all(pad),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text('UP NEXT', style: W.eyebrow(11)),
              SizedBox(height: pad * 0.6),
              Expanded(
                child: next.isEmpty
                    ? Center(child: Text('Nothing queued', style: W.body(13, color: W.ink3)))
                    : wide
                    ? LayoutBuilder(
                        // As many covers as truly fit.
                        builder: (context, cc) => Row(
                        children: [
                          for (final q in next.take((cc.maxWidth / (c.maxHeight * 0.48 + pad * 0.6)).floor().clamp(1, 6)))
                            Padding(
                              padding: EdgeInsets.only(right: pad * 0.6),
                              child: GestureDetector(
                                onTap: q['tap'] == null ? null : () => state.feedTap('queue', q['tap'] as String),
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: [
                                    cover(q, c.maxHeight * 0.48),
                                    const SizedBox(height: 5),
                                    SizedBox(width: c.maxHeight * 0.48, child: Text('${q['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: W.ink, weight: FontWeight.w600))),
                                  ],
                                ),
                              ),
                            ),
                        ],
                      ),
                      )
                    : ListView(
                        padding: EdgeInsets.zero,
                        children: [
                          for (final q in next)
                            GestureDetector(
                              onTap: q['tap'] == null ? null : () => state.feedTap('queue', q['tap'] as String),
                              child: Padding(
                                padding: const EdgeInsets.only(bottom: 10),
                                child: Row(
                                  children: [
                                    cover(q, 40),
                                    const SizedBox(width: 10),
                                    Expanded(
                                      child: Column(
                                        crossAxisAlignment: CrossAxisAlignment.start,
                                        children: [
                                          Text('${q['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(13.5)),
                                          Text('${q['sub'] ?? ''}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: W.ink3)),
                                        ],
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ),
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

// ---- the player capsule ------------------------------------------------------------------

/// The full player's one control: a floating glass capsule — transport,
/// the song (tap: back to it in the cover-flow; slide along it to scrub)
/// and like · sound. Rises on any touch, sinks after 4 s; hidden in the
/// screensaver.
class MusicCapsule extends StatefulWidget {
  const MusicCapsule({super.key, required this.state, this.saver = false});
  final DeckState state;
  final bool saver;
  @override
  State<MusicCapsule> createState() => _MusicCapsuleState();
}

class _MusicCapsuleState extends State<MusicCapsule> {
  bool _shown = true;
  Timer? _hide, _tick;
  double? _scrub; // 0..1 while sliding along the song

  @override
  void initState() {
    super.initState();
    musicTouch.addListener(_touched);
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && _shown && shownAt(context) && (widget.state.nowPlaying?.playing ?? false)) setState(() {});
    });
    _touched();
  }

  @override
  void dispose() {
    musicTouch.removeListener(_touched);
    _hide?.cancel();
    _tick?.cancel();
    super.dispose();
  }

  void _touched() {
    if (!mounted || widget.saver) return;
    if (!_shown) setState(() => _shown = true);
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 4), () {
      if (mounted && _scrub == null) setState(() => _shown = false);
    });
  }

  Widget _btn(IconData i, VoidCallback onTap, {double size = 24, bool on = false}) => IconButton(
    onPressed: () {
      Fb.tick();
      musicTouch.value++;
      onTap();
    },
    iconSize: size,
    color: on ? Colors.white : Colors.white.withValues(alpha: 0.9),
    icon: Icon(i),
  );

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final len = np?.lengthMs ?? 0, pos = np?.positionMs ?? 0;
    final f = _scrub ?? (len > 0 ? (pos / len).clamp(0.0, 1.0) : 0.0);
    final shown = _shown && !widget.saver;
    final capsule = Glass(
      tint: const Color(0x2EFFFFFF),
      child: Container(
        decoration: ShapeDecoration(shape: StadiumBorder(side: BorderSide(color: Colors.white.withValues(alpha: 0.16)))),
        child: SizedBox(
        height: 66,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8),
          child: Row(
            children: [
              _btn(Icons.skip_previous_rounded, () => s.media('Previous')),
              // Play/pause: the one solid button.
              GestureDetector(
                onTap: () {
                  Fb.tick();
                  musicTouch.value++;
                  s.media('PlayPause');
                },
                child: Container(
                  width: 48,
                  height: 48,
                  decoration: const BoxDecoration(color: Colors.white, shape: BoxShape.circle),
                  child: Icon(np?.playing == true ? Icons.pause_rounded : Icons.play_arrow_rounded, color: Colors.black, size: 28),
                ),
              ),
              _btn(Icons.skip_next_rounded, () => s.media('Next')),
              const SizedBox(width: 8),
              // The song: tap returns the cover-flow to it; slide to scrub.
              Expanded(
                child: LayoutBuilder(
                  builder: (context, c) => GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: () {
                      Fb.tick();
                      musicTouch.value++;
                      recallCovers();
                    },
                    onHorizontalDragStart: len > 0 ? (_) => setState(() => _scrub = f) : null,
                    onHorizontalDragUpdate: len > 0
                        ? (d) {
                            musicTouch.value++;
                            setState(() => _scrub = ((_scrub ?? f) + d.delta.dx / c.maxWidth).clamp(0.0, 1.0));
                          }
                        : null,
                    onHorizontalDragEnd: len > 0
                        ? (_) {
                            s.media('Seek:${((_scrub ?? f) * len).round()}');
                            setState(() => _scrub = null);
                            _touched();
                          }
                        : null,
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.center,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          _scrub != null ? '${_mmss((f * len).round())} / ${_mmss(len)}' : (np?.title ?? 'Not playing'),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: W.body(14, weight: FontWeight.w600).copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
                        ),
                        const SizedBox(height: 1),
                        Text(np?.artist ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: Colors.white60)),
                        const SizedBox(height: 7),
                        // Progress: thickens while scrubbing.
                        AnimatedContainer(
                          duration: W.quick,
                          height: _scrub != null ? 6 : 3,
                          decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.18), borderRadius: BorderRadius.circular(3)),
                          alignment: Alignment.centerLeft,
                          child: FractionallySizedBox(
                            widthFactor: f,
                            child: Container(decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(3))),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              if (s.liked != null) _btn(s.liked! ? Icons.favorite_rounded : Icons.favorite_border_rounded, () => s.media('Like:${!s.liked!}'), size: 22, on: s.liked!),
              _btn(Icons.volume_up_rounded, () => showSoundSheet(context, s), size: 22),
            ],
          ),
        ),
      ),
      ),
    );
    final bar = Align(
      alignment: Alignment.bottomCenter,
      child: SafeArea(
        minimum: const EdgeInsets.only(bottom: 14),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 640),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 24),
            child: IgnorePointer(
              ignoring: !shown,
              child: AnimatedSlide(
                offset: shown ? Offset.zero : const Offset(0, 0.6),
                duration: const Duration(milliseconds: 380),
                curve: W.ease,
                child: AnimatedOpacity(opacity: shown ? 1 : 0, duration: const Duration(milliseconds: 260), child: capsule),
              ),
            ),
          ),
        ),
      ),
    );
    return Stack(
      fit: StackFit.expand,
      children: [
        // A soft shade rises with the capsule so it reads over any cover.
        Positioned(
          left: 0,
          right: 0,
          bottom: 0,
          height: 170,
          child: IgnorePointer(
            child: AnimatedOpacity(
              opacity: shown ? 1 : 0,
              duration: const Duration(milliseconds: 300),
              child: const DecoratedBox(
                decoration: BoxDecoration(gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x00000000), Color(0xB0000000)])),
              ),
            ),
          ),
        ),
        bar,
      ],
    );
  }
}


/// A 30 fps repeating callback (for spins that needn't follow every refresh).
class _Spinner {
  Timer? _t;
  bool get isAnimating => _t != null;
  void start(VoidCallback tick) => _t ??= Timer.periodic(const Duration(microseconds: 33333), (_) => tick());
  void stop() {
    _t?.cancel();
    _t = null;
  }
}

/// A queue cover, or the plain tile while the PC hasn't sent it yet.
Widget _coverOr(ImageProvider? img) => img == null
    ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
    : Image(image: img, fit: BoxFit.cover, gaplessPlayback: true, errorBuilder: (_, _, _) => const ColoredBox(color: W.raised));
