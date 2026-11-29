import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/foundation.dart' show kReleaseMode;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show RenderMetaData;
import 'package:flutter/scheduler.dart' show Ticker;
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'context_menu.dart';
import 'deck_state.dart';
import 'grid.dart';
import 'src/rust/frb_generated.dart';
import 'debug_borders.dart';
import 'fps_meter.dart';
import 'expand.dart'
    show
        Expandable,
        Look,
        expand,
        openSaverFrom,
        fullOpen,
        homeFrozen,
        homeOut,
        openKind,
        rectOf,
        saverKind,
        saverOn,
        saverState,
        saverRequest,
        widgetAnchors;
import 'home.dart';
import 'side_menu.dart';
import 'pebble.dart' show pebbleShapes, pebbleLooks, PebbleBorder, PebbleTile, mixShape, pebbleUnit;
import 'theme.dart';
import 'tiles.dart';
import 'wsheets.dart';
import 'wweather.dart' show fxClock, fxUsers, fxAwake;
import 'wtiles.dart'
    show looksOf, AudioOverlay, Wallpaper, WMusic, statStyles, defaultStatStyle;

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // In the installed app a build error paints its whole area flat grey (a
  // menu or popup = the whole screen). Draw nothing there instead, so the
  // rest of the screen stays usable; the error is still logged.
  if (kReleaseMode) ErrorWidget.builder = (_) => const SizedBox.shrink();
  await RustLib.init();
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
  WakelockPlus.enable(); // a desk panel should stay on
  runApp(const MiraApp());
}

class MiraApp extends StatelessWidget {
  const MiraApp({super.key});
  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Mira',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      brightness: Brightness.dark,
      scaffoldBackgroundColor: kBg,
      colorScheme: const ColorScheme.dark(
        primary: Colors.white,
        secondary: kAccent,
        surface: kTile,
      ),
      fontFamily: W.sans,
      snackBarTheme: const SnackBarThemeData(
        backgroundColor: kTileHi,
        contentTextStyle: TextStyle(color: kText, fontSize: 15),
        actionTextColor: kAccent,
        behavior: SnackBarBehavior.floating,
      ),
    ),
    home: const DeckScreen(),
    builder: (context, child) => Stack(
      children: [
        if (child != null) _StableInsets(child: child),
        ValueListenableBuilder<bool>(
          valueListenable: layoutBorders,
          builder: (context, on, _) => on
              ? const Positioned.fill(child: LayoutBorders())
              : const SizedBox.shrink(),
        ),
        ValueListenableBuilder<bool>(
          valueListenable: fpsMeter,
          builder: (context, on, _) =>
              on ? const FpsMeter() : const SizedBox.shrink(),
        ),
      ],
    ),
  );
}

/// Android shows and hides the system bars (and the camera cutout's inset)
/// by itself in immersive mode; every change used to shift the whole layout
/// mid-animation. Mira is full-screen (the bars only ever float over it), so
/// the safe padding is held at the smallest seen for this orientation — just
/// the cutout — and never moves when the bars come and go.
class _StableInsets extends StatefulWidget {
  const _StableInsets({required this.child});
  final Widget child;
  @override
  State<_StableInsets> createState() => _StableInsetsState();
}

class _StableInsetsState extends State<_StableInsets> {
  final _min = <Orientation, EdgeInsets>{};

  EdgeInsets _least(EdgeInsets? a, EdgeInsets b) => a == null
      ? b
      : EdgeInsets.fromLTRB(
          a.left < b.left ? a.left : b.left,
          a.top < b.top ? a.top : b.top,
          a.right < b.right ? a.right : b.right,
          a.bottom < b.bottom ? a.bottom : b.bottom,
        );

  @override
  Widget build(BuildContext context) {
    final mq = MediaQuery.of(context);
    final pad = _min[mq.orientation] = _least(_min[mq.orientation], mq.padding);
    return ValueListenableBuilder<bool>(
      valueListenable: cutoutArea,
      builder: (context, full, child) => MediaQuery(
        data: mq.copyWith(padding: full ? EdgeInsets.zero : pad, viewPadding: full ? EdgeInsets.zero : pad),
        child: child!,
      ),
      child: widget.child,
    );
  }
}

/// A screen fades out over the last stretch of sliding away (it used to stay
/// fully drawn in the edge strip, then vanish in one frame when the pager
/// dropped it).
class _PageFade extends StatelessWidget {
  const _PageFade({
    required this.pager,
    required this.index,
    required this.child,
  });
  final PageController pager;
  final int index;
  final Widget child;

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: pager,
    builder: (context, child) {
      // Exactly one attached view (a rebuild can briefly attach two).
      final ok = pager.positions.length == 1 && pager.position.haveDimensions;
      final p = ok ? (pager.page ?? index.toDouble()) : index.toDouble();
      final d = ((p - index).abs() - 0.6) / 0.4;
      final t = d.clamp(0.0, 1.0);
      return Opacity(opacity: 1 - t * t * (3 - 2 * t), child: child);
    },
    child: child,
  );
}

/// Shows a short message at the bottom. Replaces the current one (no queue)
/// and always times out, even with an action button.
void showToast(
  BuildContext context,
  String text, {
  String? action,
  VoidCallback? onAction,
  int seconds = 3,
}) {
  final m = ScaffoldMessenger.of(context);
  m.hideCurrentSnackBar();
  m.showSnackBar(
    SnackBar(
      content: Text(
        text,
        style: look.widget
            ? W.body(14.5, color: W.ink, weight: FontWeight.w500)
            : null,
      ),
      duration: Duration(seconds: seconds),
      persist: false,
      // Widget style: a floating capsule, like an iOS banner.
      width: look.widget ? 460 : null,
      behavior: look.widget ? SnackBarBehavior.floating : null,
      backgroundColor: look.widget ? const Color(0xF2262629) : null,
      elevation: look.widget ? 0 : null,
      shape: look.widget
          ? const StadiumBorder(side: BorderSide(color: W.hairline))
          : null,
      action: action == null
          ? null
          : SnackBarAction(
              label: action,
              onPressed: onAction ?? () {},
              textColor: look.widget ? W.blue : null,
            ),
    ),
  );
}

void applyOrientation(bool allowPortrait) =>
    SystemChrome.setPreferredOrientations(
      allowPortrait
          ? []
          : const [
              DeviceOrientation.landscapeLeft,
              DeviceOrientation.landscapeRight,
            ],
    );

class DeckScreen extends StatefulWidget {
  /// [state] and [autoStart] exist for tests/previews that render the deck
  /// without a live link.
  const DeckScreen({
    super.key,
    this.state,
    this.autoStart = true,
    this.startPage = 0,
  });
  final DeckState? state;
  final bool autoStart;

  /// 0 = Home, 1.. = your screens (tests/previews).
  final int startPage;
  @override
  State<DeckScreen> createState() => _DeckScreenState();
}

class _DeckScreenState extends State<DeckScreen> with TickerProviderStateMixin {
  late final DeckState state = widget.state ?? DeckState();
  late final pager = PageController(initialPage: widget.startPage);
  late int page = widget.startPage;
  bool dragging = false; // a tile is being moved/resized: freeze paging
  int _errorSeen = 0;
  int _showSeen = 0;
  int _toastSeen = 0;
  int _bannerSeen = 0;

