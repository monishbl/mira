// Fullscreen views opened from Home (long-press a card or the clock), and
// the screensaver. The card morphs into the view: its background grows to
// fill the screen and its key piece (art, temperature, time) flies to its
// new place (shared-element "hero" transitions); everything else fades.
// Leave with a tap on empty space, a swipe down (follows the finger) or a
// pinch, and it morphs back into the card.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';
import 'package:timezone/data/latest.dart' as tzdata;
import 'package:timezone/timezone.dart' as tz;

import 'ai_screen.dart';
import 'deck_state.dart';
import 'glance.dart';
import 'main.dart' show DeckGrid, showControlGallery;
import 'tiles.dart';

/// iOS-like motion: a nearly critically damped spring, as a curve, so the
/// window, the content and every flying piece move as one.
class SpringCurve extends Curve {
  const SpringCurve();
  static final _sim = SpringSimulation(const SpringDescription(mass: 1, stiffness: 320, damping: 36), 0, 1, 0);
  static const _settle = 0.42; // seconds of spring time mapped onto 0..1
  static final _end = _sim.x(_settle);

  @override
  double transformInternal(double t) => t >= 1 ? 1 : (_sim.x(t * _settle) / _end).clamp(0.0, 1.0);
}

const kSpring = SpringCurve();

/// 0..1 while a fullscreen view opens: Home recedes behind it.
final homeRecede = ValueNotifier<double>(0);

double _springOf(Animation<double> a) =>
    (a.status == AnimationStatus.reverse || a.status == AnimationStatus.dismissed) ? kSpring.flipped.transform(a.value) : kSpring.transform(a.value);

/// Names of the fullscreen views.
const fullNames = {
  'clock': 'Clock',
  'music': 'Cover-flow',
  'weather': 'Weather',
  'calendar': 'Calendar',
  'ai': 'AI sessions',
  'notifs': 'Notifications',
  'grid': 'Core grid',
};

/// A piece that moves between a card and its fullscreen view (time,
/// temperature, a list row…). Mid-flight it cross-morphs: the card's
/// version fades into the fullscreen one while both scale to the moving
/// box, so nothing re-lays out, clips or jumps.
Widget morph(String tag, Widget child, {BoxFit fit = BoxFit.contain, Alignment align = Alignment.centerLeft}) => Hero(
  tag: tag,
  curve: kSpring,
  reverseCurve: kSpring.flipped,
  flightShuttleBuilder: (context, anim, dir, from, to) {
    Widget shot(BuildContext c) {
      final box = c.findRenderObject() as RenderBox?;
      final size = box != null && box.hasSize ? box.size : Size.zero;
      return FittedBox(
        fit: fit,
        alignment: align,
        child: SizedBox.fromSize(size: size, child: (c.widget as Hero).child),
      );
    }

    final a = shot(from), b = shot(to);
    return AnimatedBuilder(
      animation: anim,
      builder: (context, _) {
        // 0→1 opening, 1→0 closing; t = how far from where this flight began.
        final t = dir == HeroFlightDirection.push ? anim.value : 1 - anim.value;
        // Short hand-over: the old piece is gone by 55%, the new one
        // arrives from 35%, so the two barely overlap.
        return Stack(
          fit: StackFit.expand,
          children: [
            Opacity(opacity: 1 - const Interval(0, 0.55).transform(t), child: a),
            Opacity(opacity: const Interval(0.35, 1).transform(t), child: b),
          ],
        );
      },
    );
  },
  child: Material(type: MaterialType.transparency, child: child),
);

/// [morph] when there's a tag (only the first few rows/hours fly).
Widget _maybeMorph(String? tag, Widget child, {BoxFit fit = BoxFit.contain}) => tag == null ? child : morph(tag, child, fit: fit);

/// Old name, kept for the clock and temperature.
Widget textHero(String tag, Widget child) => morph(tag, child);

/// The card's panel on Home (the fullscreen window grows out of it).
const _cardColor = Color(0x47000000);
Widget cardPanel(String kind, {bool full = false}) => DecoratedBox(
  decoration: BoxDecoration(color: full ? Colors.black : _cardColor, borderRadius: BorderRadius.circular(full ? 0 : 26)),
);

/// Where the fullscreen window is while you drag or pinch it (null = the
/// whole screen); closing shrinks from there into the card.
final _liveRect = ValueNotifier<Rect?>(null);

/// A widget's rect on screen, for the window to grow out of.
Rect? rectOf(BuildContext context) {
  final box = context.findRenderObject() as RenderBox?;
  if (box == null || !box.hasSize || !box.attached) return null;
  return box.localToGlobal(Offset.zero) & box.size;
}

/// How many fullscreen views are open, and whether one is the screensaver.
final fullOpen = ValueNotifier<int>(0);
bool saverOn = false;

/// Idle while a fullscreen view is open: it becomes the screensaver in
/// place (dims, or morphs into the cover-flow when music plays) instead of
/// closing and reopening. Set by the deck; the open view answers it.
final saverRequest = ValueNotifier<String?>(null);

/// What the screensaver shows: the cover-flow while music plays, else the
/// open view (if any), else the clock.
String saverKind(DeckState s, {String? open}) => (s.nowPlaying?.playing ?? false) ? 'music' : (open ?? 'clock');

