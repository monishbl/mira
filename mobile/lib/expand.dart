// Expand: a Home block becomes its fullscreen view by morphing, not by
// changing page. The same card leaves Home, grows to fill the screen and
// rearranges its own elements into the fullscreen layout, then collapses
// back the same way.
//
// One spring drives a progress value p (0 = the block on Home, 1 =
// fullscreen), and everything is staged off it:
//   0.00–0.35  the rest of Home fades and settles back
//   0.10–1.00  the card grows; corners straighten, colours blend,
//              elements glide to their fullscreen places
//   0.60–1.00  details that only exist fullscreen arrive
// Closing runs the same timeline backwards. Dragging down drives p under
// the finger (change your mind mid-way); letting go springs with the
// swipe's speed. Pinch and back also collapse it.
//
// Each block draws itself with a [MorphView] at every p, so the card on
// Home (p = 0) and the start of the expansion are literally the same
// layout: there is no second copy to cross-fade.

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show lerpDouble;

import 'package:flutter/gestures.dart' show PointerDeviceKind, VelocityTracker;
import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';
import 'package:timezone/timezone.dart' as tz;

import 'ai_screen.dart';
import 'deck_state.dart';
import 'fullscreen.dart';
import 'glance.dart';
import 'home.dart';
import 'pebble.dart';
import 'theme.dart';
import 'tiles.dart';
import 'wmusic_view.dart';
import 'wweather.dart' show WHourly, WWeek;
import 'wtiles.dart' show AudioOverlay, WMusic;

// ---- shared state ------------------------------------------------------------------------

/// How many expanded views are open, and whether one is the screensaver.
final fullOpen = ValueNotifier<int>(0);
bool get saverOn => saverState.value;
set saverOn(bool v) => saverState.value = v;

/// The screensaver is up (the phone dims its backlight meanwhile).
final saverState = ValueNotifier<bool>(false);

/// Idle while a view is expanded: bump this and the view on top becomes
/// the screensaver in place (an event counter, so it can't get stuck).
final saverRequest = ValueNotifier<int>(0);

/// Home is fully covered by an expanded view: it can skip rebuilding.
final homeFrozen = ValueNotifier<bool>(false);

/// 0..1: how far the rest of Home has faded back for an expansion.
final homeOut = ValueNotifier<double>(0);

/// The block that is expanded right now (hidden on Home meanwhile).
final expandedSource = ValueNotifier<Object?>(null);

/// Widget style: where each openable widget on the Home screen is (kind →
/// key), so the screensaver can grow out of it.
final widgetAnchors = <String, GlobalKey>{};

/// The fullscreen view a widget-style tile opens into, if any.
String? openKind(String tileKind) => switch (tileKind) {
  'NowPlaying' => 'music',
  'Clock' => 'clock',
  'Weather' => 'weather',
  // Other looks of weather and music open the same full views.
  'WeatherView' => 'weather',
  'MusicView' => 'music',
  'AiSessions' => 'ai',
  'Notifications' => 'notifs',
  _ => null,
};

/// What the screensaver shows: the cover-flow while music plays, else the
/// open view (if any), else the clock.
String saverKind(DeckState s, {String? open}) =>
    (s.nowPlaying?.playing ?? false) ? 'music' : (open ?? 'clock');

/// A widget's rect on screen.
Rect? rectOf(BuildContext context) {
  final box = context.findRenderObject() as RenderBox?;
  if (box == null || !box.hasSize || !box.attached) return null;
  return box.localToGlobal(Offset.zero) & box.size;
}

/// How a block looks on Home (its starting shape and colours).
enum Look {
  /// A card in the swipeable stack (over the colour wash).
  stack,

  /// A dark rounded panel.
  panel,

  /// A small sky-coloured weather panel.
  sky,

  /// A circle (pebbles).
  circle,

  /// A tall pill (pebbles' music).
  pill,

  /// A chip or other small trigger: everything grows in from it.
  chip,

  /// A widget of the Widget style (squircle surface, its own layout).
  widget,
}

/// A Widget-style widget of [f] is the small size class (about 2×2).
bool _isSmall(Size f) => f.width <= f.height * 1.45 && f.shortestSide <= 260;

const kRadius = 26.0;

double _radiusOf(Look look, Size s) => switch (look) {
  Look.circle => s.shortestSide / 2,
  Look.pill => s.width / 2,
  Look.chip => math.min(20, s.height / 2),
  Look.widget => W.radius(s),
  _ => kRadius,
};

// Stages of p.
/// Smooth 0→1 between [a] and [b] (no corners: nothing pops on at a cue).
double _smooth(double a, double b, double x) {
  final t = ((x - a) / (b - a)).clamp(0.0, 1.0);
  return t * t * (3 - 2 * t);
}

// One continuous take: p is already eased in time (gentle start, gentle
// landing); every stage overlaps the others in long arcs.
// The choreography (p is linear in time; each phase eases itself and
// overlaps the next, so it never stops moving):
/// Like [_smooth] but half linear: soft at the ends without ever stopping,
/// so overlapping phases hand over without a stop-start feel.
double _ramp(double a, double b, double x) {
  final t = ((x - a) / (b - a)).clamp(0.0, 1.0);
  return 0.5 * t + 0.5 * t * t * (3 - 2 * t);
}

/// The whole take rides one curve: moves the moment you let go, keeps its
/// momentum, lands softly (closing too, back into the tile's slot).
const kTake = Cubic(0.22, 0.75, 0.2, 1);

// Phases (p is already eased in time by [kTake]):
double _out(double p) => _ramp(0, 0.42, p); // the rest of Home fades out
// All geometry rides ONE curve (the spring's p): the card's position, size,
// corners and every element inside move in straight lines, in sync, with no
// direction changes. (Separate glide-to-centre and grow phases made content
// travel a dog-leg — out one way, then back — and arrive at different times.)
double _moveX(double p) => p;
double _moveY(double p) => p;
double _grow(double p) => p;
double _extra(double p) =>
    _ramp(0.5, 1, p); // what's behind/around it staggers in

/// Expands [kind] out of [from] (the block's rect on screen).
bool get _pebbleOn => look.pebble;

Future<void> expand(
  BuildContext context,
  DeckState state,
  String kind, {
  Rect? from,
  Look look = Look.panel,
  Object? source,
  bool saver = false,
  Widget? side,
  Widget? preview,
  GlobalKey? content,
  bool contentIsMorph = true,
  Widget? card,
  bool fullCard = false,
}) {
  if (!saver) HapticFeedback.mediumImpact();
  AudioOverlay.dismiss();
  return Navigator.of(context).push(
    _ExpandRoute(
      // Pebble: the view grows out of this widget's own shape and keeps its looks.
      pShape: _pebbleOn ? PebbleScope.shapeOf(context) : null,
      pTile: PebbleScope.tileOf(context),
      state: state,
      kind: kind,
      from: from,
      look: look,
      source: source,
      saver: saver,
      side: side,
      preview: preview,
      content: content,
      contentIsMorph: contentIsMorph,
      card: card,
      fullCard: fullCard,
    ),
  );
}

/// A see-through route that draws nothing by itself: the expansion runs
/// its own spring. (A route, so sheets opened from it appear above it.)
class _ExpandRoute extends PageRoute<void> {
  _ExpandRoute({
    required this.state,
    required this.kind,
    required this.from,
    required this.look,
    this.source,
    this.saver = false,
    this.side,
    this.preview,
    this.content,
    this.contentIsMorph = true,
    this.card,
    this.fullCard = false,
    this.pShape,
    this.pTile,
  });
  final bool fullCard;
  final String? pShape, pTile;
  final DeckState state;
  final String kind;
  final Rect? from;
  final Look look;
  final Object? source;
  final bool saver;
  final Widget? side;
  final Widget? preview;
  final GlobalKey? content;
  final bool contentIsMorph;
  final Widget? card;

  @override
  bool get opaque => false;
  @override
  Color? get barrierColor => null;
  @override
  String? get barrierLabel => null;
  @override
  bool get maintainState => true;
  @override
  Duration get transitionDuration => Duration.zero;
  @override
  Duration get reverseTransitionDuration => Duration.zero;

  @override
  Widget buildPage(
    BuildContext context,
    Animation<double> a,
    Animation<double> s,
  ) {
    final view = _Expanded(
      state: state,
      kind: kind,
      from: from,
      look: look,
      source: source,
      saver: saver,
      side: side,
      preview: preview,
      content: content,
      contentIsMorph: contentIsMorph,
      card: card,
      fullCard: fullCard,
    );
    return pShape == null && pTile == null ? view : PebbleScope(shape: pShape, tileId: pTile, child: view);
  }
}

class _Expanded extends StatefulWidget {
  const _Expanded({
    required this.state,
    required this.kind,
    required this.from,
    required this.look,
    this.source,
    this.saver = false,
    this.side,
    this.preview,
    this.content,
    this.contentIsMorph = true,
    this.card,
    this.fullCard = false,
  });
  final DeckState state;
  final String kind;
  final Rect? from;
  final Look look;
  final Object? source;
  final bool saver;
  final Widget? side;

  /// [card] fills the screen: the widget's own look, full screen.
  final bool fullCard;

  /// A block with its own look (a pill, a chip): it grows as itself and
  /// dissolves into the view, instead of borrowing another block's picture.
  final Widget? preview;

  /// The block's own element on Home: it *moves* in here (state, timers,
  /// scroll position and all) for as long as this is open, and moves back
  /// when it closes. One element, never a copy.
  final GlobalKey? content;

  /// [content] is the block's MorphView (else something the morph places,
  /// like the music widget's controls).
  final bool contentIsMorph;

  /// Opens as a floating card holding [card] (the widget itself), not a
  /// fullscreen view.
  final Widget? card;

  @override
  State<_Expanded> createState() => _ExpandedState();
}

class _ExpandedState extends State<_Expanded> with TickerProviderStateMixin {
  // Pebble opens on a springy spring: room for a few percent of overshoot.
  late final AnimationController _p = AnimationController(vsync: this, upperBound: _pebbleOn ? 1.06 : 1);