  // The left menu (0 closed .. 1 open); follows the finger.
  late final AnimationController _menu = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 320),
  );
  Size _deckSize = const Size(800, 300);
  double _menuW = 400;
  bool _menuWarm =
      false; // the menu is built (a finger is on the grabber, or it's open)
  bool _pulling = false; // swiping right past Home drives the menu

  /// The menu moves on the same no-bounce spring as the views: it starts
  /// from rest (or the finger's speed), never with a jump.
  void _springMenu(double to, [double velocity = 0]) {
    const response = 0.4;
    final k = math.pow(2 * math.pi / response, 2).toDouble();
    final sim = SpringSimulation(
      SpringDescription.withDampingRatio(mass: 1, stiffness: k, ratio: 1),
      _menu.value,
      to,
      velocity,
      tolerance: const Tolerance(distance: 0.001, velocity: 0.01),
    );
    _menu.animateWith(sim).whenCompleteOrCancel(() {
      if (mounted && !_menu.isAnimating && (_menu.value - to).abs() < 0.002)
        _menu.value = to;
    });
  }

  void _openMenu() {
    if (state.editing) return;
    HapticFeedback.mediumImpact();
    _springMenu(1);
  }

  void _closeMenu() => _springMenu(0);

  void _menuStatus(AnimationStatus st) {
    if (st == AnimationStatus.dismissed ||
        (_menu.value == 0 && !_menu.isAnimating)) {
      if (_menuWarm && mounted) setState(() => _menuWarm = false);
    }
  }

  void _settleMenu([double velocity = 0]) {
    final open = velocity > 300 || (velocity > -300 && _menu.value > 0.35);
    _springMenu(open ? 1 : 0, velocity / _menuW);
  }

  // Two-finger tap.
  final Map<int, Offset> _down = {};
  DateTime? _twoAt;
  bool _twoMoved = false;

  final Map<int, DateTime> _downAt = {};

  void _pointerDown(PointerDownEvent e) {
    final now = DateTime.now();
    // Forget fingers whose lift we missed (a view opened over them).
    _downAt.removeWhere(
      (k, t) => now.difference(t) > const Duration(seconds: 2),
    );
    _down.removeWhere((k, _) => !_downAt.containsKey(k));
    _down[e.pointer] = e.position;
    _downAt[e.pointer] = now;
    final onTop = ModalRoute.of(context)?.isCurrent ?? true;
    // Two fingers landing together (not a double tap, not over an open view).
    if (_down.length == 2 &&
        onTop &&
        _downAt.values.every(
          (t) => now.difference(t) < const Duration(milliseconds: 150),
        )) {
      _twoAt = now;
      _twoMoved = false;
    } else {
      _twoAt = null;
    }
  }

  void _pointerMove(PointerMoveEvent e) {
    final o = _down[e.pointer];
    if (o != null && (e.position - o).distance > 24) _twoMoved = true;
  }

  void _pointerUp(PointerEvent e) {
    _down.remove(e.pointer);
    _downAt.remove(e.pointer);
    final at = _twoAt;
    if (_down.isEmpty && at != null) {
      _twoAt = null;
      if (!_twoMoved &&
          DateTime.now().difference(at) < const Duration(milliseconds: 400))
        _openMenu();
    }
  }

  /// Long press on empty space (not on a tile).
  void _longPress(LongPressStartDetails d) {
    final hit = HitTestResult();
    WidgetsBinding.instance.hitTestInView(
      hit,
      d.globalPosition,
      View.of(context).viewId,
    );
    final onTile = hit.path.any(
      (e) =>
          e.target is RenderMetaData &&
          (e.target as RenderMetaData).metaData == kTileTag,
    );
    if (!onTile) _openMenu();
  }

  // Idle: back to Home, then the screensaver (a fullscreen view over
  // Home; one touch morphs it back to exactly where you were).
  final _home = GlobalKey<HomeScreenState>();
  Widget? _frozen; // the deck as last built (kept while hidden)
  Timer? _idle;

  // Power: the display runs fast (your frame rate) only while you touch it
  // and for a moment after; effects run for 15 s after the last touch.
  Timer? _slowDown, _fxSleep;
  bool _fast = true;

  void _awake() {
    if (!_fast) {
      _fast = true;
      state.applyFrameRate(state.frameRate);
    }
    _slowDown?.cancel();
    _slowDown = Timer(const Duration(seconds: 3), () {
      if (_fingers > 0) return _awake();
      _fast = false;
      state.applyFrameRate(60);
    });
    if (!fxAwake.value) fxAwake.value = true;
    _fxSleep?.cancel();
    _fxSleep = Timer(const Duration(seconds: 15), () {
      if (_fingers > 0) return _awake();
      fxAwake.value = false;
    });
  }

  // Screensaver: backlight down, display at its slowest.
  void _onSaver() {
    state.saverBacklight(saverState.value);
    if (saverState.value) {
      _slowDown?.cancel();
      _fast = false;
      state.applyFrameRate(60);
    }
  }

  void _touched() {
    _awake();
    _idle?.cancel();
    final secs = state.dimAfter;
    if (secs <= 0) return;
    _idle = Timer(Duration(seconds: secs), () async {
      if (!mounted || state.editing || dragging || saverOn) return;
      // A finger is still down (holding push-to-talk, a slider…): not idle.
      if (_fingers > 0) {
        _touched();
        return;
      }
      AudioOverlay.dismiss(); // going idle closes the audio panel
      final onTop = ModalRoute.of(context)?.isCurrent ?? true;
      if (!onTop && fullOpen.value == 0)
        return; // a sheet or another page is open
      // A fullscreen view is open: it becomes the screensaver in place.
      if (fullOpen.value > 0) {
        saverRequest.value++;
        return;
      }
      if (_menu.value > 0) _closeMenu();
      final touches = _touches;
      if (pager.hasClients && page != 0) {
        await pager.animateToPage(
          0,
          duration: const Duration(milliseconds: 600),
          curve: Curves.easeInOutCubic,
        );
      }
      // Touched while it slid back to Home: not idle any more.
      if (mounted && !saverOn && touches == _touches)
        look.widget ? _widgetSaver() : _home.currentState?.startSaver();
    });
  }

  /// Widget style: the screensaver grows out of its widget on Home (or the
  /// middle of the screen if Home doesn't have one).
  void _widgetSaver() {
    if (!mounted || saverOn) return;
    final kind = saverKind(state);
    final anchor = widgetAnchors[kind];
    // The widget itself becomes the screensaver (else it grows from the middle).
    if (anchor != null && openSaverFrom(anchor)) return;
    expand(context, state, kind, saver: true, look: Look.chip);
  }

  /// Screens before your own: the built-in Pebble Home, or none (the
  /// Widget style's Home is your first screen).
  int get _lead => look.widget ? 0 : 1;

  // Touches anywhere, including fullscreen views above the deck.
  int _fingers = 0, _touches = 0;
  void _anyPointer(PointerEvent e) {
    if (e is PointerDownEvent) {
      _fingers++;
      _touches++;
      _touched();
    } else if (e is PointerUpEvent || e is PointerCancelEvent) {
      _fingers = math.max(0, _fingers - 1);
      _awake(); // fast for a moment after the finger lifts (flings, springs)
    }
  }

  /// Your screens, minus any that only hold a Glance (Home replaces it).
  List<PageDef> get _deckPages => [
    for (final p in state.layout?.pages ?? const <PageDef>[])
      if (!(p.tiles.isNotEmpty && p.tiles.every((t) => t.kind == 'Glance')) &&
          p.name.toLowerCase() != 'core' &&
          (look.widget || p.id != 'home') &&
          !state.isSubPage(p.id))
        p,
  ];

  // Ambient clocks are plain timers, not Tickers: a running Ticker makes
  // Flutter build and draw a whole frame on every display refresh (90-120
  // a second) even when nothing changed, which kept the phone hot. A timer
  // only marks what listens to it, at its own rate.

  // "Gentle living" motion: one clock for every ambient animation, 20 fps,
  // only while it's on and the screensaver isn't.
  Timer? _ambient;
  String _style = look.style;

  // Widget effects (sky, vinyl, visualizer): one 15 fps clock, running only
  // while effects are on, an effect widget is on screen and the phone was
  // touched in the last 15 s.
  Timer? _fx;

  void _syncFx() {
    final on = look.effects && look.gradient != 'off' && !look.pebble && fxUsers.value > 0 && fxAwake.value;
    if (on && _fx == null) {
      _fx = Timer.periodic(const Duration(microseconds: 66667), (_) {
        if (!saverOn) fxClock.value += 1 / 15;
      });
    }
    if (!on && _fx != null) {
      _fx!.cancel();
      _fx = null;
    }
  }

  void _syncAmbient() {
    _syncFx();
    // Flat widgets have no glows to move: the clock stays off.
    final on = look.living && look.gradient != 'off' && fxAwake.value;
    if (on && _ambient == null) {
      _ambient = Timer.periodic(const Duration(microseconds: 66667), (_) {
        if (!saverOn) ambient.value += 1 / 15;
      });
    }
    if (!on && _ambient != null) {
      _ambient!.cancel();
      _ambient = null;
    }
  }

  late final AppLifecycleListener _life;

  @override
  void initState() {
    super.initState();
    _life = AppLifecycleListener(
      onHide: AudioOverlay.dismiss,
    ); // the phone sleeps / app hides
    _menu.addStatusListener(_menuStatus);
    state.addListener(_onState);
    WidgetsBinding.instance.addPostFrameCallback((_) => _syncAmbient());
    fxUsers.addListener(_syncFx);
    fxAwake.addListener(_syncAmbient);
    saverState.addListener(_onSaver);
    WidgetsBinding.instance.addPostFrameCallback((_) => _awake());
    GestureBinding.instance.pointerRouter.addGlobalRoute(_anyPointer);
    if (!widget.autoStart) return;
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await state.loadPrefs();
      applyOrientation(state.allowPortrait);
      if (!mounted) return;
      final v = View.of(context);
      final shortest = v.physicalSize.shortestSide / v.devicePixelRatio;
      state.start(
        screenW: v.physicalSize.width.round(),
        screenH: v.physicalSize.height.round(),
        form: shortest >= 600 ? 'tablet' : 'phone',
      );
    });
  }

  @override
  void dispose() {
    _idle?.cancel();
    _life.dispose();
    _ambient?.cancel();
    fxUsers.removeListener(_syncFx);
    fxAwake.removeListener(_syncAmbient);
    saverState.removeListener(_onSaver);
    _slowDown?.cancel();
    _fxSleep?.cancel();
    _fx?.cancel();
    GestureBinding.instance.pointerRouter.removeGlobalRoute(_anyPointer);
    _menu.dispose();
    state.removeListener(_onState);
    super.dispose();
  }

  // Album art in the player's queue, fetched ahead (the cover-flow shows it
  // the moment music opens; fetching then left blank covers for ~0.3 s).
  final _precached = <String>{};
  void _precacheQueue() {
    final items = (state.feeds['queue']?['items'] as List?) ?? const [];
    for (final q in items) {
      final u = q is Map ? q['image'] : null;
      if (u is String && u.isNotEmpty && _precached.add(u)) {
        precacheImage(state.cover(u), context, onError: (_, _) {});
      }
    }
    if (_precached.length > 400) _precached.clear();
  }

  void _onState() {
    _syncAmbient();
    if (mounted) _precacheQueue();
    // The style switched: Home moves (built-in Pebble Home vs your first screen).
    if (look.style != _style) {
      _style = look.style;
      page = 0;
      if (pager.hasClients) pager.jumpToPage(0);
    }
    if (state.errorSeq != _errorSeen && mounted) {
      _errorSeen = state.errorSeq;
      HapticFeedback.heavyImpact();
      showToast(context, state.lastError ?? 'Edit failed', seconds: 4);
    }
    if (state.toastSeq != _toastSeen && mounted) {
      _toastSeen = state.toastSeq;
      showToast(context, state.lastToast ?? '');
    }
    if (state.bannerSeq != _bannerSeen && mounted) {
      _bannerSeen = state.bannerSeq;
      final n = state.banner!;
      if (look.widget) {
        _pill(n);
        return;
      }
      final m = ScaffoldMessenger.of(context);
      m.hideCurrentMaterialBanner();
      m.showMaterialBanner(
        MaterialBanner(
          backgroundColor: kTileHi,
          leading: const Icon(Icons.notifications_rounded, color: kOrange),
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                '${n['app']} · ${n['title']}',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  color: kText,
                  fontWeight: FontWeight.w700,
                ),
              ),
              if ((n['body'] as String).isNotEmpty)
                Text(
                  n['body'],
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kMuted),
                ),
            ],
          ),
          actions: [
            TextButton(
              onPressed: m.hideCurrentMaterialBanner,
              child: const Text('Dismiss'),
            ),
          ],
        ),
      );
      Future.delayed(const Duration(seconds: 5), () {
        if (mounted && state.bannerSeq == _bannerSeen)
          m.hideCurrentMaterialBanner();
      });
    }
    final pages = _lead + _deckPages.length; // (Pebble Home) + yours
    if (pages > 0 && page >= pages) setState(() => page = pages - 1);
    // Pebble Home isn't editable: editing starts on your first screen.
    if (state.editing && page < _lead && pages > 1 && pager.hasClients) {
      pager.animateToPage(
        1,
        duration: const Duration(milliseconds: 380),
        curve: Curves.easeInOutCubic,
      );
    }
    // The PC switched apps and a screen follows that app.
    if (state.showSeq != _showSeen) {
      _showSeen = state.showSeq;
      final j = _deckPages.indexWhere((p) => p.id == state.showPageId);
      final i = j + _lead;
      if (j >= 0 &&
          i != page &&
          !state.editing &&
          !dragging &&
          pager.hasClients) {
        pager.animateToPage(
          i,
          duration: const Duration(milliseconds: 380),
          curve: Curves.easeInOutCubic,
        );
      }
    }
  }

  // Widget style: a PC notification drops in as a capsule at the top.
  OverlayEntry? _pillEntry;
  void _pill(Map<String, dynamic> n) {
    _pillEntry?.remove();
    final seq = state.bannerSeq;
    late final OverlayEntry entry;
    entry = OverlayEntry(
      builder: (context) => _NotificationPill(
        app: '${n['app']}',
        title: '${n['title']}',
        body: '${n['body'] ?? ''}',
        onGone: () {
          if (_pillEntry == entry) _pillEntry = null;
          entry.remove();
        },
        hideAfter: const Duration(seconds: 5),
        stillCurrent: () => state.bannerSeq == seq,
      ),
    );
    _pillEntry = entry;
    Overlay.of(context).insert(entry);
  }

  String? get _pageId {
    final pages = _deckPages;
    if (pages.isEmpty) return null;
    return pages[(page - _lead).within(0, pages.length - 1)].id;
  }

  @override
  Widget build(BuildContext context) {
    _idle ?? _touched();
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: _pointerDown,
      onPointerMove: _pointerMove,
      onPointerUp: _pointerUp,
      onPointerCancel: _pointerUp,
      child: Stack(
        children: [
          GestureDetector(
            behavior: HitTestBehavior.translucent,
            onLongPressStart: state.editing ? null : _longPress,
            // A fullscreen view opening: Home recedes a little behind it (iOS-like).
            child: AnimatedBuilder(
              animation: homeOut,
              // An expansion: the rest of Home fades and settles back first.
              // Always the same structure (never re-parents Home mid-animation).
              // A veil, not an Opacity layer (no offscreen pass); once fully
              // covered, Home isn't drawn at all.
              builder: (context, child) {
                final o = homeOut.value;
                // A black floor, so skipping Home never shows the window colour.
                return ColoredBox(
                  color: Colors.black,
                  // Fully covered: laid out and kept, not painted (Offstage).
                  child: SizedBox.expand(
                    child: Offstage(
                      offstage: o >= 0.999,
                      child: Stack(
                        fit: StackFit.passthrough,
                        children: [
                          Transform.scale(scale: 1 - 0.04 * o, child: child),
                          IgnorePointer(
                            child: ColoredBox(
                              color: Colors.black.withValues(alpha: o),
                              child: const SizedBox.expand(),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                );
              },
              child: RepaintBoundary(child: _scaffold(context)),
            ),
          ),
          // The menu's always-visible hint: a faint grabber on the left edge.
          if (!state.editing)
            Positioned(
              left: 0,
              top: 0,
              bottom: 0,
              width: 26,
              child: Listener(
                onPointerDown: (_) {
                  if (!_menuWarm) setState(() => _menuWarm = true);
                },
                child: _Grabber(
                  onTap: _openMenu,
                  onDrag: (dx) =>
                      _menu.value = (_menu.value + dx / _menuW).clamp(0.0, 1.0),
                  onEnd: _settleMenu,
                ),
              ),
            ),
          // The left menu: half the screen, over the deck.
          AnimatedBuilder(
            animation: _menu,
            builder: (context, _) {
              final v = _menu.value;
              // Closed: stays built (offstage, asleep) so opening never
              // spends its first frame building the menu.
              return Positioned.fill(
                // Built from the moment a finger touches the grabber (so the
                // first frame of opening isn't spent building it), dropped
                // once closed; costs nothing while closed.
                child: _menuWarm || v > 0
                    ? Offstage(
                        offstage: v == 0,
                        child: TickerMode(
                          enabled: v > 0,
                          child: _menuBody(context, v),
                        ),
                      )
                    : const SizedBox.shrink(),
              );
            },
          ),
        ],
      ),
    );
  }

  Widget _menuBody(BuildContext context, double v) {
    final layout = state.layout;
    final deck = DeckLayout(
      layout?.form ?? '',
      layout?.cols ?? 1,
      layout?.rows ?? 1,
      _deckPages,
    );
    return LayoutBuilder(
      builder: (context, c) {
        _menuW = c.maxWidth / 2;
        void drag(DragUpdateDetails d) =>
            _menu.value = (_menu.value + d.delta.dx / _menuW).clamp(0.0, 1.0);
        void end(DragEndDetails d) => _settleMenu(d.primaryVelocity ?? 0);
        return Stack(
          children: [
            // Scrim: tap or swipe it to close.
            GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: _closeMenu,
              onHorizontalDragUpdate: drag,
              onHorizontalDragEnd: end,
              child: ColoredBox(
                color: Colors.black.withValues(alpha: 0.5 * v),
                child: const SizedBox.expand(),
              ),
            ),
            Positioned(
              left: -_menuW * (1 - v),
              top: 0,
              bottom: 0,
              width: _menuW,
              child: GestureDetector(
                onHorizontalDragUpdate: drag,
                onHorizontalDragEnd: end,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    boxShadow: [
                      BoxShadow(
                        color: Colors.black.withValues(alpha: 0.6 * v),
                        blurRadius: 30,
                      ),
                    ],
                  ),
                  child: ListenableBuilder(
                    listenable: state,
                    builder: (context, _) => SideMenu(
                      state: state,
                      deck: deck,
                      page: page,
                      lead: _lead,
                      deckSize: _deckSize,
                      onClose: _closeMenu,
                      onPage: (i) {
                        _closeMenu();
                        pager.animateToPage(
                          i,
                          duration: const Duration(milliseconds: 420),
                          curve: Curves.easeInOutCubic,
                        );
                      },
                      onEdit: () {
                        _closeMenu();
                        HapticFeedback.mediumImpact();
                        page < _lead
                            ? showEditHome(context, state)
                            : state.setEditing(true);
                      },
                      onSettings: () {
                        _closeMenu();
                        _settings(context);
                      },
                    ),
                  ),
                ),
              ),
            ),
          ],
        );
      },
    );
  }

  Widget _scaffold(BuildContext context) {
    // The canvas (black or the living wallpaper) is always its own layer
    // under a see-through scaffold: switching canvas or gradients only
    // changes that layer. (Wrapping/unwrapping the scaffold used to rebuild
    // the whole deck, attaching the pager twice for a frame — a crash that
    // showed as a grey/white screen.)
    final scaffold = Scaffold(
      backgroundColor: Colors.transparent,
      body: SafeArea(
        child: ListenableBuilder(
          listenable: Listenable.merge([state, homeFrozen]),
          builder: (context, _) {
            // Fully covered by an expanded view: don't rebuild (same widget =
            // nothing to do). It refreshes the moment a collapse starts.
            if (homeFrozen.value && _frozen != null) return _frozen!;
            final layout = state.layout;
            final deck = DeckLayout(
              layout?.form ?? '',
              layout?.cols ?? 1,
              layout?.rows ?? 1,
              _deckPages,
            );
            return _frozen = Padding(
              padding: const EdgeInsets.fromLTRB(8, 8, 8, 2),
              child: Column(
                children: [
                  // Only while editing; otherwise everything lives in the left menu.
                  AnimatedSize(
                    duration: const Duration(milliseconds: 260),
                    curve: Curves.easeOutCubic,
                    child: state.editing
                        ? Padding(
                            padding: const EdgeInsets.fromLTRB(6, 0, 6, 6),
                            child: _TopStrip(
                              state: state,
                              onAdd: () => _gallery(context),
                              onScreens: () => _screens(context),
                              onSettings: () => _settings(context),
                            ),
                          )
                        : const SizedBox(width: double.infinity),
                  ),
                  Expanded(
                    child: layout == null
                        ? _Waiting(state: state)
                        : LayoutBuilder(
                            builder: (context, c) {
                              _deckSize = c.biggest;
                              return NotificationListener<ScrollNotification>(
                                onNotification: _pagerScroll,
                                child: ScrollConfiguration(
                                  behavior: ScrollConfiguration.of(context)
                                      .copyWith(overscroll: false),
                                  child: PageView.builder(
                                    controller: pager,
                                    // Glows and pressed controls may reach past a screen's edge.
                                    clipBehavior: Clip.none,
                                    physics: dragging
                                        ? const NeverScrollableScrollPhysics()
                                        : const PageScrollPhysics(),
                                    itemCount: _lead + deck.pages.length,
                                    onPageChanged: (i) {
                                      AudioOverlay.dismiss();
                                      setState(() => page = i);
                                      state.setVisiblePage(
                                        i < _lead
                                            ? null
                                            : deck.pages[i - _lead].id,
                                      );
                                    },
                                    // 6 px each side: screens sit one grid gap (12) apart.
                                    itemBuilder: (context, i) => _PageFade(
                                      pager: pager,
                                      index: i,
                                      child: Padding(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 6,
                                        ),
                                        child: i < _lead
                                            ? HomeScreen(
                                                key: _home,
                                                state: state,
                                              )
                                            : _ScreenStack(
                                                state: state,
                                                dragging: dragging,
                                                screen: deck.pages[i - _lead],
                                                grid: (page) => DeckGrid(
                                                  layout: deck,
                                                  page: page,
                                                  state: state,
                                                  onDragging: (d) => setState(
                                                    () => dragging = d,
                                                  ),
                                                  onMoveTo: (i) =>
                                                      pager.animateToPage(
                                                        i + _lead,
                                                        duration:
                                                            const Duration(
                                                              milliseconds: 320,
                                                            ),
                                                        curve:
                                                            Curves.easeOutCubic,
                                                      ),
                                                  onEmptyLongPress: _openMenu,
                                                ),
                                              ),
                                      ),
                                    ),
                                  ),
                                ),
                              );
                            },
                          ),
                  ),
                  if (layout != null && _lead + deck.pages.length > 1)
                    _Dots(
                      count: _lead + deck.pages.length,
                      index: page,
                      onTap: (i) => pager.animateToPage(
                        i,
                        duration: const Duration(milliseconds: 280),
                        curve: Curves.easeOut,
                      ),
                    ),
                ],
              ),
            );
          },
        ),
      ),
    );
    return Stack(
      fit: StackFit.expand,
      children: [
        ListenableBuilder(
          listenable: state,
          builder: (context, _) =>
              look.widget &&
                  look.canvas == 'wallpaper' &&
                  look.gradient != 'off'
              ? Wallpaper(state: state)
              : ColoredBox(color: Theme.of(context).scaffoldBackgroundColor),
        ),
        scaffold,
      ],
    );
  }

  /// Swiping right past Home pulls the menu in with the finger.
  bool _pagerScroll(ScrollNotification n) {
    if (n.depth != 0 || n.metrics.axis != Axis.horizontal) return false;
    if (n is OverscrollNotification &&
        n.dragDetails != null &&
        n.overscroll < 0 &&
        !state.editing) {
      _pulling = true;
      _menu.value = (_menu.value - n.overscroll / _menuW).clamp(0.0, 1.0);
    } else if (n is ScrollUpdateNotification &&
        _pulling &&
        n.dragDetails != null &&
        _menu.value > 0) {
      // Dragging back left while pulling: close it first.
      _menu.value = (_menu.value - (n.scrollDelta ?? 0) / _menuW).clamp(
        0.0,
        1.0,
      );
    } else if (n is ScrollEndNotification && _pulling) {
      _pulling = false;
      _settleMenu(n.dragDetails?.primaryVelocity ?? 0);
    }
    return false;
  }

  void _gallery(BuildContext context) {
    final pageId = _pageId;
    if (pageId == null) return;
    if (look.widget) {
      final l = state.layout!;
      final page = l.pages.firstWhere(
        (p) => p.id == pageId,
        orElse: () => l.pages.first,
      );
      showWidgetGallery(
        context,
        state,
        pageId,
        fits: (c) =>
            freeSpot(
              page.tiles,
              c.w.clamp(1, l.cols),
              c.h.clamp(1, l.rows),
              l.cols,
              l.rows,
            ) !=
            null,
      );
      return;
    }
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      isScrollControlled: true,
      showDragHandle: true,
      constraints: const BoxConstraints(maxWidth: double.infinity),
      builder: (_) => _Gallery(state: state, pageId: pageId),
    );
  }

  void _screens(BuildContext context) => look.widget
      ? showScreensCard(context, state)
      : showModalBottomSheet(
          context: context,
          backgroundColor: kTile,
          showDragHandle: true,
          isScrollControlled: true,
          builder: (_) => _ScreensSheet(state: state),
        );

  void _settings(BuildContext context) => look.widget
      ? showWidgetSettings(context, state, onPortrait: applyOrientation)
      : showModalBottomSheet(
          context: context,
          backgroundColor: kTile,
          isScrollControlled: true,
          showDragHandle: true,
          builder: (_) => _Settings(state: state),
        );
}