/// Opens [kind] fullscreen, growing out of [from] (the card's rect), like
/// an iOS app or widget opening: the card ([preview]) grows into the
/// window and cross-fades into the view, Home recedes, and the shared
/// pieces fly to their places, all on one spring.
Future<void> openFull(BuildContext context, DeckState state, String kind, {bool saver = false, Rect? from, Widget? preview}) {
  if (!saver) HapticFeedback.mediumImpact();
  _liveRect.value = null;
  final route = PageRouteBuilder<void>(
    opaque: false,
    transitionDuration: Duration(milliseconds: saver ? 600 : 370),
    reverseTransitionDuration: const Duration(milliseconds: 320),
    pageBuilder: (context, a, s) => FullShell(state: state, kind: kind, saver: saver),
    transitionsBuilder: (context, a, s, child) {
      final size = MediaQuery.sizeOf(context);
      final full = Offset.zero & size;
      final start = from ?? Rect.fromCenter(center: full.center, width: size.width * 0.86, height: size.height * 0.86);
      return AnimatedBuilder(
        animation: Listenable.merge([a, _liveRect]),
        builder: (context, _) {
          final t = _springOf(a);
          final live = _liveRect.value;
          final r = Rect.lerp(start, live ?? full, t)!;
          return Stack(
            children: [
              Positioned.fill(
                child: IgnorePointer(
                  child: ColoredBox(color: Colors.black.withValues(alpha: 0.5 * a.value)),
                ),
              ),
              Positioned.fromRect(
                rect: r,
                child: ClipRRect(
                  borderRadius: BorderRadius.circular(26 * (1 - t) + (live == null ? 0 : 28 * t)),
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      ColoredBox(color: Color.lerp(_cardColor, Colors.black, const Interval(0, 0.3).transform(a.value))!),
                      // The view, laid out full size and scaled into the window.
                      Opacity(
                        opacity: const Interval(0.2, 0.75).transform(a.value),
                        child: FittedBox(
                          fit: BoxFit.cover,
                          child: SizedBox.fromSize(size: size, child: child),
                        ),
                      ),
                      // The card itself, grown with the window, fading out.
                      if (preview != null && from != null)
                        IgnorePointer(
                          child: Opacity(
                            opacity: 1 - const Interval(0, 0.5).transform(a.value),
                            child: FittedBox(
                              fit: BoxFit.cover,
                              child: SizedBox.fromSize(
                                size: from.size,
                                child: HeroMode(enabled: false, child: preview),
                              ),
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ],
          );
        },
      );
    },
  );
  final done = Navigator.of(context).push(route);
  route.animation?.addListener(() => homeRecede.value = _springOf(route.animation!));
  return done;
}

class FullShell extends StatefulWidget {
  const FullShell({super.key, required this.state, required this.kind, this.saver = false});
  final DeckState state;
  final String kind;
  final bool saver;

  @override
  State<FullShell> createState() => _FullShellState();
}

class _FullShellState extends State<FullShell> with SingleTickerProviderStateMixin {
  double _dy = 0, _pinch = 1;
  late final AnimationController _back = AnimationController(vsync: this, duration: const Duration(milliseconds: 320));
  final Map<int, Offset> _pts = {};
  double? _pinch0;
  bool _closing = false;

  late String _kind = widget.kind;
  late bool _saver = widget.saver;
  String? _before; // the view you had open before it became the screensaver

  // Screensaver: drift a few px now and then (burn-in), dim by time of day.
  Timer? _drift;
  int _shift = 0;
  static const _shifts = [Offset.zero, Offset(4, 3), Offset(-3, 5), Offset(5, -3), Offset(-5, -4), Offset(2, -5), Offset(-4, 2)];

  @override
  void initState() {
    super.initState();
    fullOpen.value++;
    saverRequest.addListener(_onSaverRequest);
    if (_saver) _startSaver();
    _back.addListener(() => _setDrag(_dy * (1 - _back.value), _pinch + (1 - _pinch) * _back.value));
  }

  @override
  void dispose() {
    fullOpen.value--;
    _liveRect.value = null;
    saverRequest.removeListener(_onSaverRequest);
    if (_saver) saverOn = false;
    _drift?.cancel();
    _back.dispose();
    super.dispose();
  }

  void _startSaver() {
    saverOn = true;
    _drift?.cancel();
    _drift = Timer.periodic(const Duration(seconds: 40), (_) => setState(() => _shift = (_shift + 1) % _shifts.length));
  }

  void _onSaverRequest() {
    final req = saverRequest.value;
    if (req == null || _saver || _closing || !mounted) return;
    final k = req == 'auto' ? saverKind(widget.state, open: _kind) : req;
    scheduleMicrotask(() => saverRequest.value = null);
    setState(() {
      _before = _kind;
      _kind = k;
      _saver = true;
      _dy = 0;
      _pinch = 1;
    });
    _startSaver();
  }

  /// One touch: back to the view you had open, or out to Home.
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
      _close();
    }
  }

  void _close() {
    if (_closing) return;
    _closing = true;
    HapticFeedback.selectionClick();
    Navigator.of(context).maybePop();
  }

  void _springBack() => _back.forward(from: 0);

  /// Swipe/pinch: shrink and move the window itself.
  void _setDrag(double dy, double pinch) {
    _dy = dy;
    _pinch = pinch;
    final size = MediaQuery.sizeOf(context);
    final p = (_dy / (size.height * 0.6)).clamp(0.0, 1.0);
    final s = (1 - p * 0.25) * _pinch;
    _liveRect.value = (s >= 0.999 && _dy < 0.5)
        ? null
        : Rect.fromCenter(center: Offset(size.width / 2, size.height / 2 + _dy * 0.6), width: size.width * s, height: size.height * s);
  }

  bool get _night {
    final h = clockNow().hour;
    return h >= 22 || h < 7;
  }

  @override
  Widget build(BuildContext context) {
    final h = MediaQuery.sizeOf(context).height;
    // Changing view in place (to or from the screensaver): cross-fade with a
    // slight zoom, so it reads as one surface turning into another.
    final content = AnimatedSwitcher(
      duration: const Duration(milliseconds: 700),
      switchInCurve: Curves.easeOutCubic,
      switchOutCurve: Curves.easeInCubic,
      transitionBuilder: (c, a) => FadeTransition(
        opacity: a,
        child: ScaleTransition(scale: Tween(begin: 0.96, end: 1.0).animate(a), child: c),
      ),
      layoutBuilder: (cur, prev) => Stack(fit: StackFit.expand, children: [...prev, ?cur]),
      child: KeyedSubtree(
        key: ValueKey('$_kind$_saver'),
        child: ListenableBuilder(listenable: widget.state, builder: (context, _) => _content()),
      ),
    );
    final night = _night;
    // A tap that nothing on screen handles (empty space, text,
    // backgrounds) goes back; buttons and items win their own taps.
    final body = GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: _saver ? null : _close,
      child: SafeArea(child: content),
    );
    return Material(
      color: Colors.transparent,
      child: Stack(
        fit: StackFit.expand,
        children: [
          Listener(
            // Pinch in to go back.
            onPointerDown: (e) {
              _pts[e.pointer] = e.position;
              if (_pts.length == 2) _pinch0 = (_pts.values.first - _pts.values.last).distance;
            },
            onPointerMove: (e) {
              if (!_pts.containsKey(e.pointer) || _saver) return;
              _pts[e.pointer] = e.position;
              final p0 = _pinch0;
              if (_pts.length == 2 && p0 != null && p0 > 0) {
                final s = ((_pts.values.first - _pts.values.last).distance / p0).clamp(0.4, 1.0);
                _setDrag(_dy, 0.6 + 0.4 * s);
                if (s < 0.72) {
                  _pinch0 = null;
                  _close();
                }
              }
            },
            onPointerUp: (e) {
              _pts.remove(e.pointer);
              if (_pts.length < 2 && _pinch0 != null && !_closing) {
                _pinch0 = null;
                _springBack();
              }
            },
            onPointerCancel: (e) => _pts.remove(e.pointer),
            // Swipe down: shrinks with the finger; let go past a third to leave.
            child: GestureDetector(
              onVerticalDragUpdate: _saver
                  ? null
                  : (d) {
                      if (_pts.length > 1) return;
                      _setDrag(math.max(0, _dy + d.delta.dy), _pinch);
                    },
              onVerticalDragEnd: _saver
                  ? null
                  : (d) {
                      if (_dy > h * 0.18 || (d.primaryVelocity ?? 0) > 900) {
                        _close();
                      } else {
                        _springBack();
                      }
                    },
              child: TweenAnimationBuilder<Offset>(
                tween: Tween(end: _saver ? _shifts[_shift] : Offset.zero),
                duration: const Duration(seconds: 3),
                curve: Curves.easeInOut,
                builder: (context, o, child) => Transform.translate(offset: o, child: child),
                child: body,
              ),
            ),
          ),
          // Screensaver dim, by time of day; one touch wakes (nothing else).
          IgnorePointer(
            ignoring: !_saver,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTapDown: (_) => _wake(),
              onVerticalDragStart: (_) => _wake(),
              onHorizontalDragStart: (_) => _wake(),
              child: TweenAnimationBuilder<double>(
                tween: Tween(end: _saver ? (night ? 0.75 : 0.4) : 0),
                duration: Duration(milliseconds: _saver ? 1400 : 350),
                curve: Curves.easeInOut,
                builder: (context, v, _) =>
                    v < 0.005 ? const SizedBox.expand() : ColoredBox(color: (night ? const Color(0xFF120800) : Colors.black).withValues(alpha: v)),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _content() => switch (_kind) {
    'clock' => ClockFaces(state: widget.state),
    'music' => _MusicFull(state: widget.state, saver: _saver),
    'weather' => _WeatherFull(state: widget.state),
    'calendar' => _TwoPane(state: widget.state, kind: 'calendar'),
    'ai' => _TwoPane(state: widget.state, kind: 'ai'),
    'notifs' => _TwoPane(state: widget.state, kind: 'notifs'),
    'grid' => _GridFull(state: widget.state),
    _ => const SizedBox.shrink(),
  };
}

// ---- clock faces ----------------------------------------------------------------------

String hhmm(DateTime d) => '${d.hour.toString().padLeft(2, '0')}:${d.minute.toString().padLeft(2, '0')}';
String dateLine(DateTime d) {
  const days = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
  const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  return '${days[d.weekday - 1]}, ${d.day} ${months[d.month - 1]}';
}

/// Swipe between big digits, flip, analog and world clocks.
class ClockFaces extends StatefulWidget {
  const ClockFaces({super.key, required this.state});
  final DeckState state;
  @override
  State<ClockFaces> createState() => _ClockFacesState();
}

class _ClockFacesState extends State<ClockFaces> {
  static int _lastFace = 0;
  late final _pager = PageController(initialPage: _lastFace);
  late Timer _tick;
  DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => setState(() => _now = clockNow()));
  }

  @override
  void dispose() {
    _tick.cancel();
    _pager.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Stack(
    children: [
      PageView(
        controller: _pager,
        onPageChanged: (i) {
          _lastFace = i;
          HapticFeedback.selectionClick();
          setState(() {});
        },
        children: [
          _digits(),
          Center(child: _FlipClock(now: _now)),
          Center(
            child: AspectRatio(
              aspectRatio: 1,
              child: Padding(
                padding: const EdgeInsets.all(28),
                child: CustomPaint(painter: _Dial(_now)),
              ),
            ),
          ),
          _World(state: widget.state, now: _now),
        ],
      ),
      Positioned(
        bottom: 14,
        left: 0,
        right: 0,
        child: IgnorePointer(
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              for (var i = 0; i < 4; i++)
                AnimatedContainer(
                  duration: const Duration(milliseconds: 200),
                  margin: const EdgeInsets.symmetric(horizontal: 3),
                  width: 6,
                  height: 6,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: (_pager.hasClients ? (_pager.page ?? 0).round() : _lastFace) == i ? Colors.white : Colors.white30,
                  ),
                ),
            ],
          ),
        ),
      ),
    ],
  );

  Widget _digits() => LayoutBuilder(
    builder: (context, c) => Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          morph(
            'clock-date',
            Text(
              dateLine(_now),
              style: const TextStyle(color: kRed, fontSize: 18, fontWeight: FontWeight.w500),
            ),
            align: Alignment.center,
          ),
          SizedBox(
            height: c.maxHeight * 0.62,
            width: c.maxWidth * 0.86,
            child: textHero(
              'clock-time',
              FittedBox(
                child: Text(
                  hhmm(_now),
                  style: const TextStyle(
                    color: kText,
                    fontSize: 200,
                    fontWeight: FontWeight.w200,
                    height: 1,
                    letterSpacing: -6,
                    fontFeatures: [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ),
          ),
          // Seconds as a hairline.
          Container(
            width: c.maxWidth * 0.4,
            height: 2,
            color: Colors.white12,
            alignment: Alignment.centerLeft,
            child: AnimatedFractionallySizedBox(
              duration: const Duration(milliseconds: 950),
              widthFactor: _now.second / 59,
              child: const ColoredBox(color: Colors.white70),
            ),
          ),
        ],
      ),
    ),
  );
}

class _FlipClock extends StatelessWidget {
  const _FlipClock({required this.now});
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final s = hhmm(now).replaceAll(':', '');
    return LayoutBuilder(
      builder: (context, c) {
        final w = math.min(c.maxWidth * 0.18, c.maxHeight * 0.42);
        Widget flap(String d) => _Flap(digit: d, width: w);
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            flap(s[0]),
            SizedBox(width: w * 0.08),
            flap(s[1]),
            Padding(
              padding: EdgeInsets.symmetric(horizontal: w * 0.12),
              child: Text(
                ':',
                style: TextStyle(color: Colors.white38, fontSize: w * 0.6, fontWeight: FontWeight.w600),
              ),
            ),
            flap(s[2]),
            SizedBox(width: w * 0.08),
            flap(s[3]),
          ],
        );
      },
    );
  }
}

/// One split-flap digit: flips over when it changes.
class _Flap extends StatelessWidget {
  const _Flap({required this.digit, required this.width});
  final String digit;
  final double width;

  @override
  Widget build(BuildContext context) => SizedBox(
    width: width,
    height: width * 1.38,
    child: AnimatedSwitcher(
      duration: const Duration(milliseconds: 600),
      transitionBuilder: (child, a) => AnimatedBuilder(
        animation: a,
        child: child,
        builder: (context, child) {
          final incoming = child!.key == ValueKey(digit);
          final t = incoming ? a.value : 1 - a.value;
          final angle = incoming ? (1 - t) * math.pi / 2 : t * -math.pi / 2;
          return Opacity(
            opacity: incoming ? (t > 0.5 ? 1 : 0) : (t < 0.5 ? 1 : 0),
            child: Transform(
              alignment: Alignment.center,
              transform: Matrix4.identity()
                ..setEntry(3, 2, 0.002)
                ..rotateX(angle),
              child: child,
            ),
          );
        },
      ),
      child: Container(
        key: ValueKey(digit),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(width * 0.1),
          gradient: const LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: [0.5, 0.5],
            colors: [Color(0xFF1F1F23), Color(0xFF17171A)],
          ),
          boxShadow: const [BoxShadow(color: Colors.black54, blurRadius: 16, offset: Offset(0, 8))],
        ),
        alignment: Alignment.center,
        child: Stack(
          alignment: Alignment.center,
          children: [
            Text(
              digit,
              style: TextStyle(color: kText, fontSize: width * 0.95, fontWeight: FontWeight.w600, height: 1),
            ),
            Container(height: 2, color: Colors.black),
          ],
        ),
      ),
    ),
  );
}

