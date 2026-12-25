import 'dart:async';
import 'dart:math' as math;

import 'dart:ui' as ui show DisplayFeatureType;

import 'package:flutter/gestures.dart';
import 'package:flutter/foundation.dart' show kReleaseMode;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show RenderMetaData;
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'ask_layer.dart';
import 'away.dart' show AwayTile, LostCapsule, TroubleActions, troubleText;
import 'context_menu.dart';
import 'controls.dart' show kRoundControl, showToggleChooser;
import 'deck_state.dart';
import 'grid.dart';
import 'pairing.dart';
import 'src/rust/frb_generated.dart';
import 'debug_borders.dart';
import 'fps_meter.dart';
import 'expand.dart'
    show
        Expandable,
        expand,
        openSaverFrom,
        fullOpen,
        homeFrozen,
        homeOut,
        openKind,
        rectOf,
        saverKind,
        saverNight,
        saverOn,
        saverState,
        saverRequest,
        saverDismiss,
        widgetAnchors;
import 'side_menu.dart';
import 'theme.dart';
import 'tiles.dart';
import 'wobble.dart';
import 'wsheets.dart';
import 'wweather.dart' show fxClock, fxUsers, fxAwake;
import 'wtiles.dart'
    show looksOf, AudioOverlay, Wallpaper, WMusic, statStyles, defaultStatStyle;
import 'feedback.dart';
import 'find_phone.dart';
import 'files_sheet.dart' show showFilesSheet;
import 'morph.dart';
import 'pc_dark.dart';
import 'setup.dart' show SetupLayer;

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // In the installed app a build error paints its whole area flat grey (a
  // menu or popup = the whole screen). Draw nothing there instead, so the
  // rest of the screen stays usable; the error is still logged.
  if (kReleaseMode) ErrorWidget.builder = (_) => const SizedBox.shrink();
  await RustLib.init();
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
  WakelockPlus.enable(); // a desk panel should stay on
  // Decoded images (album art mostly) were allowed the default 100 MB and
  // kept after every full view closed; covers are now decoded at display
  // size, so this holds a whole queue's worth.
  PaintingBinding.instance.imageCache.maximumSizeBytes = 40 << 20;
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
        // Home recedes a little behind an AI agent's card.
        if (child != null)
          ValueListenableBuilder<double>(
            valueListenable: askRecede,
            builder: (context, v, child) => Transform.scale(scale: 1 - 0.035 * v, child: child),
            child: StableInsets(child: child),
          ),
        // AI agents' questions pop up over everything, the screensaver too.
        const Positioned.fill(child: AgentAskLayer()),
        // First launch: the permissions setup, over the deck (and any
        // pairing screen) until it's done or skipped.
        const Positioned.fill(child: SetupLayer()),
        // Sleep with the PC: black over all of it, asks included.
        const Positioned.fill(child: PcDarkLayer()),
        // Find my phone: over even that.
        const Positioned.fill(child: FindPhoneLayer()),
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
/// the safe padding is held at the smallest seen for this way up — just the
/// cutout — and never moves when the bars come and go. Landscape has two ways
/// up, with the camera at opposite ends: sharing one between them left no
/// margin at either end once the phone had been turned round.
@visibleForTesting
class StableInsets extends StatefulWidget {
  const StableInsets({required this.child});
  final Widget child;
  @override
  State<StableInsets> createState() => StableInsetsState();
}

class StableInsetsState extends State<StableInsets> {
  final _min = <(Orientation, AxisDirection?), EdgeInsets>{};

  /// The edge the camera cutout is at (null: no cutout).
  static AxisDirection? _cameraEdge(MediaQueryData mq) {
    for (final f in mq.displayFeatures) {
      if (f.type != ui.DisplayFeatureType.cutout) continue;
      final b = f.bounds, s = mq.size;
      final gaps = {
        AxisDirection.left: b.left,
        AxisDirection.up: b.top,
        AxisDirection.right: s.width - b.right,
        AxisDirection.down: s.height - b.bottom,
      };
      // Phones have it at a short end.
      final ends = mq.orientation == Orientation.landscape
          ? const [AxisDirection.left, AxisDirection.right]
          : const [AxisDirection.up, AxisDirection.down];
      return gaps[ends[0]]! <= gaps[ends[1]]! ? ends[0] : ends[1];
    }
    return null;
  }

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
    final way = (mq.orientation, _cameraEdge(mq));
    final pad = _min[way] = _least(_min[way], mq.padding);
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
    // Its own layer: while the opacity changes (every frame of a swipe's
    // last 40 %), the page's tiles are composited again, not repainted.
    child: RepaintBoundary(child: child),
  );
}

/// Bumped to drop any widget being dragged in edit mode (a two-finger
/// swipe took over).
final cancelTileDrags = ValueNotifier<int>(0);

/// Where a carried widget would land: on [page] at x, y (w×h), with the
/// others there at [tiles] (some maybe shrunk to make room).
typedef CarryPlan = ({String page, List<TileDef> tiles, int x, int y, int w, int h});

/// The page each screen is showing (a screen or one of its sub-pages), so
/// a carried widget lands on the page you see.
final shownPage = <String, String>{};

/// A widget being carried across screens: one dragged in edit mode, or one
/// dragged out of the widget picker. Every grid listens; the one showing
/// [over] works out where it would land ([plan]) and draws that.
class Carry extends ChangeNotifier {
  TileDef? tile; // a widget moved in edit mode…
  CatalogEntry? entry; // …or one from the picker
  String from = '', over = ''; // the screen it started on / is shown
  String? made; // the screen made for it (held past the last one)
  Offset at = Offset.zero; // the finger (global)
  Offset grab = Offset.zero; // where the finger holds the widget
  int side = 0; // -1 / +1 while held at a side
  CarryPlan? plan;
  (int, int, int, int)? miss; // no room: where it would have gone (red)

  /// The deck's side under a finger (set by the deck screen).
  int Function(Offset)? edgeOf;

  bool get active => tile != null || entry != null;

  void begin({required String page, TileDef? tile, CatalogEntry? entry, required Offset at, Offset grab = Offset.zero}) {
    this.tile = tile;
    this.entry = entry;
    from = over = page;
    made = null;
    this.grab = grab;
    plan = null;
    miss = null;
    move(at);
  }

  void move(Offset p) {
    at = p;
    side = edgeOf?.call(p) ?? 0;
    notifyListeners();
  }

  void changed() => notifyListeners();

  void end() {
    if (!active) return;
    tile = null;
    entry = null;
    plan = null;
    miss = null;
    side = 0;
    notifyListeners();
  }
}

final carry = Carry();

/// The last finger position anywhere (a picker drag's target only gets the
/// dragged card's corner).
Offset? _fingerAt;

/// Applies [next] positions to [page]'s tiles here and sends the ones that
/// changed. True if any did.
bool _applyPlaced(DeckState s, String page, List<TileDef> next) {
  final tiles = s.layout?.pages.where((p) => p.id == page).firstOrNull?.tiles;
  if (tiles == null) return false;
  final changed = <TileDef>[];
  for (final n in next) {
    final o = tiles.where((e) => e.id == n.id).firstOrNull;
    if (o == null) continue;
    if (o.x != n.x || o.y != n.y || o.w != n.w || o.h != n.h) {
      o
        ..x = n.x
        ..y = n.y
        ..w = n.w
        ..h = n.h;
      changed.add(o);
    }
  }
  if (changed.isNotEmpty) s.place(page, changed);
  return changed.isNotEmpty;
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
        style: W.body(14.5, color: W.ink, weight: FontWeight.w500),
      ),
      duration: Duration(seconds: seconds),
      persist: false,
      // Widget style: a floating capsule, like an iOS banner.
      width: 460,
      behavior: SnackBarBehavior.floating,
      backgroundColor: const Color(0xF2262629),
      elevation: 0,
      shape: const StadiumBorder(side: BorderSide(color: W.hairline)),
      action: action == null
          ? null
          : SnackBarAction(
              label: action,
              onPressed: onAction ?? () {},
              textColor: W.blue,
            ),
    ),
  );
}