// ---- top strip & page dots ---------------------------------------------------------

class _TopStrip extends StatelessWidget {
  const _TopStrip({
    required this.state,
    required this.onAdd,
    required this.onScreens,
    required this.onSettings,
  });
  final DeckState state;
  final VoidCallback onAdd, onScreens, onSettings;

  Widget _pillButton(
    IconData icon,
    String label,
    VoidCallback onTap, {
    bool primary = false,
  }) => GestureDetector(
    onTap: () {
      HapticFeedback.selectionClick();
      onTap();
    },
    child: Container(
      height: 36,
      padding: const EdgeInsets.symmetric(horizontal: 16),
      decoration: ShapeDecoration(
        color: primary ? Colors.white : W.raised,
        shape: const StadiumBorder(),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (!primary) ...[
            Icon(icon, size: 18, color: W.ink),
            const SizedBox(width: 6),
          ],
          Text(
            label,
            style: W.body(
              14,
              color: primary ? Colors.black : W.ink,
              weight: FontWeight.w600,
            ),
          ),
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    if (state.editing && look.widget) {
      return SizedBox(
        height: 40,
        child: Row(
          children: [
            _pillButton(Icons.add_rounded, 'Add widget', onAdd),
            const SizedBox(width: 8),
            _pillButton(Icons.view_carousel_rounded, 'Screens', onScreens),
            Expanded(
              child: Text(
                'DRAG TO MOVE  ·  TAP TO EDIT  ·  HOLD AT AN EDGE FOR THE NEXT SCREEN',
                maxLines: 1,
                textAlign: TextAlign.center,
                overflow: TextOverflow.ellipsis,
                style: W.eyebrow(10),
              ),
            ),
            _pillButton(
              Icons.check_rounded,
              'Done',
              () => state.setEditing(false),
              primary: true,
            ),
          ],
        ),
      );
    }
    if (state.editing) {
      return SizedBox(
        height: 40,
        child: Row(
          children: [
            FilledButton.tonalIcon(
              onPressed: onAdd,
              icon: const Icon(Icons.add_rounded),
              label: const Text('Add control'),
              style: FilledButton.styleFrom(
                backgroundColor: kTileHi,
                foregroundColor: kText,
              ),
            ),
            const SizedBox(width: 8),
            TextButton.icon(
              onPressed: onScreens,
              icon: const Icon(Icons.view_carousel_rounded),
              label: const Text('Screens'),
              style: TextButton.styleFrom(foregroundColor: kText),
            ),
            Expanded(
              child: Text(
                'Drag to move · tap to edit · hold at a side to change screen',
                maxLines: 1,
                textAlign: TextAlign.right,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(color: kMuted, fontSize: 12),
              ),
            ),
            const SizedBox(width: 12),
            FilledButton(
              onPressed: () {
                HapticFeedback.selectionClick();
                state.setEditing(false);
              },
              style: FilledButton.styleFrom(
                backgroundColor: Colors.white,
                foregroundColor: Colors.black,
              ),
              child: const Text(
                'Done',
                style: TextStyle(fontWeight: FontWeight.w700),
              ),
            ),
          ],
        ),
      );
    }
    return const SizedBox.shrink(); // shown only while editing
  }
}

/// A screen and the pages under it: swipe up/down between them (vertical
/// dots on the right show where you are). A screen without sub-pages is
/// just its grid.
class _ScreenStack extends StatefulWidget {
  const _ScreenStack({
    required this.state,
    required this.screen,
    required this.grid,
    required this.dragging,
  });
  final DeckState state;
  final PageDef screen;
  final Widget Function(PageDef) grid;
  final bool dragging;
  @override
  State<_ScreenStack> createState() => _ScreenStackState();
}

class _ScreenStackState extends State<_ScreenStack> {
  final _pages = PageController();
  int _at = 0;

  @override
  void dispose() {
    _pages.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final subs = widget.state.subPages(widget.screen.id);
    if (subs.isEmpty) return widget.grid(widget.screen);
    final all = [widget.screen, ...subs];
    return Stack(
      children: [
        PageView.builder(
          controller: _pages,
          scrollDirection: Axis.vertical,
          physics: widget.dragging
              ? const NeverScrollableScrollPhysics()
              : const PageScrollPhysics(),
          itemCount: all.length,
          onPageChanged: (i) {
            HapticFeedback.selectionClick();
            setState(() => _at = i);
          },
          itemBuilder: (context, i) => Padding(
            padding: const EdgeInsets.only(right: 10),
            child: widget.grid(all[i]),
          ),
        ),
        Positioned(
          right: 0,
          top: 0,
          bottom: 0,
          child: IgnorePointer(
            child: Center(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (var i = 0; i < all.length; i++)
                    AnimatedContainer(
                      duration: const Duration(milliseconds: 200),
                      margin: const EdgeInsets.symmetric(vertical: 3),
                      width: 5,
                      height: i == _at ? 14 : 5,
                      decoration: BoxDecoration(
                        color: i == _at ? Colors.white : Colors.white30,
                        borderRadius: BorderRadius.circular(3),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// A thin rounded bar on the left edge (the iOS home indicator, turned
/// sideways): tap or drag it to bring in the menu.
class _Grabber extends StatefulWidget {
  const _Grabber({
    required this.onTap,
    required this.onDrag,
    required this.onEnd,
  });
  final VoidCallback onTap;
  final ValueChanged<double> onDrag;
  final void Function(double velocity) onEnd;
  @override
  State<_Grabber> createState() => _GrabberState();
}

class _GrabberState extends State<_Grabber> {
  bool _on = false;

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.translucent,
    onTapDown: (_) => setState(() => _on = true),
    onTapCancel: () => setState(() => _on = false),
    onTap: () {
      setState(() => _on = false);
      widget.onTap();
    },
    onHorizontalDragStart: (_) => setState(() => _on = true),
    onHorizontalDragUpdate: (d) => widget.onDrag(d.delta.dx),
    onHorizontalDragEnd: (d) {
      setState(() => _on = false);
      widget.onEnd(d.primaryVelocity ?? 0);
    },
    child: Center(
      child: Padding(
        padding: const EdgeInsets.only(left: 5),
        child: Align(
          alignment: Alignment.centerLeft,
          child: AnimatedContainer(
            duration: W.medium,
            curve: W.spring,
            width: _on ? 6 : 4,
            height: _on ? 64 : 44,
            decoration: BoxDecoration(
              color: Colors.white.withValues(alpha: _on ? 0.6 : 0.2),
              borderRadius: BorderRadius.circular(3),
            ),
          ),
        ),
      ),
    ),
  );
}

class _Dots extends StatelessWidget {
  const _Dots({required this.count, required this.index, required this.onTap});
  final int count, index;
  final ValueChanged<int> onTap;
  @override
  Widget build(BuildContext context) => SizedBox(
    height: 16,
    child: Row(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        for (var i = 0; i < count; i++)
          GestureDetector(
            onTap: () => onTap(i),
            behavior: HitTestBehavior.opaque,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 5),
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 200),
                width: i == index ? 16 : 6,
                height: 6,
                decoration: BoxDecoration(
                  color: i == index ? Colors.white : Colors.white30,
                  borderRadius: BorderRadius.circular(4),
                ),
              ),
            ),
          ),
      ],
    ),
  );
}

// ---- grid with iOS-style edit mode ---------------------------------------------------

class DeckGrid extends StatefulWidget {
  const DeckGrid({
    super.key,
    required this.layout,
    required this.page,
    required this.state,
    required this.onDragging,
    required this.onMoveTo,
    this.onEmptyLongPress,
    this.preview = false,
  });
  final DeckLayout layout;
  final PageDef page;
  final DeckState state;
  final ValueChanged<bool> onDragging;

  /// Show screen [index] (a tile was carried there).
  final ValueChanged<int> onMoveTo;

  /// Long press on empty space (opens the menu).
  final VoidCallback? onEmptyLongPress;

  /// A picture of the screen (side menu): nothing registers or reacts.
  final bool preview;
  @override
  State<DeckGrid> createState() => _DeckGridState();
}

class _DeckGridState extends State<DeckGrid>
    with SingleTickerProviderStateMixin {
  static const gap = 12.0;
  static const edge =
      44.0; // px from the side that carries a tile to the next screen
  late final AnimationController _jiggle = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 280),
  );

  // Active gesture
  String? _id;
  bool _resizing = false;
  Offset _delta = Offset.zero;
  double _travel = 0; // total finger travel, to tell taps from drags
  List<TileDef>? _preview; // everyone's positions while dragging
  int _edgeSide = 0; // -1 / +1 while hovering a side
  bool _edgeFull = false; // that screen has no room for the tile
  Timer? _edgeTimer;

  @override
  void dispose() {
    _edgeTimer?.cancel();
    _jiggle.dispose();
    super.dispose();
  }

  void _syncJiggle(bool editing) {
    if (!editing && _id != null) {
      // Left edit mode mid-gesture: drop it.
      _edgeTimer?.cancel();
      _id = null;
      _preview = null;
      _delta = Offset.zero;
      _edgeSide = 0;
      WidgetsBinding.instance.addPostFrameCallback(
        (_) => widget.onDragging(false),
      );
    }
    if (editing && !_jiggle.isAnimating) {
      _jiggle.repeat(reverse: true);
    } else if (!editing && _jiggle.isAnimating) {
      _jiggle.stop();
      _jiggle.value = 0.5;
    }
  }

  (int, int, int, int) _target(TileDef t, double cw, double ch) {
    final sx = cw + gap, sy = ch + gap;
    final l = widget.layout;
    if (_resizing) {
      final w = ((t.w * sx + _delta.dx) / sx).round().within(1, l.cols - t.x);
      final h = ((t.h * sy + _delta.dy) / sy).round().within(1, l.rows - t.y);
      return (t.x, t.y, w, h);
    }
    final x = ((t.x * sx + _delta.dx) / sx).round().within(0, l.cols - t.w);
    final y = ((t.y * sy + _delta.dy) / sy).round().within(0, l.rows - t.h);
    return (x, y, t.w, t.h);
  }

  void _start(TileDef t, bool resize) {
    setState(() {
      _id = t.id;
      _resizing = resize;
      _delta = Offset.zero;
      _travel = 0;
      _preview = null;
    });
    widget.onDragging(true);
  }

  void _update(TileDef t, DragUpdateDetails d, double cw, double ch) {
    _delta += d.delta;
    _travel += d.delta.distance;
    if (_travel > 6 && _travel - d.delta.distance <= 6)
      HapticFeedback.selectionClick();
    final (x, y, w, h) = _target(t, cw, ch);
    final p = placeTile(
      widget.page.tiles,
      t.id,
      x,
      y,
      w,
      h,
      widget.layout.cols,
      widget.layout.rows,
    );
    if (!_resizing) _watchEdge(t, d.globalPosition);
    setState(() => _preview = p ?? _preview);
  }

  /// Holding a dragged tile at the left/right edge carries it to that screen.
  void _watchEdge(TileDef t, Offset global) {
    final box = context.findRenderObject() as RenderBox?;
    if (box == null) return;
    final local = box.globalToLocal(global);
    final pages = widget.layout.pages;
    final i = pages.indexWhere((p) => p.id == widget.page.id);
    var side = 0;
    if (local.dx < edge && i > 0) side = -1;
    if (local.dx > box.size.width - edge && i < pages.length - 1) side = 1;
    if (side == _edgeSide) return;
    _edgeTimer?.cancel();
    // Only carry it if it fits over there (checked here, before flipping).
    final full =
        side != 0 &&
        freeSpot(
              pages[i + side].tiles,
              t.w,
              t.h,
              widget.layout.cols,
              widget.layout.rows,
            ) ==
            null;
    setState(() {
      _edgeSide = side;
      _edgeFull = full;
    });
    if (side == 0) return;
    if (full) {
      HapticFeedback.heavyImpact();
      showToast(context, '“${pages[i + side].name}” is full', seconds: 2);
      return;
    }
    _edgeTimer = Timer(const Duration(milliseconds: 650), () {
      if (!mounted || _id != t.id) return;
      HapticFeedback.mediumImpact();
      final to = pages[i + side];
      widget.state.moveTileToPage(t.id, to.id);
      _reset();
      widget.onMoveTo(i + side);
    });
  }

  void _end(TileDef t, double cw, double ch, {bool fromBody = false}) {
    if (_id != t.id) return; // already carried to another screen
    if (fromBody && _travel < 8) {
      _reset();
      _openTile(t);
      return;
    }
    final (x, y, w, h) = _target(t, cw, ch);
    final p = placeTile(
      widget.page.tiles,
      t.id,
      x,
      y,
      w,
      h,
      widget.layout.cols,
      widget.layout.rows,
    );
    if (p == null) {
      HapticFeedback.heavyImpact(); // no room: snap back
    } else {
      _commit(p);
    }
    _reset();
  }

  void _commit(List<TileDef> p) {
    final changed = <TileDef>[];
    for (final n in p) {
      final o = widget.page.tiles.firstWhere((e) => e.id == n.id);
      if (o.x != n.x || o.y != n.y || o.w != n.w || o.h != n.h) {
        o
          ..x = n.x
          ..y = n.y
          ..w = n.w
          ..h = n.h;
        changed.add(o);
      }
    }
    if (changed.isNotEmpty) {
      HapticFeedback.lightImpact();
      widget.state.place(widget.page.id, changed);
    }
  }

  void _reset() {
    _edgeTimer?.cancel();
    setState(() {
      _id = null;
      _preview = null;
      _delta = Offset.zero;
      _edgeSide = 0;
    });
    widget.onDragging(false);
  }

  void _remove(TileDef t) {
    HapticFeedback.mediumImpact();
    widget.state.removeTile(widget.page.id, t.id);
    showToast(
      context,
      'Removed ${t.label.isEmpty ? 'control' : t.label}',
      action: 'Undo',
      onAction: widget.state.undoRemove,
      seconds: 5,
    );
  }

  /// Resizes [t] in place (or to the nearest spot it fits); false: no room.
  bool _resizeTo(TileDef t, int w, int h) {
    final l = widget.layout;
    var p = placeTile(
      widget.page.tiles,
      t.id,
      t.x.within(0, l.cols - w),
      t.y.within(0, l.rows - h),
      w,
      h,
      l.cols,
      l.rows,
    );
    if (p == null) {
      final others = widget.page.tiles.where((e) => e.id != t.id).toList();
      final spot = freeSpot(others, w, h, l.cols, l.rows, near: (t.x, t.y));
      if (spot != null)
        p = placeTile(
          widget.page.tiles,
          t.id,
          spot.$1,
          spot.$2,
          w,
          h,
          l.cols,
          l.rows,
        );
    }
    if (p == null) return false;
    _commit(p);
    setState(() {});
    return true;
  }

  static const _controlKinds = {
    'Button',
    'Toggle',
    'Slider',
    'Touchpad',
    'PhoneMic',
    'PhoneCamera',
    'PcAudioHere',
    'Controls',
  };

  /// Widget style: the long-press menu of a widget.
  void _menu(TileDef t, Rect at) {
    final l = widget.layout;
    const sizes = [
      ('Small', 2, 2, Icons.crop_square_rounded),
      ('Medium', 4, 2, Icons.crop_16_9_rounded),
      ('Large', 4, 4, Icons.crop_din_rounded),
    ];
    showContextMenu(context, at, [
      MenuItem(
        'Edit screen',
        Icons.apps_rounded,
        () => widget.state.setEditing(true),
      ),
      for (final (name, w, h, icon) in sizes)
        MenuItem(
          name,
          icon,
          () {
            if (!_resizeTo(t, w, h)) {
              HapticFeedback.heavyImpact();
              showToast(
                context,
                'No room for a ${name.toLowerCase()} widget here',
              );
            }
          },
          selected: t.w == w && t.h == h,
          enabled: w <= l.cols && h <= l.rows,
        ),
      if (t.kind == 'Stat')
        for (final e in statStyles.entries)
          MenuItem(
            e.value,
            switch (e.key) {
              'gauge' => Icons.speed_rounded,
              'graph' => Icons.show_chart_rounded,
              _ => Icons.pin_rounded,
            },
            () => widget.state.setTileStyle(t.id, e.key),
            selected:
                widget.state.tileStyle(
                  t.id,
                  defaultStatStyle(t.metric ?? 'cpu'),
                ) ==
                e.key,
          ),
      // Weather and music: switch between their looks.
      if (looksOf(t.kind, t.metric) case (final cur, final looks))
        for (final (id, name, icon) in looks)
          MenuItem(
            name,
            icon,
            () => widget.state.setTileView(t.id, id),
            selected: cur == id,
          ),
      // Pebble: the clock's and music widget's looks.
      if (look.pebble)
        for (final (id, name, icon) in pebbleLooks(t.kind))
          MenuItem(
            name,
            icon,
            () => widget.state.setTileStyle(t.id, id),
            selected: widget.state.tileStyles[t.id] == id,
          ),
      // Pebble: this widget's own shape.
      if (look.pebble)
        for (final e in pebbleShapes.entries)
          MenuItem(
            e.key == 'auto' ? 'Shape: as all' : e.value,
            switch (e.key) {
              'auto' => Icons.auto_awesome_rounded,
              'circle' => Icons.circle_outlined,
              'pill' => Icons.rectangle_rounded,
              'soft' => Icons.square_rounded,
              'cookie' => Icons.cookie_outlined,
              'clover' => Icons.filter_vintage_outlined,
              _ => Icons.local_florist_outlined,
            },
            () => widget.state.setTileShape(t.id, e.key),
            selected: (widget.state.tileShape(t.id) ?? 'auto') == e.key,
          ),
      MenuItem(
        'Remove',
        Icons.remove_circle_outline_rounded,
        () => _remove(t),
        danger: true,
      ),
    ]);
  }

  /// Widget style, at rest: widgets open on tap and show their menu on a
  /// long press; controls keep their own touches.
  Widget _widgetGestures(TileDef t, Widget child) {
    if (_controlKinds.contains(t.kind)) return child;
    final opener = _opener(t, child);
    // Pebble: the opener is the pebble (its shape, looks and press spring
    // reach the view that grows out of it).
    if (!look.pebble) return opener;
    final shape = widget.state.tileShape(t.id) ?? (look.pebbleShape == 'mix' ? mixShape(t.id) : null);
    return PebbleTile(shape: shape, tileId: t.id, child: opener);
  }

  Widget _opener(TileDef t, Widget child) {
    final open = openKind(t.kind);
    // Timers act on a tap: they don't open.
    if (const {'Timer', 'Pomodoro', 'Stopwatch'}.contains(t.kind)) {
      return Builder(
        builder: (context) => GestureDetector(
          onLongPress: () {
            final r = rectOf(context);
            if (r != null) _menu(t, r);
          },
          child: child,
        ),
      );
    }
    if (open == null || open == 'ai' || open == 'notifs') {
      // Small widgets open as a floating card: the widget itself, larger.
      return Expandable(
        kind: 'card',
        state: widget.state,
        look: Look.widget,
        tapOpens: true,
        card: true,
        onHold: (r) => _menu(t, r),
        child: child,
      );
    }
    // The Home screen's first widget of each kind is where the screensaver grows from.
    final first =
        widget.page.tiles.firstWhere((e) => e.kind == t.kind).id == t.id;
    // (Marked as a tile from outside, so the element that travels is the widget itself.)
    return MetaData(
      metaData: kTileTag,
      behavior: HitTestBehavior.translucent,
      child: Expandable(
        kind: open,
        state: widget.state,
        look: Look.widget,
        tapOpens: true,
        anchor: widget.page.id == 'home' && first
            ? widgetAnchors.putIfAbsent(open, GlobalKey.new)
            : null,
        onHold: (r) => _menu(t, r),
        // Clock and weather are their own morph (drawn by Expandable); music
        // keeps its widget, whose art the morph moves. Other looks (sky,
        // vinyl, lyrics…) show themselves and hand over to the view.
        pictureOnly: const {'WeatherView', 'MusicView'}.contains(t.kind),
        child: const {'WeatherView', 'MusicView'}.contains(t.kind)
            ? child
            : open == 'music'
            ? WMusic(
                state: widget.state,
                onSound: () => showSoundSheet(context, widget.state),
              )
            : null,
      ),
    );
  }

  void _openTile(TileDef t) {
    HapticFeedback.selectionClick();
    if (look.widget) {
      showTileCard(
        context,
        state: widget.state,
        tile: t,
        page: widget.page,
        layout: widget.layout,
        onResize: (w, h) => _resizeTo(t, w, h),
        onRemove: () => _remove(t),
      );
      return;
    }
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (_) => _TileSheet(
        tile: t,
        page: widget.page,
        layout: widget.layout,
        state: widget.state,
        onResize: (w, h) => _resizeTo(t, w, h),
        onRemove: () => _remove(t),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final l = widget.layout;
      final editing = widget.state.editing;
      // Landscape-first: portrait shows the grid transposed (read-only).
      final portrait = c.maxHeight > c.maxWidth && l.cols > l.rows;
      final canEdit = editing && !portrait;
      _syncJiggle(canEdit);
      final cols = portrait ? l.rows : l.cols,
          rows = portrait ? l.cols : l.rows;
      final cw = (c.maxWidth - gap * (cols - 1)) / cols;
      final ch = (c.maxHeight - gap * (rows - 1)) / rows;
      // Pebble: shapes are built from square modules (the smaller cell
      // side), centred in their cells, so every circle and pill shares one
      // thickness.
      final unit = math.min(cw, ch);
      if (look.pebble) pebbleUnit = unit;
      Rect rectOf(int x, int y, int w, int h) {
        final (rx, ry, rw, rh) = portrait ? (y, x, h, w) : (x, y, w, h);
        final r = Rect.fromLTWH(
          rx * (cw + gap),
          ry * (ch + gap),
          rw * cw + (rw - 1) * gap,
          rh * ch + (rh - 1) * gap,
        );
        if (!look.pebble) return r;
        return Rect.fromCenter(
          center: r.center,
          width: math.min(r.width, rw * unit + (rw - 1) * gap),
          height: math.min(r.height, rh * unit + (rh - 1) * gap),
        );
      }

      final tiles = widget.page.tiles;
      final shown = _preview ?? tiles;
      // Where the dragged tile would land.
      Rect? landing;
      if (_id != null) {
        final t = tiles.where((e) => e.id == _id).firstOrNull;
        if (t != null) {
          final (x, y, w, h) = _target(t, cw, ch);
          if (_preview != null) landing = rectOf(x, y, w, h);
        }
      }
      // Draw the dragged tile last so it floats above the others.
      final ordered = [
        ...tiles.where((t) => t.id != _id),
        ...tiles.where((t) => t.id == _id),
      ];
      return Stack(
        clipBehavior: Clip.none,
        children: [
          // Long-press on empty space opens the menu (edit is in there). It
          // sits behind the tiles, so holding a control never does.
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onLongPress: editing ? null : widget.onEmptyLongPress,
            ),
          ),
          if (canEdit)
            for (var y = 0; y < rows; y++)
              for (var x = 0; x < cols; x++)
                Positioned.fromRect(
                  rect: rectOf(x, y, 1, 1),
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      borderRadius: BorderRadius.circular(18),
                      border: Border.all(color: Colors.white10),
                    ),
                  ),
                ),
          if (landing != null)
            Positioned.fromRect(
              rect: landing,
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: Colors.white.withValues(alpha: 0.06),
                  borderRadius: BorderRadius.circular(
                    moduleRadius(landing.size),
                  ),
                  border: Border.all(color: Colors.white38, width: 1.5),
                ),
              ),
            ),
          if (portrait && editing)
            const Center(
              child: Text(
                'Rotate to landscape to edit',
                style: TextStyle(color: kMuted),
              ),
            ),
          for (final t in ordered) _tile(t, shown, rectOf, cw, ch, canEdit),
          // Edge glow: keep holding to carry the tile to the next screen.
          if (_edgeSide != 0)
            Positioned(
              top: 0,
              bottom: 0,
              left: _edgeSide < 0 ? -10 : null,
              right: _edgeSide > 0 ? -10 : null,
              width: 14,
              child: IgnorePointer(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: (_edgeFull ? kRed : kAccent).withValues(alpha: 0.7),
                    borderRadius: BorderRadius.circular(8),
                    boxShadow: [
                      BoxShadow(
                        color: (_edgeFull ? kRed : kAccent).withValues(
                          alpha: 0.6,
                        ),
                        blurRadius: 16,
                      ),
                    ],
                  ),
                ),
              ),
            ),
        ],
      );
    },
  );

  Widget _badge({
    required IconData icon,
    required Color bg,
    required Color fg,
    double size = 26,
  }) => Container(
    width: size,
    height: size,
    decoration: BoxDecoration(
      color: bg,
      shape: BoxShape.circle,
      boxShadow: const [BoxShadow(color: Colors.black54, blurRadius: 4)],
    ),
    child: Icon(icon, size: size * 0.66, color: fg),
  );

  Widget _pan({
    required TileDef t,
    required bool resize,
    required double cw,
    required double ch,
    required Widget child,
  }) => RawGestureDetector(
    behavior: HitTestBehavior.opaque,
    gestures: {
      EagerPan: GestureRecognizerFactoryWithHandlers<EagerPan>(
        EagerPan.new,
        (r) => r
          ..onStart = ((_) => _start(t, resize))
          ..onUpdate = ((d) => _update(t, d, cw, ch))
          ..onEnd = ((_) => _end(t, cw, ch, fromBody: !resize))
          ..onCancel = (() {
            if (_id == t.id) _reset();
          }),
      ),
    },
    child: child,
  );

  Widget _tile(
    TileDef t,
    List<TileDef> shown,
    Rect Function(int, int, int, int) rectOf,
    double cw,
    double ch,
    bool canEdit,
  ) {
    final active = _id == t.id;
    final s = shown.firstWhere((e) => e.id == t.id, orElse: () => t);
    var rect = active ? rectOf(t.x, t.y, t.w, t.h) : rectOf(s.x, s.y, s.w, s.h);
    if (active && !_resizing) rect = rect.shift(_delta);
    if (active && _resizing) {
      rect = Rect.fromLTWH(
        rect.left,
        rect.top,
        math.max(cw * 0.6, rect.width + _delta.dx),
        math.max(ch * 0.6, rect.height + _delta.dy),
      );
    }
    Widget child = buildTile(t, widget.state);
    if (canEdit) {
      final phase = (t.id.hashCode % 7) / 7;
      // Same ~1.2 px wobble at the corners whatever the tile's size.
      final amp = 1.2 / (math.max(rect.width, rect.height) / 2);
      child = AnimatedBuilder(
        animation: _jiggle,
        builder: (_, w) => Transform.rotate(
          angle: active
              ? 0
              : math.sin((_jiggle.value + phase) * math.pi * 2) * amp,
          child: w,
        ),
        child: IgnorePointer(child: child),
      );
      final small = rect.shortestSide < 70;
      child = Stack(
        clipBehavior: Clip.none,
        children: [
          // Footprint, so frameless tiles (clock) and round ones show their size.
          Positioned.fill(
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: look.pebble
                    ? ShapeDecoration(
                        color: kBg,
                        shape: PebbleBorder(
                          shape: widget.state.tileShape(t.id) ?? look.pebbleShape,
                          roundness: look.roundness,
                          side: BorderSide(color: active ? Colors.white54 : Colors.white24),
                        ),
                      )
                    : BoxDecoration(
                        color: kBg,
                        borderRadius: BorderRadius.circular(moduleRadius(rect.size)),
                        border: Border.all(
                          color: active ? Colors.white54 : Colors.white24,
                        ),
                      ),
              ),
            ),
          ),
          Positioned.fill(
            child: _pan(
              t: t,
              resize: false,
              cw: cw,
              ch: ch,
              child: AnimatedScale(
                scale: active ? 1.05 : 1,
                duration: const Duration(milliseconds: 120),
                child: AnimatedOpacity(
                  opacity: active ? 0.92 : 1,
                  duration: const Duration(milliseconds: 120),
                  child: child,
                ),
              ),
            ),
          ),
          // Both stay mounted while dragging: removing the widget that owns
          // the gesture would drop the drag halfway.
          ...[
            // Remove (inside the tile, so it's never clipped)
            Positioned(
              left: 2,
              top: 2,
              child: IgnorePointer(
                ignoring: active,
                child: AnimatedOpacity(
                  opacity: active ? 0 : 1,
                  duration: const Duration(milliseconds: 120),
                  child: GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: () => _remove(t),
                    child: Padding(
                      padding: const EdgeInsets.all(2),
                      child: _badge(
                        icon: Icons.remove_rounded,
                        bg: const Color(0xFFE5E5EA),
                        fg: Colors.black,
                        size: small ? 22 : 26,
                      ),
                    ),
                  ),
                ),
              ),
            ),
            // Resize
            Positioned(
              right: 2,
              bottom: 2,
              child: _pan(
                t: t,
                resize: true,
                cw: cw,
                ch: ch,
                child: Padding(
                  padding: const EdgeInsets.all(2),
                  child: _badge(
                    icon: Icons.open_in_full_rounded,
                    bg: Colors.white,
                    fg: Colors.black,
                    size: small ? 22 : 26,
                  ),
                ),
              ),
            ),
          ],
        ],
      );
    }
    if (!canEdit) {
      if (look.widget && !widget.preview) child = _widgetGestures(t, child);
      // Tiles always own their touches (nothing falls through to the
      // long-press-to-edit layer behind them).
      child = Listener(behavior: HitTestBehavior.opaque, child: child);
    }
    return AnimatedPositioned(
      key: ValueKey(t.id),
      duration: active ? Duration.zero : const Duration(milliseconds: 220),
      curve: Curves.easeOutCubic,
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
      child: child,
    );
  }
}