class _Dial extends CustomPainter {
  _Dial(this.now);
  final DateTime now;

  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.shortestSide / 2;
    canvas.drawCircle(
      c,
      r,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..color = Colors.white24,
    );
    for (var i = 0; i < 12; i++) {
      final a = i * math.pi / 6;
      final o = Offset(math.sin(a), -math.cos(a));
      canvas.drawLine(
        c + o * r * 0.86,
        c + o * r * (i % 3 == 0 ? 0.74 : 0.8),
        Paint()
          ..strokeWidth = i % 3 == 0 ? 3 : 1.5
          ..strokeCap = StrokeCap.round
          ..color = Colors.white54,
      );
    }
    void hand(double turns, double len, double w, Color col) {
      final a = turns * 2 * math.pi;
      canvas.drawLine(
        c,
        c + Offset(math.sin(a), -math.cos(a)) * r * len,
        Paint()
          ..strokeWidth = w
          ..strokeCap = StrokeCap.round
          ..color = col,
      );
    }

    hand((now.hour % 12 + now.minute / 60) / 12, 0.5, 6, kText);
    hand((now.minute + now.second / 60) / 60, 0.74, 4, kText);
    hand(now.second / 60, 0.82, 1.6, kRed);
    canvas.drawCircle(c, 5, Paint()..color = kRed);
  }

  @override
  bool shouldRepaint(_Dial old) => old.now.second != now.second;
}