/// Landscape, whichever way up the phone is held (or any way, with portrait
/// allowed). Android's side does it: Flutter's own call obeys the phone's
/// rotation lock, so a locked phone always opened the same way up.
Future<void> applyOrientation(bool allowPortrait) async {
  try {
    await const MethodChannel('mira/native').invokeMethod<void>('orientation', {'portrait': allowPortrait});
  } catch (_) {
    await SystemChrome.setPreferredOrientations(
      allowPortrait ? [] : const [DeviceOrientation.landscapeLeft, DeviceOrientation.landscapeRight],
    );
  }
}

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

  /// The screen to start on (tests/previews; 0 = Home, your first screen).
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
  int _filesSeen = 0;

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
    Fb.click();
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

  // Edit mode: two fingers swiping sideways change screens (one finger
  // moves widgets).
  bool _twoSwiped = false;

  void _pointerMove(PointerMoveEvent e) {
    final o = _down[e.pointer];
    if (o != null && (e.position - o).distance > 24) _twoMoved = true;
    if (!state.editing || _down.length != 2 || _twoSwiped || !pager.hasClients) return;
    final moved = [for (final k in _down.keys) (k == e.pointer ? e.position : _lastPos[k] ?? _down[k]!) - _down[k]!];
    _lastPos[e.pointer] = e.position;
    final dx = moved.map((d) => d.dx).reduce((a, b) => a + b) / 2;
    final dy = moved.map((d) => d.dy).reduce((a, b) => a + b) / 2;
    if (dx.abs() > 70 && dx.abs() > dy.abs() * 1.5) {
      _twoSwiped = true;
      cancelTileDrags.value++; // the first finger may have picked up a widget
      final to = (page + (dx < 0 ? 1 : -1)).within(0, _deckPages.length - 1);
      if (to != page) {
        Fb.tick();
        pager.animateToPage(to, duration: const Duration(milliseconds: 320), curve: Curves.easeOutCubic);
      }
    }
  }

  final _lastPos = <int, Offset>{};

  void _pointerUp(PointerEvent e) {
    _down.remove(e.pointer);
    _downAt.remove(e.pointer);
    _lastPos.remove(e.pointer);
    if (_down.isEmpty) _twoSwiped = false;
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
  Widget? _frozen; // the deck as last built (kept while hidden)
  Timer? _idle;

  // Power: the display runs fast (your frame rate) only while you touch it
  // and for a moment after; effects run for 15 s after the last touch.
  Timer? _slowDown, _fxSleep;
  bool _fast = true;

  /// Android's "Remove animations" is on: everything that moves just for
  /// looks (glows, sky, vinyl) stays still, as when nobody touched the
  /// phone for a while.
  bool _calm = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final calm = MediaQuery.disableAnimationsOf(context);
    if (calm == _calm) return;
    _calm = calm;
    // (Later: listeners rebuild, and this runs during a build.)
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _awake();
    });
  }

  void _awake() {
    if (!_fast) {
      _fast = true;
      state.applyFrameRate(state.wantedRate);
    }
    _slowSoon();
    if (fxAwake.value == _calm) fxAwake.value = !_calm;
    _fxSleep?.cancel();
    _fxSleep = Timer(const Duration(seconds: 15), () {
      if (_fingers > 0) return _awake();
      fxAwake.value = false;
    });
  }

  void _slowSoon() {
    _slowDown?.cancel();
    _slowDown = Timer(const Duration(seconds: 3), () {
      if (_fingers > 0) return _awake();
      // An ask's card keeps the fast rate while it is up; _onAskShowing
      // starts the countdown again when it goes.
      if (askShowing.value) return;
      _fast = false;
      state.applyFrameRate(60);
    });
  }

  // Screensaver: backlight down, display at its slowest.
  void _onSaver() {
    state.setDeckCovered(saver: saverState.value);
    state.saverBacklight(saverState.value, night: saverNight.value);
    if (saverState.value) {
      _slowDown?.cancel();
      _fast = false;
      state.applyFrameRate(60);
    }
  }

  /// Sleep with the PC: dark, nothing runs toward the screensaver; lit
  /// again (the PC is back, or a tap), Mira wakes as from a touch: out of
  /// the screensaver, the backlight back, the idle countdown afresh.
  void _onPcDark() {
    if (state.pcDark.value) {
      _idle?.cancel();
      _slowDown?.cancel();
      _fast = false;
      state.applyFrameRate(60);
      return;
    }
    state.saverBacklight(false);
    saverDismiss.value++;
    _touched();
  }

  void _touched() {
    _awake();
    _armIdle();
  }

  void _armIdle() {
    _idle?.cancel();
    final secs = state.dimAfter;
    if (secs > 0) _idle = Timer(Duration(seconds: secs), _onIdle);
  }

  Future<void> _onIdle() async {
    // Each of these arms it again when it ends (see [_onPcDark], [_onState];
    // the screensaver ends with a touch).
    if (!mounted || saverOn || state.pcDark.value || _pairUp) return;
    // A finger is still down (holding push-to-talk, a slider…): not idle.
    if (_fingers > 0) return _touched();
    if (dragging || carry.active) return _armIdle();
    AudioOverlay.dismiss(); // going idle closes the audio panel
    final onTop = ModalRoute.of(context)?.isCurrent ?? true;
    final touches = _touches;
    // A fullscreen view is open: it becomes the screensaver in place.
    if (!onTop && fullOpen.value > 0) saverRequest.value++;
    if (saverOn) return;
    // Each edit was sent as it was made: leaving edit mode loses nothing.
    if (onTop && state.editing) state.setEditing(false);
    // Night mode by the room's light: one reading before it picks a view.
    await state.readRoomLight();
    // Touched meanwhile: not idle any more.
    if (!mounted || saverOn || touches != _touches) return;
    final kind = saverKind(state);
    // On Home the widget itself becomes the screensaver.
    if (onTop && page == 0 && _menu.value == 0) {
      final anchor = widgetAnchors[kind];
      if (anchor != null && openSaverFrom(anchor)) return;
    }
    // Anywhere else (another screen, the menu, settings, a sheet) it fades in
    // over what's there, and a touch brings exactly that back.
    expand(context, state, kind, saver: true, over: true);
  }

  // Touches anywhere, including fullscreen views above the deck.
  int _fingers = 0, _touches = 0;
  void _anyPointer(PointerEvent e) {
    if (e is PointerDownEvent || e is PointerMoveEvent) _fingerAt = e.position;
    // A picker drag let go (dropped on a screen or not): it's over.
    if ((e is PointerUpEvent || e is PointerCancelEvent) && carry.entry != null) {
      scheduleMicrotask(() {
        if (carry.entry != null) carry.end();
      });
    }
    if (e is PointerDownEvent) {
      _fingers++;
      _touches++;
      _touched();
      if (_saverBack?.isActive ?? false) _onAskShowing();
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

  // Widget effects (sky, vinyl, visualizer): one 15 fps clock, running only
  // while effects are on, an effect widget is on screen and the phone was
  // touched in the last 15 s.
  Timer? _fx;

  void _syncFx() {
    final on = look.effects && look.gradient != 'off' && fxUsers.value > 0 && fxAwake.value;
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
    LastTouch.install(); // sheets and menus grow from what was touched
    _life = AppLifecycleListener(
      // The phone sleeps / the app hides.
      onHide: () {
        AudioOverlay.dismiss();
        state.setDeckCovered(hidden: true);
      },
      onShow: () => state.setDeckCovered(hidden: false),
      // Back in front: ask for the rate this side believes is set (Android
      // may have changed the window's mode while away; see resendFrameRate).
      onResume: () {
        state.resendFrameRate();
        state.checkPerms(); // back from a system settings page (Settings → Display's hint)
      },
    );
    _menu.addStatusListener(_menuStatus);
    state.addListener(_onState);
    WidgetsBinding.instance.addPostFrameCallback((_) => _syncAmbient());
    fxUsers.addListener(_syncFx);
    fxAwake.addListener(_syncAmbient);
    saverState.addListener(_onSaver);
    saverNight.addListener(_onSaver);
    askShowing.addListener(_onAskShowing);
    state.pcDark.addListener(_onPcDark);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _awake();
      _reportPage(); // the first layout may be here already
    });
    GestureBinding.instance.pointerRouter.addGlobalRoute(_anyPointer);
    carry.edgeOf = _edgeOf;
    carry.addListener(_onCarry);
    WidgetsBinding.instance.addPostFrameCallback((_) => askHost.value = state);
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
    // (Later: the tree is locked while this runs.)
    scheduleMicrotask(() {
      if (askHost.value == state) askHost.value = null;
    });
    _idle?.cancel();
    _life.dispose();
    _ambient?.cancel();
    fxUsers.removeListener(_syncFx);
    fxAwake.removeListener(_syncAmbient);
    saverState.removeListener(_onSaver);
    saverNight.removeListener(_onSaver);
    askShowing.removeListener(_onAskShowing);
    state.pcDark.removeListener(_onPcDark);
    _saverBack?.cancel();
    _slowDown?.cancel();
    _fxSleep?.cancel();
    _fx?.cancel();
    GestureBinding.instance.pointerRouter.removeGlobalRoute(_anyPointer);
    carry.removeListener(_onCarry);
    if (carry.edgeOf == _edgeOf) carry.edgeOf = null;
    _flip?.cancel();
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
        final img = state.cover(u);
        if (img != null) {
          precacheImage(img, context, onError: (_, _) {});
        } else {
          _precached.remove(u); // not here yet: precache when it comes
        }
      }
    }
    if (_precached.length > 400) _precached.clear();
  }

  // An ask's card over the screensaver: the screen lights to the card's
  // dim (the layer draws it) at the fast rate; 4 s after it goes with no
  // touch, the saver dims again.
  Timer? _saverBack;

  void _onAskShowing() {
    if (!saverState.value) {
      if (!askShowing.value && _fast) _slowSoon();
      return;
    }
    _saverBack?.cancel();
    if (askShowing.value) {
      _fast = true; // so a touch on the card doesn't think it must speed up
      state.saverBacklight(false);
      state.applyFrameRate(state.wantedRate);
      return;
    }
    _saverBack = Timer(const Duration(seconds: 4), () {
      if (!saverState.value || askShowing.value) return;
      state.saverBacklight(true, night: saverNight.value);
      _slowDown?.cancel();
      _fast = false;
      state.applyFrameRate(60);
    });
  }

  bool _pairUp = false;

  void _onState() {
    // A PC asking to pair (or a pairing that failed): out of the
    // screensaver, so the code can be read; no screensaver while it's up.
    final pairUp = state.pairing != null || state.pairFailed != null;
    if (pairUp && !_pairUp) {
      state.wakeScreen();
      state.saverBacklight(false);
      saverDismiss.value++;
      _touched();
    }
    if (!pairUp && _pairUp) _armIdle();
    _pairUp = pairUp;
    // The deck went (the PC was forgotten or switched, or its place is
    // taken by a code to type): it comes back on its first screen.
    if ((state.layout == null || pairUp) && page != widget.startPage) setState(() => page = widget.startPage);
    _reportPage();
    _syncAmbient();
    if (mounted) _precacheQueue();
    if (state.errorSeq != _errorSeen && mounted) {
      _errorSeen = state.errorSeq;
      Fb.bump();
      showToast(context, state.lastError ?? 'Edit failed', seconds: 4);
    }
    // A file the PC offers (asking first) or something shared: the Files sheet.
    if (state.filesSheetSeq != _filesSeen && mounted) {
      _filesSeen = state.filesSheetSeq;
      if (ModalRoute.of(context)?.isCurrent ?? true) showFilesSheet(context, state);
    }
    if (state.toastSeq != _toastSeen && mounted) {
      _toastSeen = state.toastSeq;
      final update = state.toastUpdate;
      final (label, tap) = state.toastAction ?? (null, null);
      showToast(
        context,
        state.lastToast ?? '',
        seconds: state.toastSeconds,
        action: update ? 'Update' : label,
        onAction: update ? state.installUpdate : tap,
      );
      state.toastSeconds = 3;
      state.toastUpdate = false;
      state.toastAction = null;
    }
    if (state.bannerSeq != _bannerSeen && mounted) {
      _bannerSeen = state.bannerSeq;
      final n = state.banner!;
      _pill(n);
      return;
    }
    final pages = _deckPages.length;
    if (pages > 0 && page >= pages) setState(() => page = pages - 1);
    // The screen made for a carried widget exists now: go there.
    final made = _newScreen;
    if (made != null && carry.active && pages > made) {
      _newScreen = null;
      carry.made = _deckPages[made].id;
      _showCarry(made);
    }
    // The PC switched apps and a screen follows that app.
    if (state.showSeq != _showSeen) {
      _showSeen = state.showSeq;
      final j = _deckPages.indexWhere((p) => p.id == state.showPageId);
      final i = j;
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

  // Carrying a widget across screens: held at a side, the next screen comes
  // every 0.8 s; past the last one a new screen is made and shown.
  final _deckKey = GlobalKey();
  Timer? _flip;
  int _flipSide = 0;
  int? _newScreen; // index of the screen asked for

  /// The side of the deck under [global] (-1 / +1), if there's somewhere
  /// to go that way (right always: a new screen).
  int _edgeOf(Offset global) {
    final box = _deckKey.currentContext?.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize) return 0;
    final p = box.globalToLocal(global);
    if (p.dy < 0 || p.dy > box.size.height) return 0;
    const zone = 50.0; // the grid's 6 px inset + 44
    final i = _screenOf(carry.over);
    if (p.dx < zone && i > 0) return -1;
    if (p.dx > box.size.width - zone) return 1;
    return 0;
  }

  /// The screen index holding page [id] (a screen or one of its sub-pages).
  int _screenOf(String id) => _deckPages.indexWhere((e) => e.id == id || state.subPages(e.id).any((p) => p.id == id));

  void _onCarry() {
    if (!carry.active) _newScreen = null;
    final side = carry.active ? carry.side : 0;
    if (side == _flipSide) return;
    _flipSide = side;
    _flip?.cancel();
    _flip = side == 0 ? null : Timer.periodic(const Duration(milliseconds: 800), (_) => _flipTo(side));
  }

  void _flipTo(int side) {
    if (!mounted || !carry.active || !pager.hasClients) return;
    final pages = _deckPages;
    final i = _screenOf(carry.over);
    final to = (i < 0 ? page : i) + side;
    if (to < 0) return;
    if (to < pages.length) return _showCarry(to);
    if (_newScreen != null || side < 0) return; // already asked for one
    _newScreen = pages.length;
    state.addPage('Screen ${pages.length + 1}');
  }

  /// Shows screen [i] under the carried widget (the pager's page change
  /// gives the haptic tick).
  void _showCarry(int i) {
    final pages = _deckPages;
    if (i >= pages.length || !pager.hasClients) return;
    final id = pages[i].id, shown = shownPage[id];
    carry
      // The page that screen shows (it may be scrolled to a sub-page).
      ..over = shown != null && state.subPages(id).any((p) => p.id == shown) ? shown : id
      ..plan = null
      ..miss = null;
    carry.move(carry.at); // the sides may differ there
    pager
        .animateToPage(i, duration: const Duration(milliseconds: 320), curve: Curves.easeOutCubic)
        // Settled: work out the landing again with the screen in place.
        .then((_) {
          if (carry.active) carry.changed();
        });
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
    return pages[page.within(0, pages.length - 1)].id;
  }

  /// The page you're looking at (a screen, or the page under it that it was
  /// swiped to), told to the PC side at every change.
  void _reportPage() {
    final id = state.layout == null ? null : _pageId, shown = shownPage[id];
    state.setVisiblePage(id != null && shown != null && state.subPages(id).any((p) => p.id == shown) ? shown : id);
  }

  /// Back: closes the top thing (edit mode, the menu), then goes Home; on
  /// Home, a second back within 2 s exits (one shows a hint).
  DateTime? _backAt;
  void _back() {
    if (state.editing) {
      state.setEditing(false);
    } else if (_menu.value > 0) {
      _closeMenu();
    } else if (page != 0 && pager.hasClients) {
      pager.animateToPage(0, duration: const Duration(milliseconds: 420), curve: Curves.easeInOutCubic);
    } else {
      final now = DateTime.now();
      if (_backAt != null && now.difference(_backAt!) < const Duration(seconds: 2)) {
        SystemNavigator.pop();
        return;
      }
      _backAt = now;
      showToast(context, 'Back again to leave Mira', seconds: 2);
    }
  }

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: false,
    onPopInvokedWithResult: (didPop, _) {
      if (!didPop) _back();
    },
    child: _deck(context),
  );

  Widget _deck(BuildContext context) {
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
                  // Fully covered: laid out and kept, not painted (Offstage),
                  // and its animations and second-timers paused (TickerMode;
                  // Offstage alone left them rebuilding Home unseen).
                  child: SizedBox.expand(
                    child: Offstage(
                      offstage: o >= 0.999,
                      child: TickerMode(
                        enabled: o < 0.999,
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
          // The PC is away: says so, over the deck (which stays usable).
          Positioned(
            top: 0,
            left: 0,
            right: 0,
            child: SafeArea(
              minimum: const EdgeInsets.only(top: 6),
              child: Center(heightFactor: 1, child: LostCapsule(state: state, onHelp: () => _showConnectHelp(context, state))),
            ),
          ),
          // The left menu: half the screen, over the deck.
          // Built once here and reused every frame: while it slides, only
          // its offset, the scrim's alpha and the Offstage/TickerMode flags
          // change (no rebuild of the menu, no relayout, no repaint of it).
          AnimatedBuilder(
            animation: _menu,
            child: _menuBody(context),
            builder: (context, body) {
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
                          child: body!,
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

  Widget _menuBody(BuildContext context) {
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
              child: FadeTransition(
                opacity: _menu,
                child: const ColoredBox(
                  color: Color(0x80000000),
                  child: SizedBox.expand(),
                ),
              ),
            ),
            Positioned(
              left: 0,
              top: 0,
              bottom: 0,
              width: _menuW,
              // Slides in from the left edge, following _menu (the finger
              // or its spring); the panel itself is one cached layer.
              child: AnimatedBuilder(
                animation: _menu,
                builder: (context, panel) => Transform.translate(
                  offset: Offset(-_menuW * (1 - _menu.value), 0),
                  child: panel,
                ),
                child: GestureDetector(
                  onHorizontalDragUpdate: drag,
                  onHorizontalDragEnd: end,
                  child: RepaintBoundary(
                    child: DecoratedBox(
                      decoration: const BoxDecoration(
                        boxShadow: [
                          BoxShadow(
                            color: Color(0x99000000),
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
                            Fb.click();
                            state.setEditing(true);
                          },
                          onSettings: () {
                            _closeMenu();
                            _settings(context);
                          },
                          onFiles: () {
                            _closeMenu();
                            showFilesSheet(context, state);
                          },
                        ),
                      ),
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
                  Expanded(
                    child: state.pairing != null || state.pairFailed != null
                        // A PC that doesn't know this phone: the code to type there.
                        ? PairingPanel(state: state)
                        : layout == null
                        ? _Waiting(state: state)
                        : LayoutBuilder(
                            builder: (context, c) {
                              _deckSize = c.biggest;
                              return NotificationListener<ScrollNotification>(
                                key: _deckKey,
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
                                    itemCount: deck.pages.length,
                                    onPageChanged: (i) {
                                      // The PC first, then the local feedback.
                                      page = i;
                                      _reportPage();
                                      Fb.tick();
                                      AudioOverlay.dismiss();
                                      setState(() {});
                                    },
                                    // 6 px each side: screens sit one grid gap (12) apart.
                                    itemBuilder: (context, i) => _PageFade(
                                      pager: pager,
                                      index: i,
                                      child: Padding(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 6,
                                        ),
                                        child: _ScreenStack(
                                                state: state,
                                                dragging: dragging,
                                                screen: deck.pages[i],
                                                onShown: _reportPage,
                                                grid: (page) => DeckGrid(
                                                  layout: deck,
                                                  page: page,
                                                  state: state,
                                                  onDragging: (d) => setState(
                                                    () => dragging = d,
                                                  ),
                                                  onMoveTo: (i) =>
                                                      pager.animateToPage(
                                                        i,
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
                  if (layout != null && state.editing)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(6, 6, 6, 4),
                      child: _EditBar(
                        state: state,
                        deck: deck,
                        page: page,
                        onPage: (i) => pager.animateToPage(i, duration: const Duration(milliseconds: 320), curve: Curves.easeOutCubic),
                        onAdd: () => _gallery(context),
                        onScreens: () => _screens(context),
                      ),
                    )
                  else if (layout != null && deck.pages.length > 1)
                    _Dots(
                      count: deck.pages.length,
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
  }

  void _screens(BuildContext context) => showScreensCard(context, state);

  void _settings(BuildContext context) =>
      showWidgetSettings(context, state, onPortrait: applyOrientation);
}

// ---- top strip & page dots ---------------------------------------------------------

/// Edit mode's bottom bar: your screens (tap to go, hold for the screens
/// sheet, + for a new one) and Undo · Redo · Add · Done.
class _EditBar extends StatelessWidget {
  const _EditBar({
    required this.state,
    required this.deck,
    required this.page,
    required this.onPage,
    required this.onAdd,
    required this.onScreens,
  });
  final DeckState state;
  final DeckLayout deck;
  final int page;
  final ValueChanged<int> onPage;
  final VoidCallback onAdd, onScreens;

  Widget _round(IconData icon, VoidCallback? onTap, {String? tip}) => Opacity(
    opacity: onTap == null ? 0.35 : 1,
    child: GestureDetector(
      onTap: onTap == null
          ? null
          : () {
              Fb.tick();
              onTap();
            },
      child: Container(
        width: 44,
        height: 44,
        decoration: const ShapeDecoration(color: W.raised, shape: CircleBorder()),
        child: Icon(icon, size: 21, color: W.ink, semanticLabel: tip),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final aspect = deck.cols / deck.rows * 1.1;
    return SizedBox(
      height: 56,
      child: Row(
        children: [
          Expanded(
            child: ListView(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.symmetric(vertical: 4),
              children: [
                for (var i = 0; i < deck.pages.length; i++)
                  Padding(
                    padding: const EdgeInsets.only(right: 8),
                    child: GestureDetector(
                      onTap: () {
                        Fb.tick();
                        onPage(i);
                      },
                      onLongPress: onScreens,
                      child: AnimatedContainer(
                        duration: W.quick,
                        width: 48 * aspect,
                        padding: const EdgeInsets.all(4),
                        decoration: ShapeDecoration(
                          color: i == page ? W.raised : Colors.transparent,
                          shape: RoundedSuperellipseBorder(
                            borderRadius: BorderRadius.circular(12),
                            side: BorderSide(color: i == page ? Colors.white : W.hairline, width: i == page ? 1.5 : 1),
                          ),
                        ),
                        child: CustomPaint(painter: _MiniScreen(deck, deck.pages[i])),
                      ),
                    ),
                  ),
                GestureDetector(
                  onTap: () {
                    Fb.tick();
                    state.addPage('Screen ${deck.pages.length + 1}');
                  },
                  child: Container(
                    width: 48 * aspect,
                    decoration: ShapeDecoration(
                      shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(12), side: const BorderSide(color: W.hairline)),
                    ),
                    child: const Icon(Icons.add_rounded, color: W.ink2, size: 22),
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 12),
          _round(Icons.undo_rounded, state.undoSteps > 0 ? state.undo : null, tip: 'Undo'),
          const SizedBox(width: 8),
          _round(Icons.redo_rounded, state.redoSteps > 0 ? state.redo : null, tip: 'Redo'),
          const SizedBox(width: 8),
          _round(Icons.add_rounded, onAdd, tip: 'Add widget'),
          const SizedBox(width: 8),
          GestureDetector(
            onTap: () {
              Fb.tick();
              state.setEditing(false);
            },
            child: Container(
              height: 44,
              padding: const EdgeInsets.symmetric(horizontal: 22),
              alignment: Alignment.center,
              decoration: const ShapeDecoration(color: Colors.white, shape: StadiumBorder()),
              child: Text('Done', style: W.body(15, color: Colors.black, weight: FontWeight.w600)),
            ),
          ),
        ],
      ),
    );
  }
}

/// A screen's widgets as outlines (the edit bar's thumbnails).
class _MiniScreen extends CustomPainter {
  _MiniScreen(this.deck, this.page);
  final DeckLayout deck;
  final PageDef page;

  @override
  void paint(Canvas canvas, Size size) {
    final cw = size.width / deck.cols, ch = size.height / deck.rows;
    final fill = Paint()..color = const Color(0x40FFFFFF);
    for (final t in page.tiles) {
      final r = Rect.fromLTWH(t.x * cw, t.y * ch, t.w * cw, t.h * ch).deflate(1);
      canvas.drawRRect(RRect.fromRectAndRadius(r, Radius.circular(math.min(r.shortestSide * 0.25, 5))), fill);
    }
  }

  @override
  bool shouldRepaint(_MiniScreen old) => old.page != page || old.deck != deck;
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
    required this.onShown,
  });

  /// Another page of it is up ([shownPage] says which).
  final VoidCallback onShown;
  final DeckState state;
  final PageDef screen;
  final Widget Function(PageDef) grid;
  final bool dragging;
  @override
  State<_ScreenStack> createState() => _ScreenStackState();
}

class _ScreenStackState extends State<_ScreenStack>
    with AutomaticKeepAliveClientMixin {
  // Back on the page it showed last (what a carried widget aims for).
  late int _at = widget.state.subPages(widget.screen.id).indexWhere((p) => p.id == shownPage[widget.screen.id]) + 1;
  late final _pages = PageController(initialPage: _at);

  // Its grids keep themselves alive in the inner pager; this keeps the
  // whole stack in the outer one while a widget is carried.
  @override
  bool get wantKeepAlive => carry.active;

  @override
  void initState() {
    super.initState();
    carry.addListener(updateKeepAlive);
  }

  @override
  void dispose() {
    carry.removeListener(updateKeepAlive);
    _pages.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    super.build(context); // keep-alive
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
            shownPage[widget.screen.id] = all[i].id;
            widget.onShown();
            Fb.tick();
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
    child: Semantics(
      label: 'Menu',
      button: true,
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
          Semantics(
            label: 'Screen ${i + 1} of $count',
            button: true,
            selected: i == index,
            child: GestureDetector(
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

  /// Show screen [index]. (Carrying a widget across screens flips them from
  /// the deck screen itself, see [carry].)
  final ValueChanged<int> onMoveTo;

  /// Long press on empty space (opens the menu).
  final VoidCallback? onEmptyLongPress;

  /// A picture of the screen (side menu): nothing registers or reacts.
  final bool preview;
  @override
  State<DeckGrid> createState() => _DeckGridState();
}

class _DeckGridState extends State<DeckGrid>
    with SingleTickerProviderStateMixin, AutomaticKeepAliveClientMixin {
  static const gap = 12.0;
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
  (int, int, int, int)? _land; // where the dragged tile would land
  bool _bad = false; // …and it can't (red outline, snaps back)
  Offset _finger0 = Offset.zero; // finger at pick-up (grid coordinates)

  // Cell size as last laid out (the carry is worked out between builds).
  double _cw = 0, _ch = 0;
  bool _portrait = false;
  String _planKey = '';

  // A screen being carried away (or the picker's drag) mustn't be dropped by
  // the pager: it owns the gesture.
  @override
  bool get wantKeepAlive => !widget.preview && carry.active;

  @override
  void initState() {
    super.initState();
    cancelTileDrags.addListener(_cancelDrag);
    if (!widget.preview) carry.addListener(_onCarry);
  }

  void _cancelDrag() {
    if (_id != null && mounted) _reset();
  }

  @override
  void dispose() {
    cancelTileDrags.removeListener(_cancelDrag);
    carry.removeListener(_onCarry);
    _jiggle.dispose();
    super.dispose();
  }

  void _syncJiggle(bool editing) {
    if (!editing && _id != null) {
      // Left edit mode mid-gesture: drop it.
      final id = _id;
      _id = null;
      _preview = null;
      _land = null;
      _delta = Offset.zero;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        widget.onDragging(false);
        if (carry.tile?.id == id) carry.end();
      });
    }
    // ("Remove animations": the badges alone say it's edit mode.)
    final wobble = editing && !MediaQuery.disableAnimationsOf(context);
    if (wobble && !_jiggle.isAnimating) {
      _jiggle.repeat(reverse: true);
    } else if (!wobble && _jiggle.isAnimating) {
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

  /// This grid shows a widget carried in from another screen (or the
  /// picker's): it works out where it lands.
  bool get _carriedHere =>
      carry.active &&
      carry.over == widget.page.id &&
      !(carry.tile != null && carry.from == widget.page.id);

  void _onCarry() {
    updateKeepAlive();
    if (!mounted) return;
    if (_carriedHere) {
      _planCarry();
      setState(() {}); // the ghost follows the finger
    } else if (_planKey.isNotEmpty) {
      setState(() => _planKey = ''); // gone from here: drop the outline
    }
  }

  /// Where the carried widget lands on this screen ([carry.plan]; null and
  /// [carry.miss] when there's no room). True if that changed.
  bool _planCarry() {
    final box = context.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize || _cw <= 0 || _portrait) return false;
    final l = widget.layout, c = carry;
    final sx = _cw + gap, sy = _ch + gap;
    final p = box.globalToLocal(c.at);
    final cell = ((p.dx / sx).floor().within(0, l.cols - 1), (p.dy / sy).floor().within(0, l.rows - 1));
    final t = c.tile, e = c.entry;
    final (w, h) = t != null ? (t.w, t.h) : (e!.w, e.h);
    // A widget keeps where the finger holds it; a picker item hangs from its corner.
    final (x, y) = t != null
        ? (((p.dx - c.grab.dx) / sx).round(), ((p.dy - c.grab.dy) / sy).round())
        : cell;
    final r = landAt(
      widget.page.tiles,
      x,
      y,
      w,
      h,
      minSize(t?.kind ?? e!.kind),
      cell,
      l.cols,
      l.rows,
      anywhere: t != null,
    );
    c.plan = r == null ? null : (page: widget.page.id, tiles: r.tiles, x: r.x, y: r.y, w: r.w, h: r.h);
    final mw = math.min(w, l.cols), mh = math.min(h, l.rows);
    c.miss = r == null ? (x.within(0, l.cols - mw), y.within(0, l.rows - mh), mw, mh) : null;
    final key = r == null
        ? 'miss ${c.miss}'
        : '${r.x},${r.y},${r.w},${r.h} ${[for (final o in r.tiles) '${o.x},${o.y},${o.w},${o.h}'].join(' ')}';
    if (key == _planKey) return false;
    _planKey = key;
    return true;
  }

  void _start(TileDef t, bool resize, Offset global) {
    final box = context.findRenderObject() as RenderBox?;
    final at = box?.globalToLocal(global) ?? Offset.zero;
    setState(() {
      _id = t.id;
      _resizing = resize;
      _delta = Offset.zero;
      _travel = 0;
      _preview = null;
      _land = null;
      _bad = false;
      _finger0 = at;
    });
    widget.onDragging(true);
    if (!resize) {
      final sx = _cw + gap, sy = _ch + gap;
      carry.begin(page: widget.page.id, tile: t, at: global, grab: at - Offset(t.x * sx, t.y * sy));
    }
  }

  void _update(TileDef t, DragUpdateDetails d, double cw, double ch) {
    if (_id != t.id) return; // dropped (a two-finger swipe took over)
    _delta += d.delta;
    _travel += d.delta.distance;
    if (_travel > 6 && _travel - d.delta.distance <= 6)
      Fb.tick();
    if (!_resizing) carry.move(d.globalPosition);
    setState(() => _plan(t, cw, ch));
  }

  /// Where the dragged tile goes and what that does to the others: over
  /// another widget it splits that one's area; otherwise it pushes others
  /// aside (shrinking them if they've nowhere to go).
  void _plan(TileDef t, double cw, double ch) {
    final l = widget.layout, tiles = widget.page.tiles;
    if (!_resizing && carry.over != widget.page.id) {
      _preview = null; // carried to another screen: everyone stays put here
      _land = null;
      return;
    }
    if (!_resizing) {
      final f = _finger0 + _delta;
      final fx = f.dx / (cw + gap), fy = f.dy / (ch + gap);
      final under = tiles
          .where((e) => e.id != t.id && fx >= e.x && fx < e.x + e.w && fy >= e.y && fy < e.y + e.h)
          .firstOrNull;
      if (under != null) {
        final s = splitDrop(under, t.kind, fx, fy);
        _land = s.moved;
        _bad = !s.ok;
        _preview = s.ok
            ? [
                for (final e in tiles)
                  e.id == under.id
                      ? _at(e, s.target)
                      : e.id == t.id
                      ? _at(e, s.moved)
                      : e.copy(),
              ]
            : null;
        return;
      }
    }
    final (x, y, w, h) = _target(t, cw, ch);
    final p = placeOrShrink(tiles, t.id, x, y, w, h, l.cols, l.rows);
    _land = (x, y, w, h);
    _bad = p == null;
    _preview = p;
  }

  static TileDef _at(TileDef t, (int, int, int, int) r) => t.copy()
    ..x = r.$1
    ..y = r.$2
    ..w = r.$3
    ..h = r.$4;

  void _end(TileDef t, double cw, double ch, {bool fromBody = false}) {
    if (_id != t.id) return; // dropped already
    if (fromBody && _travel < 8) {
      _reset();
      _openTile(t);
      return;
    }
    if (!_resizing && carry.over != widget.page.id) {
      // Let go on another screen.
      final plan = carry.plan, to = carry.over, made = carry.made;
      _reset();
      _sendTo(t, to, plan, join: to == made);
      return;
    }
    _plan(t, cw, ch);
    final p = _preview;
    if (_bad || p == null) {
      Fb.bump(); // no room / a half too small: snap back
    } else {
      _commit(p);
    }
    _reset();
  }

  void _commit(List<TileDef> p) {
    if (_applyPlaced(widget.state, widget.page.id, p)) Fb.click();
  }

  /// Puts [t] on screen [to] as [plan] says (others there shrunk first, so
  /// the PC finds room for it); no plan: that screen is full. [join]: [to]
  /// was just made for it, so making it and moving there are one step.
  void _sendTo(TileDef t, String to, CarryPlan? plan, {bool join = false}) {
    final s = widget.state;
    final dest = s.layout?.pages.where((p) => p.id == to).firstOrNull;
    if (dest == null) return;
    if (plan == null || plan.page != to) {
      Fb.bump();
      showToast(context, '“${dest.name}” is full', seconds: 2);
      return;
    }
    // One change (one undo step), though the PC gets several edits.
    s.batch(() {
      _applyPlaced(s, to, plan.tiles);
      // Smaller than it was: shrink it here first (the PC moves it at its size).
      if (plan.w != t.w || plan.h != t.h) s.place(widget.page.id, [_at(t, (t.x, t.y, plan.w, plan.h))]);
      s.moveTileToPage(t.id, to);
      s.place(to, [_at(t, (plan.x, plan.y, plan.w, plan.h))]);
    }, join: join);
    Fb.click();
  }

  /// Long-press menu → a screen: there if it fits, else others shrink.
  void _moveToScreen(TileDef t, PageDef to) {
    final l = widget.layout;
    if (freeSpot(to.tiles, t.w, t.h, l.cols, l.rows) != null) {
      Fb.click();
      widget.state.moveTileToPage(t.id, to.id);
      return;
    }
    final r = landAt(to.tiles, 0, 0, t.w, t.h, minSize(t.kind), (0, 0), l.cols, l.rows, anywhere: true);
    _sendTo(t, to.id, r == null ? null : (page: to.id, tiles: r.tiles, x: r.x, y: r.y, w: r.w, h: r.h));
  }

  /// A picker item let go over the deck: added where the outline showed.
  void _dropEntry(CatalogEntry e) {
    final plan = carry.plan, to = carry.over, made = carry.made;
    carry.end();
    final s = widget.state;
    if (plan == null || plan.page != to) {
      Fb.bump();
      showToast(context, 'No room for ${e.name} here', seconds: 2);
      return;
    }
    if (!s.editing) s.setEditing(true);
    s.batch(() {
      _applyPlaced(s, to, plan.tiles);
      s.addControlAt(to, e.id, plan.x, plan.y, plan.w, plan.h);
    }, join: to == made);
    Fb.click();
  }

  void _reset() {
    final id = _id;
    setState(() {
      _id = null;
      _preview = null;
      _land = null;
      _bad = false;
      _delta = Offset.zero;
    });
    widget.onDragging(false);
    if (id != null && carry.tile?.id == id) carry.end();
  }

  void _remove(TileDef t) {
    Fb.click();
    widget.state.removeTile(widget.page.id, t.id);
    showToast(
      context,
      'Removed ${t.label.isEmpty ? 'control' : t.label}',
      action: 'Undo',
      onAction: widget.state.undoRemove,
      seconds: 5,
    );
  }

  /// Resizes [t] in place (or to the nearest spot it fits, or by shrinking
  /// the others); false: no room.
  bool _resizeTo(TileDef t, int w, int h) {
    final p = _resizePlan(t, w, h);
    if (p == null) return false;
    _commit(p);
    setState(() {});
    return true;
  }

  /// Where everyone goes if [t] becomes w×h; null: no room.
  List<TileDef>? _resizePlan(TileDef t, int w, int h) {
    final l = widget.layout;
    if (w > l.cols || h > l.rows) return null;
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
    p ??= placeOrShrink(
      widget.page.tiles,
      t.id,
      t.x.within(0, l.cols - w),
      t.y.within(0, l.rows - h),
      w,
      h,
      l.cols,
      l.rows,
    );
    return p;
  }

  /// Edit mode: a tap on an empty cell opens the picker for that spot.
  void _tapCell(Offset at) {
    if (_cw <= 0 || _id != null) return;
    final l = widget.layout;
    final x = (at.dx / (_cw + gap)).floor().within(0, l.cols - 1);
    final y = (at.dy / (_ch + gap)).floor().within(0, l.rows - 1);
    if (widget.page.tiles.any((t) => t.overlaps(x, y, 1, 1))) return;
    Fb.tick();
    // The gallery grows out of the tapped cell.
    final box = context.findRenderObject() as RenderBox?;
    final cell = box == null || !box.attached
        ? null
        : box.localToGlobal(Offset(x * (_cw + gap), y * (_ch + gap))) & Size(_cw, _ch);
    showWidgetGallery(context, widget.state, widget.page.id, at: (x, y), origin: cell);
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
    final others = [for (final p in l.pages) if (p.id != widget.page.id) p];
    // The sizes it can take, drawn as their grid shapes (dimmed: no room).
    final shapes = [
      for (final (w, h) in sizeChoices(t.kind, l.cols, l.rows, (t.w, t.h)))
        (w, h, (w == t.w && h == t.h) || _resizePlan(t, w, h) != null),
    ];
    showContextMenu(context, at, [
      MenuItem(
        'Edit screen',
        Icons.apps_rounded,
        () => widget.state.setEditing(true),
      ),
      if (shapes.length > 1)
        MenuItem.custom(
          (close) => SizeChoices(
            shapes: shapes,
            current: (t.w, t.h),
            onPick: (w, h) {
              close();
              if (w == t.w && h == t.h) return;
              if (!_resizeTo(t, w, h)) {
                Fb.bump();
                showToast(context, 'No room for $w×$h here');
              }
            },
          ),
          height: SizeChoices.height,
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
      if (t.kind == 'Controls')
        MenuItem(
          'Choose toggles',
          Icons.toggle_on_outlined,
          () => showToggleChooser(context, widget.state),
        ),
      if (others.isNotEmpty)
        MenuItem(
          'Move to screen…',
          Icons.drive_file_move_outline,
          // The screens come up as a second menu in the same place.
          () => showContextMenu(context, at, [
            for (final p in others)
              MenuItem(
                p.name,
                p.id == 'home' ? Icons.home_rounded : Icons.dashboard_rounded,
                () => _moveToScreen(t, p),
              ),
          ]),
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
    // Quick toggles and app panels: their buttons act where they are.
    if (t.kind == 'Controls' || t.kind == 'Panel') return _groupHold(t, child);
    if (_controlKinds.contains(t.kind)) return child;
    return _opener(t, child);
  }

  /// Quick toggles: the toggles keep their own touches (push to talk is
  /// held down); holding the widget around them shows its menu.
  Widget _groupHold(TileDef t, Widget child) => Builder(
    builder: (context) => GestureDetector(
      onLongPressStart: (d) {
        final hit = HitTestResult();
        WidgetsBinding.instance.hitTestInView(hit, d.globalPosition, View.of(context).viewId);
        final onToggle = hit.path.any((e) => e.target is RenderMetaData && (e.target as RenderMetaData).metaData == kRoundControl);
        final r = rectOf(context);
        if (!onToggle && r != null) _menu(t, r);
      },
      child: child,
    ),
  );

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
    final looks = const {'WeatherView', 'MusicView'}.contains(t.kind);
    return MetaData(
      metaData: kTileTag,
      behavior: HitTestBehavior.translucent,
      // Drawn here rather than by [buildTile]: dimmed here too when the PC
      // is away (its other looks bring that along in [child]).
      child: _away(t, !looks, Expandable(
        kind: open,
        state: widget.state,
        tapOpens: true,
        anchor: widget.page.id == 'home' && first
            ? widgetAnchors.putIfAbsent(open, GlobalKey.new)
            : null,
        onHold: (r) => _menu(t, r),
        // Clock and weather are their own morph (drawn by Expandable); music
        // keeps its widget, whose art the morph moves. Other looks (sky,
        // vinyl, lyrics…) show themselves and hand over to the view.
        pictureOnly: looks,
        child: looks
            ? child
            : open == 'music'
            ? WMusic(
                state: widget.state,
                onSound: () => showSoundSheet(context, widget.state),
              )
            : null,
      )),
    );
  }

  Widget _away(TileDef t, bool wrap, Widget child) => wrap ? AwayTile(state: widget.state, kind: t.kind, child: child) : child;

  void _openTile(TileDef t) {
    Fb.tick();
    showTileCard(
      context,
      state: widget.state,
      tile: t,
      page: widget.page,
      layout: widget.layout,
      onResize: (w, h) => _resizeTo(t, w, h),
      onRemove: () => _remove(t),
    );
  }

  @override
  Widget build(BuildContext context) {
    super.build(context); // keep-alive
    return LayoutBuilder(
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
        _cw = cw;
        _ch = ch;
        _portrait = portrait;
        Rect rectOf(int x, int y, int w, int h) {
          final (rx, ry, rw, rh) = portrait ? (y, x, h, w) : (x, y, w, h);
          return Rect.fromLTWH(
            rx * (cw + gap),
            ry * (ch + gap),
            rw * cw + (rw - 1) * gap,
            rh * ch + (rh - 1) * gap,
          );
        }

        final tiles = widget.page.tiles;
        // Something carried in from another screen (or the picker): where it
        // lands, worked out again once this screen is laid out where it ends up.
        final here = !widget.preview && _carriedHere;
        if (here) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted && _carriedHere && _planCarry()) setState(() {});
          });
        }
        final plan = here ? carry.plan : null;
        final shown = _preview ?? plan?.tiles ?? tiles;
        // Where the dragged tile would land (red: it can't).
        Rect? landing;
        var bad = false;
        if (_id != null && _land != null) {
          final (x, y, w, h) = _land!;
          landing = rectOf(x, y, w, h);
          bad = _bad;
        } else if (here && (plan != null || carry.miss != null)) {
          final (x, y, w, h) = plan != null ? (plan.x, plan.y, plan.w, plan.h) : carry.miss!;
          landing = rectOf(x, y, w, h);
          bad = plan == null;
        }
        // Draw the dragged tile last so it floats above the others.
        final ordered = [
          ...tiles.where((t) => t.id != _id),
          ...tiles.where((t) => t.id == _id),
        ];
        // A widget from another screen follows the finger here.
        final ghost = here ? carry.tile : null;
        Rect? ghostAt;
        if (ghost != null) {
          final box = context.findRenderObject() as RenderBox?;
          if (box != null && box.hasSize) {
            final p = box.globalToLocal(carry.at) - carry.grab;
            ghostAt = rectOf(0, 0, ghost.w, ghost.h).shift(p);
          }
        }
        final side = here || (carry.over == widget.page.id && _id != null) ? carry.side : 0;
        final stack = Stack(
          clipBehavior: Clip.none,
          children: [
            // Long-press on empty space opens the menu (edit is in there). It
            // sits behind the tiles, so holding a control never does. In edit
            // mode a tap on an empty cell adds a widget there.
            Positioned.fill(
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onLongPress: editing ? null : widget.onEmptyLongPress,
                onTapUp: canEdit && !widget.preview ? (d) => _tapCell(d.localPosition) : null,
              ),
            ),
            if (canEdit)
              for (var y = 0; y < rows; y++)
                for (var x = 0; x < cols; x++)
                  Positioned.fromRect(
                    rect: rectOf(x, y, 1, 1),
                    child: IgnorePointer(
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(18),
                          border: Border.all(color: Colors.white10),
                        ),
                      ),
                    ),
                  ),
            if (landing != null)
              Positioned.fromRect(
                rect: landing,
                child: IgnorePointer(
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: (bad ? W.red : Colors.white).withValues(alpha: bad ? 0.14 : 0.06),
                      borderRadius: BorderRadius.circular(
                        moduleRadius(landing.size),
                      ),
                      border: Border.all(color: bad ? W.red : Colors.white38, width: 1.5),
                    ),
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
            if (ghost != null && ghostAt != null)
              Positioned.fromRect(
                rect: ghostAt,
                child: IgnorePointer(
                  child: Transform.scale(
                    scale: 1.05,
                    child: Opacity(opacity: 0.92, child: buildTile(ghost, widget.state)),
                  ),
                ),
              ),
            // Edge glow: keep holding to carry the widget to the next screen.
            if (side != 0)
              Positioned(
                top: 0,
                bottom: 0,
                left: side < 0 ? -10 : null,
                right: side > 0 ? -10 : null,
                width: 14,
                child: IgnorePointer(
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: kAccent.withValues(alpha: 0.7),
                      borderRadius: BorderRadius.circular(8),
                      boxShadow: [
                        BoxShadow(
                          color: kAccent.withValues(alpha: 0.6),
                          blurRadius: 16,
                        ),
                      ],
                    ),
                  ),
                ),
              ),
          ],
        );
        if (widget.preview) return stack;
        // Widgets dragged out of the picker drop here (edit mode or not).
        return DragTarget<CatalogEntry>(
          onWillAcceptWithDetails: (_) => !portrait,
          onMove: (d) {
            if (carry.entry != d.data) {
              carry.begin(page: widget.page.id, entry: d.data, at: _fingerAt ?? d.offset);
            }
            // The finger, once the deck has seen this move too.
            scheduleMicrotask(() {
              if (carry.entry == d.data) carry.move(_fingerAt ?? d.offset);
            });
          },
          onAcceptWithDetails: (d) => _dropEntry(d.data),
          builder: (context, _, _) => stack,
        );
      },
    );
  }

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
          ..onStart = ((d) => _start(t, resize, d.globalPosition))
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
      // Both sides of the wobble are their own layers, so a frame of it
      // repaints just the turn (not the tile, nor the edit chrome around).
      // Turned at paint time, the tile and the turn each on their own
      // layer: a frame of the wobble repaints the turn alone (it was a
      // rebuild that relaid the grid and repainted the whole screen, about
      // 300 render objects every frame while editing). See wobble.dart.
      child = RepaintBoundary(
        child: Wobble(
          animation: _jiggle,
          phase: phase,
          amp: active ? 0 : amp,
          child: RepaintBoundary(child: IgnorePointer(child: child)),
        ),
      );
      final small = rect.shortestSide < 70;
      child = Stack(
        clipBehavior: Clip.none,
        children: [
          // Footprint, so frameless tiles (clock) and round ones show their size.
          Positioned.fill(
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: BoxDecoration(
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
      if (!widget.preview) child = _widgetGestures(t, child);
      // Tiles always own their touches (nothing falls through to the
      // long-press-to-edit layer behind them).
      child = Listener(behavior: HitTestBehavior.opaque, child: child);
    }
    return AnimatedPositioned(
      key: ValueKey(t.id),
      // Resizes and make-way moves settle on a spring.
      duration: active ? Duration.zero : const Duration(milliseconds: 380),
      curve: kTileSpring,
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
      child: child,
    );
  }
}

class _Waiting extends StatefulWidget {
  const _Waiting({required this.state});
  final DeckState state;
  @override
  State<_Waiting> createState() => _WaitingState();
}

/// Looking for the PC; meanwhile lists the PCs on this network to pick.
class _WaitingState extends State<_Waiting> {
  /// Nothing after a while: say what to check.
  Timer? _slow;
  bool _hint = false;

  @override
  void initState() {
    super.initState();
    widget.state.startDiscovery();
    _slow = Timer(const Duration(seconds: 10), () => setState(() => _hint = true));
  }

  @override
  void dispose() {
    _slow?.cancel();
    widget.state.stopDiscovery();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final state = widget.state;
    return Center(
      child: SingleChildScrollView(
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
                  ? 'Pick your PC below, or plug the phone in over USB\nand tap Pair over USB: Mira shows a code to type on the PC.'
                  : 'Trying USB${state.tetherOn ? ', USB tethering' : ''} and ${state.lanUrls.length} network address${state.lanUrls.length == 1 ? '' : 'es'}.',
              textAlign: TextAlign.center,
              style: const TextStyle(color: kMuted),
            ),
            if (state.pairBlocked) ...[
              const SizedBox(height: 10),
              TextButton(onPressed: () => askPairOverUsb(context, state), child: const Text('Pair over USB')),
            ],
            if (state.pairedWith != null) ...[
              const SizedBox(height: 10),
              Text('Paired with ${state.pairedWith}', style: const TextStyle(color: kText)),
            ],
            const SizedBox(height: 22),
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 420),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Padding(
                    padding: EdgeInsets.fromLTRB(14, 0, 14, 6),
                    child: Text('PCS ON THIS NETWORK', style: TextStyle(color: kMuted, fontSize: 11, letterSpacing: 1.2)),
                  ),
                  FoundPcList(state: state, dense: true),
                ],
              ),
            ),
            if (troubleText(state) != null || _hint) ...[
              const SizedBox(height: 14),
              _ConnectHint(state: state),
            ],
            const SizedBox(height: 10),
            TroubleActions(state: state),
            const SizedBox(height: 10),
            _ConnectActions(state: state),
          ],
        ),
      ),
    );
  }
}

/// Why there's no PC, if the link knows; else what to check.
class _ConnectHint extends StatelessWidget {
  const _ConnectHint({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => ConstrainedBox(
    constraints: const BoxConstraints(maxWidth: 420),
    child: Text(
      troubleText(state) ??
      'Check that Mira is running on the PC and that both are on the same Wi‑Fi (guest networks often keep devices apart). A USB cable always works.',
      textAlign: TextAlign.center,
      style: W.body(13.5, color: W.ink2),
    ),
  );
}

/// The other ways in: a typed address, and where to get the PC side.
class _ConnectActions extends StatelessWidget {
  const _ConnectActions({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => Wrap(
    alignment: WrapAlignment.center,
    spacing: 8,
    children: [
      TextButton.icon(
        icon: const Icon(Icons.dialpad_rounded, size: 18),
        label: const Text('Enter address'),
        onPressed: () async {
          final a = await askText(context, 'PC address', '', hint: 'e.g. 192.168.1.20', done: 'Pair', type: TextInputType.url);
          if (a != null && a.trim().isNotEmpty) await state.pairWith(a.trim());
        },
      ),
      TextButton.icon(
        icon: const Icon(Icons.download_rounded, size: 18),
        label: const Text('Get Mira for your PC'),
        onPressed: () => _showGetMira(context),
      ),
    ],
  );
}

/// Where the PC app is. Text to copy or type there, not a link: Mira never
/// goes to the internet itself.
const kPcDownload = 'https://github.com/monishbl/mira/releases/latest';

void _showGetMira(BuildContext context) => showCard<void>(
  context,
  builder: (context) => WSheet(
    title: 'Get Mira for your PC',
    subtitle: 'Open this address on the PC, then install and start Mira there.',
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(22, 4, 22, 14),
        child: SelectableText(kPcDownload, style: W.body(15.5, color: W.ink, weight: FontWeight.w600)),
      ),
      Padding(
        padding: const EdgeInsets.symmetric(horizontal: 22),
        child: Align(
          alignment: Alignment.centerLeft,
          child: FilledButton.icon(
            icon: const Icon(Icons.copy_rounded, size: 18),
            label: const Text('Copy address'),
            style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
            onPressed: () {
              Fb.tick();
              Clipboard.setData(const ClipboardData(text: kPcDownload));
              Navigator.pop(context);
              showToast(context, 'Address copied');
            },
          ),
        ),
      ),
    ],
  ),
);

/// The capsule's help, over a deck whose PC can't be reached.
Future<void> _showConnectHelp(BuildContext context, DeckState state) async {
  unawaited(state.startDiscovery());
  await showCard<void>(
  context,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) => WSheet(
      title: state.linkLost ? 'Can’t reach your PC' : (state.updateNeeded ? 'Update Mira' : 'Connected'),
      subtitle: state.linkLost ? 'Mira keeps trying. Timers and the clock work meanwhile.' : null,
      children: [
        if (state.linkLost) ...[
          Padding(padding: const EdgeInsets.fromLTRB(22, 4, 22, 10), child: _ConnectHint(state: state)),
          Padding(
            padding: const EdgeInsets.fromLTRB(22, 0, 22, 10),
            child: TroubleActions(state: state, onPairing: () => Navigator.pop(context)),
          ),
          WGroup(title: 'PCs on this network', children: [FoundPcList(state: state, onPairing: () => Navigator.of(context).maybePop())]),
          _ConnectActions(state: state),
        ] else if (state.updateNeeded) ...[
          Padding(padding: const EdgeInsets.fromLTRB(22, 4, 22, 10), child: _ConnectHint(state: state)),
          if (state.appUpdate != null)
            Center(
              child: FilledButton(
                style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
                onPressed: state.updateProgress == null ? state.installUpdate : null,
                child: const Text('Update'),
              ),
            ),
        ],
      ],
    ),
  ),
  );
  unawaited(state.stopDiscovery());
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
