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
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';
import 'package:timezone/timezone.dart' as tz;

import 'apps_tiles.dart' show MeetingTile;
import 'deck_state.dart';
import 'fullscreen.dart';
import 'glance.dart';
import 'theme.dart';
import 'tiles.dart';
import 'wmusic_view.dart';
import 'wweather.dart' show WHourly, WWeek;
import 'wtiles.dart' show AudioOverlay, WMusic;
import 'feedback.dart';
import 'zoom_morph.dart';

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

/// Bump to wake the screensaver as a touch would (the PC is back after
/// "sleep with the PC").
final saverDismiss = ValueNotifier<int>(0);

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

/// What the screensaver opens with: at night only the clock; else the first
/// of [standbyViews].
String saverKind(DeckState s, {String? open}) => standbyViews(s, open: open).first;

/// The screensaver's views, what matters most first: a meeting that's on, a
/// Discord call you're in, what's playing, else the view that was open, and
/// always the clock. More than one: swipe sideways between them.
List<String> standbyViews(DeckState s, {String? open}) {
  if (s.nightNow) return const ['clock'];
  List<Map> items(String id) => ((s.feeds[id]?['items'] as List?) ?? const []).cast<Map>();
  return {
    if (s.path != LinkPath.offline || s.pressSink != null) ...[
      if (items('meeting').isNotEmpty) 'meeting',
      // (Not in a call: its list holds the saved channels.)
      if (items('discord').any((i) => '${i['tap']}'.startsWith('person:'))) 'discord',
    ],
    if (s.nowPlaying?.playing ?? false) 'music',
    ?open,
    'clock',
  }.toList();
}

/// The screensaver is in night mode right now (dimmer, red, clock only).
final saverNight = ValueNotifier<bool>(false);

/// A widget's rect on screen.
Rect? rectOf(BuildContext context) {
  final box = context.findRenderObject() as RenderBox?;
  if (box == null || !box.hasSize || !box.attached) return null;
  return box.localToGlobal(Offset.zero) & box.size;
}

/// How a block starts out. Everything uses the Widget look now (squircle
/// surface, its own layout), the screensaver included; [chip] is only kept
/// so older callers still compile, and is drawn exactly like [widget].
enum Look {
  /// Legacy: treated as [widget].
  chip,

  /// A widget of the Widget style (squircle surface, its own layout).
  widget,
}

/// A Widget-style widget of [f] is the small size class (about 2×2).
bool _isSmall(Size f) => f.width <= f.height * 1.45 && f.shortestSide <= 260;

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
// The rest of Home fades out (and recedes). Not in the last 2 % of a close:
// Home is back at exactly full size before the view is handed back (it
// used to be ~0.2 % small and snapped up, shifting all of Home by half a
// pixel in the hand-back frame).
double _out(double p) => _ramp(0.02, 0.42, p);
// All geometry rides ONE curve (the spring's p): the card's position, size,
// corners and every element inside move in straight lines, in sync, with no
// direction changes. (Separate glide-to-centre and grow phases made content
// travel a dog-leg — out one way, then back — and arrive at different times.)
double _moveX(double p) => p;
double _moveY(double p) => p;
double _grow(double p) => p;
double _extra(double p) =>
    _ramp(0.5, 1, p); // what's behind/around it staggers in

/// Expands [kind] out of [from] (the block's rect on screen). Without
/// [from] (a screensaver with no widget on Home) it grows from the middle.
/// [over]: the screensaver over whatever is open (a sheet, another page, a
/// screen that isn't Home): it fades in at full size and fades out again;
/// what's under it is left as it is, so waking shows the same screen, with
/// what was typed in it.
/// [look] is ignored: every view, the screensaver too, uses the Widget look.
Future<void> expand(
  BuildContext context,
  DeckState state,
  String kind, {
  Rect? from,
  Rect? Function()? fromNow,
  Look? look,
  Object? source,
  bool saver = false,
  Widget? preview,
  GlobalKey? content,
  bool contentIsMorph = true,
  Widget? card,
  bool fullCard = false,
  bool over = false,
}) {
  if (!saver) Fb.click();
  AudioOverlay.dismiss();
  return Navigator.of(context).push(
    _ExpandRoute(
      state: state,
      kind: kind,
      from: from,
      fromNow: fromNow,
      source: source,
      saver: saver,
      preview: preview,
      content: content,
      contentIsMorph: contentIsMorph,
      card: card,
      fullCard: fullCard,
      over: over,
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
    this.fromNow,
    this.source,
    this.saver = false,
    this.preview,
    this.content,
    this.contentIsMorph = true,
    this.card,
    this.fullCard = false,
    this.over = false,
  });
  final bool fullCard, over;
  final DeckState state;
  final String kind;
  final Rect? from;
  final Rect? Function()? fromNow;
  final Object? source;
  final bool saver;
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
    return _Expanded(
      state: state,
      kind: kind,
      from: from,
      fromNow: fromNow,
      source: source,
      saver: saver,
      preview: preview,
      content: content,
      contentIsMorph: contentIsMorph,
      card: card,
      fullCard: fullCard,
      over: over,
    );
  }
}