bool _tzReady = false;
void _ensureTz() {
  if (_tzReady) return;
  tzdata.initializeTimeZones();
  _tzReady = true;
}

String cityOf(String id) => id.split('/').last.replaceAll('_', ' ');

class _World extends StatelessWidget {
  const _World({required this.state, required this.now});
  final DeckState state;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    _ensureTz();
    final here = ((state.weather?['place'] as String?) ?? 'Here').split(',').first;
    return Padding(
      padding: const EdgeInsets.fromLTRB(40, 40, 40, 30),
      child: Row(
        children: [
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(here, style: const TextStyle(color: kMuted, fontSize: 16)),
                FittedBox(
                  child: Text(
                    hhmm(now),
                    style: const TextStyle(color: kText, fontSize: 120, fontWeight: FontWeight.w200, height: 1),
                  ),
                ),
                Text(dateLine(now), style: const TextStyle(color: kRed, fontSize: 15)),
              ],
            ),
          ),
          const SizedBox(width: 30),
          Expanded(
            child: ListView(
              shrinkWrap: true,
              children: [
                for (final id in state.worldCities) _cityRow(context, id),
                const SizedBox(height: 8),
                OutlinedButton.icon(
                  onPressed: () => pickWorldCity(context, state),
                  icon: const Icon(Icons.add_rounded),
                  label: const Text('Add city'),
                  style: OutlinedButton.styleFrom(
                    foregroundColor: kText,
                    side: const BorderSide(color: Colors.white24),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _cityRow(BuildContext context, String id) {
    tz.Location loc;
    try {
      loc = tz.getLocation(id);
    } catch (_) {
      return const SizedBox.shrink();
    }
    final t = tz.TZDateTime.now(loc);
    final diff = (t.timeZoneOffset - now.timeZoneOffset).inMinutes / 60;
    final dayDiff = DateTime(t.year, t.month, t.day).difference(DateTime(now.year, now.month, now.day)).inDays;
    final sign = diff >= 0 ? '+' : '';
    final rel = '${dayDiff == 0 ? 'Today' : (dayDiff > 0 ? 'Tomorrow' : 'Yesterday')}, $sign${diff == diff.roundToDouble() ? diff.round() : diff}h';
    return Dismissible(
      key: ValueKey(id),
      direction: DismissDirection.endToStart,
      onDismissed: (_) => state.setWorldCities([...state.worldCities]..remove(id)),
      background: Container(
        alignment: Alignment.centerRight,
        padding: const EdgeInsets.only(right: 16),
        child: const Icon(Icons.delete_rounded, color: kRed),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    cityOf(id),
                    style: const TextStyle(color: kText, fontSize: 17, fontWeight: FontWeight.w600),
                  ),
                  Text(rel, style: const TextStyle(color: kMuted, fontSize: 12.5)),
                ],
              ),
            ),
            Text(
              hhmm(t),
              style: const TextStyle(color: kText, fontSize: 34, fontWeight: FontWeight.w300, fontFeatures: [FontFeature.tabularFigures()]),
            ),
          ],
        ),
      ),
    );
  }
}

