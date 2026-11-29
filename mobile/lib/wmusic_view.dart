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
import 'fullscreen.dart' show hhmm, musicStageInsets;
import 'glance.dart' show CoverFlowStage, coverFlowRecall;
import 'theme.dart';
import 'wsheets.dart' show showSoundSheet;
import 'wweather.dart' show fxAwake;
import 'expand.dart' show saverOn;

/// Any touch on the open music view (the controls show for 4 s after).
final musicTouch = ValueNotifier<int>(0);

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
    final stage = SafeArea(
      child: Padding(
        padding: musicStageInsets,
        child: RepaintBoundary(
          child: IgnorePointer(
            ignoring: !live,
            // The morph draws the front cover while it flies.
            child: CoverFlowStage(state: s, entrance: entrance, hideFront: !widget.settled, onInteract: () => musicTouch.value++),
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
    if (!mounted) return;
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
                    HapticFeedback.selectionClick();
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
        if (bytes != null)
          ImageFiltered(
            imageFilter: ui.ImageFilter.blur(sigmaX: 60, sigmaY: 60),
            child: Image(image: ResizeImage(MemoryImage(bytes), width: 64, height: 64), fit: BoxFit.cover, gaplessPlayback: true),
          ),
        ColoredBox(color: Colors.black.withValues(alpha: bytes == null ? 0.9 : 0.55)),
        list,
      ],
    );
  }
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
                                          : Image(image: state.cover(q['image'] as String), fit: BoxFit.cover, gaplessPlayback: true, errorBuilder: (_, _, _) => const ColoredBox(color: W.raised)),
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

// ---- controls that morph ---------------------------------------------------------------------

/// The music widget's transport and progress, gliding into the full
/// player's controls (and back). Fully open they show on touch and fade
/// after 4 s; shuffle / repeat / like / sound arrive there.
class MusicControls extends StatefulWidget {
  const MusicControls({super.key, required this.state, required this.F, required this.A, required this.t, required this.x, required this.live, required this.saver});
  final DeckState state;
  final Size F;
  final Rect A;
  final double t, x;
  final bool live, saver;
  @override
  State<MusicControls> createState() => _MusicControlsState();
}

class _MusicControlsState extends State<MusicControls> {
  bool _shown = true;
  Timer? _hide, _tick;
  double? _scrub; // 0..1 while dragging the bar

  @override
  void initState() {
    super.initState();
    musicTouch.addListener(_touched);
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && (widget.state.nowPlaying?.playing ?? false) && widget.t > 0.01) setState(() {});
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
    if (!mounted) return;
    if (!_shown) setState(() => _shown = true);
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 4), () {
      if (mounted && _scrub == null) setState(() => _shown = false);
    });
  }

  @override
  void didUpdateWidget(MusicControls old) {
    super.didUpdateWidget(old);
    if (!old.live && widget.live) _touched(); // just opened: show, then fade
  }

  Positioned _at(Rect a, Rect b, double t, Widget child, {double opacity = 1}) {
    final r = Rect.lerp(a, b, t)!;
    return Positioned.fromRect(rect: r, child: Opacity(opacity: opacity.clamp(0.0, 1.0), child: child));
  }

  Widget _btn(IconData icon, VoidCallback onTap, {bool solid = false, bool on = false}) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: () {
      HapticFeedback.selectionClick();
      musicTouch.value++;
      onTap();
    },
    child: LayoutBuilder(
      builder: (context, c) {
        final d = c.biggest.shortestSide;
        return Center(
          child: Container(
            width: d,
            height: d,
            decoration: BoxDecoration(shape: BoxShape.circle, color: solid ? Colors.white : Colors.black.withValues(alpha: on ? 0 : 0.36)),
            child: Icon(icon, size: d * (solid ? 0.52 : 0.5), color: solid ? Colors.black : (on ? W.green : Colors.white)),
          ),
        );
      },
    ),
  );

  @override
  Widget build(BuildContext context) {
    final s = widget.state, F = widget.F, A = widget.A, t = widget.t;
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final playing = np?.playing ?? false;
    if (widget.saver) {
      // The screensaver: only a small clock at the bottom.
      return Stack(
        children: [
          Positioned(
            left: A.left,
            width: A.width,
            top: A.bottom - 40,
            child: Opacity(
              opacity: _s(0.6, 1, t),
              child: Text(hhmm(clockNow()), textAlign: TextAlign.center, style: W.body(17, color: Colors.white70, weight: FontWeight.w300).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
            ),
          ),
        ],
      );
    }
    // On Home (large widget): the transport row at the bottom, the bar above.
    final large = !(F.width > F.height * 1.45) && F.shortestSide > 260;
    final pad = F.shortestSide * (large ? 0.055 : 0.09);
    final d0 = math.min(58.0, F.height * 0.16);
    final rowY = F.height - pad - d0;
    final cx0 = F.width / 2;
    final prev0 = Rect.fromCenter(center: Offset(cx0 - d0 * 0.5 - d0 * 0.28 - d0 * 0.41, rowY + d0 / 2), width: d0 * 0.82, height: d0 * 0.82);
    final play0 = Rect.fromCenter(center: Offset(cx0, rowY + d0 / 2), width: d0, height: d0);
    final next0 = Rect.fromCenter(center: Offset(cx0 + d0 * 0.5 + d0 * 0.28 + d0 * 0.41, rowY + d0 / 2), width: d0 * 0.82, height: d0 * 0.82);
    final bar0 = Rect.fromLTWH(pad, rowY - pad * 0.9 - 27, F.width - 2 * pad, 27);
    // Fully open: a player bar across the bottom.
    const d1 = 62.0;
    final row1 = A.bottom - 22 - d1;
    final cx1 = A.center.dx;
    final prev1 = Rect.fromCenter(center: Offset(cx1 - d1 * 1.25, row1 + d1 / 2), width: d1 * 0.78, height: d1 * 0.78);
    final play1 = Rect.fromCenter(center: Offset(cx1, row1 + d1 / 2), width: d1, height: d1);
    final next1 = Rect.fromCenter(center: Offset(cx1 + d1 * 1.25, row1 + d1 / 2), width: d1 * 0.78, height: d1 * 0.78);
    final bar1 = Rect.fromLTWH(A.left + 56, row1 - 14 - 27, A.width - 112, 27);
    final title1 = Rect.fromLTWH(A.left + 56, bar1.top - 54, A.width * 0.55, 46);
    // Medium/small widgets have their transport elsewhere: the controls
    // grow in from the widget's middle bottom instead.
    final from = large ? null : Rect.fromCenter(center: Offset(F.width / 2, F.height - pad - 12), width: 24, height: 24);
    final vis = t < 0.999 ? 1.0 : (_shown ? 1.0 : 0.0);
    final pos = np?.positionMs ?? 0, len = np?.lengthMs ?? 0;
    final f = _scrub ?? (len > 0 ? (pos / len).clamp(0.0, 1.0) : 0.0);
    final extrasIn = _s(0.75, 1, t);
    return IgnorePointer(
      ignoring: !widget.live || !_shown,
      child: AnimatedOpacity(
        opacity: vis,
        duration: const Duration(milliseconds: 350),
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            // A soft shade under the bar, fully open.
            Positioned(
              left: 0,
              right: 0,
              top: A.bottom - 190,
              height: 190,
              child: IgnorePointer(
                child: Opacity(
                  opacity: _s(0.6, 1, t),
                  child: const DecoratedBox(
                    decoration: BoxDecoration(gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x00000000), Color(0xC0000000)])),
                  ),
                ),
              ),
            ),
            if (np != null)
              _at(
                title1.shift(const Offset(0, 24)),
                title1,
                extrasIn,
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(np.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(20, weight: FontWeight.w700)),
                    Text(np.artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(14, color: W.ink2)),
                  ],
                ),
                opacity: extrasIn,
              ),
            if (np != null && len > 0)
              _at(
                from ?? bar0,
                bar1,
                t,
                GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onHorizontalDragStart: (d) => setState(() => _scrub = f),
                  onHorizontalDragUpdate: (d) => setState(() => _scrub = ((_scrub ?? f) + d.delta.dx / bar1.width).clamp(0.0, 1.0)),
                  onHorizontalDragEnd: (_) {
                    s.media('Seek:${((_scrub ?? f) * len).round()}');
                    setState(() => _scrub = null);
                    musicTouch.value++;
                  },
                  child: Column(
                    children: [
                      Row(
                        children: [
                          Text(_mmss(((_scrub ?? f) * len).round()), style: W.body(11.5, color: Colors.white70, weight: FontWeight.w500).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
                          const Spacer(),
                          Text('-${_mmss(math.max(0, len - ((_scrub ?? f) * len).round()))}', style: W.body(11.5, color: Colors.white70, weight: FontWeight.w500).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
                        ],
                      ),
                      const SizedBox(height: 7),
                      LayoutBuilder(
                        builder: (context, c) => AnimatedContainer(
                          duration: const Duration(milliseconds: 160),
                          height: _scrub != null ? 8 : 4,
                          child: Stack(
                            children: [
                              Container(decoration: BoxDecoration(color: Colors.white24, borderRadius: BorderRadius.circular(4))),
                              Container(width: c.maxWidth * f, decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(4))),
                            ],
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            _at(from ?? prev0, prev1, t, _btn(Icons.skip_previous_rounded, () => s.media('Previous'))),
            _at(from ?? play0, play1, t, _btn(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), solid: true)),
            _at(from ?? next0, next1, t, _btn(Icons.skip_next_rounded, () => s.media('Next'))),
            // Only fully open: shuffle, repeat (left), like, sound (right).
            if (extrasIn > 0) ...[
              if (s.shuffle != null)
                _at(Rect.fromLTWH(A.left + 56, row1 + 12, 40, 40), Rect.fromLTWH(A.left + 56, row1 + 12, 40, 40), 1, _btn(Icons.shuffle_rounded, () => s.media('Shuffle:${!(s.shuffle ?? false)}'), on: s.shuffle ?? false), opacity: extrasIn),
              if (s.repeat != null)
                _at(
                  Rect.fromLTWH(A.left + 104, row1 + 12, 40, 40),
                  Rect.fromLTWH(A.left + 104, row1 + 12, 40, 40),
                  1,
                  _btn(s.repeat == 1 ? Icons.repeat_one_rounded : Icons.repeat_rounded, () => s.media('Repeat:${((s.repeat ?? 0) + 1) % 3}'), on: (s.repeat ?? 0) > 0),
                  opacity: extrasIn,
                ),
              if (s.liked != null)
                _at(
                  Rect.fromLTWH(A.right - 152, row1 + 12, 40, 40),
                  Rect.fromLTWH(A.right - 152, row1 + 12, 40, 40),
                  1,
                  _btn(s.liked! ? Icons.favorite_rounded : Icons.favorite_border_rounded, () => s.media('Like:${!s.liked!}')),
                  opacity: extrasIn,
                ),
              _at(
                Rect.fromLTWH(A.right - 104, row1 + 12, 40, 40),
                Rect.fromLTWH(A.right - 104, row1 + 12, 40, 40),
                1,
                Builder(builder: (context) => _btn(Icons.speaker_group_rounded, () => showSoundSheet(context, s))),
                opacity: extrasIn,
              ),
            ],
          ],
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
  return b == null ? null : MemoryImage(b);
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
      HapticFeedback.selectionClick();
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
class WVinyl extends StatefulWidget {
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
  final _clock = Stopwatch();
  Duration _last = Duration.zero;

  void _step() {
    final playing = widget.state.nowPlaying?.playing ?? false;
    final target = playing && look.effects && fxAwake.value && !saverOn ? 2 * math.pi * 33.3 / 60 : 0.0;
    final now = _clock.elapsed;
    final dt = ((now - _last).inMicroseconds / 1e6).clamp(0.0, 0.1);
    _last = now;
    _speed += (target - _speed) * math.min(1, dt * 2.2);
    _angle = (_angle + _speed * dt) % (2 * math.pi);
    if (target == 0 && _speed < 0.01) {
      _speed = 0;
      _spin.stop();
      _clock
        ..stop()
        ..reset();
      _last = Duration.zero;
    }
    setState(() {});
  }

  void _sync() {
    final playing = widget.state.nowPlaying?.playing ?? false;
    if (playing && look.effects && fxAwake.value && !saverOn && !_spin.isAnimating) {
      _clock.start();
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
    return LayoutBuilder(
      builder: (context, c) {
        final wide = c.maxWidth > c.maxHeight * 1.45;
        final pad = c.biggest.shortestSide * 0.09;
        final d = (wide ? c.maxHeight : c.biggest.shortestSide) - pad * 2;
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
        return Surface(
          rich: true,
          glow: const Color(0xFF8E2DE2),
          glowAt: const Alignment(-0.6, 1.3),
          padding: EdgeInsets.all(pad),
          child: wide
              ? Row(
                  children: [
                    record,
                    SizedBox(width: pad * 1.2),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        mainAxisAlignment: MainAxisAlignment.center,
                        children: [_titleBlock(np, size: 16), SizedBox(height: pad), _miniTransport(s, math.min(42, c.maxHeight * 0.22))],
                      ),
                    ),
                  ],
                )
              : Center(child: record),
        );
      },
    );
  }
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
          borderRadius: BorderRadius.circular(d * (look.pebble ? 0.5 : 0.16)),
          child: SizedBox.square(
            dimension: d,
            child: q['image'] == null
                ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
                : Image(image: state.cover(q['image'] as String), fit: BoxFit.cover, gaplessPlayback: true, errorBuilder: (_, _, _) => const ColoredBox(color: W.raised)),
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
                        // As many covers as truly fit (a pebble insets its content).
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
      if (mounted && _shown && (widget.state.nowPlaying?.playing ?? false)) setState(() {});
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
      HapticFeedback.selectionClick();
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
                  HapticFeedback.selectionClick();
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
                      HapticFeedback.selectionClick();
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