/// Tap a tile in edit mode: rename, size, move to another screen, remove.
class _TileSheet extends StatefulWidget {
  const _TileSheet({
    required this.tile,
    required this.page,
    required this.layout,
    required this.state,
    required this.onResize,
    required this.onRemove,
  });
  final TileDef tile;
  final PageDef page;
  final DeckLayout layout;
  final DeckState state;
  final bool Function(int w, int h) onResize;
  final VoidCallback onRemove;
  @override
  State<_TileSheet> createState() => _TileSheetState();
}

class _TileSheetState extends State<_TileSheet> {
  late final name = TextEditingController(text: widget.tile.label);
  String? error;

  @override
  void dispose() {
    name.dispose();
    super.dispose();
  }

  void _saveName() {
    final v = name.text.trim();
    if (v != widget.tile.label) widget.state.setTileLabel(widget.tile.id, v);
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.tile, l = widget.layout;
    const presets = [
      (1, 1),
      (2, 1),
      (1, 2),
      (2, 2),
      (3, 2),
      (4, 1),
      (4, 2),
      (3, 3),
      (4, 3),
      (4, 4),
      (6, 4),
      (8, 2),
      (8, 4),
    ];
    final sizes = presets
        .where((s) => s.$1 <= l.cols && s.$2 <= l.rows)
        .toList();
    final others = l.pages.where((p) => p.id != widget.page.id).toList();
    Widget label(String t) => Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Text(
        t,
        style: const TextStyle(
          color: kMuted,
          fontSize: 12,
          fontWeight: FontWeight.w700,
          letterSpacing: 1,
        ),
      ),
    );
    final header = Row(
      children: [
        Icon(kindIcon(t.kind, t.icon), color: kText),
        const SizedBox(width: 10),
        Expanded(
          child: TextField(
            controller: name,
            style: const TextStyle(
              color: kText,
              fontSize: 18,
              fontWeight: FontWeight.w700,
            ),
            decoration: const InputDecoration(
              hintText: 'Name',
              isDense: true,
              suffixIcon: Icon(Icons.edit_rounded, size: 16, color: kMuted),
              enabledBorder: UnderlineInputBorder(
                borderSide: BorderSide(color: kLine),
              ),
            ),
            textInputAction: TextInputAction.done,
            onSubmitted: (_) => _saveName(),
            onTapOutside: (_) => _saveName(),
          ),
        ),
      ],
    );
    final size = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        label('SIZE  ·  now ${t.w}×${t.h}'),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            for (final (w, h) in sizes)
              ChoiceChip(
                visualDensity: VisualDensity.compact,
                label: Text('$w×$h'),
                selected: t.w == w && t.h == h,
                onSelected: (_) {
                  _saveName();
                  if (widget.onResize(w, h)) {
                    Navigator.pop(context);
                  } else {
                    HapticFeedback.heavyImpact();
                    setState(() => error = 'No room for $w×$h on this screen');
                  }
                },
              ),
          ],
        ),
        if (error != null)
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Text(error!, style: const TextStyle(color: kRed)),
          ),
      ],
    );
    final move = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        label('MOVE TO SCREEN'),
        if (others.isEmpty)
          const Text(
            'Only one screen. Add more under Screens.',
            style: TextStyle(color: kMuted),
          ),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            for (final p in others)
              ActionChip(
                visualDensity: VisualDensity.compact,
                avatar: const Icon(Icons.arrow_forward_rounded, size: 16),
                label: Text(p.name),
                onPressed: () {
                  _saveName();
                  widget.state.moveTileToPage(t.id, p.id);
                  Navigator.pop(context);
                },
              ),
          ],
        ),
      ],
    );
    final actions = Row(
      children: [
        TextButton.icon(
          onPressed: () {
            Navigator.pop(context);
            widget.onRemove();
          },
          icon: const Icon(Icons.delete_outline_rounded, color: kRed),
          label: const Text('Remove', style: TextStyle(color: kRed)),
        ),
        const SizedBox(width: 8),
        const Expanded(
          child: Text(
            'Actions are set in the admin panel',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            textAlign: TextAlign.right,
            style: TextStyle(color: kMuted, fontSize: 12),
          ),
        ),
        const SizedBox(width: 12),
        FilledButton(
          onPressed: () {
            _saveName();
            Navigator.pop(context);
          },
          style: FilledButton.styleFrom(
            backgroundColor: Colors.white,
            foregroundColor: Colors.black,
          ),
          child: const Text('Done'),
        ),
      ],
    );
    final mq = MediaQuery.of(context);
    final wide = mq.size.width > mq.size.height;
    return Padding(
      padding: EdgeInsets.fromLTRB(20, 0, 20, 12 + mq.viewInsets.bottom),
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            header,
            const SizedBox(height: 12),
            // Landscape phones are short: size and screens side by side.
            if (wide)
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(flex: 3, child: size),
                  const SizedBox(width: 20),
                  Expanded(flex: 2, child: move),
                ],
              )
            else ...[
              size,
              const SizedBox(height: 14),
              move,
            ],
            const SizedBox(height: 8),
            actions,
          ],
        ),
      ),
    );
  }
}