/// Search every time zone city; tap to add it to the world clocks.
Future<void> pickWorldCity(BuildContext context, DeckState state) {
  _ensureTz();
  final all = tz.timeZoneDatabase.locations.keys.where((k) => k.contains('/') && !k.startsWith('Etc/')).toList()
    ..sort((a, b) => cityOf(a).compareTo(cityOf(b)));
  var q = '';
  return showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (context) => StatefulBuilder(
      builder: (context, set) {
        final hits = q.isEmpty ? all : all.where((k) => k.toLowerCase().contains(q.toLowerCase())).toList();
        return SizedBox(
          height: MediaQuery.sizeOf(context).height * 0.8,
          child: Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
                child: TextField(
                  autofocus: true,
                  onChanged: (v) => set(() => q = v),
                  style: const TextStyle(color: kText),
                  decoration: const InputDecoration(hintText: 'Search a city', prefixIcon: Icon(Icons.search_rounded)),
                ),
              ),
              Expanded(
                child: ListView.builder(
                  itemCount: hits.length,
                  itemBuilder: (context, i) => ListTile(
                    title: Text(cityOf(hits[i]), style: const TextStyle(color: kText)),
                    subtitle: Text(hits[i], style: const TextStyle(color: kMuted)),
                    onTap: () {
                      if (!state.worldCities.contains(hits[i])) state.setWorldCities([...state.worldCities, hits[i]]);
                      Navigator.pop(context);
                    },
                  ),
                ),
              ),
            ],
          ),
        );
      },
    ),
  );
}

// ---- music --------------------------------------------------------------------------