class _Expanded extends StatefulWidget {
  const _Expanded({
    required this.state,
    required this.kind,
    required this.from,
    this.fromNow,
    this.source,
    this.saver = false,
    this.preview,
    this.content,
    this.contentIsMorph = true,
    this.card,
    this.fullCard = false,
    this.over = false,
  });
  final DeckState state;
  final String kind;
  final Rect? from;

  /// Where the block's slot on Home is right now. The view lands there,
  /// not where the block was when it opened: it opened dipped under the
  /// finger (3 % smaller) and the slot has since sprung back to full size,
  /// or Home has re-laid out meanwhile. (Landing on the old rect made the
  /// widget pop a few pixels bigger the moment it was handed back.)
  final Rect? Function()? fromNow;
  final Object? source;
  final bool saver;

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

  /// Over a sheet or page: see [expand].
  final bool over;

  /// Opens as a floating card holding [card] (the widget itself), not a
  /// fullscreen view.
  final Widget? card;

  @override
  State<_Expanded> createState() => _ExpandedState();
}

class _ExpandedState extends State<_Expanded> with TickerProviderStateMixin {
  late final AnimationController _p = AnimationController(vsync: this);

  /// The screensaver's dim (and night warmth): fades in on sleep, out on wake.
  /// 1 s (was 1.8 s): each saver start drew ~100 frames just for this fade;
  /// it's still a slow, eased dim.
  late final AnimationController _dim = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1000),
    reverseDuration: const Duration(milliseconds: 500),
  );
  bool _closing = false;

  /// Home rests while this covers it (unless a view under this one already
  /// has it resting: then it's that view's to wake).
  late final bool _rests = !widget.over || !homeFrozen.value;

  /// Closed: the block has moved back to Home (this draws nothing more).
  bool _released = false;

  /// Widget-style music: the cover-flow, lyrics and queue pages (vertical).
  final _musicPages = PageController();

  /// (A card taken over by the screensaver keeps showing its card.)
  bool get _wMusic => _kind == 'music' && (!_card || _kind == widget.kind);

  /// Still growing open: a second tap (of a double tap) is ignored.
  bool get _settling => !_closing && _p.isAnimating && _p.value < 0.9;
  bool get _card => widget.card != null;

  late String _kind = widget.kind;
  late bool _saver = widget.saver;
  String? _before; // the view that was open before it became the screensaver

  /// What the screensaver offers now, and what it offered last.
  List<String> _views = const [];

  /// What was showing has ended (the music paused…): a moment's grace, a
  /// song change isn't an end.
  Timer? _leave;

  /// The dots show for a moment after a swipe or a change.
  final _dots = ValueNotifier<bool>(false);
  Timer? _dotsOff;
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
    _rests; // decided now, before this view changes anything
    // The block left Home in this same frame (its Expandable set this before
    // pushing); only blocks opened from elsewhere set it here.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      fullOpen.value++;
      if (widget.source != null && expandedSource.value != widget.source)
        expandedSource.value = widget.source;
    });
    saverRequest.addListener(_onSaverRequest);
    saverDismiss.addListener(_onSaverDismiss);
    // A card leaves Home visible behind it, dimmed.
    if (!widget.over) _p.addListener(
      () => homeOut.value =
          _out(_p.value) * (_card && !widget.fullCard ? 0.6 : 1),
    );
    _p.addStatusListener((st) {
      // Fully open: Home is hidden, it can stop rebuilding.
      if (st == AnimationStatus.completed &&
          _p.value >= 0.999 &&
          !_closing &&
          !_card &&
          _rests)
        homeFrozen.value = true;
    });
    if (_saver) _startSaver();
    _run(1, 0, _saver ? 0.8 : 0.48);
  }

  @override
  void dispose() {
    saverRequest.removeListener(_onSaverRequest);
    saverDismiss.removeListener(_onSaverDismiss);
    if (_saver) {
      saverOn = false;
      saverNight.value = false;
    }
    final src = widget.source, over = widget.over, rests = _rests;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      fullOpen.value--;
      if (over) {
        if (rests) homeFrozen.value = false;
        return; // what's under it still needs the rest of Home as it is
      }
      if (expandedSource.value == src) expandedSource.value = null;
      homeOut.value = 0;
      homeFrozen.value = false;
    });
    _drift?.cancel();
    _stopViews();
    _dotsOff?.cancel();
    _dots.dispose();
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
      ratio: 1,
    );
    final sim = SpringSimulation(
      spring,
      _p.value,
      to,
      velocity,
      // Settles within 0.05 % (a few tenths of a pixel even across the
      // screen): it used to stop up to 0.2 % short and the hand-back frame
      // made up the rest in one step (a card of text visibly shifting).
      tolerance: const Tolerance(distance: 0.0005, velocity: 0.01),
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
    if (_rests) homeFrozen.value =
        false; // Home shows again as this collapses: refresh it now
    Fb.tick();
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
    if (_rests) homeFrozen.value = false;
    _p.stop();
  }

  void _startSaver() {
    saverNight.value = _nightTint = widget.state.nightNow;
    saverOn = true;
    _dim.forward();
    _drift?.cancel();
    // Once a minute: burn-in care moves it a few pixels, and night mode
    // looks at the clock (or the room's light) again.
    _drift = Timer.periodic(const Duration(minutes: 1), (_) => _minute());
    _views = standbyViews(widget.state, open: _before);
    if (_views.length > 1) _showDots();
    widget.state.addListener(_onActivity);
    _checkNight();
  }

  void _stopViews() {
    _leave?.cancel();
    _leave = null;
    widget.state.removeListener(_onActivity);
  }

  void _showDots() {
    _dots.value = true;
    _dotsOff?.cancel();
    _dotsOff = Timer(const Duration(seconds: 3), () {
      if (mounted) _dots.value = false;
    });
  }

  /// Something started or ended while it shows: what's new and matters more
  /// comes up once (swiping away from it isn't fought).
  void _onActivity() {
    if (!mounted || !_saver || _closing) return;
    final now = standbyViews(widget.state, open: _before);
    if (listEquals(now, _views)) return;
    final came = now.where((v) => !_views.contains(v)).firstOrNull;
    _views = now;
    if (now.contains(_kind)) {
      _leave?.cancel();
      _leave = null;
    } else {
      _leave ??= Timer(const Duration(seconds: 15), () {
        _leave = null;
        if (mounted && _saver && !_closing && !_views.contains(_kind)) _showView(_views.first);
      });
    }
    if (came != null && came != _kind && (!now.contains(_kind) || now.indexOf(came) < now.indexOf(_kind))) _showView(came);
  }

  void _showView(String kind) {
    setState(() => _kind = kind);
    _showDots();
  }

  /// Sideways over the screensaver: the next view (or the one before).
  void _swipe(int by) {
    if (_views.length < 2) return;
    final at = _views.indexOf(_kind);
    Fb.tick();
    _showView(_views[(math.max(0, at) + by) % _views.length]);
  }

  void _minute() {
    if (!mounted || !_saver) return;
    if (widget.state.saverShift) setState(() => _shift = (_shift + 1) % _shifts.length);
    _checkNight();
  }

  /// Night starts or ends while the screensaver shows: the tint and the
  /// backlight follow, and only the clock stays.
  Future<void> _checkNight() async {
    await widget.state.readRoomLight();
    if (!mounted || !_saver) return;
    final night = widget.state.nightNow;
    if (night != saverNight.value) saverNight.value = night;
    setState(() {
      _nightTint = night;
      if (night) _kind = 'clock';
    });
    _onActivity(); // the others go at night, and come back after
  }

  void _onSaverRequest() {
    // Only the view you're looking at (not one under a sheet or page).
    if (_saver ||
        _closing ||
        !mounted ||
        // A card is a tile in the middle: the screensaver fades in over it.
        (_card && !widget.fullCard) ||
        !(ModalRoute.of(context)?.isCurrent ?? false))
      return;
    setState(() {
      _before = _kind;
      _kind = saverKind(widget.state, open: _kind);
      _saver = true;
    });
    _startSaver();
  }

  void _onSaverDismiss() {
    if (_saver && !_closing && mounted) _wake();
  }

  void _wake() {
    _stopViews();
    saverNight.value = false;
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
      // on the way (not cut off at the end). (Night turned it into the
      // clock: back to the widget's own view as it shrinks.)
      _drift?.cancel();
      saverOn = false;
      setState(() {
        _shift = 0;
        _kind = widget.kind;
      });
      _close();
    }
    _dim.reverse();
  }

  /// The dim's colour is night's red (kept while it fades out on waking).
  bool _nightTint = false;

  @override
  Widget build(BuildContext context) {
    if (_released) return const SizedBox.shrink();
    final size = MediaQuery.sizeOf(context);
    final pad = MediaQuery.paddingOf(context);
    // A card: centred, big enough to read a list, Home showing around it.
    final full = _card && !widget.fullCard
        ? Rect.fromCenter(
            // Centred in the safe area (clear of the camera cutout).
            center: Offset(
              (pad.left + size.width - pad.right) / 2,
              (pad.top + size.height - pad.bottom) / 2,
            ),
            width: math.min((size.width - pad.horizontal) * 0.62, 760),
            height: (size.height - pad.vertical) * 0.88,
          )
        : Offset.zero & size;
    // Measured each frame (see [_Expanded.fromNow]).
    Rect fromNow() =>
        (widget.over ? full : _slot()) ??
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
        child: _faded(Stack(
          children: [
            if (widget.over) const Positioned.fill(child: ColoredBox(color: Colors.black)),
            // A look of its own (sky, vinyl…): it zooms open full screen (no reflow), see [_zoomView].
            if (_zoom) _zoomView(size, full, fromNow),
            // Music: one cover-flow from first frame to last (the other covers
            // fan out behind the art as it becomes the front cover), with
            // lyrics and the queue below it. The screensaver taking over an
            // open view (or waking from it) cross-fades it with that view.
            Positioned.fill(
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 450),
                child: _wMusic && !_zoom
                    ? KeyedSubtree(
                        key: const ValueKey('music'),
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
                                  p: widget.over ? 1 : p.clamp(0.0, 1.0),
                                  settled: settled,
                                  saver: _saver,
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
                              );
                            },
                          ),
                        ),
                      )
                    : const SizedBox.shrink(),
              ),
            ),
            if (_card)
              Positioned.fill(child: _gestures(size, const SizedBox.expand())),
            if (!_zoom)
              AnimatedBuilder(
                // Progress and live data (track changes, edits, new rows…).
                animation: Listenable.merge([_p, widget.state]),
                builder: (context, _) {
                  final from = fromNow();
                  // Fading in or out, it's laid out open from the first frame.
                  final p = widget.over ? 1.0 : _p.value;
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
                    W.radius(from.size),
                    _card ? 34 : 0,
                    g,
                  )!;
                  final settled = _p.value > 0.995 && !_closing;
                  if (_card) {
                    return Positioned.fromRect(
                      rect: r,
                      child: _clip(
                        radius,
                        child: _cardLayers(r.size, from.size, full.size, g),
                      ),
                    );
                  }
                  // Music, fully open: taps belong to the cover-flow and the
                  // controls; the controls ride along when paging to lyrics.
                  final musicOpen = _wMusic && settled;
                  _gesturesOff = musicOpen;
                  return Positioned.fromRect(
                    rect: r,
                    // Paging to lyrics lifts the view with the pages: a
                    // transform per scroll frame, not a rebuilt morph.
                    child: _lifted(_gestures(
                      size,
                      _clip(
                        radius,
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
                                      t: g.clamp(0.0, 1.0),
                                      extra: _extra(p.clamp(0.0, 1.0)),
                                      fromSize: from.size,
                                      fullSize: size,
                                      pad: MediaQuery.paddingOf(context),
                                      live: settled && !_saver,
                                      saver: _saver,
                                      contentKey:
                                          widget.contentIsMorph ||
                                              _kind != widget.kind
                                          ? null
                                          : widget.content,
                                      onPull: (dy) {
                                        _grab();
                                        _p.value =
                                            (_p.value -
                                                    dy / (size.height * 0.9))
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
                    )),
                  );
                },
              ),
            // Screensaver dim; one touch wakes it (and does nothing else).
            Positioned.fill(
              child: IgnorePointer(
                ignoring: !_saver,
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: _wake,
                  onVerticalDragStart: (_) => _wake(),
                  onHorizontalDragStart: (_) {
                    _slid = 0;
                    if (_views.length < 2) _wake();
                  },
                  onHorizontalDragUpdate: (d) => _slid += d.delta.dx,
                  onHorizontalDragEnd: (_) {
                    if (_saver && !_closing && _slid.abs() > 24) _swipe(_slid < 0 ? 1 : -1);
                  },
                  child: _saver ? Align(alignment: Alignment.bottomCenter, child: _dotRow()) : const SizedBox.expand(),
                ),
              ),
            ),
          ],
        )),
      ),
    );
  }

  double _slid = 0;

  Widget _dotRow() => ValueListenableBuilder<bool>(
    valueListenable: _dots,
    builder: (context, on, _) => AnimatedOpacity(
      opacity: on && _views.length > 1 ? 1 : 0,
      duration: W.medium,
      child: Padding(
        padding: const EdgeInsets.only(bottom: 14),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final v in _views)
              Container(
                width: 6,
                height: 6,
                margin: const EdgeInsets.symmetric(horizontal: 4),
                decoration: BoxDecoration(shape: BoxShape.circle, color: v == _kind ? Colors.white70 : Colors.white24),
              ),
          ],
        ),
      ),
    ),
  );

  /// [_Expanded.over]: the whole view fades as one; nothing moves.
  Widget _faded(Widget child) => widget.over
      ? AnimatedBuilder(
          animation: _p,
          builder: (context, child) => Opacity(opacity: _p.value.clamp(0.0, 1.0), child: child),
          child: child,
        )
      : child;

  /// A card on its way. A widget re-fits itself at each size, and every
  /// size step it has (a line that wraps, a row that appears, a second
  /// column) used to pop mid-way. Now it's laid out at the card's size as
  /// it grows (so the number, the title, the rows grow and move as one
  /// thing), but its steps are locked (see [LayoutLock]): to Home's layout
  /// for the first half of the way, to the open card's for the second,
  /// handing over in place around the middle (what both share sits in
  /// the same spot in both; only what differs fades). Near either end it
  /// isn't re-laid out at all, just scaled the last few pixels (a line of
  /// text re-fitting in the last frames used to flick as it landed). The
  /// open one is the widget itself, moved here from Home; Home's is a
  /// copy that goes once the open one is opaque.
  Widget _cardLayers(Size at, Size home, Size open, double g) {
    final fin = _smooth(0.4, 0.6, g);
    // A part both layouts show in different places (see [SharedSlot]) is
    // drawn once while they hand over, gliding between its two places.
    final flying = fin > 0 && fin < 1;
    Widget layer(ValueKey<String> key, Size lock, bool live, Widget child) {
      final laid = live ? at : lock;
      return Positioned(
        key: key,
        left: 0,
        top: 0,
        width: laid.width,
        height: laid.height,
        child: Transform(
          transform: Matrix4.diagonal3Values(at.width / laid.width, at.height / laid.height, 1),
          child: LayoutLock(
            lock: lock,
            actual: laid,
            child: FlightScope(flight: _flight, open: key.value == 'open', flying: flying, child: child),
          ),
        ),
      );
    }

    return Stack(
      clipBehavior: Clip.hardEdge,
      children: [
        if (fin < 1)
          layer(
            const ValueKey('home'),
            home,
            g > 0.03,
            IgnorePointer(child: widget.card!),
          ),
        layer(
          const ValueKey('open'),
          open,
          // (Unseen until the hand-over: kept at its own size till then.)
          fin > 0 && g < 0.97,
          Opacity(
            opacity: fin,
            child: KeyedSubtree(key: widget.content, child: widget.card!),
          ),
        ),
        Positioned.fill(
          child: IgnorePointer(
            child: CustomPaint(key: _flightHost, painter: flying ? FlightPainter(_flight, fin, _flightHost) : null),
          ),
        ),
      ],
    );
  }

  final _flight = Flight();
  final _flightHost = GlobalKey();

  /// The music view rides up with its pages (lyrics, queue below).
  Widget _lifted(Widget child) => AnimatedBuilder(
    animation: _musicPages,
    builder: (context, child) {
      final lift =
          _wMusic && _musicPages.hasClients && _musicPages.position.hasPixels
          ? _musicPages.offset
          : 0.0;
      return Transform.translate(offset: Offset(0, -lift), child: child);
    },
    child: child,
  );

  Rect? _lastSlot;

  /// The block's slot on Home now (else where it was last seen).
  Rect? _slot() {
    final r = widget.fromNow?.call();
    if (r != null && !r.isEmpty) _lastSlot = r;
    return _lastSlot ?? widget.from;
  }

  /// A look of its own opens by zooming: the view is never re-laid out
  /// while it moves.
  bool get _zoom => widget.fullCard && !_saver && _kind == widget.kind;

  /// ...and it draws that zoom itself (see [ZoomMorph]).
  late final bool _selfZoom = widget.content != null && selfZooms(widget.card);

  /// iOS-like: the widget's picture zooms up out of its spot while the
  /// finished view, scaled to the same box, fades in over it. Both are
  /// laid out once at their own sizes and only scaled: nothing stretches or
  /// spills. Closing is the same in reverse.
  Widget _zoomView(Size size, Rect full, Rect Function() fromNow) => AnimatedBuilder(
    animation: Listenable.merge([_p, widget.state, _musicPages]),
    builder: (context, _) {
      final from = fromNow();
      final p = _p.value;
      final g = p.clamp(0.0, 1.0);
      // One box grows straight from the widget to the view. Both pictures
      // sit in it, scaled uniformly to cover it: they move and grow exactly
      // with it, never re-laid out.
      final box = Rect.lerp(from, full, p)!;
      final vis = box;
      final view = box;
      final settled = p > 0.995 && !_closing;
      _gesturesOff = _wMusic && settled;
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
      final pad = MediaQuery.paddingOf(context);
      final body = Stack(
        children: [
          if (_selfZoom)
            // A look that draws its own zoom (the sky, the vinyl): the
            // widget itself, moved here from Home, laid out in the growing
            // box and placing its parts between its Home layout and its
            // full one. One picture all the way: what both layouts show
            // (the temperature, the sky, the record) moves and grows.
            Positioned.fill(
              child: Padding(
                // Full screen, but its content stays clear of the cutout.
                padding: EdgeInsets.lerp(EdgeInsets.zero, pad, g)!,
                child: ZoomMorph(
                  t: g,
                  from: from.size,
                  to: pad.deflateSize(full.size),
                  child: IgnorePointer(
                    ignoring: !settled,
                    child: KeyedSubtree(key: widget.content, child: widget.card!),
                  ),
                ),
              ),
            )
          else if (_card && widget.preview != null) ...[
            // The widget's look, full screen: its Home picture hands over to
            // the same look laid out once at the full size.
            scaled(
              box,
              from.size,
              IgnorePointer(
                child: Opacity(opacity: fout, child: widget.preview!),
              ),
            ),
            scaled(
              view,
              full.size,
              Opacity(
                opacity: fin,
                // Full screen, but its content stays clear of the cutout.
                child: IgnorePointer(
                  ignoring: !settled,
                  child: Padding(padding: MediaQuery.paddingOf(context), child: widget.card!),
                ),
              ),
            ),
          ] else if (_card)
            scaled(
              view,
              full.size,
              KeyedSubtree(key: widget.content, child: widget.card!),
            ),
        ],
      );
      return Positioned.fromRect(
        rect: vis,
        child: _gestures(
          size,
          _clip(
            lerpDouble(W.radius(from.size), 0, g)!,
            // Solid under both pictures: a neutral dark, going to the view's
            // black as it opens.
            child: ColoredBox(
              color: Color.lerp(
                const Color(0xFF1C1C1F),
                Colors.black,
                _smooth(0.3, 0.9, g),
              )!,
              child: body,
            ),
          ),
        ),
      );
    },
  );

  /// The saver's dim drawn over [child] only (the saver), never over Home.
  Widget _tinted(Widget child) => Stack(
    fit: StackFit.passthrough,
    children: [
      // Its own layer, so each frame of the dim re-records one rect over it
      // instead of repainting the whole view. (Not the multiply painter
      // itself: a cached layer of it would lose the blend with what's under.)
      RepaintBoundary(child: child),
      Positioned.fill(
        child: IgnorePointer(
          child: CustomPaint(
            painter: _Multiply(
              _dim,
              // Night: red-amber (white becomes a dim ember), else grey.
              _nightTint ? const Color(0xFFA0301A) : const Color(0xFF999999),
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

  Widget _clip(double radius, {required Widget child}) => ClipRSuperellipse(
    borderRadius: BorderRadius.circular(radius),
    child: child,
  );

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
    required this.t,
    required this.fromSize,
    required this.fullSize,
    this.extra = 0,
    this.pad = EdgeInsets.zero,
    this.live = false,
    this.saver = false,
    this.contentKey,
    this.onPull,
    this.onPullEnd,
  });

  /// On Home: the block as it rests (t = 0) at [size]. [look] is ignored
  /// (always the Widget look).
  factory MorphView.rest({
    required String kind,
    required DeckState state,
    Look? look,
    required Size size,
  }) =>
      MorphView(kind: kind, state: state, t: 0, fromSize: size, fullSize: size);

  final String kind;
  final DeckState state;
  final double t, extra;
  final Size fromSize, fullSize;
  final EdgeInsets pad;
  final bool live, saver;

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
    // Standby only: the widgets as they are, in the middle.
    'meeting' || 'discord' => ColoredBox(
      color: Colors.black,
      child: Center(
        child: SizedBox(
          width: math.min(area.width * 0.7, 640),
          height: math.min(area.height * 0.78, 420),
          child: kind == 'meeting' ? MeetingTile(state: state) : FeedTile(tile: TileDef('standby', 0, 0, 4, 3, '', null, 'Feed', 'discord'), state: state, embedded: true),
        ),
      ),
    ),
    // Every other view opens as a card (the widget itself), not a morph.
    _ => const SizedBox.shrink(),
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

/// Like [_at], but on an arc instead of a straight line: for pieces that
/// end up beside something growing where they started (the weather's
/// description and details beside the temperature). On one straight line
/// they crossed the growing temperature half way. From above it, a piece
/// changes rows late (one way on screen in both directions); from below
/// ([under]) it gets out sideways first.
Widget _atAside(Rect a, Rect b, double t, Widget child, {bool under = false}) {
  final k = t.clamp(0.0, 1.0);
  final r = Rect.lerp(a, b, t)!;
  final x = under ? 1 - math.pow(1 - k, 3).toDouble() : t;
  final y = under ? t : math.pow(k, 2.5).toDouble();
  return Positioned.fromRect(
    rect: Rect.fromLTWH(lerpDouble(a.left, b.left, x)!, lerpDouble(a.top, b.top, y)!, r.width, r.height),
    child: child,
  );
}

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

/// The [k]-th of a set arriving one after another as [x] goes 0→1.
double _stagger(double x, int k) =>
    _smooth(0, 1, x * 1.6 - 0.12 * math.max(0, k));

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
}) => Surface(
  rich: rich,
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
final widgetTimeStyle = W.display(200, weight: FontWeight.w300);
const _panelColor = Color(0xFF141416);

// ---- weather ---------------------------------------------------------------------------------

class _WeatherMorph extends StatelessWidget {
  const _WeatherMorph({required this.m});
  final MorphView m;

  @override
  Widget build(BuildContext context) {
    final w = m.state.weather;
    final t = m.t;
    final sky = skyFor(w);
    final fromFill = _solid(_panelColor);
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
    // Fully open: the hourly forecast and the week sit below (swipe up).
    return _PullPages(
      live: m.live,
      onPull: m.onPull,
      onPullEnd: m.onPullEnd,
      pages: [
        _widgetWeather(
          context,
          m,
          w,
          sky,
          toFill,
          deg,
          icon,
          desc,
          hourly,
          place,
        ),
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
  final iconC = Rect.fromLTWH(pad, headY, 17, 17);
  final descC = Rect.fromLTWH(pad + 23, headY, leftW - 23, 17);
  final footC = Rect.fromLTWH(pad, F.height - pad * 0.85 - 16, leftW, 16);
  final tempTop = headY + 26, tempBottom = footC.top - 6;
  final th = math.min(tempBottom - tempTop, F.height * 0.42);
  final tempC = Rect.fromLTWH(
    pad - 2,
    tempTop + (tempBottom - tempTop - th) / 2,
    leftW,
    th,
  );
  final hx = pad * 2 + leftW, hw = F.width - hx - pad;
  final day = w['is_day'] == true;
  const align = Alignment.centerLeft;
  const ink = Colors.white;
  final ink2 = Colors.white.withValues(alpha: 0.78);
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
      ),
      _atAside(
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
      _atAside(descC, descF, t, _fit(desc, W.title(14, color: ink), align: align)),
      _at(
        tempC,
        tempF,
        t,
        _fit(deg(w['temp'] as num), W.display(200, color: ink), align: align),
      ),
      // The footer becomes the first details line; the rest arrive under it.
      _atAside(
        under: true,
        footC,
        infoF,
        t,
        _fit(
          '$place  ·  H ${deg(w['high'] as num)}  L ${deg(w['low'] as num)}',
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

/// One-line summaries for under the clock.
List<String> quietLines(DeckState s) {
  final out = <String>[];
  final cal = ((s.feeds['calendar']?['items'] as List?) ?? const [])
      .cast<Map>();
  if (cal.isNotEmpty)
    out.add(
      '${cal.first['title']} · ${cal.first['trailing'] ?? cal.first['sub'] ?? ''}',
    );
  final w = s.weather;
  if (w != null) {
    final unit = ((w['unit'] as String?) ?? '°')
        .replaceAll('C', '')
        .replaceAll('F', '');
    out.add(
      '${(w['temp'] as num).round()}$unit · ${wmo((w['code'] as num).toInt(), w['is_day'] == true).$2}',
    );
  }
  return out;
}

class _ClockMorph extends StatefulWidget {
  const _ClockMorph({required this.m});
  final MorphView m;
  @override
  State<_ClockMorph> createState() => _ClockMorphState();
}

class _ClockMorphState extends State<_ClockMorph> {
  Timer? _tick;
  DateTime _now = clockNow();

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
    Fb.tick();
    setState(() {});
    _schedule(); // the analog face needs seconds, the others don't
  }

  /// Seconds are on show: the analog face's hand, or the digits face's
  /// hairline (open, not the screensaver). Otherwise the clock only needs
  /// redrawing as the minute turns: the screensaver redrew every second
  /// (1.7 % CPU against 0.8 % for idle Home) for digits that change once a
  /// minute.
  bool get _seconds {
    final m = widget.m;
    final face = m.state.clockFace.clamp(0, 3);
    return face == 2 || (face == 0 && _hairline(m));
  }

  @override
  void initState() {
    super.initState();
    _schedule();
  }

  /// One timer, due at the next second or minute boundary (whichever is
  /// on show), not a 1 s tick checked each time.
  void _schedule() {
    _tick?.cancel();
    final n = clockNow();
    final wait = _seconds
        ? Duration(milliseconds: 1000 - n.millisecond)
        : Duration(seconds: 60 - n.second, milliseconds: -n.millisecond);
    _tick = Timer(
      wait < const Duration(milliseconds: 20)
          ? const Duration(milliseconds: 20)
          : wait,
      () {
        if (!mounted) return;
        // Hidden: keep the time, skip the redraw (showing again rebuilds).
        shownAt(context)
            ? setState(() => _now = clockNow())
            : _now = clockNow();
        _schedule();
      },
    );
  }

  @override
  void didUpdateWidget(_ClockMorph old) {
    super.didUpdateWidget(old);
    // Opening (the hairline arrives) or a face change: from minutes to
    // seconds at once, and back.
    final was = old.m.state.clockFace.clamp(0, 3) == 2 ||
        (old.m.state.clockFace.clamp(0, 3) == 0 && _hairline(old.m));
    if (was != _seconds) {
      _now = clockNow();
      _schedule();
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    _faces.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final m = widget.m;
    final t = m.t;
    final F = m.fromSize, A = m.area;
    // Fullscreen = the big-digits face exactly, so the hand-over to the
    // live faces is invisible.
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

    return _widget(m, t, F, A, dateF, timeF, dialF, quietLines(m.state));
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
    final left = pad * 1.15;
    final w = F.width - left - pad;
    final align = Alignment.lerp(Alignment.centerLeft, Alignment.center, t)!;
    final dateStyle = widgetDateStyle.copyWith(fontSize: 12);
    final dateC = Rect.fromLTWH(left, pad, w, 14);
    final lineH = lines.isEmpty ? 0.0 : 20.0;
    final timeTop = pad + 20;
    final timeC = Rect.fromLTWH(
      left - 3,
      timeTop,
      w,
      F.height - pad * 0.9 - lineH - timeTop,
    );
    final lineC = Rect.fromLTWH(left, F.height - pad * 0.9 - 17, w, 17);
    Widget quiet() => _at(
      lineC,
      lineC.shift(const Offset(0, 18)),
      t,
      Align(
        alignment: Alignment.centerLeft,
        child: Text(
          lines.first,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: W.body(13, color: _a(W.ink3, 1 - _smooth(0, 0.4, t))),
        ),
      ),
    );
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
          // The seconds hairline arrives as it opens (not on the
          // screensaver: it would redraw the clock every second).
          if (_hairline(m))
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

/// The digits face shows its seconds hairline: opening or open, not as the
/// screensaver.
bool _hairline(MorphView m) => m.t > 0.3 && !m.saver;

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

// ---- music -------------------------------------------------------------------------------------

class _MusicMorph extends StatelessWidget {
  const _MusicMorph({required this.m});
  final MorphView m;

  @override
  Widget build(BuildContext context) {
    final s = m.state;
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    final A = m.area;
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
        ? Image(image: artImage(bytes), fit: BoxFit.cover, gaplessPlayback: true)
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
    return _widgetMusic(m, art: art, coverF: coverF, side: side);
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
  // drawn exactly as on Home (its sound button too: without a callback
  // here it vanished the moment the widget left Home, and popped back in
  // as it landed);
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
            // Gone (fully open, the screensaver too): its progress bar's
            // glide would keep frames running for nothing.
            child: TickerMode(
              enabled: t < 0.45,
              child: KeyedSubtree(
                key: m.contentKey,
                // Laid out once, not rebuilt every frame of the morph.
                child: Steady(
                  listen: s,
                  build: (_) => WMusic(state: s, artless: true, onSound: _noSound),
                ),
              ),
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
        child: Steady(
          listen: s,
          deps: m.saver,
          build: (_) => MusicCapsule(state: s, saver: m.saver),
        ),
      ),
    ),
  );
  return Stack(
    fit: StackFit.expand,
    children: medium ? [chrome, moving, controls] : [moving, chrome, controls],
  );
}

/// The music widget's sound button while it morphs (not tappable then).
void _noSound() {}

// ---- Home side: a block that expands -----------------------------------------------------------

/// A Home block: draws [MorphView] at rest, dips under the finger, and
/// expands on long-press (or tap, for circles and chips). While expanded
/// it hides here, since the expansion *is* this block.
class Expandable extends StatefulWidget {
  const Expandable({
    super.key,
    required this.kind,
    required this.state,
    this.tapOpens = false,
    this.child,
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
  final bool tapOpens;

  /// Draw this instead of the resting morph (chips, pills…); still expands.
  final Widget? child;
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

  void _open({bool saver = false}) {
    if (expandedSource.value == _token) return;
    // Grow from exactly where it looks right now (dipped under the finger).
    final from = rectOf(_drawn.currentContext ?? context);
    setState(() => _down = false);
    // It leaves its slot in the same frame the open view takes it.
    expandedSource.value = _token;
    // A look of its own (sky, vinyl, lyrics…) isn't the view's morph: its
    // picture hands over to the view (cross-fades as it grows).
    final picture = widget.child != null && widget.pictureOnly;
    // ...unless it draws its own zoom (the sky, the vinyl): then it's the
    // widget itself that moves into the view and grows (one element).
    final zooms = picture && selfZooms(widget.child);
    expand(
      context,
      widget.state,
      widget.kind,
      from: from,
      fromNow: () => rectOf(_drawn.currentContext ?? context),
      source: _token,
      saver: saver,
      preview: picture ? widget.child : null,
      content: picture && !zooms ? null : _content,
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
              // While open, the slot keeps its size and nothing else.
              if (src == _token) return const SizedBox.expand();
              return widget.child != null
                  ? KeyedSubtree(key: _content, child: widget.child!)
                  : LayoutBuilder(
                      builder: (context, c) => ClipRSuperellipse(
                        borderRadius: BorderRadius.circular(
                          W.radius(c.biggest),
                        ),
                        child: KeyedSubtree(
                          key: _content,
                          child: MorphView.rest(
                            kind: widget.kind,
                            state: widget.state,
                            size: c.biggest,
                          ),
                        ),
                      ),
                    );
            },
          ),
        ),
      ),
    ),
  );
}