// ---- add-control gallery --------------------------------------------------------------

/// The "add control" gallery for [pageId]; [at] = the cell to put it in.
void showControlGallery(
  BuildContext context,
  DeckState state,
  String pageId, {
  (int, int)? at,
}) => showModalBottomSheet(
  context: context,
  backgroundColor: kTile,
  isScrollControlled: true,
  showDragHandle: true,
  constraints: const BoxConstraints(maxWidth: double.infinity),
  builder: (_) => _Gallery(state: state, pageId: pageId, at: at),
);

class _Gallery extends StatefulWidget {
  const _Gallery({required this.state, required this.pageId, this.at});
  final DeckState state;
  final String pageId;
  final (int, int)? at;
  @override
  State<_Gallery> createState() => _GalleryState();
}

class _GalleryState extends State<_Gallery> {
  String cat = 'All';

  @override
  Widget build(BuildContext context) {
    final state = widget.state;
    final cats = <String>[
      'All',
      ...{for (final c in state.catalog) c.category},
    ];
    final items = state.catalog
        .where((c) => cat == 'All' || c.category == cat)
        .toList();
    final l = state.layout!;
    final page = l.pages.firstWhere(
      (p) => p.id == widget.pageId,
      orElse: () => l.pages.first,
    );
    bool fits(CatalogEntry c) =>
        freeSpot(
          page.tiles,
          c.w.clamp(1, l.cols),
          c.h.clamp(1, l.rows),
          l.cols,
          l.rows,
        ) !=
        null;
    return SizedBox(
      height: MediaQuery.of(context).size.height * 0.88,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 0),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                const Text(
                  'Add a control',
                  style: TextStyle(
                    color: kText,
                    fontSize: 20,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Text(
                    'to “${page.name}” · custom buttons are made in the admin panel',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: kMuted),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 10),
            SizedBox(
              height: 36,
              child: ListView(
                scrollDirection: Axis.horizontal,
                children: [
                  for (final c in cats)
                    Padding(
                      padding: const EdgeInsets.only(right: 6),
                      child: ChoiceChip(
                        visualDensity: VisualDensity.compact,
                        label: Text(c),
                        selected: c == cat,
                        onSelected: (_) => setState(() => cat = c),
                      ),
                    ),
                ],
              ),
            ),
            const SizedBox(height: 10),
            Expanded(
              child: GridView.extent(
                maxCrossAxisExtent: 136,
                mainAxisSpacing: 10,
                crossAxisSpacing: 10,
                childAspectRatio: 1.15,
                padding: const EdgeInsets.only(bottom: 20),
                children: [
                  for (final c in items)
                    _GalleryItem(
                      entry: c,
                      fits: fits(c),
                      onTap: () {
                        if (!fits(c)) {
                          HapticFeedback.heavyImpact();
                          return;
                        }
                        HapticFeedback.lightImpact();
                        state.addControl(widget.pageId, c.id, at: widget.at);
                        Navigator.pop(context);
                      },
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

class _GalleryItem extends StatelessWidget {
  const _GalleryItem({
    required this.entry,
    required this.onTap,
    this.fits = true,
  });
  final CatalogEntry entry;
  final VoidCallback onTap;
  final bool fits;
  @override
  Widget build(BuildContext context) {
    const unit = 11.0;
    final w = entry.w * unit, h = entry.h * unit;
    final round = entry.w == entry.h && entry.w == 1;
    return Opacity(
      opacity: fits ? 1 : 0.4,
      child: Material(
        color: kTileHi,
        borderRadius: BorderRadius.circular(16),
        child: InkWell(
          onTap: onTap,
          borderRadius: BorderRadius.circular(16),
          child: Padding(
            padding: const EdgeInsets.all(10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(
                  child: Center(
                    child: Container(
                      width: math.max(w, 28),
                      height: math.max(h, 28),
                      decoration: BoxDecoration(
                        color: const Color(0xFF3A3A3C),
                        shape: round ? BoxShape.circle : BoxShape.rectangle,
                        borderRadius: round ? null : BorderRadius.circular(8),
                      ),
                      child: Icon(
                        kindIcon(entry.kind, entry.icon),
                        size: 16,
                        color: kText,
                      ),
                    ),
                  ),
                ),
                const SizedBox(height: 6),
                Text(
                  entry.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                    color: kText,
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                Text(
                  fits
                      ? '${entry.w}×${entry.h}'
                      : '${entry.w}×${entry.h} · no room',
                  maxLines: 1,
                  style: TextStyle(
                    color: fits ? kMuted : kOrange,
                    fontSize: 11,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

// ---- screens manager -------------------------------------------------------------------

class _ScreensSheet extends StatelessWidget {
  const _ScreensSheet({required this.state});
  final DeckState state;

  Future<String?> _ask(BuildContext context, String title, String initial) {
    final ctl = TextEditingController(text: initial);
    return showDialog<String>(
      context: context,
      builder: (c) => AlertDialog(
        backgroundColor: kTile,
        title: Text(title),
        content: TextField(
          controller: ctl,
          autofocus: true,
          onSubmitted: (v) => Navigator.pop(c, v),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(c),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(c, ctl.text),
            child: const Text('Save'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final pages = state.layout?.pages ?? const <PageDef>[];
      return SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Screens',
              style: TextStyle(
                color: kText,
                fontSize: 20,
                fontWeight: FontWeight.w700,
              ),
            ),
            Text(
              state.focusedApp == null
                  ? 'Link a screen to a PC app and it shows up when you switch to that app.'
                  : 'Focused on your PC now: ${state.focusedApp}. Tap the app icon on a screen to link it.',
              style: const TextStyle(color: kMuted),
            ),
            const SizedBox(height: 8),
            for (var i = 0; i < pages.length; i++)
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: CircleAvatar(
                  backgroundColor: kTileHi,
                  child: Text('${i + 1}', style: const TextStyle(color: kText)),
                ),
                title: Text(
                  pages[i].name,
                  style: const TextStyle(color: kText),
                ),
                subtitle: Text(
                  [
                    '${pages[i].tiles.length} controls',
                    if (pages[i].apps.isNotEmpty)
                      'follows ${pages[i].apps.join(', ')}',
                    'tap to rename',
                  ].join(' · '),
                  style: const TextStyle(color: kMuted),
                ),
                onTap: () async {
                  final n = await _ask(context, 'Rename screen', pages[i].name);
                  if (n != null && n.trim().isNotEmpty)
                    state.renamePage(pages[i].id, n.trim());
                },
                trailing: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    IconButton(
                      tooltip: pages[i].apps.isNotEmpty
                          ? 'Stop following ${pages[i].apps.join(', ')}'
                          : (state.focusedApp == null
                                ? 'Focus an app on the PC to link it'
                                : 'Show when ${state.focusedApp} is focused'),
                      onPressed: pages[i].apps.isNotEmpty
                          ? () => state.setPageApps(pages[i].id, [])
                          : (state.focusedApp == null
                                ? null
                                : () => state.setPageApps(pages[i].id, [
                                    state.focusedApp!,
                                  ])),
                      icon: Icon(
                        pages[i].apps.isNotEmpty
                            ? Icons.link_off_rounded
                            : Icons.app_shortcut_rounded,
                        color: pages[i].apps.isNotEmpty ? kOrange : null,
                      ),
                    ),
                    IconButton(
                      tooltip: 'Move left',
                      onPressed: i == 0
                          ? null
                          : () => state.movePage(pages[i].id, i - 1),
                      icon: const Icon(Icons.chevron_left_rounded),
                    ),
                    IconButton(
                      tooltip: 'Move right',
                      onPressed: i == pages.length - 1
                          ? null
                          : () => state.movePage(pages[i].id, i + 1),
                      icon: const Icon(Icons.chevron_right_rounded),
                    ),
                    IconButton(
                      tooltip: 'Delete',
                      onPressed: pages.length <= 1
                          ? null
                          : () => state.removePage(pages[i].id),
                      icon: const Icon(
                        Icons.delete_outline_rounded,
                        color: kRed,
                      ),
                    ),
                  ],
                ),
              ),
            const SizedBox(height: 8),
            FilledButton.tonalIcon(
              onPressed: () async {
                final n = await _ask(
                  context,
                  'New screen',
                  'Screen ${pages.length + 1}',
                );
                if (n != null && n.trim().isNotEmpty) state.addPage(n.trim());
              },
              icon: const Icon(Icons.add_rounded),
              label: const Text('Add screen'),
            ),
          ],
        ),
      );
    },
  );
}

// ---- waiting & settings ---------------------------------------------------------------------

class _Waiting extends StatelessWidget {
  const _Waiting({required this.state});
  final DeckState state;
  @override
  Widget build(BuildContext context) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const SizedBox(
          width: 28,
          height: 28,
          child: CircularProgressIndicator(
            strokeWidth: 2.5,
            color: Colors.white,
          ),
        ),
        const SizedBox(height: 18),
        const Text(
          'Looking for your PC…',
          style: TextStyle(
            color: kText,
            fontSize: 17,
            fontWeight: FontWeight.w600,
          ),
        ),
        const SizedBox(height: 6),
        Text(
          state.lanUrls.isEmpty
              ? 'Plug the phone into your PC once and Mira\nremembers it for Wi‑Fi. Or pair with a code in Settings.'
              : 'Trying USB and ${state.lanUrls.length} Wi‑Fi address${state.lanUrls.length == 1 ? '' : 'es'}.',
          textAlign: TextAlign.center,
          style: const TextStyle(color: kMuted),
        ),
      ],
    ),
  );
}

/// A PC notification as a capsule that drops in at the top and leaves.
class _NotificationPill extends StatefulWidget {
  const _NotificationPill({
    required this.app,
    required this.title,
    required this.body,
    required this.onGone,
    required this.hideAfter,
    required this.stillCurrent,
  });
  final String app, title, body;
  final VoidCallback onGone;
  final Duration hideAfter;
  final bool Function() stillCurrent;
  @override
  State<_NotificationPill> createState() => _NotificationPillState();
}

class _NotificationPillState extends State<_NotificationPill>
    with SingleTickerProviderStateMixin {
  late final AnimationController _a = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 520),
    reverseDuration: const Duration(milliseconds: 300),
  );
  Timer? _t;

  @override
  void initState() {
    super.initState();
    _a.forward();
    _t = Timer(widget.hideAfter, _hide);
  }

  void _hide() {
    if (!mounted) return;
    _a.reverse().whenComplete(() {
      if (mounted) widget.onGone();
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    _a.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Positioned(
    top: MediaQuery.paddingOf(context).top + 10,
    left: 0,
    right: 0,
    child: Center(
      child: AnimatedBuilder(
        animation: _a,
        builder: (context, child) {
          final t =
              (_a.status == AnimationStatus.reverse ? Curves.easeIn : W.spring)
                  .transform(_a.value);
          return Transform.translate(
            offset: Offset(0, -70 * (1 - t)),
            child: Opacity(
              opacity: _a.value.clamp(0.0, 1.0),
              child: Transform.scale(scale: 0.9 + 0.1 * t, child: child),
            ),
          );
        },
        child: GestureDetector(
          onTap: _hide,
          onVerticalDragEnd: (_) => _hide(),
          child: Container(
            constraints: const BoxConstraints(maxWidth: 520, minWidth: 260),
            padding: const EdgeInsets.fromLTRB(8, 8, 20, 8),
            decoration: const ShapeDecoration(
              color: Color(0xF5232326),
              shape: StadiumBorder(side: BorderSide(color: W.hairline)),
              shadows: [
                BoxShadow(
                  color: Color(0x99000000),
                  blurRadius: 24,
                  offset: Offset(0, 8),
                ),
              ],
            ),
            child: Material(
              type: MaterialType.transparency,
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 38,
                    height: 38,
                    decoration: const BoxDecoration(
                      color: W.orange,
                      shape: BoxShape.circle,
                    ),
                    child: const Icon(
                      Icons.notifications_rounded,
                      color: Colors.white,
                      size: 20,
                    ),
                  ),
                  const SizedBox(width: 12),
                  Flexible(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          '${widget.app.toUpperCase()}  ·  ${widget.title}',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: W.title(14),
                        ),
                        if (widget.body.isNotEmpty)
                          Text(
                            widget.body,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: W.body(13, color: W.ink3),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    ),
  );
}

class _Settings extends StatefulWidget {
  const _Settings({required this.state});
  final DeckState state;
  @override
  State<_Settings> createState() => _SettingsState();
}

class _SettingsState extends State<_Settings> {
  final addr = TextEditingController();
  final pairAddr = TextEditingController();
  final pairCode = TextEditingController();
  String? pairMsg;
  bool pairing = false;
  late final AppLifecycleListener _life;

  @override
  void initState() {
    super.initState();
    widget.state.checkReopen();
    // Back from Android's permission screen: look again.
    _life = AppLifecycleListener(onResume: widget.state.checkReopen);
  }

  @override
  void dispose() {
    _life.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    return Padding(
      padding: EdgeInsets.fromLTRB(
        20,
        0,
        20,
        20 + MediaQuery.of(context).viewInsets.bottom,
      ),
      child: ListenableBuilder(
        listenable: s,
        builder: (context, _) => SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (s.appUpdate != null) _UpdateCard(state: s),
              const Text(
                'Look',
                style: TextStyle(
                  color: kText,
                  fontSize: 18,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 10),
              _choice(
                'Style',
                'Widget: Apple-like widgets. Pebble: Material Expressive.',
                s.style,
                const {'widget': 'Widget', 'pebble': 'Pebble'},
                (v) => s.setLook(style: v),
              ),
              _choice(
                'Motion',
                'Gentle living: glows drift and breathe slowly.',
                s.motion,
                const {'static': 'Only on touch', 'living': 'Gentle living'},
                (v) => s.setLook(motion: v),
              ),
              if (s.widgetStyle) ...[
                _choice('Canvas', 'Behind the widgets.', s.canvas, const {
                  'black': 'Black',
                  'wallpaper': 'Dynamic',
                }, (v) => s.setLook(canvas: v)),
                _choice(
                  'Glass',
                  'Real blur costs battery and GPU.',
                  s.glass,
                  const {
                    'never': 'Never',
                    'imagery': 'Over art',
                    'all': 'Everywhere',
                  },
                  (v) => s.setLook(glass: v),
                ),
              ],
              const Divider(color: kLine, height: 28),
              const Text(
                'Connection',
                style: TextStyle(
                  color: kText,
                  fontSize: 18,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 12),
              _kv('PC', s.host ?? '—'),
              _kv('App', s.appVersion),
              _kv(
                'USB',
                s.usbUp
                    ? (s.path == LinkPath.usb
                          ? 'connected · active'
                          : 'connected')
                    : 'not connected',
              ),
              _kv(
                'Wi-Fi',
                s.wifiUp
                    ? (s.path == LinkPath.wifi
                          ? 'connected · active'
                          : 'connected · standby')
                    : 'not connected',
              ),
              _kv(
                'Layout',
                s.layout == null
                    ? '—'
                    : '${s.layout!.form} · ${s.layout!.cols}×${s.layout!.rows}',
              ),
              const SizedBox(height: 12),
              const Text(
                'PCs',
                style: TextStyle(color: kMuted, fontWeight: FontWeight.w600),
              ),
              for (final pc in s.pcs)
                ListTile(
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  leading: Icon(
                    pc.key == s.activePc
                        ? Icons.radio_button_checked_rounded
                        : Icons.radio_button_off_rounded,
                    color: pc.key == s.activePc ? kGreen : kMuted,
                  ),
                  title: Text(pc.name, style: const TextStyle(color: kText)),
                  subtitle: Text(
                    pc.urls.isEmpty
                        ? 'USB only'
                        : pc.urls.first
                              .replaceAll('ws://', '')
                              .replaceAll(':7701/link', ''),
                    style: const TextStyle(color: kMuted),
                  ),
                  onTap: pc.key == s.activePc ? null : () => s.switchPc(pc.key),
                  trailing: IconButton(
                    tooltip: 'Forget',
                    icon: const Icon(Icons.close_rounded, color: kMuted),
                    onPressed: () => s.forgetPc(pc.key),
                  ),
                ),
              if (s.pcs.length > 1)
                const Text(
                  'Tap a PC to switch. Plugging in USB switches to that PC automatically.',
                  style: TextStyle(color: kMuted, fontSize: 12),
                ),
              const SizedBox(height: 8),
              const Text(
                'Known PC addresses',
                style: TextStyle(color: kMuted, fontWeight: FontWeight.w600),
              ),
              for (final u in s.lanUrls)
                Text(
                  u,
                  style: const TextStyle(
                    color: kText,
                    fontFamily: 'monospace',
                    fontSize: 12.5,
                  ),
                ),
              if (s.lanUrls.isEmpty)
                const Text(
                  'None yet: plug in USB once, or add one below.',
                  style: TextStyle(color: kMuted),
                ),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: addr,
                      style: const TextStyle(color: kText),
                      decoration: const InputDecoration(
                        hintText: 'PC IP, e.g. 192.168.1.20',
                        isDense: true,
                      ),
                    ),
                  ),
                  const SizedBox(width: 10),
                  FilledButton(
                    onPressed: () {
                      if (addr.text.trim().isNotEmpty)
                        s.addPcAddress(addr.text.trim());
                      addr.clear();
                    },
                    child: const Text('Add'),
                  ),
                ],
              ),
              TextButton(
                onPressed: s.forgetPcAddresses,
                child: const Text('Forget addresses'),
              ),
              const Divider(color: kLine),
              const Text(
                'Pair with code (no USB)',
                style: TextStyle(color: kText, fontWeight: FontWeight.w700),
              ),
              const Text(
                'On the PC: admin panel → Devices → Show pairing code. Wi-Fi is encrypted and only paired phones get in.',
                style: TextStyle(color: kMuted),
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: pairAddr,
                      style: const TextStyle(color: kText),
                      decoration: const InputDecoration(
                        hintText: 'PC address',
                        isDense: true,
                      ),
                    ),
                  ),
                  const SizedBox(width: 10),
                  SizedBox(
                    width: 120,
                    child: TextField(
                      controller: pairCode,
                      keyboardType: TextInputType.number,
                      style: const TextStyle(color: kText, letterSpacing: 2),
                      decoration: const InputDecoration(
                        hintText: 'Code',
                        isDense: true,
                      ),
                    ),
                  ),
                  const SizedBox(width: 10),
                  FilledButton(
                    onPressed: pairing
                        ? null
                        : () async {
                            setState(() {
                              pairing = true;
                              pairMsg = null;
                            });
                            final e = await s.pairWithCode(
                              pairAddr.text.trim(),
                              pairCode.text.trim(),
                            );
                            setState(() {
                              pairing = false;
                              pairMsg =
                                  e ??
                                  'Paired. Connected over encrypted Wi-Fi.';
                            });
                          },
                    child: Text(pairing ? '…' : 'Pair'),
                  ),
                ],
              ),
              if (pairMsg != null)
                Padding(
                  padding: const EdgeInsets.only(top: 6),
                  child: Text(pairMsg!, style: const TextStyle(color: kMuted)),
                ),
              _kv(
                'Security',
                s.pcKey == null
                    ? 'not paired yet (plug in USB once)'
                    : 'paired · Wi-Fi encrypted',
              ),
              const Divider(color: kLine),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: s.stayConnected,
                onChanged: s.setStayConnected,
                title: const Text(
                  'Stay connected with the screen off',
                  style: TextStyle(color: kText),
                ),
                subtitle: const Text(
                  'Shows a quiet notification while Mira runs in the background.',
                  style: TextStyle(color: kMuted),
                ),
              ),
              if (!s.widgetStyle)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 6),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const Text(
                        'Home layout',
                        style: TextStyle(color: kText, fontSize: 16),
                      ),
                      const SizedBox(height: 8),
                      SegmentedButton<String>(
                        showSelectedIcon: false,
                        segments: [
                          for (final e in homeLayouts.entries)
                            ButtonSegment(
                              value: e.key,
                              label: Text(
                                '${e.key.toUpperCase()} · ${e.value}',
                              ),
                            ),
                        ],
                        selected: {s.homeLayout},
                        onSelectionChanged: (v) => s.setHomeLayout(v.first),
                      ),
                    ],
                  ),
                ),
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 6),
                child: Row(
                  children: [
                    const Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'Screensaver',
                            style: TextStyle(color: kText, fontSize: 16),
                          ),
                          Text(
                            'Cover-flow while music plays, else the clock (or the view you set); touch to wake',
                            style: TextStyle(color: kMuted),
                          ),
                        ],
                      ),
                    ),
                    SegmentedButton<int>(
                      showSelectedIcon: false,
                      segments: const [
                        ButtonSegment(value: 0, label: Text('Never')),
                        ButtonSegment(value: 15, label: Text('15s')),
                        ButtonSegment(value: 30, label: Text('30s')),
                        ButtonSegment(value: 60, label: Text('1 min')),
                        ButtonSegment(value: 120, label: Text('2 min')),
                      ],
                      selected: {s.dimAfter},
                      onSelectionChanged: (v) => s.setDimAfter(v.first),
                    ),
                  ],
                ),
              ),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: s.allowPortrait,
                onChanged: (v) {
                  s.setAllowPortrait(v);
                  applyOrientation(v);
                },
                title: const Text(
                  'Allow portrait',
                  style: TextStyle(color: kText),
                ),
                subtitle: const Text(
                  'Mira is designed for landscape, like StandBy. Portrait shows the grid rotated.',
                  style: TextStyle(color: kMuted),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _choice(
    String title,
    String sub,
    String value,
    Map<String, String> options,
    ValueChanged<String> onPick,
  ) => Padding(
    padding: const EdgeInsets.only(bottom: 12),
    child: Row(
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(title, style: const TextStyle(color: kText, fontSize: 16)),
              Text(sub, style: const TextStyle(color: kMuted, fontSize: 12.5)),
            ],
          ),
        ),
        SegmentedButton<String>(
          showSelectedIcon: false,
          segments: [
            for (final e in options.entries)
              ButtonSegment(value: e.key, label: Text(e.value)),
          ],
          selected: {value},
          onSelectionChanged: (v) => onPick(v.first),
        ),
      ],
    ),
  );

  Widget _kv(String k, String v) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 3),
    child: Row(
      children: [
        SizedBox(
          width: 70,
          child: Text(k, style: const TextStyle(color: kMuted)),
        ),
        Expanded(
          child: Text(v, style: const TextStyle(color: kText)),
        ),
      ],
    ),
  );
}