class _MusicFull extends StatefulWidget {
  const _MusicFull({required this.state, required this.saver});
  final DeckState state;
  final bool saver;
  @override
  State<_MusicFull> createState() => _MusicFullState();
}

class _MusicFullState extends State<_MusicFull> {
  bool _bar = false;
  Timer? _hide, _tick;
  DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 5), (_) {
      final n = clockNow();
      if (n.minute != _now.minute && mounted) setState(() => _now = n);
    });
  }

  void _touch() {
    if (widget.saver) return;
    setState(() => _bar = true);
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 4), () {
      if (mounted) setState(() => _bar = false);
    });
  }

  @override
  void dispose() {
    _hide?.cancel();
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Listener(
    behavior: HitTestBehavior.translucent,
    onPointerDown: (_) => _touch(),
    child: Stack(
      children: [
        Positioned.fill(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 20, 16, 44),
            child: CoverFlowStage(state: widget.state, heroFront: true),
          ),
        ),
        // A tiny clock at the bottom; the bar takes its place on touch.
        Positioned(
          left: 0,
          right: 0,
          bottom: 14,
          child: IgnorePointer(
            child: AnimatedOpacity(
              opacity: _bar ? 0 : 1,
              duration: const Duration(milliseconds: 300),
              child: Text(
                hhmm(_now),
                textAlign: TextAlign.center,
                style: const TextStyle(
                  color: Colors.white70,
                  fontSize: 17,
                  fontWeight: FontWeight.w300,
                  letterSpacing: 1,
                  fontFeatures: [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ),
        ),
        // The bar rises in on touch and fades after 4 s.
        AnimatedPositioned(
          duration: const Duration(milliseconds: 420),
          curve: Curves.easeOutCubic,
          left: 24,
          right: 24,
          bottom: _bar ? 14 : -90,
          child: AnimatedOpacity(
            opacity: _bar ? 1 : 0,
            duration: const Duration(milliseconds: 300),
            child: PlayerCapsule(state: widget.state, onInteract: _touch),
          ),
        ),
      ],
    ),
  );
}

// ---- weather -------------------------------------------------------------------------

/// Sky for the hour: day blue, warm around sunset, navy at night.
List<Color> skyFor(Map<String, dynamic>? w) {
  final h = clockNow().hour;
  final day = w?['is_day'] == true;
  if (h >= 17 && h <= 19) return const [Color(0xFFFF8A4C), Color(0xFF9B4A8C), Color(0xFF1D1840)];
  if (h >= 5 && h <= 7) return const [Color(0xFFF6B78C), Color(0xFF7A8FC4), Color(0xFF243156)];
  if (day) return const [Color(0xFF3B82D6), Color(0xFF6FAEE8), Color(0xFF1E4F86)];
  return const [Color(0xFF0B1026), Color(0xFF1B2A4A), Color(0xFF060914)];
}

class _WeatherFull extends StatelessWidget {
  const _WeatherFull({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    if (w == null)
      return const Center(
        child: Text('Set a city in the admin panel (Integrations → Weather)', style: TextStyle(color: kMuted)),
      );
    final day = w['is_day'] == true;
    final code = (w['code'] as num).toInt();
    final (icon, desc) = wmo(code, day);
    final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
    String t(num v) => '${v.round()}$unit';
    final hourly = (w['hourly'] as List).cast<List>().take(12).toList();
    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: skyFor(w)),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(36, 48, 36, 24),
        child: Column(
          children: [
            Expanded(
              child: Row(
                children: [
                  SizedBox(
                    width: 260,
                    child: textHero(
                      'wx-deg',
                      FittedBox(
                        child: Text(
                          t(w['temp'] as num),
                          style: const TextStyle(color: Colors.white, fontSize: 160, fontWeight: FontWeight.w200, height: 1),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 24),
                  Expanded(
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.center,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Row(
                          children: [
                            morph('wx-icon', Icon(icon, color: Colors.white, size: 34), align: Alignment.center),
                            const SizedBox(width: 10),
                            Flexible(
                              child: morph(
                                'wx-desc',
                                Text(
                                  desc,
                                  style: const TextStyle(color: Colors.white, fontSize: 28, fontWeight: FontWeight.w500),
                                ),
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: 6),
                        Text(
                          '${'${w['place']}'.split(',').first} · H ${t(w['high'] as num)}  L ${t(w['low'] as num)}',
                          style: const TextStyle(color: Colors.white70, fontSize: 16),
                        ),
                        Text(
                          'Feels ${t(w['feels'] as num)} · Humidity ${w['humidity']}% · Wind ${(w['wind_kmh'] as num).round()} km/h',
                          style: const TextStyle(color: Colors.white70, fontSize: 16),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            SizedBox(
              height: 86,
              child: Row(
                children: [
                  for (final (i, hh) in hourly.indexed)
                    Expanded(
                      child: _maybeMorph(
                        i < 5 ? 'wx-h$i' : null,
                        Container(
                          margin: const EdgeInsets.symmetric(horizontal: 3),
                          decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.12), borderRadius: BorderRadius.circular(14)),
                          child: Column(
                            mainAxisAlignment: MainAxisAlignment.center,
                            children: [
                              Text('${(hh[0] as num).toInt().toString().padLeft(2, '0')}:00', style: const TextStyle(color: Colors.white70, fontSize: 11.5)),
                              Icon(wmo((hh[2] as num).toInt(), true).$1, color: Colors.white, size: 18),
                              Text(
                                t(hh[1] as num),
                                style: const TextStyle(color: Colors.white, fontWeight: FontWeight.w600),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

// ---- lists: calendar, AI, notifications (two panes) -----------------------------------------

class _Row {
  const _Row(this.title, this.sub, this.detail, {this.hot = false, this.id});
  final String title, sub, detail;
  final bool hot;
  final String? id;
}

List<_Row> _rowsFor(DeckState s, String kind) {
  switch (kind) {
    case 'calendar':
      return [
        for (final e in ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>())
          _Row(e['title'] ?? '', '${e['sub'] ?? ''}', '${e['trailing'] ?? ''}', hot: e['accent'] == 'orange'),
      ];
    case 'ai':
      return [
        for (final a in ((s.ai?['sessions'] as List?) ?? const []).cast<Map>())
          _Row(
            a['title'] ?? '',
            switch (a['status']) {
              'waiting' => 'Needs you',
              'working' => 'Working',
              'your-turn' => 'Your turn',
              _ => 'Idle',
            },
            [
              '${a['project']} · ${a['branch']} · ${a['model']}',
              if ((a['detail'] as String? ?? '').isNotEmpty) a['detail'],
              if ((a['last_prompt'] as String? ?? '').isNotEmpty) '“${a['last_prompt']}”',
              if ((a['agents_running'] as num? ?? 0) > 0) '${a['agents_running']} agents running',
            ].join('\n\n'),
            hot: a['status'] == 'waiting',
            id: a['id'] as String?,
          ),
      ];
    default:
      return [for (final n in s.notifications) _Row('${n['app']} · ${n['title']}', n['body'] ?? '', n['body'] ?? '')];
  }
}

class _TwoPane extends StatefulWidget {
  const _TwoPane({required this.state, required this.kind});
  final DeckState state;
  final String kind;
  @override
  State<_TwoPane> createState() => _TwoPaneState();
}

class _TwoPaneState extends State<_TwoPane> {
  int _sel = 0;

  @override
  Widget build(BuildContext context) {
    final rows = _rowsFor(widget.state, widget.kind);
    if (rows.isEmpty) {
      return Center(
        child: Text(switch (widget.kind) {
          'calendar' => 'Nothing on today',
          'ai' => 'No AI sessions',
          _ => 'No notifications',
        }, style: const TextStyle(color: kMuted, fontSize: 16)),
      );
    }
    final sel = _sel.clamp(0, rows.length - 1);
    final r = rows[sel];
    return Padding(
      padding: const EdgeInsets.fromLTRB(24, 56, 24, 20),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SizedBox(
            width: MediaQuery.sizeOf(context).width * 0.38,
            child: ListView.separated(
              padding: EdgeInsets.zero,
              itemCount: rows.length,
              separatorBuilder: (_, _) => const SizedBox(height: 8),
              itemBuilder: (context, i) =>
                  _maybeMorph(i < 3 ? '${widget.kind}-row-$i' : null, _item(rows[i], i == sel, () => setState(() => _sel = i)), fit: BoxFit.fill),
            ),
          ),
          const SizedBox(width: 18),
          Expanded(
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 260),
              transitionBuilder: (c, a) => FadeTransition(
                opacity: a,
                child: SlideTransition(
                  position: Tween(begin: const Offset(0.03, 0), end: Offset.zero).animate(a),
                  child: c,
                ),
              ),
              child: Container(
                key: ValueKey(sel),
                padding: const EdgeInsets.all(22),
                decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.05), borderRadius: BorderRadius.circular(22)),
                child: ListView(
                  padding: EdgeInsets.zero,
                  children: [
                    if (r.hot) Align(alignment: Alignment.centerLeft, child: _pill(widget.kind == 'calendar' ? 'Soon' : 'Needs you')),
                    Text(
                      r.title,
                      style: const TextStyle(color: kText, fontSize: 24, fontWeight: FontWeight.w600),
                    ),
                    const SizedBox(height: 6),
                    Text(r.sub, style: const TextStyle(color: kMuted, fontSize: 16)),
                    const SizedBox(height: 14),
                    if (r.detail != r.sub) Text(r.detail, style: const TextStyle(color: Color(0xFFC9C9D1), fontSize: 16, height: 1.45)),
                    if (widget.kind == 'ai' && r.id != null) ...[
                      const SizedBox(height: 18),
                      Align(
                        alignment: Alignment.centerLeft,
                        child: FilledButton.icon(
                          onPressed: () => Navigator.of(context).push(
                            MaterialPageRoute(
                              builder: (_) => AiSessionScreen(state: widget.state, id: r.id!),
                            ),
                          ),
                          icon: const Icon(Icons.open_in_full_rounded, size: 18),
                          label: const Text('Agents, worktrees and activity'),
                          style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _pill(String t) => Container(
    margin: const EdgeInsets.only(bottom: 8),
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
    decoration: BoxDecoration(color: kOrange.withValues(alpha: 0.2), borderRadius: BorderRadius.circular(8)),
    child: Text(
      t,
      style: const TextStyle(color: kOrange, fontSize: 11.5, fontWeight: FontWeight.w700),
    ),
  );

  Widget _item(_Row r, bool on, VoidCallback tap) => GestureDetector(
    onTap: () {
      HapticFeedback.selectionClick();
      tap();
    },
    child: AnimatedContainer(
      duration: const Duration(milliseconds: 200),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
      decoration: BoxDecoration(
        color: Colors.white.withValues(alpha: on ? 0.14 : 0.06),
        borderRadius: BorderRadius.circular(16),
        border: r.hot ? Border.all(color: kOrange.withValues(alpha: 0.5)) : null,
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            r.title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(color: kText, fontWeight: FontWeight.w600),
          ),
          Text(
            r.sub,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(color: kMuted, fontSize: 12.5),
          ),
        ],
      ),
    ),
  );
}

// ---- core grid -------------------------------------------------------------------------

/// The screen that holds the Home core grid (named "Core"), if any.
PageDef? corePage(DeckState s) => s.layout?.pages.where((p) => p.name.toLowerCase() == 'core').firstOrNull;

/// Add a control at a grid cell, creating the Core screen first if needed.
Future<void> addCoreControl(BuildContext context, DeckState s, (int, int) at) async {
  var page = corePage(s);
  if (page == null) {
    s.addPage('Core');
    for (var i = 0; i < 20 && page == null; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 100));
      page = corePage(s);
    }
    if (page == null || !context.mounted) return;
  }
  if (context.mounted) showControlGallery(context, s, page.id, at: at);
}

/// 4×4 of the Core screen's controls; [edit] shows − and + to change them.
class CoreGrid extends StatelessWidget {
  const CoreGrid({super.key, required this.state, this.edit = false});
  final DeckState state;
  final bool edit;

  @override
  Widget build(BuildContext context) {
    final page = corePage(state);
    final layout = state.layout;
    if (!edit && page != null && page.tiles.isNotEmpty && layout != null) {
      final four = PageDef(page.id, page.name, [
        for (final t in page.tiles)
          if (t.x + t.w <= 4 && t.y + t.h <= 4) t,
      ]);
      return DeckGrid(layout: DeckLayout(layout.form, 4, 4, [four]), page: four, state: state, onDragging: (_) {}, onMoveTo: (_) {});
    }
    // Edit (or empty): every cell; tiles get −, empty cells get +.
    final taken = <(int, int), TileDef>{};
    for (final t in page?.tiles ?? const <TileDef>[]) {
      for (var x = t.x; x < t.x + t.w; x++) {
        for (var y = t.y; y < t.y + t.h; y++) {
          taken[(x, y)] = t;
        }
      }
    }
    return LayoutBuilder(
      builder: (context, c) {
        const gap = 8.0;
        final cw = (c.maxWidth - gap * 3) / 4, ch = (c.maxHeight - gap * 3) / 4;
        Rect cell(int x, int y, [int w = 1, int h = 1]) => Rect.fromLTWH(x * (cw + gap), y * (ch + gap), w * cw + (w - 1) * gap, h * ch + (h - 1) * gap);
        final drawn = <String>{};
        return Stack(
          children: [
            for (var y = 0; y < 4; y++)
              for (var x = 0; x < 4; x++)
                if (taken[(x, y)] == null)
                  Positioned.fromRect(
                    rect: cell(x, y),
                    child: GestureDetector(
                      onTap: () => addCoreControl(context, state, (x, y)),
                      child: Container(
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(color: Colors.white24),
                        ),
                        child: const Icon(Icons.add_rounded, color: Colors.white38),
                      ),
                    ),
                  )
                else if (drawn.add(taken[(x, y)]!.id) && taken[(x, y)]!.x + taken[(x, y)]!.w <= 4)
                  Positioned.fromRect(
                    rect: cell(taken[(x, y)]!.x, taken[(x, y)]!.y, taken[(x, y)]!.w, taken[(x, y)]!.h),
                    child: Stack(
                      clipBehavior: Clip.none,
                      children: [
                        Positioned.fill(
                          child: Container(
                            decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.08), borderRadius: BorderRadius.circular(14)),
                            alignment: Alignment.center,
                            padding: const EdgeInsets.all(6),
                            child: Text(
                              taken[(x, y)]!.label.isEmpty ? taken[(x, y)]!.kind : taken[(x, y)]!.label,
                              textAlign: TextAlign.center,
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: const TextStyle(color: kText, fontSize: 12),
                            ),
                          ),
                        ),
                        Positioned(
                          top: -6,
                          left: -6,
                          child: GestureDetector(
                            onTap: () {
                              HapticFeedback.selectionClick();
                              state.removeTile(page!.id, taken[(x, y)]!.id);
                            },
                            child: Container(
                              width: 24,
                              height: 24,
                              decoration: const BoxDecoration(color: kRed, shape: BoxShape.circle),
                              child: const Icon(Icons.remove_rounded, size: 18, color: Colors.white),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
          ],
        );
      },
    );
  }
}

class _GridFull extends StatefulWidget {
  const _GridFull({required this.state});
  final DeckState state;
  @override
  State<_GridFull> createState() => _GridFullState();
}

class _GridFullState extends State<_GridFull> {
  bool _edit = false;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(24, 56, 24, 20),
    child: Row(
      children: [
        const Spacer(),
        AspectRatio(
          aspectRatio: 1,
          child: morph(
            'core-grid',
            CoreGrid(state: widget.state, edit: _edit || corePage(widget.state) == null),
            fit: BoxFit.fill,
          ),
        ),
        Expanded(
          child: Align(
            alignment: Alignment.bottomRight,
            child: FilledButton(
              onPressed: () => setState(() => _edit = !_edit),
              style: FilledButton.styleFrom(backgroundColor: _edit ? Colors.white : kTile, foregroundColor: _edit ? Colors.black : kText),
              child: Text(_edit ? 'Done' : 'Edit'),
            ),
          ),
        ),
      ],
    ),
  );
}