  /// The screensaver's dim (and night warmth): fades in on sleep, out on wake.
  late final AnimationController _dim = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1800),
    reverseDuration: const Duration(milliseconds: 500),
  );
  bool _closing = false;

  /// Closed: the block has moved back to Home (this draws nothing more).
  bool _released = false;

  /// Widget-style music: the cover-flow, lyrics and queue pages (vertical).
  final _musicPages = PageController();
  bool get _wMusic => _kind == 'music' && widget.look == Look.widget;

  /// Still growing open: a second tap (of a double tap) is ignored.
  bool get _settling => !_closing && _p.isAnimating && _p.value < 0.9;
  bool get _card => widget.card != null;

  late String _kind = widget.kind;
  late bool _saver = widget.saver;
  String? _before; // the view that was open before it became the screensaver
  Timer? _drift;
  int _shift = 0;
  static const _shifts = [
    Offset.zero,
    Offset(4, 3),
    Offset(-3, 5),
    Offset(5, -3),
    Offset(-5, -4),
    Offset(2, -5),
    Offset(-4, 2),
  ];

  // Pinch.
  final Map<int, Offset> _pts = {};
  double? _pinch0, _pinchP;

  @override
  void initState() {
    super.initState();
    // The block left Home in this same frame (its Expandable set this before
    // pushing); only blocks opened from elsewhere set it here.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      fullOpen.value++;
      if (widget.source != null && expandedSource.value != widget.source)
        expandedSource.value = widget.source;
    });
    saverRequest.addListener(_onSaverRequest);
    // A card leaves Home visible behind it, dimmed.
    _p.addListener(() => homeOut.value = _out(_p.value) * (_card && !widget.fullCard ? 0.6 : 1));
    _p.addStatusListener((st) {
      // Fully open: Home is hidden, it can stop rebuilding.
      if (st == AnimationStatus.completed &&
          _p.value >= 0.999 &&
          !_closing &&
          !_card)
        homeFrozen.value = true;
    });
    if (_saver) _startSaver();
    _run(1, 0, _saver ? 0.8 : 0.48);
  }

  @override
  void dispose() {
    saverRequest.removeListener(_onSaverRequest);
    if (_saver) saverOn = false;
    final src = widget.source;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      fullOpen.value--;
      if (expandedSource.value == src) expandedSource.value = null;
      homeOut.value = 0;
      homeFrozen.value = false;
    });
    _drift?.cancel();
    _p.dispose();
    _dim.dispose();
    _musicPages.dispose();
    super.dispose();
  }

  /// Springs to [to], starting at the finger's [velocity] (progress per
  /// second), so a release carries straight on without a seam. Critically
  /// damped: no bounce, settles in about [response] seconds.
  TickerFuture _run(double to, [double velocity = 0, double response = 0.48]) {
    final k = math.pow(2 * math.pi / response, 2).toDouble();
    final spring = SpringDescription.withDampingRatio(
      mass: 1,
      stiffness: k,
      // Pebble: opening bounces a little past full and settles back.
      ratio: _pebbleOn && to == 1 ? 0.72 : 1,
    );
    final sim = SpringSimulation(
      spring,
      _p.value,
      to,
      velocity,
      tolerance: const Tolerance(distance: 0.002, velocity: 0.02),
    );
    return _p.animateWith(sim)..whenCompleteOrCancel(() {
      if (mounted && (_p.value - to).abs() < 0.002 && !_p.isAnimating)
        _p.value = to;
    });
  }

  void _close([double velocity = 0]) {
    if (_closing) return;
    _closing = true;
    if (_kind == 'music') {
      recallCovers(); // the strip slides back to the playing song as it shrinks
      if (_musicPages.hasClients &&
          _musicPages.position.hasPixels &&
          _musicPages.offset > 0)
        _musicPages.animateTo(
          0,
          duration: const Duration(milliseconds: 300),
          curve: W.ease,
        );
    }
    homeFrozen.value =
        false; // Home shows again as this collapses: refresh it now
    HapticFeedback.selectionClick();
    _run(0, velocity, 0.44).whenCompleteOrCancel(() {
      // Grabbed mid-collapse? Then it's the finger's again, not closing.
      if (!mounted || !_closing || _p.value > 0.003) return;
      // Hand the block back to Home: in one frame it leaves here and is
      // placed back in its slot. Then this empty route goes.
      setState(() => _released = true);
      if (expandedSource.value == widget.source) expandedSource.value = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) Navigator.of(context).pop();
      });
    });
  }

  /// A finger takes over (drag or pinch), even mid-collapse.
  void _grab() {
    _closing = false;
    homeFrozen.value = false;
    _p.stop();
  }

  void _startSaver() {
    saverOn = true;
    _dim.forward();
    _drift?.cancel();
    _drift = Timer.periodic(
      const Duration(seconds: 40),
      (_) => setState(() => _shift = (_shift + 1) % _shifts.length),
    );
  }

  void _onSaverRequest() {
    // Only the view you're looking at (not one under a sheet or page).
    if (_saver ||
        _closing ||
        !mounted ||
        !(ModalRoute.of(context)?.isCurrent ?? false))
      return;
    setState(() {
      _before = _kind;
      _kind = saverKind(widget.state, open: _kind);
      _saver = true;
    });
    _startSaver();
  }

  void _wake() {
    if (_before != null) {
      _drift?.cancel();
      saverOn = false;
      setState(() {
        _kind = _before!;
        _before = null;
        _saver = false;
        _shift = 0;
      });
    } else {
      // The saver grew out of its widget: shrink back, fading the dim out
      // on the way (not cut off at the end).
      _drift?.cancel();
      saverOn = false;
      _shift = 0;
      _close();
    }
    _dim.reverse();
  }

  bool get _night {
    final h = clockNow().hour;
    return h >= 22 || h < 7;
  }

  @override
  Widget build(BuildContext context) {
    if (_released) return const SizedBox.shrink();
    final size = MediaQuery.sizeOf(context);
    final pad = MediaQuery.paddingOf(context);
    // A card: centred, big enough to read a list, Home showing around it.
    final full = _card && !widget.fullCard
        ? Rect.fromCenter(
            center: Offset(
              size.width / 2,
              (pad.top + size.height - pad.bottom) / 2,
            ),
            width: math.min(size.width * 0.62, 760),
            height: (size.height - pad.vertical) * 0.88,
          )
        : Offset.zero & size;
    final from =
        widget.from ??
        Rect.fromCenter(
          center: full.center,
          width: size.width * 0.4,
          height: size.height * 0.4,
        );
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _saver ? _wake() : _close();
      },
      child: Material(
        type: MaterialType.transparency,
        child: Stack(
          children: [
            // Pebble: the whole widget zooms open (no reflow), see [_zoomView].
            if (_zoom) _zoomView(size, full, from),
            // Media: the other covers fan out behind the tile as it becomes
            // the front cover (and fold back first when it closes).
            // Widget style: one cover-flow from first frame to last, with
            // lyrics and the queue below it.
            if (_wMusic && !_zoom)
              Positioned.fill(
                child: _tinted(
                  AnimatedBuilder(
                    animation: _p,
                    builder: (context, _) {
                      final p = _p.value;
                      final settled = (p > 0.995 && !_closing);
                      return Listener(
                        behavior: HitTestBehavior.translucent,
                        onPointerDown: (_) => musicTouch.value++,
                        child: MusicPages(
                          state: widget.state,
                          controller: _musicPages,
                          p: p.clamp(0.0, 1.0),
                          settled: settled,
                          saver: _saver,
                          onPull: (dy) {
                            _grab();
                            _p.value = (_p.value - dy / (size.height * 0.9))
                                .clamp(0.0, 1.0);
                          },
                          onPullEnd: (vy) {
                            final v = -vy / (size.height * 0.9);
                            if (_p.value < 0.75 || v < -1.2) {
                              _close(v);
                            } else {
                              _run(1, v);
                            }
                          },
                        ),
                      );
                    },
                  ),
                ),
              ),
            if (!_wMusic && !_zoom)
              AnimatedBuilder(
                animation: _p,
                builder: (context, _) {
                  final p = _p.value;
                  final show =
                      _kind == 'music' && p > 0.4 && !(p > 0.995 && !_closing);
                  return Positioned.fill(
                    child: IgnorePointer(
                      child: show
                          ? SafeArea(
                              child: Padding(
                                padding: musicStageInsets,
                                child: RepaintBoundary(
                                  child: CoverFlowStage(
                                    state: widget.state,
                                    entrance: _smooth(0.45, 1, p),
                                    hideFront: true,
                                  ),
                                ),
                              ),
                            )
                          : const SizedBox.shrink(),
                    ),
                  );
                },
              ),
            if (_card)
              Positioned.fill(child: _gestures(size, const SizedBox.expand())),
            if (!_zoom)
            AnimatedBuilder(
              // Progress and live data (track changes, edits, new rows…).
              animation: Listenable.merge([_p, widget.state, _musicPages]),
              builder: (context, _) {
                final p = _p.value;
                final g = _grow(p);
                // First to the centre at its own size, then out to the view.
                final c = Offset(
                  lerpDouble(from.center.dx, full.center.dx, _moveX(p))!,
                  lerpDouble(from.center.dy, full.center.dy, _moveY(p))!,
                );
                final r = Rect.lerp(
                  Rect.fromCenter(
                    center: c,
                    width: from.width,
                    height: from.height,
                  ),
                  full,
                  g,
                )!;
                final radius = lerpDouble(
                  _radiusOf(widget.look, from.size),
                  _card ? 34 : 0,
                  g,
                )!;
                final settled = p > 0.995 && !_closing;
                if (_card) {
                  return Positioned.fromRect(
                    rect: r,
                    child: _clip(
                      true,
                      radius,
                      open: g,
                      card: true,
                      // The widget itself, laid out at the card's size as it grows.
                      child: KeyedSubtree(
                        key: widget.content,
                        child: widget.card!,
                      ),
                    ),
                  );
                }
                // Music, fully open: taps belong to the cover-flow and the
                // controls; the controls ride along when paging to lyrics.
                final musicOpen = _wMusic && settled;
                _gesturesOff = musicOpen;
                final lift =
                    _wMusic &&
                        _musicPages.hasClients &&
                        _musicPages.position.hasPixels
                    ? _musicPages.offset
                    : 0.0;
                return Positioned.fromRect(
                  rect: r.shift(Offset(0, -lift)),
                  child: _gestures(
                    size,
                    _clip(
                      widget.look == Look.widget,
                      radius,
                      open: g,
                      child: _tinted(
                        TweenAnimationBuilder<Offset>(
                          tween: Tween(
                            end: _saver ? _shifts[_shift] : Offset.zero,
                          ),
                          // Jumps (no glide): the saver draws nothing between ticks.
                          duration: Duration.zero,
                          builder: (context, o, child) =>
                              Transform.translate(offset: o, child: child),
                          child: AnimatedSwitcher(
                            // The screensaver taking over an open view.
                            duration: const Duration(milliseconds: 450),
                            layoutBuilder: (cur, prev) => Stack(
                              fit: StackFit.expand,
                              children: [...prev, ?cur],
                            ),
                            child: KeyedSubtree(
                              key: ValueKey(_kind),
                              child: _withPreview(
                                from.size,
                                g,
                                _keyed(
                                  MorphView(
                                    kind: _kind,
                                    state: widget.state,
                                    look: _kind == widget.kind
                                        ? widget.look
                                        : Look.chip,
                                    // The box overshoots on Pebble's spring; what's in it doesn't.
                                    t: g.clamp(0.0, 1.0),
                                    extra: _extra(p.clamp(0.0, 1.0)),
                                    fromSize: from.size,
                                    fullSize: size,
                                    pad: MediaQuery.paddingOf(context),
                                    live: settled && !_saver,
                                    saver: _saver,
                                    side: widget.side,
                                    contentKey:
                                        widget.contentIsMorph ||
                                            _kind != widget.kind
                                        ? null
                                        : widget.content,
                                    onPull: (dy) {
                                      _grab();
                                      _p.value =
                                          (_p.value - dy / (size.height * 0.9))
                                              .clamp(0.0, 1.0);
                                    },
                                    onPullEnd: (vy) {
                                      final v = -vy / (size.height * 0.9);
                                      if (_p.value < 0.75 || v < -1.2) {
                                        _close(v);
                                      } else {
                                        _run(1, v);
                                      }
                                    },
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
            // Screensaver dim; one touch wakes it (and does nothing else).
            Positioned.fill(
              child: IgnorePointer(
                ignoring: !_saver,
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTapDown: (_) => _wake(),
                  onVerticalDragStart: (_) => _wake(),
                  onHorizontalDragStart: (_) => _wake(),
                  child: const SizedBox.expand(),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  /// Pebble opens by zooming: the view is never re-laid out while it moves.
  bool get _zoom => (_pebbleOn || widget.fullCard) && !_saver && _kind == widget.kind;

  /// The widget as it rests on Home (its own element, carried here), laid
  /// out once at its Home size.
  Widget _restPicture(Size fromSize) {
    // A widget with its own look (sky, vinyl…): its picture.
    if (widget.preview != null) return widget.preview!;
    if (widget.contentIsMorph)
      return KeyedSubtree(
        key: widget.content,
        child: MorphView.rest(kind: _kind, state: widget.state, look: widget.look, size: fromSize, side: widget.side),
      );
    return KeyedSubtree(
      key: widget.content,
      child: _kind == 'music' ? WMusic(state: widget.state) : const SizedBox.expand(),
    );
  }

  /// The fully open view, laid out once at the full screen size.
  Widget _openView(Size size, Size fromSize, bool settled, double lift) {
    void pull(double dy) {
      _grab();
      _p.value = (_p.value - dy / (size.height * 0.9)).clamp(0.0, 1.0);
    }

    void pullEnd(double vy) {
      final v = -vy / (size.height * 0.9);
      if (_p.value < 0.75 || v < -1.2) {
        _close(v);
      } else {
        _run(1, v);
      }
    }

    return Stack(
      fit: StackFit.expand,
      children: [
        if (_wMusic)
          Listener(
            behavior: HitTestBehavior.translucent,
            onPointerDown: (_) => musicTouch.value++,
            child: MusicPages(
              state: widget.state,
              controller: _musicPages,
              p: 1,
              settled: settled,
              saver: false,
              onPull: pull,
              onPullEnd: pullEnd,
            ),
          ),
        Transform.translate(
          offset: Offset(0, -lift),
          child: MorphView(
            kind: _kind,
            state: widget.state,
            look: widget.look,
            t: 1,
            extra: 1,
            fromSize: fromSize,
            fullSize: size,
            pad: MediaQuery.paddingOf(context),
            live: settled,
            side: widget.side,
            onPull: pull,
            onPullEnd: pullEnd,
          ),
        ),
      ],
    );
  }

  /// Pebble (iOS-like): the widget's picture zooms up out of its spot while
  /// the finished view, scaled to the same box, fades in over it. Both are
  /// laid out once at their own sizes and only scaled: nothing stretches or
  /// spills. Closing is the same in reverse.
  Widget _zoomView(Size size, Rect full, Rect from) => AnimatedBuilder(
    animation: Listenable.merge([_p, widget.state, _musicPages]),
    builder: (context, _) {
      final p = _p.value;
      final g = p.clamp(0.0, 1.0);
      // One box grows straight from the widget to the view (a touch past it
      // on the spring). Both pictures sit in it, scaled uniformly to cover
      // it: they move and grow exactly with it, never re-laid out.
      final box = Rect.lerp(from, full, p)!;
      final vis = box;
      final view = box;
      final settled = p > 0.995 && !_closing;
      _gesturesOff = _wMusic && settled;
      final lift = _wMusic && _musicPages.hasClients && _musicPages.position.hasPixels ? _musicPages.offset : 0.0;
      // A quick hand-off: the widget's picture goes as the view arrives.
      // One hand-off, exactly complementary (never a dark dip between).
      final fin = _smooth(0.06, 0.3, g);
      final fout = 1 - fin;
      Widget scaled(Rect at, Size laid, Widget child) => Positioned.fromRect(
        rect: at.shift(-vis.topLeft),
        child: FittedBox(
          fit: BoxFit.cover,
          clipBehavior: Clip.hardEdge,
          child: SizedBox.fromSize(size: laid, child: child),
        ),
      );
      final body = Stack(
        children: [
          if (_card && widget.preview != null) ...[
            // The widget's look, full screen: its Home picture hands over to
            // the same look laid out once at the full size.
            scaled(box, from.size, IgnorePointer(child: Opacity(opacity: fout, child: widget.preview!))),
            scaled(view, full.size, Opacity(opacity: fin, child: IgnorePointer(ignoring: !settled, child: widget.card!))),
          ] else if (_card)
            scaled(view, full.size, KeyedSubtree(key: widget.content, child: widget.card!))
          else ...[
            // Stays mounted (invisible once open) so the widget's own
            // element goes back to Home whole.
            scaled(box, from.size, IgnorePointer(child: Opacity(opacity: fout, child: _restPicture(from.size)))),
            scaled(view, full.size, Opacity(opacity: fin, child: IgnorePointer(ignoring: !settled, child: _openView(size, from.size, settled, lift)))),
          ],
        ],
      );
      return Positioned.fromRect(
        rect: vis,
        child: _gestures(
          size,
          _clip(
            true,
            lerpDouble(_radiusOf(widget.look, from.size), widget.fullCard ? 0 : 34, g)!,
            open: _card && !widget.fullCard ? g : _smooth(0.35, 1, g),
            card: _card && !widget.fullCard,
            // Solid under both pictures: the widget's own surface, going to
            // the view's black as it opens.
            child: ColoredBox(color: _card && !widget.fullCard ? P.surface : Color.lerp(P.surface, Colors.black, _smooth(0.3, 0.9, g))!, child: body),
          ),
        ),
      );
    },
  );

  /// The saver's dim drawn over [child] only (the saver), never over Home.
  Widget _tinted(Widget child) => Stack(
    fit: StackFit.passthrough,
    children: [
      child,
      Positioned.fill(
        child: IgnorePointer(
          child: CustomPaint(
            painter: _Multiply(
              _dim,
              _night ? const Color(0xFF8A5530) : const Color(0xFF999999),
            ),
          ),
        ),
      ),
    ],
  );

  /// The block's own MorphView element, moved here from Home.
  Widget _keyed(Widget morph) =>
      widget.contentIsMorph && widget.content != null && _kind == widget.kind
      ? KeyedSubtree(key: widget.content, child: morph)
      : morph;

  Widget _clip(bool squircle, double radius, {required Widget child, double open = 0, bool card = false}) =>
      // Pebble: the widget's own shape opening out (a card keeps round
      // corners, as a soft square).
      squircle && look.pebble
      ? ClipPath(
          clipper: ShapeBorderClipper(
            shape: PebbleBorder(
              shape: card && const {'cookie', 'clover', 'flower'}.contains(PebbleScope.shapeOf(context)) ? 'soft' : PebbleScope.shapeOf(context),
              roundness: look.roundness,
              open: card ? 0.55 * open : open,
            ),
          ),
          child: child,
        )
      : squircle
      ? ClipRSuperellipse(
          borderRadius: BorderRadius.circular(radius),
          child: child,
        )
      : ClipRRect(borderRadius: BorderRadius.circular(radius), child: child);

  /// A custom-looking block: its own picture, grown with the box, fades
  /// out over the first third while the view fades in.
  Widget _withPreview(Size fromSize, double g, Widget morph) {
    final pic = widget.preview;
    if (pic == null || _kind != widget.kind) return morph;
    // A quick hand-off (a long overlap shows both pictures at once).
    final out = 1 - _smooth(0.04, 0.3, g);
    return Stack(
      fit: StackFit.expand,
      children: [
        Opacity(opacity: _smooth(0.12, 0.36, g), child: morph),
        IgnorePointer(
          child: Opacity(
            opacity: out,
            child: FittedBox(
              fit: BoxFit.fill,
              child: SizedBox.fromSize(
                size: fromSize,
                child: HeroMode(enabled: false, child: pic),
              ),
            ),
          ),
        ),
      ],
    );
  }

  /// Tap empty space, drag down (follows the finger) or pinch to collapse.
  /// Off while music is fully open (its own pages and controls take the
  /// touches) — the wrapper itself always stays, so the view is never rebuilt.
  bool _gesturesOff = false;

  Widget _gestures(Size size, Widget child) => _gesturesOff
      ? _gesturesWrap(size, child, false)
      : _gesturesWrap(size, child, true);

  Widget _gesturesWrap(Size size, Widget child, bool on) => Listener(
    onPointerDown: (e) {
      if (!on) return;
      _pts[e.pointer] = e.position;
      if (_pts.length == 2 && !_saver) {
        _grab();
        _pinch0 = (_pts.values.first - _pts.values.last).distance;
        _pinchP = _p.value;
      }
    },
    onPointerMove: (e) {
      if (!_pts.containsKey(e.pointer) || _saver) return;
      _pts[e.pointer] = e.position;
      final p0 = _pinch0;
      if (_pts.length == 2 && p0 != null && p0 > 0) {
        final s = (_pts.values.first - _pts.values.last).distance / p0;
        _p.value = (_pinchP! - (1 - s) * 1.4).clamp(0.0, 1.0);
      }
    },
    onPointerUp: (e) {
      _pts.remove(e.pointer);
      if (_pinch0 != null && _pts.length < 2) {
        _pinch0 = null;
        _p.value < 0.8 ? _close() : _run(1);
      }
    },
    onPointerCancel: (e) => _pts.remove(e.pointer),
    child: GestureDetector(
      // Off: touches pass through to what's under the view (the cover-flow).
      behavior: on ? HitTestBehavior.opaque : HitTestBehavior.deferToChild,
      onTap: _saver || !on
          ? null
          : () {
              if (!_settling) _close();
            },
      onVerticalDragStart: _saver || !on ? null : (_) => _grab(),
      onVerticalDragUpdate: _saver || !on
          ? null
          : (d) {
              if (_pts.length > 1) return;
              // Down collapses; the card follows the finger.
              _p.value = (_p.value - d.delta.dy / (size.height * 0.9)).clamp(
                0.0,
                1.0,
              );
            },
      onVerticalDragEnd: _saver || !on
          ? null
          : (d) {
              final v =
                  -(d.primaryVelocity ?? 0) /
                  (size.height * 0.9); // p per second
              if (_p.value < 0.75 || v < -1.2) {
                _close(v);
              } else {
                _run(1, v);
              }
              if (_p.value >= 0.999) homeFrozen.value = true;
            },
      // Another gesture (a scroller inside the view) took the finger
      // mid-drag: settle instead of hanging half open.
      onVerticalDragCancel: _saver || !on
          ? null
          : () {
              if (_closing || _p.isAnimating) return;
              _p.value < 0.75 ? _close() : _run(1);
            },
      child: child,
    ),
  );
}

// ---- the morph -----------------------------------------------------------------------------

/// A block at progress [t] between its Home look (0) and fullscreen (1).
/// [extra] fades in details that exist only fullscreen. [live] = fully
/// open and interactive.
class MorphView extends StatelessWidget {
  const MorphView({
    super.key,
    required this.kind,
    required this.state,
    required this.look,
    required this.t,
    required this.fromSize,
    required this.fullSize,
    this.extra = 0,
    this.pad = EdgeInsets.zero,
    this.live = false,
    this.saver = false,
    this.side,
    this.contentKey,
    this.onPull,
    this.onPullEnd,
  });

  /// On Home: the block as it rests (t = 0) at [size].
  factory MorphView.rest({
    required String kind,
    required DeckState state,
    required Look look,
    required Size size,
    Widget? side,
  }) => MorphView(
    kind: kind,
    state: state,
    look: look,
    t: 0,
    fromSize: size,
    fullSize: size,
    side: side,
  );

  final String kind;
  final DeckState state;
  final Look look;
  final double t, extra;
  final Size fromSize, fullSize;
  final EdgeInsets pad;
  final bool live, saver;
  final Widget? side;

  /// The Home element some morphs carry along (the music widget's controls).
  final GlobalKey? contentKey;

  /// A view that scrolls vertically itself hands the pull past its top here
  /// (drag down to close follows the finger), and the release.
  final ValueChanged<double>? onPull;
  final ValueChanged<double>? onPullEnd;

  /// Resting on Home: skip pieces that only exist fullscreen (cheaper).
  bool get rest =>
      t == 0 && extra == 0 && !live && !saver && fromSize == fullSize;

  /// The fullscreen area (inside the system bars).
  Rect get area => Rect.fromLTRB(
    pad.left,
    pad.top,
    fullSize.width - pad.right,
    fullSize.height - pad.bottom,
  );

  @override
  Widget build(BuildContext context) => switch (kind) {
    'weather' => _WeatherMorph(m: this),
    'clock' => _ClockMorph(m: this),
    'music' => _MusicMorph(m: this),
    'grid' => _GridMorph(m: this),
    _ => _ListMorph(m: this),
  };
}

/// Multiplies everything under it towards [color] by [amount] (0 = no
/// change): dims and warms without touching black.
class _Multiply extends CustomPainter {
  _Multiply(this.amount, this.color) : super(repaint: amount);
  final Animation<double> amount;
  final Color color;
  @override
  void paint(Canvas canvas, Size size) {
    final v = Curves.easeInOut.transform(amount.value);
    if (v < 0.005) return;
    canvas.drawRect(
      Offset.zero & size,
      Paint()
        ..color = Color.lerp(Colors.white, color, v)!
        ..blendMode = BlendMode.multiply,
    );
  }

  @override
  bool shouldRepaint(_Multiply old) =>
      old.color != color || old.amount != amount;
}

/// Places [child] in a rect that glides from [a] to [b].
Widget _at(Rect a, Rect b, double t, Widget child, {double opacity = 1}) {
  final r = Rect.lerp(a, b, t)!;
  return Positioned.fromRect(
    rect: r,
    // One shape whatever the opacity, so nothing is rebuilt mid-flight.
    child: Opacity(opacity: opacity.clamp(0.0, 1.0), child: child),
  );
}

/// [_fit] for other files (the live clock face uses it so it matches the morph).
Widget fitText(
  String s,
  TextStyle style, {
  Alignment align = Alignment.centerLeft,
}) => _fit(s, style, align: align);

/// Text sized to its box (never re-wraps mid-flight). The size moves in
/// whole pixels, not as a smooth transform: the renderer then reuses its
/// drawn letters instead of re-rasterising them every frame (the biggest
/// cost of a morph on this phone). [fade] dims through the text colour
/// (no offscreen layer, unlike Opacity).
Widget _fit(
  String s,
  TextStyle style, {
  Alignment align = Alignment.centerLeft,
  double fade = 1,
}) => LayoutBuilder(
  builder: (context, c) {
    // Measure with the same font the Text will use (inherited style merged in).
    final merged = DefaultTextStyle.of(context).style.merge(style);
    final st = fade >= 1
        ? merged
        : merged.copyWith(color: _a(merged.color ?? Colors.white, fade));
    final base = st.fontSize ?? 14;
    final tp = TextPainter(
      text: TextSpan(text: s, style: st),
      textDirection: TextDirection.ltr,
      maxLines: 1,
      textScaler: TextScaler.noScaling,
    )..layout();
    final k = (tp.width <= 0 || tp.height <= 0)
        ? 1.0
        : math.min(c.maxWidth / tp.width, c.maxHeight / tp.height);
    tp.dispose();
    // The exact size, continuous (whole-pixel font sizes made the text's box
    // grow in steps, so its position wobbled around the path). It's laid out
    // at a fixed size per octave and *scaled* to the exact size: smooth
    // geometry, and the glyphs are only re-rasterised when the octave changes.
    final size = (base * k).clamp(1.0, 4000.0);
    final octave = math.pow(2, (math.log(size) / math.ln2).ceil()).toDouble();
    return ClipRect(
      child: OverflowBox(
        alignment: align,
        minWidth: 0,
        minHeight: 0,
        maxWidth: double.infinity,
        maxHeight: double.infinity,
        child: Transform.scale(
          scale: size / octave,
          alignment: align,
          child: Text(
            s,
            maxLines: 1,
            softWrap: false,
            textScaler: TextScaler.noScaling,
            // Its own width (so [align] can centre it), not the box's.
            textWidthBasis: TextWidthBasis.longestLine,
            // Letter spacing scales with the size (it's set for the base size),
            // so the text looks the same at every size and on every path.
            style: st.copyWith(
              fontSize: octave,
              letterSpacing: (st.letterSpacing ?? 0) * octave / base,
            ),
          ),
        ),
      ),
    );
  },
);

/// [c] with its alpha scaled by [f].
Color _a(Color c, double f) => c.withValues(alpha: c.a * f.clamp(0.0, 1.0));

/// Cross-fades two values of a piece that changes wording (old out by
/// 50%, new in from 50%).
/// The [k]-th of a set arriving one after another as [x] goes 0→1.
double _stagger(double x, int k) =>
    _smooth(0, 1, x * 1.6 - 0.12 * math.max(0, k));

double _outHalf(double t) => 1 - _smooth(0, 0.6, t);
double _inHalf(double t) => _smooth(0.4, 1, t);

/// Background: blends the Home look's fill into the fullscreen one.
Widget _bg(Gradient from, Gradient to, double t) => DecoratedBox(
  decoration: BoxDecoration(gradient: Gradient.lerp(from, to, t)),
);

LinearGradient _solid(Color c) => LinearGradient(colors: [c, c]);

/// A Widget-style surface at morph progress [t]: its fill blends into [to],
/// its glow, sheen and edge fade, its corners follow the route's clip.
Widget _wSurface(
  Size f,
  double t, {
  Gradient? fill,
  required Gradient to,
  Color? glow,
  Alignment glowAt = const Alignment(0, 1.25),
  double glowSize = 1,
  double strength = 1,
  bool rich = false,
  Color? flat,
}) => Surface(
  rich: rich,
  flat: flat,
  gradient: Gradient.lerp(fill ?? surfaceFill, to, t),
  glow: glow,
  glowAt: glowAt,
  glowSize: glowSize,
  glowStrength: strength * (1 - _smooth(0, 0.7, t)),
  radius: lerpDouble(W.radius(f), 0, t),
  edge: 1 - _smooth(0, 0.5, t),
);

/// The clock's date line in the Widget style ("FRIDAY 27 NOV").
String widgetDate(DateTime n) {
  const days = [
    'Monday',
    'Tuesday',
    'Wednesday',
    'Thursday',
    'Friday',
    'Saturday',
    'Sunday',
  ];
  const months = [
    'Jan',
    'Feb',
    'Mar',
    'Apr',
    'May',
    'Jun',
    'Jul',
    'Aug',
    'Sep',
    'Oct',
    'Nov',
    'Dec',
  ];
  return '${days[n.weekday - 1]} ${n.day} ${months[n.month - 1]}'.toUpperCase();
}

TextStyle get widgetDateStyle => TextStyle(
  fontFamily: W.mono,
  fontWeight: FontWeight.w500,
  color: Color(0xFFFF6B5E),
  letterSpacing: 1.4,
  height: 1.2,
);
final widgetTimeStyle = W.display(200, weight: FontWeight.w200);
const _panelColor = Color(0xFF141416);

Gradient _homeFill(Look look, {List<Color>? sky}) => switch (look) {
  Look.stack => LinearGradient(
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
    colors: sky == null
        ? const [Color(0xFF1C1B20), Color(0xFF121115)]
        : [for (final c in sky.take(2)) Color.lerp(c, Colors.black, 0.52)!],
  ),
  Look.sky => LinearGradient(
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
    colors: [
      for (final c in (sky ?? const [_panelColor, _panelColor]).take(2))
        Color.lerp(c, Colors.black, 0.25)!,
    ],
  ),
  Look.circle => const LinearGradient(
    begin: Alignment.topLeft,
    end: Alignment.bottomRight,
    colors: [Color(0xFF1E1E21), Color(0xFF1E1E21)],
  ),
  Look.chip => _solid(const Color(0xFF232327)),
  _ => _solid(_panelColor),
};

// ---- weather ---------------------------------------------------------------------------------

class _WeatherMorph extends StatelessWidget {
  const _WeatherMorph({required this.m});
  final MorphView m;

  @override
  Widget build(BuildContext context) {
    final w = m.state.weather;
    final t = m.t, x = m.extra;
    final sky = skyFor(w);
    final circle = m.look == Look.circle;
    final fromFill = circle
        ? const LinearGradient(
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
            colors: [Color(0xFFE3B47C), Color(0xFF8C5A2E)],
          )
        : _homeFill(m.look, sky: sky);
    final toFill = LinearGradient(
      begin: Alignment.topCenter,
      end: Alignment.bottomCenter,
      colors: [sky[0], sky[1]],
    );
    if (w == null) {
      return Stack(
        fit: StackFit.expand,
        children: [
          _bg(fromFill, toFill, t),
          const Center(
            child: Text(
              'Set a city in the admin panel',
              style: TextStyle(color: kMuted),
            ),
          ),
        ],
      );
    }
    final unit = ((w['unit'] as String?) ?? '°')
        .replaceAll('C', '')
        .replaceAll('F', '');
    String deg(num v) => '${v.round()}$unit';
    final (icon, desc) = wmo((w['code'] as num).toInt(), w['is_day'] == true);
    final hourly = ((w['hourly'] as List?) ?? const [])
        .cast<List>()
        .take(12)
        .toList();
    final place = '${w['place']}'.split(',').first;
    final F = m.fromSize, A = m.area;
    if (m.look == Look.widget) {
      // Fully open: the hourly forecast and the week sit below (swipe up).
      return _PullPages(
        live: m.live,
        onPull: m.onPull,
        onPullEnd: m.onPullEnd,
        pages: [
          _widgetWeather(context, m, w, sky, toFill, deg, icon, desc, hourly, place),
          // Always there (built only when scrolled to), so the structure
          // never changes under a finger.
          ColoredBox(
            color: Colors.black,
            child: SafeArea(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: WHourly(state: m.state),
              ),
            ),
          ),
          ColoredBox(
            color: Colors.black,
            child: SafeArea(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: WWeek(state: m.state),
              ),
            ),
          ),
        ],
      );
    }
    final ink = circle
        ? Color.lerp(const Color(0xFF5A3A1C), Colors.white, t)!
        : Colors.white;

    // Where things sit on Home …
    final compact = m.look == Look.sky;
    final placeC = Rect.fromLTWH(
      compact ? 16 : 20,
      compact ? 12 : 18,
      F.width - 40,
      compact ? 13 : 15,
    );
    final tempC = circle
        ? Rect.fromLTWH(
            F.width * 0.2,
            F.height * 0.28,
            F.width * 0.6,
            F.height * 0.3,
          )
        : compact
        ? Rect.fromLTWH(16, F.height * 0.24, F.width * 0.62, F.height * 0.44)
        : Rect.fromLTWH(20, F.height * 0.2, F.width * 0.55, F.height * 0.34);
    final iconC = circle
        ? Rect.fromCenter(center: F.center(Offset.zero), width: 0, height: 0)
        : Rect.fromLTWH(
            F.width - (compact ? 16 : 20) - 38,
            tempC.center.dy - 19,
            38,
            38,
          );
    final descC = circle
        ? Rect.fromLTWH(F.width * 0.18, F.height * 0.62, F.width * 0.64, 13)
        : Rect.fromLTWH(
            compact ? 16 : 20,
            compact ? F.height - 30 : F.height * 0.6,
            F.width - 40,
            16,
          );
    final hoursC = Rect.fromLTWH(20, F.height - 18 - 34, F.width - 46, 34);
    // … and fullscreen.
    final L = A.left + 36;
    final tempF = Rect.fromLTWH(
      L,
      A.top + A.height * 0.12,
      A.width * 0.3,
      A.height * 0.46,
    );
    final iconF = Rect.fromLTWH(
      L + A.width * 0.33,
      A.top + A.height * 0.2,
      34,
      34,
    );
    final descF = Rect.fromLTWH(
      L + A.width * 0.33 + 44,
      A.top + A.height * 0.19,
      A.width * 0.45,
      36,
    );
    final chips = Rect.fromLTWH(L, A.bottom - 22 - 86, A.width - 72, 86);
    final chipW = chips.width / 12;
    final showHoursOnHome = m.look == Look.stack;

    return Stack(
      fit: StackFit.expand,
      children: [
        _bg(fromFill, toFill, t),
        // Place label: on Home only (fullscreen it's in the details line).
        if (!circle)
          _at(
            placeC,
            placeC.shift(const Offset(0, -10)),
            t,
            _fit(
              place.toUpperCase(),
              const TextStyle(
                color: Colors.white60,
                fontWeight: FontWeight.w700,
                letterSpacing: 1.4,
              ),
              fade: 1 - _smooth(0, 0.5, t),
            ),
          ),
        _at(
          tempC,
          tempF,
          t,
          _fit(
            deg(w['temp'] as num),
            TextStyle(
              color: ink,
              fontSize: 200,
              fontWeight: FontWeight.w200,
              height: 1,
            ),
            align: circle
                ? Alignment.lerp(Alignment.center, Alignment.centerLeft, t)!
                : Alignment.centerLeft,
          ),
        ),
        _at(
          iconC,
          iconF,
          t,
          LayoutBuilder(
            builder: (context, c) => Center(
              child: Icon(
                icon,
                color: _a(Colors.white, circle ? t : 1),
                size: c.biggest.shortestSide.floorToDouble(),
              ),
            ),
          ),
        ),
        // Condition: Home's line (with H/L) hands over to the big one.
        _at(
          descC,
          descF,
          t,
          _fit(
            circle
                ? desc.toUpperCase()
                : (compact
                      ? desc
                      : '$desc · H ${deg(w['high'] as num)} L ${deg(w['low'] as num)}'),
            TextStyle(
              color: circle ? ink : Colors.white70,
              letterSpacing: circle ? 1.2 : 0,
            ),
            align: circle
                ? Alignment.lerp(Alignment.center, Alignment.centerLeft, t)!
                : Alignment.centerLeft,
            fade: _outHalf(t),
          ),
        ),
        if (!m.rest)
          _at(
            descC,
            descF,
            t,
            _fit(
              desc,
              const TextStyle(color: Colors.white, fontWeight: FontWeight.w500),
              fade: _inHalf(t),
            ),
          ),
        // Details only fullscreen.
        if (!m.rest)
          _at(
            Rect.fromLTWH(
              L + A.width * 0.33,
              A.top + A.height * 0.36,
              A.width * 0.55,
              70,
            ),
            Rect.fromLTWH(
              L + A.width * 0.33,
              A.top + A.height * 0.33,
              A.width * 0.55,
              70,
            ),
            x,
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  '$place · H ${deg(w['high'] as num)}  L ${deg(w['low'] as num)}',
                  maxLines: 1,
                  style: TextStyle(color: _a(Colors.white70, x), fontSize: 16),
                ),
                Text(
                  'Feels ${deg(w['feels'] as num)} · Humidity ${w['humidity']}% · Wind ${(w['wind_kmh'] as num).round()} km/h',
                  maxLines: 1,
                  style: TextStyle(color: _a(Colors.white70, x), fontSize: 16),
                ),
                if ('${w['sunrise'] ?? ''}'.isNotEmpty)
                  Text(
                    'Sunrise ${w['sunrise']} · Sunset ${w['sunset']}',
                    maxLines: 1,
                    style: TextStyle(
                      color: _a(Colors.white70, x),
                      fontSize: 16,
                    ),
                  ),
              ],
            ),
          ),
        // Hours: Home's five glide into the first five chips; the rest arrive.
        for (final (i, h) in hourly.indexed)
          if (!m.rest || (i < 5 && showHoursOnHome))
            _at(
              i < 5 && showHoursOnHome
                  ? Rect.fromLTWH(
                      hoursC.left + i * hoursC.width / 5,
                      hoursC.top,
                      hoursC.width / 5,
                      hoursC.height,
                    )
                  : Rect.fromLTWH(
                      chips.left + i * chipW + 3 + 24,
                      chips.top + 12,
                      chipW - 6,
                      chips.height,
                    ),
              Rect.fromLTWH(
                chips.left + i * chipW + 3,
                chips.top,
                chipW - 6,
                chips.height,
              ),
              i < 5 && showHoursOnHome ? t : _stagger(x, i - 5),
              _HourChip(
                hour: (h[0] as num).toInt(),
                temp: deg(h[1] as num),
                icon: wmo((h[2] as num).toInt(), true).$1,
                chip: t,
                fade: i < 5 && showHoursOnHome ? 1 : _stagger(x, i - 5),
              ),
            ),
      ],
    );
  }
}

/// The Widget style's weather: sky widget on Home (t = 0), full sky view at 1.
Widget _widgetWeather(
  BuildContext context,
  MorphView m,
  Map<String, dynamic> w,
  List<Color> sky,
  Gradient toFill,
  String Function(num) deg,
  IconData icon,
  String desc,
  List<List> hourly,
  String place,
) {
  final t = m.t, x = m.extra;
  final F = m.fromSize, A = m.area;
  final medium = F.width > F.height * 1.45;
  final pad = F.shortestSide * 0.11;
  final leftW = medium ? (F.width - 3 * pad) * 5 / 11 : F.width - 2 * pad;
  // On Home …
  final headY = pad * 0.95;
  var iconC = Rect.fromLTWH(pad, headY, 17, 17);
  var descC = Rect.fromLTWH(pad + 23, headY, leftW - 23, 17);
  var footC = Rect.fromLTWH(pad, F.height - pad * 0.85 - 16, leftW, 16);
  final tempTop = headY + 26, tempBottom = footC.top - 6;
  final th = math.min(tempBottom - tempTop, F.height * 0.42);
  var tempC = Rect.fromLTWH(
    pad - 2,
    tempTop + (tempBottom - tempTop - th) / 2,
    leftW,
    th,
  );
  var hx = pad * 2 + leftW, hw = F.width - hx - pad;
  // Pebble: the warm circle (dark ink on tan by day), everything centred
  // inside the round edge; a pill keeps its hours on the right.
  final day = w['is_day'] == true;
  var align = Alignment.centerLeft;
  var ink = Colors.white, ink2 = Colors.white.withValues(alpha: 0.78);
  Color? flat;
  if (look.pebble) {
    flat = day ? P.warm : P.night;
    if (day) {
      ink = Color.lerp(P.warmInk, Colors.white, _smooth(0.2, 0.8, t))!;
      ink2 = ink.withValues(alpha: 0.72);
    }
    final shape = resolveShape(PebbleScope.shapeOf(context), F);
    final r = pebbleInset(shape, F).deflateRect(Offset.zero & F);
    if (!medium) {
      // Centred in the circle; left-aligned like the full view as it opens.
      align = Alignment.lerp(Alignment.center, Alignment.centerLeft, _smooth(0, 0.6, t))!;
      final cx = r.center.dx;
      iconC = Rect.fromCenter(center: Offset(cx, r.top + r.height * 0.1), width: 17, height: 17);
      tempC = Rect.fromLTWH(r.left, r.top + r.height * 0.2, r.width, r.height * 0.46);
      descC = Rect.fromLTWH(r.left, tempC.bottom + 4, r.width, 15);
      footC = Rect.fromLTWH(r.left, descC.bottom + 3, r.width, 13);
    } else {
      final dx = r.left - pad * 0.6;
      iconC = iconC.shift(Offset(dx, 0));
      descC = descC.shift(Offset(dx, 0));
      footC = footC.shift(Offset(dx, 0));
      tempC = tempC.shift(Offset(dx, 0));
      hx += dx;
      hw = r.right - hx;
    }
  }
  // … and fullscreen.
  final L = A.left + 36;
  final tempF = Rect.fromLTWH(
    L,
    A.top + A.height * 0.12,
    A.width * 0.3,
    A.height * 0.46,
  );
  final iconF = Rect.fromLTWH(
    L + A.width * 0.33,
    A.top + A.height * 0.2,
    34,
    34,
  );
  final descF = Rect.fromLTWH(
    L + A.width * 0.33 + 44,
    A.top + A.height * 0.19,
    A.width * 0.45,
    36,
  );
  final infoF = Rect.fromLTWH(
    L + A.width * 0.33,
    A.top + A.height * 0.33,
    A.width * 0.55,
    20.8,
  );
  final chips = Rect.fromLTWH(L, A.bottom - 22 - 86, A.width - 72, 86);
  final chipW = chips.width / 12;
  final white70 = ink2;
  final fill = LinearGradient(
    begin: Alignment.topCenter,
    end: Alignment.bottomCenter,
    colors: [sky[0], sky[1], sky[2]],
    stops: const [0, 0.55, 1],
  );
  final more = [
    'Feels ${deg(w['feels'] as num)} · Humidity ${w['humidity']}% · Wind ${(w['wind_kmh'] as num).round()} km/h',
    if ('${w['sunrise'] ?? ''}'.isNotEmpty)
      'Sunrise ${w['sunrise']} · Sunset ${w['sunset']}',
  ];
  return Stack(
    fit: StackFit.expand,
    children: [
      _wSurface(
        F,
        t,
        rich: true,
        fill: fill,
        to: toFill,
        glow: day ? const Color(0xFFFFE6A8) : const Color(0xFF8FA6FF),
        glowAt: const Alignment(0.9, -1.2),
        glowSize: 0.9,
        flat: flat,
      ),
      _at(
        iconC,
        iconF,
        t,
        LayoutBuilder(
          builder: (context, c) => Icon(
            icon,
            color: ink,
            size: c.biggest.shortestSide.floorToDouble(),
          ),
        ),
      ),
      _at(descC, descF, t, _fit(desc, W.title(14, color: ink), align: align)),
      _at(tempC, tempF, t, _fit(deg(w['temp'] as num), W.display(200, color: ink), align: align)),
      // The footer becomes the first details line; the rest arrive under it.
      _at(
        footC,
        infoF,
        t,
        _fit(
          look.pebble && !medium ? 'H ${deg(w['high'] as num)}  L ${deg(w['low'] as num)}' : '$place  ·  H ${deg(w['high'] as num)}  L ${deg(w['low'] as num)}',
          W.body(14, color: white70),
          align: align,
        ),
      ),
      if (!m.rest)
        for (final (i, line) in more.indexed)
          _at(
            infoF.shift(Offset(0, 26.0 * (i + 1) + 14)),
            infoF.shift(Offset(0, 26.0 * (i + 1))),
            x,
            Text(line, maxLines: 1, style: W.body(16, color: _a(white70, x))),
          ),
      for (final (i, h) in hourly.indexed)
        if (!m.rest || (medium && i < 5))
          _at(
            medium && i < 5
                ? Rect.fromLTWH(
                    hx + i * hw / 5,
                    pad,
                    hw / 5,
                    F.height - 2 * pad,
                  )
                : Rect.fromLTWH(
                    chips.left + i * chipW + 3 + 24,
                    chips.top + 12,
                    chipW - 6,
                    chips.height,
                  ),
            Rect.fromLTWH(
              chips.left + i * chipW + 3,
              chips.top,
              chipW - 6,
              chips.height,
            ),
            medium && i < 5 ? t : _stagger(x, medium ? i - 5 : i),
            _HourChip(
              hour: (h[0] as num).toInt(),
              temp: deg(h[1] as num),
              icon: wmo((h[2] as num).toInt(), true).$1,
              chip: t,
              iconAlways: true,
              fade: medium && i < 5 ? 1 : _stagger(x, medium ? i - 5 : i),
            ),
          ),
    ],
  );
}

class _HourChip extends StatelessWidget {
  const _HourChip({
    required this.hour,
    required this.temp,
    required this.icon,
    required this.chip,
    this.fade = 1,
    this.iconAlways = false,
  });
  final bool iconAlways;
  final int hour;
  final String temp;
  final IconData icon;
  final double chip; // 0 = Home's bare column, 1 = a fullscreen chip
  final double fade;

  @override
  Widget build(BuildContext context) => DecoratedBox(
    decoration: BoxDecoration(
      color: Colors.white.withValues(alpha: 0.12 * chip * fade),
      borderRadius: BorderRadius.circular(14),
    ),
    // Fixed-size text and icon: only the box grows (no per-frame re-drawn
    // letters); the icon's slot opens up as it becomes a chip.
    child: ClipRect(
      child: OverflowBox(
        maxHeight: double.infinity,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              '${hour.toString().padLeft(2, '0')}:00',
              textScaler: TextScaler.noScaling,
              style: TextStyle(color: _a(Colors.white60, fade), fontSize: 11.5),
            ),
            SizedBox(
              height: iconAlways ? 24 : 24 * chip,
              child: ClipRect(
                child: OverflowBox(
                  maxHeight: 24,
                  child: Icon(
                    icon,
                    color: _a(Colors.white, (iconAlways ? 1 : chip) * fade),
                    size: 18,
                  ),
                ),
              ),
            ),
            Text(
              temp,
              textScaler: TextScaler.noScaling,
              style: TextStyle(
                color: _a(Colors.white, fade),
                fontWeight: FontWeight.w600,
                fontSize: 14,
              ),
            ),
          ],
        ),
      ),
    ),
  );
}

// ---- clock -------------------------------------------------------------------------------------

class _ClockMorph extends StatefulWidget {
  const _ClockMorph({required this.m});
  final MorphView m;
  @override
  State<_ClockMorph> createState() => _ClockMorphState();
}

class _ClockMorphState extends State<_ClockMorph> {
  /// The Pebble screensaver face (ticks once a second: the blob turns a
  /// hair each tick, cheap enough to run all night).
  Widget _pebbleSaver(Rect A) {
    final blob = A.height * 0.62;
    final turn = _now.millisecondsSinceEpoch / 1000 / 12;
    return ColoredBox(
      color: Colors.black,
      child: Stack(
        children: [
          Positioned(
            left: A.right - blob - A.width * 0.06,
            top: A.top + (A.height - blob) / 2,
            width: blob,
            height: blob,
            child: BlobArt(t: turn, shape: 'cookie', accent: P.accent),
          ),
          Positioned(
            left: A.left + A.width * 0.06,
            top: A.top,
            height: A.height,
            width: A.width * 0.58,
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(widgetDate(_now), style: W.title(18, color: P.accent, weight: FontWeight.w600).copyWith(letterSpacing: 1.2)),
                const SizedBox(height: 4),
                FittedBox(
                  fit: BoxFit.scaleDown,
                  alignment: Alignment.centerLeft,
                  child: Text(hhmm(_now), style: W.display(A.height * 0.5, weight: FontWeight.w200)),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Timer? _tick, _rotate;
  DateTime _now = clockNow();
  int _q = 0;

  /// The faces, paged vertically when fully open (this element travels
  /// between Home and the full view, so the face you leave on stays).
  late final PageController _faces = PageController(
    initialPage: widget.m.state.clockFace.clamp(0, 3),
  );

  bool _pulling = false;
  double _pulled = 0;
  // The finger's measured speed (Android often reports none when a scroll
  // ends; a guessed speed made the close stall, then surge).
  final _vt = VelocityTracker.withKind(PointerDeviceKind.touch);

  void _pickFace(int i) {
    widget.m.state.setClockFace(i);
    HapticFeedback.selectionClick();
    setState(() {});
  }

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      final n = clockNow();
      // Seconds matter for the analog hand and while open (the hairline).
      final m = widget.m;
      final seconds =
          m.look == Look.widget &&
          (m.state.clockFace == 2 || m.t > 0.01 || m.saver);
      if ((seconds || n.minute != _now.minute) && mounted)
        setState(() => _now = n);
    });
    _rotate = Timer.periodic(const Duration(seconds: 4), (_) {
      if (mounted) setState(() => _q++);
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    _rotate?.cancel();
    _faces.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final m = widget.m;
    final t = m.t;
    final analog = m.look == Look.circle;
    final F = m.fromSize, A = m.area;
    // Fullscreen = the big-digits face exactly (and the analog face for
    // the analog circle), so the hand-over to the live faces is invisible.
    final faceTop = A.top + (A.height - (22 + A.height * 0.62 + 2)) / 2;
    final dateF = Rect.fromLTWH(A.left, faceTop, A.width, 22);
    final timeF = Rect.fromLTWH(
      A.left + A.width * 0.07,
      faceTop + 22,
      A.width * 0.86,
      A.height * 0.62,
    );
    final dialSide = math.min(A.width, A.height) - 56;
    final dialF = Rect.fromCenter(
      center: A.center,
      width: dialSide,
      height: dialSide,
    );

    final lines = quietLines(m.state);
    // From the clock, so Home and the expanding copy always show the same line.
    final line = lines.isEmpty
        ? ''
        : lines[(clockNow().millisecondsSinceEpoch ~/ 4000) % lines.length];
    if (m.look == Look.widget)
    {
      final face = _widget(m, t, F, A, dateF, timeF, dialF, lines);
      if (!(m.saver && look.pebble)) return face;
      // Pebble screensaver: the clock grows out and becomes a huge Inter
      // time, an accent date and a slowly turning blob.
      final k = _smooth(0.35, 0.95, t);
      return Stack(
        fit: StackFit.expand,
        children: [
          if (k < 1) Opacity(opacity: 1 - k, child: face),
          if (k > 0) Opacity(opacity: k, child: _pebbleSaver(A)),
        ],
      );
    }
    final children = <Widget>[_bg(_homeFill(m.look), _solid(Colors.black), t)];
    if (analog) {
      children.addAll([
        _at(
          Offset.zero & F,
          dialF,
          t,
          CustomPaint(painter: SimpleHands(_now, fade: 1 - _inHalf(t))),
        ),
        if (!m.rest)
          _at(
            Offset.zero & F,
            dialF,
            t,
            CustomPaint(painter: Dial(_now, fade: _inHalf(t))),
          ),
      ]);
    } else {
      // Home: date, big time and one line, left-aligned and centred vertically.
      final padX = m.look == Look.panel ? 22.0 : 20.0;
      final sideW = m.side == null ? 0.0 : F.width * 0.42;
      final th = math.min(F.height * 0.5, (F.width - padX * 2 - sideW) * 0.34);
      final cy = F.height * 0.47;
      final dateC = Rect.fromLTWH(
        padX,
        cy - th / 2 - 24,
        F.width - padX * 2 - sideW,
        20,
      );
      final timeC = Rect.fromLTWH(
        padX - 4,
        cy - th / 2,
        (F.width - padX * 2 - sideW) * 0.98,
        th,
      );
      final lineC = Rect.fromLTWH(
        padX,
        cy + th / 2 + 8,
        F.width - padX * 2 - sideW,
        18,
      );
      final align = Alignment.lerp(Alignment.centerLeft, Alignment.center, t)!;
      children.addAll([
        _at(
          dateC,
          dateF,
          t,
          _fit(
            dateLine(_now),
            const TextStyle(color: kRed, fontWeight: FontWeight.w600),
            align: align,
          ),
        ),
        _at(
          timeC,
          timeF,
          t,
          _fit(
            hhmm(_now),
            const TextStyle(
              color: kText,
              fontSize: 200,
              fontWeight: FontWeight.w200,
              height: 1,
              letterSpacing: -6,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
            align: align,
          ),
        ),
        if (line.isNotEmpty)
          _at(
            lineC,
            lineC.shift(const Offset(0, 16)),
            t,
            AnimatedSwitcher(
              duration: const Duration(milliseconds: 600),
              child: Align(
                alignment: Alignment.centerLeft,
                key: ValueKey(line),
                child: Text(
                  line,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: _a(Colors.white54, 1 - _smooth(0, 0.45, t)),
                    fontSize: 14,
                  ),
                ),
              ),
            ),
          ),
        if (m.side != null)
          _at(
            Rect.fromLTWH(F.width - sideW - 16, 14, sideW, F.height - 28),
            Rect.fromLTWH(F.width - sideW + 30, 14, sideW, F.height - 28),
            t,
            m.side!,
            opacity: 1 - _smooth(0, 0.45, t),
          ),
      ]);
    }
    // Fully open: the live faces (swipe between them) replace the morph.
    return _LiveOver(
      // The screensaver too, once it has grown (it's the face you picked).
      on: m.live || (m.saver && t > 0.999),
      under: Stack(fit: StackFit.expand, children: children),
      // The screensaver is always the face you picked; opening the round
      // (analog) clock shows the analog face.
      live: SafeArea(
        child: ClockFaces(
          state: m.state,
          initialFace: analog && !m.saver ? 2 : null,
        ),
      ),
    );
  }
}

extension on _ClockMorphState {
  /// The Widget style's clock: one element from the Home widget to the full
  /// view and back. It shows the face you picked (digits, flip, analog,
  /// world); fully open, the faces page vertically, and the Home widget
  /// takes whichever face you leave it on.
  Widget _widget(
    MorphView m,
    double t,
    Size F,
    Rect A,
    Rect dateF,
    Rect timeF,
    Rect dialF,
    List<String> lines,
  ) {
    final face = m.state.clockFace.clamp(0, 3);
    final glow = switch (face) {
      2 => const Color(0xFF2A3A6E),
      3 => const Color(0xFF1F4A5A),
      _ => const Color(0xFF3A2A6E),
    };
    return Stack(
      fit: StackFit.expand,
      children: [
        _wSurface(
          F,
          t,
          to: _solid(Colors.black),
          glow: glow,
          glowAt: const Alignment(-1.1, 1.4),
          glowSize: 1.3,
        ),
        NotificationListener<ScrollNotification>(
          onNotification: (n) {
            if (n is OverscrollNotification &&
                n.dragDetails != null &&
                n.overscroll < 0) {
              _pulling = true;
              final dd = n.dragDetails!;
              if (dd.sourceTimeStamp != null)
                _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
              _pulled += -n.overscroll;
              m.onPull?.call(-n.overscroll);
            } else if (n is ScrollUpdateNotification &&
                _pulling &&
                n.dragDetails != null) {
              final dd = n.dragDetails!;
              if (dd.sourceTimeStamp != null)
                _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
              _pulled += -(n.scrollDelta ?? 0);
              m.onPull?.call(-(n.scrollDelta ?? 0));
            } else if (n is ScrollEndNotification && _pulling) {
              _pulling = false;
              // A deliberate pull (or a flick) past the top closes it.
              final v =
                  n.dragDetails?.primaryVelocity ??
                  (_pulled > 24 ? _vt.getVelocity().pixelsPerSecond.dy : 0.0);
              _pulled = 0;
              m.onPullEnd?.call(v);
            }
            return false;
          },
          child: PageView.builder(
            controller: _faces,
            scrollDirection: Axis.vertical,
            // Still scrollable while a pull is under way (else the drag is cut off mid-pull).
            physics: m.live || _pulling
                ? const PageScrollPhysics()
                : const NeverScrollableScrollPhysics(),
            itemCount: 4,
            onPageChanged: _pickFace,
            itemBuilder: (context, i) => Stack(
              fit: StackFit.expand,
              children: _face(i, m, t, F, A, dateF, timeF, dialF, lines),
            ),
          ),
        ),
        // Page dots (vertical, on the right): only fully open.
        if (!m.saver && t > 0.6)
          Positioned(
            right: F.width + (A.right - F.width) * t - A.right + 14,
            top: 0,
            bottom: 0,
            child: IgnorePointer(
              child: Opacity(
                opacity: _smooth(0.7, 1, t),
                child: Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (var i = 0; i < 4; i++)
                        AnimatedContainer(
                          duration: const Duration(milliseconds: 200),
                          margin: const EdgeInsets.symmetric(vertical: 3),
                          width: 6,
                          height: i == face ? 16 : 6,
                          decoration: BoxDecoration(
                            color: i == face ? Colors.white : Colors.white30,
                            borderRadius: BorderRadius.circular(3),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }

  /// Face [i] at morph progress [t] (positions glide from the widget's
  /// layout on Home to the full view's).
  List<Widget> _face(
    int i,
    MorphView m,
    double t,
    Size F,
    Rect A,
    Rect dateF,
    Rect timeF,
    Rect dialF,
    List<String> lines,
  ) {
    final small = _isSmall(F);
    final big = F.height >= 260;
    var pad = F.height * (big ? 0.12 : 0.14);
    var left = pad * 1.15;
    var w = F.width - left - pad;
    var align = Alignment.lerp(Alignment.centerLeft, Alignment.center, t)!;
    final dateStyle = widgetDateStyle.copyWith(fontSize: 12);
    var dateC = Rect.fromLTWH(left, pad, w, 14);
    final lineH = lines.isEmpty ? 0.0 : 20.0;
    var timeTop = pad + 20;
    var timeC = Rect.fromLTWH(
      left - 3,
      timeTop,
      w,
      F.height - pad * 0.9 - lineH - timeTop,
    );
    var lineC = Rect.fromLTWH(left, F.height - pad * 0.9 - 17, w, 17);
    // Pebble: everything centred inside the round edge; a round clock is
    // the analog pebble (white hour, orange minute) unless picked otherwise.
    var pebbleAnalog = false;
    if (look.pebble) {
      final shape = resolveShape(PebbleScope.shapeOf(context), F);
      final pick = m.state.tileStyles[PebbleScope.tileOf(context) ?? ''];
      pebbleAnalog = pebbleLookOf('Clock', pick, shape, F) == 'analog';
      final r = pebbleInset(shape, F).deflateRect(Offset.zero & F);
      final round = shape != 'pill' && shape != 'soft';
      align = Alignment.center;
      left = r.left;
      w = r.width;
      final th = math.min(r.height * (round ? 0.42 : 0.5), w * 0.36);
      final block = 18 + th + (lines.isEmpty ? 0 : 22);
      final top = r.top + (r.height - block) / 2;
      dateC = Rect.fromLTWH(left, top, w, 14);
      timeTop = top + 18;
      timeC = Rect.fromLTWH(left, timeTop, w, th);
      lineC = Rect.fromLTWH(left, timeC.bottom + 4, w, 17);
    }
    Widget quiet() => _at(
      lineC,
      lineC.shift(const Offset(0, 18)),
      t,
      Align(
        alignment: look.pebble ? Alignment.center : Alignment.centerLeft,
        child: Text(
          lines.first,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: W.body(13, color: _a(W.ink3, 1 - _smooth(0, look.pebble ? 0.15 : 0.4, t))),
        ),
      ),
    );
    if (pebbleAnalog && (i == 0 || i == 2)) {
      // The pebble hands rest in the circle and fade as the view opens
      // (the full view's face fades in).
      final d = F.shortestSide * 0.78;
      final dialC = Rect.fromCenter(center: F.center(Offset.zero), width: d, height: d);
      final opened = i == 2
          ? [_at(dialC, dialF, t, CustomPaint(painter: Dial(_now)), opacity: _smooth(0.2, 0.7, t))]
          : [
              _at(dateC, dateF, t, _fit(widgetDate(_now), dateStyle, align: Alignment.center), opacity: _smooth(0.3, 0.8, t)),
              _at(timeC, timeF, t, _fit(hhmm(_now), widgetTimeStyle, align: Alignment.center), opacity: _smooth(0.2, 0.7, t)),
            ];
      return [
        ...opened,
        _at(dialC, dialF, t, CustomPaint(painter: SimpleHands(_now, fade: 1 - _smooth(0, 0.45, t)))),
      ];
    }
    switch (i) {
      case 1: // flip
        return [
          _at(dateC, dateF, t, _fit(widgetDate(_now), dateStyle, align: align)),
          _at(
            timeC,
            timeF,
            t,
            FittedBox(
              fit: BoxFit.contain,
              alignment: align,
              child: SizedBox(
                width: 860,
                height: 250,
                child: Align(
                  alignment: align,
                  child: FlipClock(now: _now),
                ),
              ),
            ),
          ),
          if (lines.isNotEmpty) quiet(),
        ];
      case 2: // analog
        final d = small ? F.shortestSide * 0.8 : F.height - pad * 1.4;
        final dialC = small
            ? Rect.fromCenter(
                center: F.center(Offset.zero),
                width: d,
                height: d,
              )
            : Rect.fromLTWH(pad, (F.height - d) / 2, d, d);
        final textL = dialC.right + pad;
        return [
          _at(dialC, dialF, t, CustomPaint(painter: Dial(_now))),
          if (!small) ...[
            _at(
              Rect.fromLTWH(textL, pad, F.width - textL - pad, 14),
              Rect.fromLTWH(textL + 40, pad, F.width - textL - pad, 14),
              t,
              _fit(widgetDate(_now), dateStyle),
              opacity: 1 - _smooth(0, 0.4, t),
            ),
            _at(
              Rect.fromLTWH(
                textL - 2,
                pad + 22,
                F.width - textL - pad,
                F.height * 0.42,
              ),
              Rect.fromLTWH(
                textL + 40,
                pad + 22,
                F.width - textL - pad,
                F.height * 0.42,
              ),
              t,
              _fit(hhmm(_now), widgetTimeStyle),
              opacity: 1 - _smooth(0, 0.4, t),
            ),
            if (lines.isNotEmpty)
              _at(
                lineC.shift(Offset(textL - left, 0)),
                lineC.shift(Offset(textL - left + 40, 0)),
                t,
                Text(
                  lines.first,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: W.body(13, color: W.ink3),
                ),
                opacity: 1 - _smooth(0, 0.4, t),
              ),
          ],
        ];
      case 3: // world
        ensureTz();
        final here = '${m.state.weather?['place'] ?? 'Here'}'.split(',').first;
        final cities = m.state.worldCities;
        final restRows = small ? 1 : 2;
        final halfF = A.left + A.width * 0.52;
        final rowsTopF =
            A.top + (A.height - math.min(cities.length, 5) * 58.0) / 2;
        final colW = small ? w : w * 0.48;
        final cityL = small ? left : left + w * 0.52;
        return [
          _at(
            Rect.fromLTWH(left, pad, colW, 14),
            Rect.fromLTWH(
              A.left + 40,
              A.top + A.height * 0.28,
              A.width * 0.4,
              18,
            ),
            t,
            _fit(
              here.toUpperCase(),
              widgetDateStyle.copyWith(fontSize: 12, color: W.ink3),
            ),
          ),
          _at(
            Rect.fromLTWH(
              left - 3,
              timeTop,
              colW,
              small ? F.height * 0.32 : timeC.height,
            ),
            Rect.fromLTWH(
              A.left + 36,
              A.top + A.height * 0.34,
              A.width * 0.42,
              A.height * 0.36,
            ),
            t,
            _fit(hhmm(_now), widgetTimeStyle),
          ),
          for (final (k, id) in cities.take(5).indexed)
            if (!m.rest || k < restRows)
              _at(
                k < restRows
                    ? (small
                          ? Rect.fromLTWH(left, F.height - pad - 40, w, 40)
                          : Rect.fromLTWH(
                              cityL,
                              timeTop + k * 46.0,
                              F.width - cityL - pad,
                              40,
                            ))
                    : Rect.fromLTWH(
                        halfF + 24,
                        rowsTopF + k * 58.0 + 20,
                        A.right - halfF - 60,
                        48,
                      ),
                Rect.fromLTWH(
                  halfF,
                  rowsTopF + k * 58.0,
                  A.right - halfF - 60,
                  48,
                ),
                k < restRows ? t : _stagger(m.extra, k - restRows),
                _CityRow(
                  id: id,
                  now: _now,
                  fade: k < restRows ? 1 : _stagger(m.extra, k - restRows),
                ),
              ),
        ];
      default: // digits
        return [
          _at(dateC, dateF, t, _fit(widgetDate(_now), dateStyle, align: align)),
          _at(timeC, timeF, t, _fit(hhmm(_now), widgetTimeStyle, align: align)),
          if (lines.isNotEmpty) quiet(),
          // The seconds hairline arrives as it opens.
          if (t > 0.3)
            _at(
              // Travels with the time, from under it in the widget.
              Rect.fromLTWH(
                timeC.left + timeC.width * 0.1,
                timeC.bottom,
                timeC.width * 0.5,
                2,
              ),
              Rect.fromLTWH(
                A.left + A.width * 0.3,
                timeF.bottom,
                A.width * 0.4,
                2,
              ),
              t,
              Container(
                color: Colors.white12,
                alignment: Alignment.centerLeft,
                child: FractionallySizedBox(
                  widthFactor: _now.second / 59,
                  child: const ColoredBox(color: Colors.white70),
                ),
              ),
              opacity: _smooth(0.5, 1, t),
            ),
        ];
    }
  }
}

/// A world-clock row: city, how far ahead/behind, its time.
class _CityRow extends StatelessWidget {
  const _CityRow({required this.id, required this.now, this.fade = 1});
  final String id;
  final DateTime now;
  final double fade;

  @override
  Widget build(BuildContext context) {
    tz.Location loc;
    try {
      loc = tz.getLocation(id);
    } catch (_) {
      return const SizedBox.shrink();
    }
    final there = tz.TZDateTime.now(loc);
    final diff = (there.timeZoneOffset - now.timeZoneOffset).inMinutes / 60;
    final dd = DateTime(
      there.year,
      there.month,
      there.day,
    ).difference(DateTime(now.year, now.month, now.day)).inDays;
    final rel =
        '${dd == 0 ? 'Today' : (dd > 0 ? 'Tomorrow' : 'Yesterday')}, ${diff >= 0 ? '+' : ''}${diff == diff.roundToDouble() ? diff.round() : diff}h';
    return Row(
      children: [
        Expanded(
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                cityOf(id),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: W.title(15, color: _a(W.ink, fade)),
              ),
              Text(
                rel,
                maxLines: 1,
                style: W.body(11.5, color: _a(W.ink3, fade)),
              ),
            ],
          ),
        ),
        FittedBox(
          child: Text(
            hhmm(there),
            style: W.display(
              30,
              color: _a(W.ink, fade),
              weight: FontWeight.w300,
            ),
          ),
        ),
      ],
    );
  }
}

/// Pages stacked vertically inside an open view (only when [live]); a pull
/// down past the first one closes the view (handed to [onPull]).
class _PullPages extends StatefulWidget {
  const _PullPages({
    required this.live,
    required this.pages,
    this.onPull,
    this.onPullEnd,
  });
  final bool live;
  final List<Widget> pages;
  final ValueChanged<double>? onPull, onPullEnd;
  @override
  State<_PullPages> createState() => _PullPagesState();
}

class _PullPagesState extends State<_PullPages> {
  bool _pulling = false;
  double _pulled = 0;
  // The finger's measured speed (Android often reports none when a scroll
  // ends; a guessed speed made the close stall, then surge).
  final _vt = VelocityTracker.withKind(PointerDeviceKind.touch);

  @override
  Widget build(BuildContext context) {
    return NotificationListener<ScrollNotification>(
      onNotification: (n) {
        if (n.depth != 0) return false;
        if (n is OverscrollNotification &&
            n.dragDetails != null &&
            n.overscroll < 0) {
          _pulling = true;
          final dd = n.dragDetails!;
          if (dd.sourceTimeStamp != null)
            _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
          _pulled += -n.overscroll;
          widget.onPull?.call(-n.overscroll);
        } else if (n is ScrollUpdateNotification &&
            _pulling &&
            n.dragDetails != null) {
          final dd = n.dragDetails!;
          if (dd.sourceTimeStamp != null)
            _vt.addPosition(dd.sourceTimeStamp!, dd.globalPosition);
          _pulled += -(n.scrollDelta ?? 0);
          widget.onPull?.call(-(n.scrollDelta ?? 0));
        } else if (n is ScrollEndNotification && _pulling) {
          _pulling = false;
          final v =
              n.dragDetails?.primaryVelocity ??
              (_pulled > 24 ? _vt.getVelocity().pixelsPerSecond.dy : 0.0);
          _pulled = 0;
          widget.onPullEnd?.call(v);
        }
        return false;
      },
      child: PageView(
        scrollDirection: Axis.vertical,
        physics: widget.live || _pulling
            ? const PageScrollPhysics()
            : const NeverScrollableScrollPhysics(),
        children: widget.pages,
      ),
    );
  }
}

/// The hand-over to a live view: [live] goes on top (fading in over a black
/// ground unless [instant]); once it's fully in, the morph drawn [under] it
/// is dropped, so nothing of it shows when the live view moves (swiping
/// clock faces, browsing covers).
class _LiveOver extends StatefulWidget {
  const _LiveOver({
    required this.on,
    required this.under,
    required this.live,
    this.instant = false,
  });
  final bool on, instant;
  final Widget under, live;
  @override
  State<_LiveOver> createState() => _LiveOverState();
}

class _LiveOverState extends State<_LiveOver> {
  bool _covered = false;
  Timer? _t;

  @override
  void didUpdateWidget(_LiveOver old) {
    super.didUpdateWidget(old);
    if (!widget.on) {
      _t?.cancel();
      _covered = false;
    }
  }

  @override
  void dispose() {
    _t?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (widget.on && !_covered && _t == null) {
      _t = Timer(Duration(milliseconds: widget.instant ? 32 : 360), () {
        _t = null;
        if (mounted && widget.on) setState(() => _covered = true);
      });
    }
    return Stack(
      fit: StackFit.expand,
      children: [
        if (!_covered) widget.under,
        if (widget.on)
          Positioned.fill(
            child: widget.instant
                ? widget.live
                : _FadeIn(
                    child: ColoredBox(color: Colors.black, child: widget.live),
                  ),
          ),
      ],
    );
  }
}

/// Fades its child in once, quickly (hand-over to a live view).
class _FadeIn extends StatelessWidget {
  const _FadeIn({required this.child});
  final Widget child;
  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
    tween: Tween(begin: 0, end: 1),
    duration: const Duration(milliseconds: 320),
    builder: (context, v, child) => Opacity(opacity: v, child: child),
    child: child,
  );
}

// ---- music -------------------------------------------------------------------------------------

class _MusicMorph extends StatelessWidget {
  const _MusicMorph({required this.m});
  final MorphView m;

  @override
  Widget build(BuildContext context) {
    final t = m.t;
    final s = m.state;
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    final F = m.fromSize, A = m.area;
    // The cover-flow's front cover (same geometry as CoverFlowStage there).
    final stage = Rect.fromLTRB(
      A.left + musicStageInsets.left,
      A.top + musicStageInsets.top,
      A.right - musicStageInsets.right,
      A.bottom - musicStageInsets.bottom,
    );
    final panelH = math.min(stage.height, stage.width / 2.2);
    var side = panelH * 0.84;
    var coverF = Rect.fromCenter(
      center: stage.center,
      width: side,
      height: side,
    );
    // No queue: the solo layout shows the art in its own shape (16:9 video
    // thumbnails): fly to exactly that rect and corner.
    if (!hasQueue(s)) {
      final (r, radius) = soloArt(s, stage.size);
      coverF = r.shift(stage.topLeft);
      side = radius / 0.055;
    }
    final art = bytes != null
        ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
        : const DecoratedBox(
            decoration: BoxDecoration(
              // Same as the cover-flow's placeholder (no colour pop when it takes over).
              gradient: LinearGradient(
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
                colors: [Color(0xFF2A2633), Color(0xFF141416)],
              ),
            ),
            child: Center(
              child: Icon(
                Icons.music_note_rounded,
                color: Colors.white24,
                size: 56,
              ),
            ),
          );
    final r0 = _radiusOf(m.look, F);
    if (m.look == Look.widget)
      return _widgetMusic(m, art: art, coverF: coverF, side: side);
    final under = Stack(
      fit: StackFit.expand,
      children: [
        // See-through: the covers fanning in behind must show.
        // The art itself becomes the front cover.
        _at(
          Offset.zero & F,
          coverF,
          t,
          ClipRRect(
            borderRadius: BorderRadius.circular(
              lerpDouble(r0, side * 0.055, t)!,
            ),
            child: art,
          ),
        ),
        // Home's controls and labels step out first.
        if (t < 0.45 &&
            ((m.look == Look.stack && F.height >= 240) || m.look == Look.pill))
          Positioned.fill(
            child: Opacity(
              opacity: 1 - _smooth(0, 0.45, t),
              // Laid out at the card's size and scaled as one picture (never re-flows).
              child: FittedBox(
                fit: BoxFit.fill,
                child: SizedBox.fromSize(
                  size: F,
                  child: m.look == Look.pill
                      ? PillLabel(state: s, size: F)
                      : MusicCard(state: s, artless: true),
                ),
              ),
            ),
          ),
      ],
    );
    return _LiveOver(
      on: m.live || (m.saver && t > 0.995),
      // Same pixels as the fanned-in covers: take over instantly (no fade).
      instant: true,
      under: under,
      live: GestureDetector(
        // Taps here belong to the music view (they bring up its bar).
        behavior: HitTestBehavior.opaque,
        onTap: () {},
        child: SafeArea(
          child: MusicFull(state: s, saver: m.saver),
        ),
      ),
    );
  }
}

/// The Widget style's music: the album art itself glides and becomes the
/// cover-flow's front cover; the widget's controls step out around it.
Widget _widgetMusic(
  MorphView m, {
  required Widget? art,
  required Rect coverF,
  required double side,
}) {
  final t = m.t, F = m.fromSize, s = m.state;
  final medium = F.width > F.height * 1.45;
  final pad = F.shortestSide * 0.09;
  final artC = medium
      ? Rect.fromLTWH(pad, pad, F.height - 2 * pad, F.height - 2 * pad)
      : Offset.zero & F;
  final r0 = medium ? 16.0 : W.radius(F);
  // Fully grown, the cover-flow (under this) draws the front cover itself.
  final settled = m.live || (m.saver && t > 0.995);
  final moving = art == null || settled
      ? const SizedBox.shrink()
      : _at(
          artC,
          coverF,
          t,
          ClipRSuperellipse(
            borderRadius: BorderRadius.circular(
              lerpDouble(r0, side * 0.055, t)!,
            ),
            child: art,
          ),
        );
  // The rest of the widget (title pill, sound button, shading) steps out;
  // it stays mounted, invisible, so the widget's element comes back whole.
  final chrome = Positioned.fill(
    child: IgnorePointer(
      child: Opacity(
        opacity: 1 - _smooth(0, 0.45, t),
        // Laid out at the widget's size and scaled as one picture (never re-flows).
        child: FittedBox(
          fit: BoxFit.fill,
          child: SizedBox.fromSize(
            size: F,
            child: KeyedSubtree(
              key: m.contentKey,
              child: WMusic(state: s, artless: true),
            ),
          ),
        ),
      ),
    ),
  );
  // The transport and progress: the same buttons, gliding to the player bar.
  // The player: one floating capsule (transport · song · like · sound),
  // arriving as the view lands.
  final controls = Positioned.fill(
    child: IgnorePointer(
      ignoring: !m.live,
      child: Opacity(
        opacity: _smooth(0.5, 1, m.extra),
        child: MusicCapsule(state: s, saver: m.saver),
      ),
    ),
  );
  return Stack(
    fit: StackFit.expand,
    children: medium ? [chrome, moving, controls] : [moving, chrome, controls],
  );
}

// ---- core grid ----------------------------------------------------------------------------------

class _GridMorph extends StatelessWidget {
  const _GridMorph({required this.m});
  final MorphView m;

  @override
  Widget build(BuildContext context) {
    final t = m.t;
    final F = m.fromSize, A = m.area;
    final circle = m.look == Look.circle;
    final sideC = math.min(F.width - 46, F.height - 18 - 44);
    final gridC = circle
        ? Rect.fromCenter(
            center: F.center(Offset.zero),
            width: F.width * 0.4,
            height: F.width * 0.4,
          )
        : Rect.fromLTWH((F.width - sideC) / 2, 44, sideC, sideC);
    final sideF = A.height - 76;
    final gridF = Rect.fromCenter(
      center: Offset(A.center.dx, A.top + 56 + sideF / 2),
      width: sideF,
      height: sideF,
    );
    final under = Stack(
      fit: StackFit.expand,
      children: [
        _bg(_homeFill(m.look), _solid(Colors.black), t),
        if (!circle)
          _at(
            const Rect.fromLTWH(20, 18, 80, 15),
            const Rect.fromLTWH(20, 8, 80, 15),
            t,
            _fit(
              'CORE',
              const TextStyle(
                color: Colors.white60,
                fontWeight: FontWeight.w700,
                letterSpacing: 1.4,
              ),
              fade: 1 - _smooth(0, 0.45, t),
            ),
          ),
        if (circle)
          Center(
            child: Icon(
              Icons.grid_view_rounded,
              color: _a(Colors.white54, 1 - _smooth(0, 0.45, t)),
              size: 48,
            ),
          ),
        if (!(circle && m.rest))
          _at(
            gridC,
            gridF,
            t,
            CoreGrid(state: m.state, edit: corePage(m.state) == null),
            opacity: circle ? _inHalf(t) : 1,
          ),
      ],
    );
    return _LiveOver(
      on: m.live,
      under: under,
      live: SafeArea(child: GridFull(state: m.state)),
    );
  }
}

// ---- lists: calendar, AI, notifications ----------------------------------------------------------

class _ListMorph extends StatefulWidget {
  const _ListMorph({required this.m});
  final MorphView m;
  @override
  State<_ListMorph> createState() => _ListMorphState();
}

class _ListMorphState extends State<_ListMorph> {
  int _sel = 0;

  @override
  Widget build(BuildContext context) {
    final m = widget.m;
    final t = m.t, x = m.extra;
    final kind = m.kind;
    final rows = rowsFor(m.state, kind);
    final F = m.fromSize, A = m.area;
    final title = switch (kind) {
      'calendar' => 'TODAY',
      'ai' => 'AI SESSIONS',
      _ => 'NOTIFICATIONS',
    };
    final chip = m.look == Look.chip;
    // Home: header and three rows; fullscreen: a list pane and a details pane.
    Rect rowC(int i) => chip
        ? Rect.fromLTWH(12, F.height / 2, F.width - 24, 0)
        : Rect.fromLTWH(20, 44 + i * 60.0, F.width - 46, 52);
    final paneW = A.width * 0.38;
    Rect rowF(int i) =>
        Rect.fromLTWH(A.left + 24, A.top + 56 + i * 64.0, paneW, 56);
    final detailF = Rect.fromLTWH(
      A.left + 24 + paneW + 18,
      A.top + 56,
      A.width - paneW - 66,
      A.height - 76,
    );
    final sel = rows.isEmpty ? 0 : _sel.within(0, rows.length - 1);
    final children = <Widget>[
      _bg(_homeFill(m.look), _solid(Colors.black), t),
      if (!chip)
        _at(
          const Rect.fromLTWH(20, 18, 160, 15),
          Rect.fromLTWH(A.left + 24, A.top + 24, 160, 15),
          t,
          _fit(
            title,
            const TextStyle(
              color: Colors.white60,
              fontWeight: FontWeight.w700,
              letterSpacing: 1.4,
            ),
          ),
        ),
    ];
    if (rows.isEmpty) {
      children.add(
        Center(
          child: Text(switch (kind) {
            'calendar' => 'Nothing on today',
            'ai' => 'No sessions',
            _ => 'All caught up',
          }, style: const TextStyle(color: kMuted)),
        ),
      );
      return Stack(fit: StackFit.expand, children: children);
    }
    if (m.live) {
      // Same geometry, now a real list you can scroll and tap.
      children.add(
        Positioned.fromRect(
          rect: Rect.fromLTWH(A.left + 24, A.top + 56, paneW, A.height - 76),
          child: ListView.separated(
            padding: EdgeInsets.zero,
            itemCount: rows.length,
            separatorBuilder: (_, _) => const SizedBox(height: 8),
            itemBuilder: (context, i) => SizedBox(
              height: 56,
              child: _RowTile(
                row: rows[i],
                on: i == sel,
                t: 1,
                onTap: () => setState(() => _sel = i),
              ),
            ),
          ),
        ),
      );
    } else {
      for (final (i, r) in rows.take(8).indexed) {
        final onHome = i < 3 && !chip;
        children.add(
          _at(
            onHome ? rowC(i) : rowF(i).shift(const Offset(0, 24)),
            rowF(i),
            onHome ? t : _stagger(x, i - 3),
            _RowTile(
              row: r,
              on: i == sel && t > 0.5,
              t: t,
              fade: onHome ? 1 : _stagger(x, i - 3),
            ),
          ),
        );
      }
    }
    // Details slide in from the right.
    final r = rows[sel];
    children.add(
      _at(
        detailF.shift(const Offset(40, 0)),
        detailF,
        x,
        Container(
          padding: const EdgeInsets.all(22),
          decoration: BoxDecoration(
            color: Colors.white.withValues(alpha: 0.05),
            borderRadius: BorderRadius.circular(22),
          ),
          child: ListView(
            padding: EdgeInsets.zero,
            physics: m.live ? null : const NeverScrollableScrollPhysics(),
            children: [
              Text(
                r.title,
                style: const TextStyle(
                  color: kText,
                  fontSize: 24,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 6),
              Text(r.sub, style: const TextStyle(color: kMuted, fontSize: 16)),
              const SizedBox(height: 14),
              if (r.detail != r.sub)
                Text(
                  r.detail,
                  style: const TextStyle(
                    color: Color(0xFFC9C9D1),
                    fontSize: 16,
                    height: 1.45,
                  ),
                ),
              if (kind == 'ai' && r.id != null) ...[
                const SizedBox(height: 18),
                Align(
                  alignment: Alignment.centerLeft,
                  child: FilledButton.icon(
                    onPressed: () => openAiSession(context, m.state, r.id!),
                    icon: const Icon(Icons.open_in_full_rounded, size: 18),
                    label: const Text('Agents, worktrees and activity'),
                    style: FilledButton.styleFrom(
                      backgroundColor: Colors.white,
                      foregroundColor: Colors.black,
                    ),
                  ),
                ),
              ],
            ],
          ),
        ),
        opacity: x,
      ),
    );
    return Stack(fit: StackFit.expand, children: children);
  }
}

class _RowTile extends StatelessWidget {
  const _RowTile({
    required this.row,
    required this.on,
    required this.t,
    this.onTap,
    this.fade = 1,
  });
  final double fade;
  final RowItem row;
  final bool on;
  final double t;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onTap: onTap == null
        ? null
        : () {
            HapticFeedback.selectionClick();
            onTap!();
          },
    child: AnimatedContainer(
      duration: const Duration(milliseconds: 180),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: Colors.white.withValues(alpha: (on ? 0.14 : 0.07) * fade),
        borderRadius: BorderRadius.circular(lerpDouble(14, 16, t)!),
        border: row.hot
            ? Border.all(color: kOrange.withValues(alpha: 0.55 * fade))
            : null,
      ),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.center,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            row.title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: _a(kText, fade),
              fontWeight: FontWeight.w600,
            ),
          ),
          Text(
            row.sub,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: _a(row.hot ? kOrange : Colors.white60, fade),
              fontSize: 12.5,
            ),
          ),
        ],
      ),
    ),
  );
}

// ---- Home side: a block that expands -----------------------------------------------------------

/// A Home block: draws [MorphView] at rest, dips under the finger, and
/// expands on long-press (or tap, for pebbles and chips). While expanded
/// it hides here, since the expansion *is* this block.
class Expandable extends StatefulWidget {
  const Expandable({
    super.key,
    required this.kind,
    required this.state,
    required this.look,
    this.tapOpens = false,
    this.child,
    this.side,
    this.anchor,
    this.onHold,
    this.card = false,
    this.pictureOnly = false,
  });

  /// [child] is a picture that hands over to the view (it doesn't move
  /// into it as the view's own element).
  final bool pictureOnly;
  final String kind;
  final DeckState state;
  final Look look;
  final bool tapOpens;

  /// Draw this instead of the resting morph (chips, pills…); still expands.
  final Widget? child;

  /// Extra content beside the clock on Home (fades out when expanding).
  final Widget? side;
  final GlobalKey? anchor;

  /// Long-press: this instead of opening (e.g. a context menu); gets the
  /// block's rect on screen.
  final void Function(Rect)? onHold;

  /// Opens [child] as a floating card (the widget itself, larger).
  final bool card;

  @override
  State<Expandable> createState() => _ExpandableState();
}

/// Widget style: the screensaver grows out of the Home widget at [anchor]
/// (the widget itself moves into it, like any opening). False if it's gone.
bool openSaverFrom(GlobalKey anchor) {
  final st = anchor.currentContext?.findAncestorStateOfType<_ExpandableState>();
  if (st == null || !st.mounted) return false;
  st._open(saver: true);
  return true;
}

class _ExpandableState extends State<Expandable> {
  bool _down = false;
  final _token = Object();
  final _drawn = GlobalKey(); // the card as drawn (inside the press dip)

  /// The block's own element: it moves into the open view and back.
  final _content = GlobalKey();
  bool get _moves => widget.look == Look.widget;

  void _open({bool saver = false}) {
    if (expandedSource.value == _token) return;
    // Grow from exactly where it looks right now (dipped under the finger).
    final from = rectOf(_drawn.currentContext ?? context);
    setState(() => _down = false);
    // It leaves its slot in the same frame the open view takes it.
    if (_moves) expandedSource.value = _token;
    // A look of its own (sky, vinyl, lyrics…) isn't the view's morph: its
    // picture hands over to the view (cross-fades as it grows).
    final picture = widget.child != null && widget.pictureOnly;
    expand(
      context,
      widget.state,
      widget.kind,
      from: from,
      look: widget.look,
      source: _token,
      saver: saver,
      side: widget.side,
      preview: _moves && !picture ? null : widget.child,
      content: _moves && !picture ? _content : null,
      contentIsMorph: widget.child == null,
      // Its own look opens as that look, full screen.
      card: widget.card || picture ? widget.child : null,
      fullCard: picture,
    );
  }

  @override
  Widget build(BuildContext context) => KeyedSubtree(
    key: widget.anchor,
    child: Listener(
      onPointerDown: (_) => setState(() => _down = true),
      onPointerUp: (_) => setState(() => _down = false),
      onPointerCancel: (_) => setState(() => _down = false),
      child: GestureDetector(
        onTap: widget.tapOpens ? _open : null,
        onLongPress: widget.onHold == null
            ? _open
            : () {
                setState(() => _down = false);
                final r = rectOf(_drawn.currentContext ?? context);
                if (r != null) widget.onHold!(r);
              },
        child: AnimatedScale(
          scale: _down ? 0.97 : 1,
          duration: _down ? W.quick : W.medium,
          curve: _down ? Curves.easeOut : W.spring,
          child: ValueListenableBuilder<Object?>(
            key: _drawn,
            valueListenable: expandedSource,
            builder: (context, src, _) {
              final away = src == _token;
              if (_moves) {
                // While open, the slot keeps its size and nothing else.
                if (away) return const SizedBox.expand();
                return widget.child != null
                    ? KeyedSubtree(key: _content, child: widget.child!)
                    : LayoutBuilder(
                        builder: (context, c) => ClipRSuperellipse(
                          borderRadius: BorderRadius.circular(
                            _radiusOf(widget.look, c.biggest),
                          ),
                          child: KeyedSubtree(
                            key: _content,
                            child: MorphView.rest(
                              kind: widget.kind,
                              state: widget.state,
                              look: widget.look,
                              size: c.biggest,
                              side: widget.side,
                            ),
                          ),
                        ),
                      );
              }
              final body =
                  widget.child ??
                  LayoutBuilder(
                    builder: (context, c) => ClipRRect(
                      borderRadius: BorderRadius.circular(
                        _radiusOf(widget.look, c.biggest),
                      ),
                      child: MorphView.rest(
                        kind: widget.kind,
                        state: widget.state,
                        look: widget.look,
                        size: c.biggest,
                        side: widget.side,
                      ),
                    ),
                  );
              return Opacity(opacity: away ? 0 : 1, child: body);
            },
          ),
        ),
      ),
    ),
  );
}