/// Settings: the app update the PC offers (installs without USB debugging).
class _UpdateCard extends StatelessWidget {
  const _UpdateCard({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final s = state, u = s.appUpdate!, p = s.updateProgress;
    final mb = ((u['size'] as num) / 1e6).toStringAsFixed(1);
    return Container(
      margin: const EdgeInsets.only(bottom: 16),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: const Color(0xFF1E1E21),
        borderRadius: BorderRadius.circular(16),
      ),
      child: Row(
        children: [
          const Icon(Icons.system_update_rounded, color: kGreen),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'Mira ${u['version']} is ready',
                  style: const TextStyle(
                    color: kText,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                Text(
                  s.updateError ??
                      (p != null
                          ? 'Getting it from your PC… ${(p * 100).round()}%'
                          : 'From your PC · $mb MB · you confirm the install'),
                  style: TextStyle(
                    color: s.updateError != null ? kOrange : kMuted,
                    fontSize: 13,
                  ),
                ),
                if (p != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: LinearProgressIndicator(
                      value: p,
                      color: kGreen,
                      backgroundColor: Colors.white12,
                    ),
                  ),
                // Android won't let an app reopen itself after updating unless
                // it may "display over other apps"; else a notification opens it.
                if (!s.canReopen)
                  GestureDetector(
                    onTap: s.allowReopen,
                    child: const Padding(
                      padding: EdgeInsets.only(top: 6),
                      child: Text(
                        'Reopen Mira by itself after updating →',
                        style: TextStyle(color: kGreen, fontSize: 13),
                      ),
                    ),
                  ),
              ],
            ),
          ),
          const SizedBox(width: 12),
          FilledButton(
            onPressed: p == null ? s.installUpdate : null,
            child: const Text('Update'),
          ),
        ],
      ),
    );
  }
}
