// Brings AI agents' questions on screen and takes them away again
// (docs/design/ai-questions.html, scenes 1, 2, 8, 9, 10): a capsule drops
// from the top and opens into the card, or the AI widget grows into it;
// several wait as a stack; an ask answered elsewhere shrinks to a line
// saying so and leaves; "Open on PC" parks it in a chip; over the
// screensaver the card rises in place. The card itself: agent_ask.dart.

import 'dart:async';
import 'dart:ui' show lerpDouble;

import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/scheduler.dart';

import 'agent_ask.dart';
import 'deck_state.dart';
import 'expand.dart' show saverState;
import 'feedback.dart';
import 'theme.dart';

/// The deck the layer follows (it sits above every route, the screensaver
/// too, so it can't find the deck through the tree).
final askHost = ValueNotifier<DeckState?>(null);

/// 0..1: how far Home has receded behind a card (the app scales it).
final askRecede = ValueNotifier<double>(0);

/// Something about an ask is on screen (the saver lights up for it).
final askShowing = ValueNotifier<bool>(false);

/// A tap on an AI widget that has asks: open the card out of it.
final _openFrom = ValueNotifier<Rect?>(null);

/// Opens the waiting asks' card out of the widget [context] is in.
void openAsks(BuildContext context) {
  // In a scrolling list the row's own object isn't a box: the list's is.
  final own = context.findRenderObject();
  final box = own is RenderBox ? own : context.findAncestorRenderObjectOfType<RenderBox>();
  if (box != null && box.hasSize) _openFrom.value = box.localToGlobal(Offset.zero) & box.size;
}

/// The AI widgets on screen that a card can grow out of.
final _anchors = <_AskAttentionState>{};

Rect? _anchorRect(Size screen) {
  for (final a in _anchors) {
    final r = a.rect(screen);
    if (r != null) return r;
  }
  return null;
}

/// The design's springs (stiffness 420–520, damping ratio 0.8–0.9).
final _openSpring = SpringDescription.withDampingRatio(mass: 1, stiffness: 420, ratio: 0.82);
const _capSpring = SpringDescription(mass: 1, stiffness: 520, damping: 30);
final _nextSpring = SpringDescription.withDampingRatio(mass: 1, stiffness: 470, ratio: 0.8);

enum _Phase { none, capsule, beat, card, leaving, chip, waiting }

/// An ask that ended elsewhere while its card was in front, folding to its
/// one-line result: frozen as it last stood (header, clock, place in the
/// stack, the cards peeking behind it, a preview opened to see all).
class _Gone {
  _Gone({required this.ask, required this.end, required this.from, required this.pos, required this.total, required this.behind, required this.clock, required this.expanded, this.queued = false});
  final Map<String, dynamic> ask;
  final Map<String, dynamic>? end;
  final Rect from;
  final int pos, total;
  final List<Map<String, dynamic>> behind;
  final (int, int, int) clock;
  final bool expanded;

  /// Another card comes in after it: its line lifts and fades out before
  /// that one slides in (never over it).
  final bool queued;
}

/// With more waiting, when in the goodbye (0..1 of its 1.8 s) the line
/// has lifted and faded out: the card folds to its line by 0.65 (till
/// then everything stays as it stood), the line rises toward the capsule
/// fading, and only then does the next card slide in, so the line never
/// floats over its header.
const _cleared = 0.82;

/// How an ask that was on screen ended, for its one-line goodbye.
/// It names the action as the card did: the command, or for an edit the
/// file (its preview is a diff).
(String title, String sub, IconData icon, Color color) endText(Map<String, dynamic>? end, Map<String, dynamic> ask) {
  final file = '${ask['file'] ?? ''}'.split(RegExp(r'[/\\]')).last;
  final preview = '${ask['preview'] ?? ''}'.split('\n').first;
  final what = switch ('${ask['kind']}') {
    'question' => '${(ask['questions'] as List?)?.firstOrNull?['question'] ?? 'question'}',
    'plan' => 'plan',
    _ when file.isNotEmpty && const {'Edit', 'MultiEdit', 'Write', 'NotebookEdit'}.contains(ask['tool']) => file,
    _ when preview.isNotEmpty && !preview.startsWith('@@ ') => preview,
    _ => '${ask['title'] ?? ''}',
  };
  final short = what.length > 44 ? '${what.substring(0, 43)}…' : what;
  // A question has no allow or deny (the PC reports its answer as
  // "Allowed"): it is named by its headers ("Music source"), as its step
  // chips were, else by its first question.
  if (ask['kind'] == 'question') {
    final heads = [for (final q in (ask['questions'] as List? ?? const [])) '${q['header'] ?? ''}'.trim()]..removeWhere((h) => h.isEmpty);
    final name = heads.isEmpty ? short : heads.join(' · ');
    final result = '${end?['result'] ?? ''}';
    return switch ('${end?['how'] ?? 'terminal'}') {
      'answered' => ('Answered on another phone', name, Icons.check_rounded, A.green),
      // Some answered here ("1 of 3 answered"): those count, Claude asks
      // the rest again in the terminal.
      'timeout' when result.isNotEmpty && result != 'Answered' => ('Back in the terminal — the rest is asked there', '$result · $name', Icons.undo_rounded, A.amber),
      'timeout' || 'handoff' => ('Back in the terminal — nothing was decided', name, Icons.undo_rounded, A.amber),
      'gone' => ('${agentName(ask)} stopped asking', name, Icons.close_rounded, A.ink2),
      // "Both" (the MCP tool): the terminal's form was answered first, or
      // declined there.
      'terminal' when result == 'Declined' => ('Declined in the terminal', name, Icons.close_rounded, A.ink2),
      'terminal' => ('Answered in the terminal', name, Icons.check_rounded, A.green),
      _ => ('Answered on the PC', name, Icons.check_rounded, A.green),
    };
  }
  final result = '${end?['result'] ?? ''}';
  String sub(String r) => r.isEmpty ? short : '$r · $short';
  return switch ('${end?['how'] ?? 'terminal'}') {
    'answered' => ('Answered on another phone', sub(result), Icons.check_rounded, A.green),
    'timeout' || 'handoff' => ('Back in the terminal — nothing was decided', short, Icons.undo_rounded, A.amber),
    'gone' => ('${agentName(ask)} stopped asking', short, Icons.close_rounded, A.ink2),
    _ => ('Answered on the PC', sub(result), Icons.check_rounded, A.green),
  };
}

/// Puts the AI widget in "needs you" mode while asks wait: an amber ring
/// that pulses once, and a tap opens the card out of it.
class AskAttention extends StatefulWidget {
  const AskAttention({super.key, required this.state, required this.child, this.anchor = true});
  final DeckState state;
  final Widget child;

  /// Cards may grow out of this one (not in a glance's copy).
  final bool anchor;

  @override
  State<AskAttention> createState() => _AskAttentionState();
}

class _AskAttentionState extends State<AskAttention> with SingleTickerProviderStateMixin {
  late final _pulse = AnimationController(vsync: this, duration: const Duration(milliseconds: 1200), value: 1);
  int _seq = -1;

  @override
  void initState() {
    super.initState();
    if (widget.anchor) _anchors.add(this);
  }

  @override
  void dispose() {
    _anchors.remove(this);
    _pulse.dispose();
    super.dispose();
  }

  /// Where it is, if fully on screen and live.
  Rect? rect(Size screen) {
    if (!mounted || !TickerMode.valuesOf(context).enabled) return null;
    final box = context.findRenderObject();
    if (box is! RenderBox || !box.attached || !box.hasSize) return null;
    final r = box.localToGlobal(Offset.zero) & box.size;
    return (Offset.zero & screen).inflate(1).contains(r.topLeft) && (Offset.zero & screen).inflate(1).contains(r.bottomRight) ? r : null;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, child) {
      final s = widget.state;
      final waiting = s.agentAsks.isNotEmpty && !s.editing;
      if (waiting && s.askSeq != _seq) {
        _seq = s.askSeq;
        _pulse.forward(from: 0);
      }
      if (!waiting) return child!;
      return GestureDetector(
        key: const ValueKey('ask-widget'),
        behavior: HitTestBehavior.opaque,
        onTap: () {
          final box = context.findRenderObject() as RenderBox?;
          if (box == null || !box.hasSize) return;
          Fb.click();
          _openFrom.value = box.localToGlobal(Offset.zero) & box.size;
        },
        child: AnimatedBuilder(
          animation: _pulse,
          builder: (context, c) {
            // 0 → 3 dp at 40 %, settling at 1.5 dp.
            final t = _pulse.value;
            final w = t < 0.4 ? 3 * t / 0.4 : lerpDouble(3, 1.5, (t - 0.4) / 0.6)!;
            return LayoutBuilder(
              builder: (context, box) => Container(
                foregroundDecoration: ShapeDecoration(
                  shape: RoundedSuperellipseBorder(
                    borderRadius: BorderRadius.circular(W.radius(box.biggest)),
                    side: BorderSide(color: A.amber.withValues(alpha: t < 0.4 ? 0.65 : 0.55), width: w),
                  ),
                ),
                child: c,
              ),
            );
          },
          child: child,
        ),
      );
    },
    child: widget.child,
  );
}

/// The AI widget's "needs you" line: how many, which projects, a pulsing dot.
class AskStrip extends StatelessWidget {
  const AskStrip({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final asks = state.agentAsks;
    if (asks.isEmpty) return const SizedBox.shrink();
    // "sol/mira": the profile too, so asks from two profiles read apart.
    final projects = {
      for (final a in asks) [if ('${a['profile'] ?? ''}'.isNotEmpty) a['profile'], if ('${a['project'] ?? ''}'.isNotEmpty) a['project']].join('/'),
    }..remove('');
    return Padding(
      key: const ValueKey('ask-strip'),
      padding: const EdgeInsets.only(bottom: 10),
      child: Row(
        children: [
          Text('${asks.length}', style: W.display(30, color: A.amber)),
          const SizedBox(width: 10),
          const _Pulse(),
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              ['need${asks.length == 1 ? 's' : ''} you', if (projects.isNotEmpty) projects.join(', ')].join(' · '),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: W.body(13, color: A.ink2),
            ),
          ),
          Text('Answer', style: W.body(13.5, color: A.amber, weight: FontWeight.w700)),
        ],
      ),
    );
  }
}

/// The small amber dot that breathes while something waits.
class _Pulse extends StatefulWidget {
  const _Pulse();

  @override
  State<_Pulse> createState() => _PulseState();
}

class _PulseState extends State<_Pulse> with SingleTickerProviderStateMixin {
  late final _c = AnimationController(vsync: this, duration: const Duration(milliseconds: 1600));

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // "Remove animations": a plain dot (its ring fully faded).
    if (MediaQuery.disableAnimationsOf(context)) {
      _c.value = 1;
    } else if (!_c.isAnimating) {
      _c.repeat();
    }
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _c,
    builder: (context, _) {
      final t = _c.value < 0.7 ? _c.value / 0.7 : 1.0;
      return Container(
        width: 8,
        height: 8,
        decoration: BoxDecoration(
          color: A.amber,
          shape: BoxShape.circle,
          boxShadow: [BoxShadow(color: A.amber.withValues(alpha: 0.55 * (1 - t)), spreadRadius: 8 * t)],
        ),
      );
    },
  );
}

/// The pop-up layer over everything.
class AgentAskLayer extends StatefulWidget {
  const AgentAskLayer({super.key});

  @override
  State<AgentAskLayer> createState() => _AgentAskLayerState();
}

class _AgentAskLayerState extends State<AgentAskLayer> with TickerProviderStateMixin {
  DeckState? _s;
  _Phase _phase = _Phase.none;

  /// The front card's ask, and the last copy of it (for its goodbye).
  String? _front;
  Map<String, dynamic>? _snap;

  /// What the card grows out of / folds back into.
  Rect? _origin;
  double _originRadius = 20;
  bool _fromCapsule = false;

  /// Over the screensaver: the card rises in place instead.
  bool _rise = false;

  /// The stack's order as it last stood (ids, every ask; see askStack).
  List<String> _order = [];

  /// Each card's own key: its state (step, typed text) goes with it into
  /// the chip, back, and into its goodbye.
  final _keys = <String, GlobalKey>{};
  GlobalKey _keyOf(String id) => _keys.putIfAbsent(id, GlobalKey.new);

  /// The front card as last drawn: its place, the cards behind it, and
  /// when each ask got here (the deck forgets that once it goes).
  int _shownPos = 0, _shownTotal = 1;
  List<Map<String, dynamic>> _shownBehind = const [];
  final _gotAt = <String, int>{};

  /// The front ask that ended elsewhere, while it folds (over the next
  /// card if one slides in).
  _Gone? _gone;

  /// "In the AI widget" mode: opened from the widget.
  bool _opened = false;
  bool _closing = false;
  int _chimed = -1;
  Size _screen = Size.zero;

  late final _cap = AnimationController.unbounded(vsync: this);
  late final _frame = AnimationController.unbounded(vsync: this);
  late final _content = AnimationController(vsync: this, duration: const Duration(milliseconds: 320));
  late final _dim = AnimationController(vsync: this, duration: const Duration(milliseconds: 500));
  late final _slide = AnimationController.unbounded(vsync: this, value: 1);
  late final _leave = AnimationController(vsync: this);
  late final _goneT = AnimationController(vsync: this, duration: const Duration(milliseconds: 1800));
  late final _chipFade = AnimationController(vsync: this, duration: const Duration(milliseconds: 250), value: 1);
  late final _dragBack = AnimationController(vsync: this, duration: const Duration(milliseconds: 220));

  /// 0..1: the card widening to the screen for a preview shown whole (on
  /// the same short spring as the preview's height).
  late final _grow = AnimationController(vsync: this, duration: AskSpring.duration);
  double _drag = 0, _dragFrom = 0;
  int _slideDir = 1;
  Timer? _hold, _chipTimer, _slideDelay;

  /// Where the card was when it started to leave.
  Rect _leaveFrom = Rect.zero;
  bool _expanded = false;

  final _cardBox = GlobalKey();
  final _typing = ValueNotifier(false);

  @override
  void initState() {
    super.initState();
    askHost.addListener(_host);
    _openFrom.addListener(_fromWidget);
    _typing.addListener(_rebuild);
    _dim.addListener(() => askRecede.value = _dim.value);
    _frame.addListener(() {
      // Content fades up once the frame is 70 % open (never stretched).
      if (_phase == _Phase.card && !_closing && !_rise && _frame.value >= 0.7 && _content.status == AnimationStatus.dismissed) {
        _content.forward();
      }
    });
    _dragBack.addListener(() => setState(() => _drag = _dragFrom * (1 - Curves.easeOut.transform(_dragBack.value))));
    // (Not from initState: it may set state.)
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _host();
    });
  }

  @override
  void dispose() {
    askHost.removeListener(_host);
    _openFrom.removeListener(_fromWidget);
    _s?.removeListener(_changed);
    _hold?.cancel();
    _chipTimer?.cancel();
    _slideDelay?.cancel();
    for (final c in [_cap, _frame, _content, _dim, _slide, _leave, _goneT, _chipFade, _dragBack, _grow]) {
      c.dispose();
    }
    _typing.dispose();
    askRecede.value = 0;
    super.dispose();
  }

  void _rebuild() {
    if (mounted) setState(() {});
  }

  void _host() {
    _s?.removeListener(_changed);
    _s = askHost.value;
    _s?.addListener(_changed);
    _changed();
  }

  void _changed() {
    if (!mounted) return;
    // Never mid-build: the deck may notify while widgets build.
    if (SchedulerBinding.instance.schedulerPhase == SchedulerPhase.persistentCallbacks) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _sync());
    } else {
      _sync();
    }
  }

  void _setPhase(_Phase p) {
    _phase = p;
    askShowing.value = p == _Phase.capsule || p == _Phase.beat || p == _Phase.card || p == _Phase.leaving;
    if (p == _Phase.none) {
      _opened = false;
      _front = null;
      _expanded = false;
      _grow.value = 0;
      _gone = null;
      _keys.removeWhere((id, _) => !_has(id));
    }
  }

  /// The asks the layer may show now, in stack order (the order itself
  /// moves on only in _sync, so this reads the same all frame).
  List<Map<String, dynamic>> get _visible {
    final s = _s;
    if (s == null || !(s.asksPopUp || _opened)) return const [];
    final byId = {for (final a in s.agentAsks) a['id'] as String: a};
    return [
      for (final id in askStack(_order, s.agentAsks, front: _front))
        if (!s.asksHidden.contains(id)) byId[id]!,
    ];
  }

  /// The card after [id] in the stack as it stood ([before]): the one that
  /// peeked behind it, else the one before it (dir -1).
  (String, int)? _after(List<String> before, String id, List<Map<String, dynamic>> vis) {
    final ids = {for (final a in vis) a['id'] as String};
    final i = before.indexOf(id);
    if (i >= 0) {
      for (final x in before.skip(i + 1)) {
        if (ids.contains(x)) return (x, 1);
      }
      for (final x in before.take(i).toList().reversed) {
        if (ids.contains(x)) return (x, -1);
      }
    }
    return vis.isEmpty ? null : (vis.first['id'] as String, 1);
  }

  bool _has(String? id) => id != null && (_s?.agentAsks.any((a) => a['id'] == id) ?? false);

  void _sync() {
    if (!mounted) return;
    _screen = MediaQuery.sizeOf(context);
    final before = _order;
    final vis = _visible;
    if (_s != null) _order = askStack(before, _s!.agentAsks, front: _front);
    for (final a in vis) {
      final got = _s!.askGot[a['id']];
      if (got != null) _gotAt[a['id'] as String] = got;
    }
    _gotAt.removeWhere((id, _) => id != _front && !_has(id));
    switch (_phase) {
      case _Phase.none:
      case _Phase.waiting:
        if (vis.isNotEmpty) {
          _arrive(vis);
        } else if (_phase == _Phase.waiting && !(_s?.agentAsks.any((a) => _s!.asksHidden.contains(a['id'])) ?? false)) {
          _setPhase(_Phase.none);
        }
      case _Phase.capsule:
      case _Phase.beat:
        if (vis.isEmpty) {
          _hold?.cancel();
          _setPhase(_Phase.none);
        } else if (!vis.any((a) => a['id'] == _front)) {
          _front = vis.first['id'] as String;
        }
      case _Phase.card:
        if (_closing) break;
        final front = _front;
        if (!_has(front)) {
          _frontEnded(front!, vis, before);
        } else if (!vis.any((a) => a['id'] == front)) {
          _fold();
        } else {
          _snap = vis.firstWhere((a) => a['id'] == front);
        }
      case _Phase.leaving:
      case _Phase.chip:
        break;
    }
    setState(() {});
  }

  Rect get _capsuleRect => Rect.fromLTWH((_screen.width - 300) / 2, 10, 300, 40);
  Rect get _chipRect => Rect.fromLTWH((_screen.width - 250) / 2, _screen.height - 16 - 44, 250, 44);

  /// The card's place on screen as last laid out (a guess before that).
  Rect get _target {
    final box = _cardBox.currentContext?.findRenderObject();
    final me = context.findRenderObject();
    if (box is RenderBox && box.hasSize && box.attached && me is RenderBox && me.hasSize) {
      return box.localToGlobal(Offset.zero, ancestor: me) & box.size;
    }
    return Rect.fromCenter(center: _screen.center(Offset.zero), width: 600, height: 260);
  }

  void _chime() {
    final s = _s!;
    if (s.askSeq == _chimed) return;
    _chimed = s.askSeq;
    Fb.chime(sound: s.askSound);
  }

  void _arrive(List<Map<String, dynamic>> vis, {Rect? from}) {
    _front = vis.first['id'] as String;
    _snap = vis.first;
    _closing = false;
    _expanded = false;
    _grow.value = 0;
    _content.value = 0;
    _slide.value = 1;
    _drag = 0;
    if (saverState.value && from == null) {
      // Scene 10: the saver's dim lifts to the card's, the card rises.
      _chime();
      _rise = true;
      _setPhase(_Phase.card);
      _frame.value = 1;
      _dim.animateTo(1, duration: const Duration(milliseconds: 600), curve: W.ease);
      Future.delayed(const Duration(milliseconds: 300), () {
        if (mounted && _phase == _Phase.card && _rise) _content.animateWith(SpringSimulation(_openSpring, 0, 1, 0));
      });
      return;
    }
    _rise = false;
    if (from != null) return _open(from, 22, capsule: false);
    if (_anchorRect(_screen) != null) {
      // Scene 2: the widget lights up first (its amber ring pulses, its
      // count shows), then its own frame grows into the card.
      _chime();
      _setPhase(_Phase.beat);
      _hold?.cancel();
      _hold = Timer(const Duration(milliseconds: 900), () {
        if (!mounted || _phase != _Phase.beat) return;
        final r = _anchorRect(_screen);
        if (r != null) return setState(() => _open(r, 22, capsule: false));
        // The widget went meanwhile: the capsule brings it instead.
        _setPhase(_Phase.none);
        _sync();
      });
      return;
    }
    // Scene 1: the capsule drops, holds a beat, then opens.
    if (from == null) _chime();
    _setPhase(_Phase.capsule);
    _cap.value = 0;
    _cap.animateWith(SpringSimulation(_capSpring, 0, 1, 0));
    _hold?.cancel();
    _hold = Timer(const Duration(milliseconds: 950), () {
      if (mounted && _phase == _Phase.capsule) _open(_capsuleRect, 20, capsule: true);
    });
  }

  void _open(Rect from, double radius, {required bool capsule}) {
    _origin = from;
    _originRadius = radius;
    _fromCapsule = capsule;
    _closing = false;
    _content.value = 0;
    _setPhase(_Phase.card);
    _frame.value = 0;
    _frame.animateWith(SpringSimulation(_openSpring, 0, 1, 0)).whenComplete(() {
      // A spring stops within a hair of 1: land on it (the card then
      // draws itself instead of the frame).
      if (mounted && !_closing && _phase == _Phase.card) _frame.value = 1;
    });
    _dim.animateTo(1, curve: W.ease);
  }

  void _fromWidget() {
    final r = _openFrom.value;
    if (r == null) return;
    _openFrom.value = null;
    final s = _s;
    if (s == null) return;
    if (_phase == _Phase.beat) {
      // Tapped during the beat: open now.
      _hold?.cancel();
      _open(r, 22, capsule: false);
      return setState(() {});
    }
    if (_phase != _Phase.none && _phase != _Phase.waiting) return;
    s.asksHidden.clear();
    _opened = true;
    final vis = _visible;
    if (vis.isNotEmpty) _arrive(vis, from: r);
    setState(() {});
  }

  /// ✕ "Later": back into the widget (or the capsule); it keeps waiting.
  void _later() {
    final s = _s!;
    for (final a in _visible) {
      s.asksHidden.add(a['id'] as String);
    }
    _fold();
  }

  /// Folds the card back where it came from and goes.
  void _fold({bool vanish = false}) {
    _closing = true;
    final anchor = _anchorRect(_screen);
    _origin = vanish ? _capsuleRect : (anchor ?? _capsuleRect);
    _originRadius = anchor != null && !vanish ? 22 : 20;
    _fromCapsule = _origin == _capsuleRect;
    _rise = false;
    _content.animateTo(0, duration: const Duration(milliseconds: 120));
    _dim.animateTo(0, curve: W.ease);
    _frame.animateWith(SpringSimulation(_openSpring, _frame.value.clamp(0, 1), 0, 0)).whenComplete(() {
      if (!mounted) return;
      _closing = false;
      final s = _s;
      final hidden = s != null && s.agentAsks.any((a) => s.asksHidden.contains(a['id']));
      _setPhase(hidden && anchor == null && s.asksPopUp ? _Phase.waiting : _Phase.none);
      _sync();
    });
    setState(() {});
  }

  void _frontEnded(String id, List<Map<String, dynamic>> vis, List<String> before) {
    final s = _s!;
    final next = _after(before, id, vis);
    if (s.answeredHere.contains(id)) {
      // Answered here: the next one slides in, or the card goes.
      if (next != null) return _next(next.$1, next.$2);
      return _fold(vanish: true);
    }
    // Scene 9: answered elsewhere, timed out, or the agent stopped. The
    // card folds to its result as it stood; with more waiting, the next
    // slides in under it (the stack advances) instead of Home showing.
    final a = _snap!;
    _gone = _Gone(
      ask: a,
      end: s.askEnds[id],
      from: _target,
      pos: _shownPos,
      total: _shownTotal,
      behind: _shownBehind,
      clock: askClock(s, a, got: _gotAt[id], now: askNow()),
      expanded: _expanded,
      queued: next != null,
    );
    Fb.tick();
    if (next == null) {
      _setPhase(_Phase.leaving);
      _goneT
        ..removeListener(_leaveDim)
        ..addListener(_leaveDim);
    } else {
      // Once the old card has folded to its line: till then its badge
      // count and pager stay as they stood (see _layers).
      _next(next.$1, next.$2, delay: _goneT.duration! * _cleared, quiet: true);
    }
    final gone = _gone;
    _goneT.forward(from: 0).whenComplete(() {
      if (!mounted || _gone != gone) return;
      _gone = null;
      if (_phase == _Phase.leaving) {
        _setPhase(_Phase.none);
        _sync();
      } else {
        setState(() {});
      }
    });
  }

  void _leaveDim() {
    // Home comes back as the card shrinks away.
    if (_phase == _Phase.leaving) {
      _dim.value = 1 - Curves.easeInOut.transform(((_goneT.value - 0.35) / 0.5).clamp(0, 1));
    } else {
      _goneT.removeListener(_leaveDim);
    }
  }

  void _next(String id, int dir, {Duration delay = Duration.zero, bool quiet = false}) {
    _front = id;
    _snap = _visible.where((a) => a['id'] == id).firstOrNull ?? _snap;
    _slideDir = dir;
    _drag = 0;
    _expanded = false;
    _grow.value = 0;
    _content.value = 1;
    _slide.value = 0;
    _slideDelay?.cancel();
    void go() {
      if (!mounted || _front != id) return;
      _slide.animateWith(SpringSimulation(_nextSpring, 0, 1, 0)).whenComplete(() {
        if (mounted && _front == id) _slide.value = 1;
      });
    }

    delay == Duration.zero ? go() : _slideDelay = Timer(delay, go);
    if (!quiet) Fb.tick();
    setState(() {});
  }

  /// "Open on PC": the terminal comes to the front, the card waits in a
  /// chip for 2 s (tap it to come back), then the terminal has it.
  void _toPc() {
    final s = _s!;
    final id = _front!;
    s.focusAsk(id);
    _leaveFrom = _target;
    _setPhase(_Phase.chip);
    _chipFade.value = 1;
    _dim.animateTo(0, curve: W.ease);
    _leave.duration = const Duration(milliseconds: 1400);
    _leave.forward(from: 0);
    _chipTimer?.cancel();
    _chipTimer = Timer(const Duration(milliseconds: 1400 + 2000), () async {
      if (!mounted || _phase != _Phase.chip) return;
      await _chipFade.animateTo(0);
      if (!mounted || _phase != _Phase.chip) return;
      _setPhase(_Phase.none);
      s.answerAsk(id, 'OpenOnPc');
      _sync();
    });
    setState(() {});
  }

  void _chipBack() {
    _chipTimer?.cancel();
    // The ask went while it waited (timed out, answered elsewhere, agent
    // stopped): nothing to come back to, so leave the chip, not strand it.
    if (!_has(_front)) {
      _setPhase(_Phase.none);
      _sync();
      return;
    }
    Fb.click();
    _open(_chipRect, 22, capsule: false);
    setState(() {});
  }

  void _dragEnd(DragEndDetails d, List<Map<String, dynamic>> vis) {
    final i = vis.indexWhere((a) => a['id'] == _front);
    final v = d.primaryVelocity ?? 0;
    if ((_drag < -80 || v < -500) && i < vis.length - 1) return _next(vis[i + 1]['id'] as String, 1);
    if ((_drag > 80 || v > 500) && i > 0) return _next(vis[i - 1]['id'] as String, -1);
    _dragFrom = _drag;
    _dragBack.forward(from: 0);
  }

  // ------------------------------------------------------------- drawing

  static Rect _lerp(Rect a, Rect b, double t) => Rect.fromLTRB(
    lerpDouble(a.left, b.left, t)!,
    lerpDouble(a.top, b.top, t)!,
    lerpDouble(a.right, b.right, t)!,
    lerpDouble(a.bottom, b.bottom, t)!,
  );

  static double _seg(double t, double a, double b) => Curves.easeInOut.transform(((t - a) / (b - a)).clamp(0, 1));

  @override
  Widget build(BuildContext context) {
    final s = _s;
    if (s == null || _phase == _Phase.none) return const SizedBox.shrink();
    return Overlay.wrap(
      child: Material(
        type: MaterialType.transparency,
        child: LayoutBuilder(
          builder: (context, c) {
            _screen = c.biggest;
            return AnimatedBuilder(
              animation: Listenable.merge([_cap, _frame, _content, _dim, _slide, _leave, _goneT, _chipFade, _grow]),
              builder: (context, _) => Stack(children: _layers(context, s)),
            );
          },
        ),
      ),
    );
  }

  List<Widget> _layers(BuildContext context, DeckState s) {
    final mq = MediaQuery.of(context);
    final vis = _visible;
    final d = _dim.value;
    // A front card that ended folds as it stood: until the next one slides
    // in, the badge and pager still count it.
    final g = _gone;
    final held = g != null && (_slideDelay?.isActive ?? false);
    final n = held ? g.total : vis.length;
    bool on(int j) => held ? j == g.pos : vis[j]['id'] == _front;
    return [
      // Home dims to ~38 % under the scrim (the app scales it back).
      if (d > 0) Positioned.fill(key: const ValueKey('l-dim'), child: IgnorePointer(child: ColoredBox(color: Colors.black.withValues(alpha: 0.715 * d.clamp(0, 1))))),
      if (_phase == _Phase.card && !_closing) Positioned.fill(key: const ValueKey('l-barrier'), child: GestureDetector(behavior: HitTestBehavior.opaque, onTap: () {})),
      if (_phase == _Phase.capsule) _capsule(s, drop: _cap.value),
      if (_phase == _Phase.waiting) _capsule(s, waiting: true),
      if (_phase == _Phase.card) ..._card(context, s, mq, vis),
      // The capsule's text fades while its frame opens (the same element).
      if (_phase == _Phase.card && _fromCapsule && !_closing && _frame.value < 0.3) _capsule(s, fade: 1 - _frame.value / 0.3, bare: true),
      if (_gone != null && (_phase == _Phase.card || _phase == _Phase.leaving)) ..._leaving(context, mq),
      if (_phase == _Phase.chip) ..._chip(),
      if (_phase == _Phase.card && !_closing && n > 1) ...[
        Positioned(
          key: const ValueKey('l-badge'),
          top: 10,
          right: 12 + mq.padding.right,
          child: Opacity(
            opacity: _content.value.clamp(0, 1),
            child: _Badge(n),
          ),
        ),
        if (!_docked(mq))
          Positioned(
            key: const ValueKey('l-pager'),
            bottom: 14,
            left: 0,
            right: 0,
            child: Opacity(
              opacity: _content.value.clamp(0, 1),
              child: Row(
                key: const ValueKey('ask-pager'),
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  for (var j = 0; j < n; j++)
                    AnimatedContainer(
                      duration: W.quick,
                      margin: const EdgeInsets.symmetric(horizontal: 3),
                      width: on(j) ? 18 : 6,
                      height: 6,
                      decoration: BoxDecoration(color: on(j) ? Colors.white : Colors.white30, borderRadius: BorderRadius.circular(3)),
                    ),
                ],
              ),
            ),
          ),
      ],
    ];
  }

  bool _docked(MediaQueryData mq) => _typing.value && mq.viewInsets.bottom > 0 && _screen.width > _screen.height;

  /// The black island at the top: arriving (scene 1) or holding asks put
  /// away with "Later".
  Widget _capsule(DeckState s, {double drop = 1, bool waiting = false, double fade = 1, bool bare = false}) {
    final a = waiting
        ? s.agentAsks.firstOrNull ?? _snap
        : (_visible.where((x) => x['id'] == _front).firstOrNull ?? _snap);
    if (a == null) return const SizedBox.shrink();
    final n = s.agentAsks.length;
    final r = _capsuleRect;
    return Positioned(
      key: const ValueKey('l-capsule'),
      left: r.left,
      top: r.top,
      width: r.width,
      height: r.height,
      child: Transform.translate(
        offset: Offset(0, -60 * (1 - drop)),
        child: Transform.scale(
          scale: 0.6 + 0.4 * drop,
          child: Opacity(
            opacity: (drop * fade).clamp(0, 1),
            child: GestureDetector(
              key: ValueKey(waiting ? 'ask-waiting' : 'ask-capsule'),
              onTap: waiting
                  ? () {
                      Fb.click();
                      s.asksHidden.clear();
                      final vis = _visible;
                      if (vis.isNotEmpty) _arrive(vis, from: _capsuleRect);
                      setState(() {});
                    }
                  : null,
              child: _CapsuleBody(
                agent: '${a['agent'] ?? 'claude'}',
                title: waiting ? '${agentName(a)} · $n waiting' : '${agentName(a)} needs you',
                trailing: waiting ? null : '${a['project'] ?? ''}',
                pulse: waiting,
                bare: bare,
              ),
            ),
          ),
        ),
      ),
    );
  }

  double _width(Map<String, dynamic> a, MediaQueryData mq, {required bool docked}) {
    final room = _screen.width - mq.padding.left - mq.padding.right - 20;
    final kind = a['kind'];
    final qs = a['questions'] as List? ?? const [];
    // Several questions, or more than two options: the wider card keeps
    // two columns of options readable and the card short enough for a
    // phone on its side.
    final w = docked
        ? A.wide
        : kind == 'plan'
        ? A.plan
        : kind == 'question' && (qs.length > 1 || qs.any((q) => ((q as Map)['options'] as List? ?? const []).length > 2))
        ? A.wide
        : A.width;
    return lerpDouble(w.clamp(0, room).toDouble(), room, _grow.value)!;
  }

  List<Widget> _card(BuildContext context, DeckState s, MediaQueryData mq, List<Map<String, dynamic>> vis) {
    final a = vis.where((x) => x['id'] == _front).firstOrNull ?? _snap;
    if (a == null) return const [];
    final docked = _docked(mq);
    final kb = mq.viewInsets.bottom;
    final i = vis.indexWhere((x) => x['id'] == _front);
    final t = _frame.value;
    final framed = !_rise && (t < 1 || _frame.isAnimating || _closing);
    final target = _target;
    final frame = _origin == null ? target : _lerp(_origin!, target, t);
    final c = _content.value.clamp(0.0, 1.0);
    final pad = docked
        ? EdgeInsets.fromLTRB(mq.padding.left + 10, 8, mq.padding.right + 10, kb + 8)
        : EdgeInsets.fromLTRB(mq.padding.left + 10, mq.padding.top + 8, mq.padding.right + 10, (kb > 0 ? kb : mq.padding.bottom) + 8);
    final width = _width(a, mq, docked: docked);
    final maxH = (_screen.height - pad.vertical).clamp(0.0, double.infinity);
    // Behind the front card, up to two peek out with their headers.
    final behind = [
      for (final x in vis.skip(i < 0 ? 0 : i + 1).take(2)) x,
    ];
    _shownPos = i < 0 ? 0 : i;
    _shownTotal = vis.length;
    _shownBehind = docked || framed ? const [] : behind;
    final got = s.askGot[a['id']];
    if (got != null) _gotAt[a['id'] as String] = got;
    final slide = _slide.value;
    final card = AgentAskCard(
      key: _keyOf(a['id'] as String),
      state: s,
      ask: a,
      pos: i < 0 ? 0 : i,
      total: vis.length,
      framed: framed,
      docked: docked,
      typing: _typing,
      expanded: _expanded,
      onExpand: (v) {
        _expanded = v;
        _grow.animateTo(v ? 1 : 0, curve: const AskSpring());
        setState(() {});
      },
      onLater: _later,
      onOpenOnPc: _toPc,
    );
    final rel = frame.shift(-target.topLeft);
    final front = KeyedSubtree(
      key: _cardBox,
      child: ClipPath(
        clipper: framed ? _FrameClip(rel, lerpDouble(_originRadius, A.radius, t.clamp(0, 1))!) : null,
        clipBehavior: framed ? Clip.antiAlias : Clip.none,
        child: Opacity(
          opacity: _rise ? c : (framed ? c : 1),
          child: Transform.translate(offset: Offset(0, framed ? 8 * (1 - c) : 0), child: card),
        ),
      ),
    );
    // Rising over the saver: from a little low and small (scene 10).
    final rise = _rise ? (1 - _content.value) : 0.0;
    return [
      if (framed)
        Positioned.fromRect(
          key: const ValueKey('l-frame'),
          rect: frame,
          child: Opacity(
            opacity: _closing && _fromCapsule ? (t * 3).clamp(0, 1) : 1,
            child: Container(
              decoration: BoxDecoration(
                color: Color.lerp(_fromCapsule ? Colors.black : A.card, A.card, (t * 2).clamp(0, 1)),
                borderRadius: BorderRadius.circular(lerpDouble(_originRadius, A.radius, t.clamp(0, 1))!),
                border: Border.all(color: A.edge),
                boxShadow: const [BoxShadow(color: Color(0x8C000000), blurRadius: 60, offset: Offset(0, 24))],
              ),
            ),
          ),
        ),
      Positioned.fill(
        key: const ValueKey('l-card'),
        child: AnimatedPadding(
          duration: const Duration(milliseconds: 350),
          curve: W.ease,
          padding: pad,
          child: AnimatedAlign(
            duration: const Duration(milliseconds: 350),
            curve: W.ease,
            alignment: docked ? Alignment.topCenter : Alignment.center,
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: width, minWidth: width, maxHeight: docked ? maxH.clamp(0, 170) : maxH),
              child: Stack(
                clipBehavior: Clip.none,
                fit: StackFit.passthrough,
                children: [
                  // The stack behind steps forward with the card that
                  // slides in.
                  if (!docked && !framed) ..._peeks(behind, c * slide.clamp(0, 1)),
                  // A card still sliding in (or waiting to, under a fold)
                  // is not seen yet: a tap meant for the card that just
                  // went must not answer it.
                  IgnorePointer(
                    // Keyed here: the peeks before it come and go.
                    key: const ValueKey('l-front'),
                    ignoring: slide < 0.9 || (_slideDelay?.isActive ?? false),
                    child: GestureDetector(
                      onHorizontalDragUpdate: vis.length > 1 && !docked ? (dd) => setState(() => _drag += dd.delta.dx) : null,
                      onHorizontalDragEnd: vis.length > 1 && !docked ? (dd) => _dragEnd(dd, vis) : null,
                      child: Transform.translate(
                        offset: Offset(_drag + 140 * (1 - slide) * _slideDir, 0) + Offset(0, rise * 0.2 * target.height),
                        child: Transform.scale(
                          scale: _rise ? 0.94 + 0.06 * (1 - rise) : 0.96 + 0.04 * slide.clamp(0, 1),
                          child: Opacity(opacity: slide.clamp(0, 1), child: front),
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    ];
  }

  /// Up to two cards peeking behind the front one, only their headers.
  static List<Widget> _peeks(List<Map<String, dynamic>> behind, double o) => [
    if (o > 0)
      for (final (k, b) in behind.indexed.toList().reversed)
        Positioned.fill(
          child: IgnorePointer(
            child: Transform.translate(
              offset: Offset(0, k == 0 ? -40 : -74),
              child: Transform.scale(
                scale: k == 0 ? 0.94 : 0.88,
                child: Opacity(opacity: (k == 0 ? 0.75 : 0.45) * o, child: _Peek(ask: b, dark: k == 0 ? 0.3 : 0.4)),
              ),
            ),
          ),
        ),
  ];

  /// The result line's width: all of its words, within the safe area.
  double _lineWidth(BuildContext context, MediaQueryData mq, String title, String sub) {
    // Measured as drawn: the text inherits the ambient style (letter spacing…).
    final base = DefaultTextStyle.of(context).style;
    double w(String t, TextStyle style) {
      final p = TextPainter(text: TextSpan(text: t, style: base.merge(style)), textDirection: TextDirection.ltr, textScaler: mq.textScaler, maxLines: 1)..layout();
      final v = p.width;
      p.dispose();
      return v;
    }

    final text = [w(title, _Result.titleStyle), w(sub, _Result.subStyle)].reduce((a, b) => a > b ? a : b);
    final room = _screen.width - mq.padding.left - mq.padding.right - 20;
    return (_Result.chrome + text.ceilToDouble() + 2).clamp(260.0, room < 260 ? 260.0 : room);
  }

  /// Scene 9, left: the card shrinks to its result, lifts into the capsule
  /// and leaves (1.8 s). Everything on it stays as it last stood.
  List<Widget> _leaving(BuildContext context, MediaQueryData mq) {
    final g = _gone;
    if (g == null) return const [];
    final a = g.ask;
    final t = _goneT.value;
    final from = g.from;
    final (title, sub, icon, color) = endText(g.end, a);
    final lw = _lineWidth(context, mq, title, sub);
    final line = Rect.fromCenter(center: from.center, width: lw, height: 64);
    // The capsule it lifts into is as wide as its words.
    final cap = Rect.fromCenter(center: _capsuleRect.center, width: lw > _capsuleRect.width ? lw : _capsuleRect.width, height: _capsuleRect.height);
    final Rect r;
    final double radius;
    if (t < 0.35) {
      (r, radius) = (from, A.radius);
    } else if (t < 0.65) {
      final k = _seg(t, 0.35, 0.65);
      (r, radius) = (_lerp(from, line, k), lerpDouble(A.radius, 32, k)!);
    } else if (t < 0.85) {
      final k = _seg(t, 0.65, 0.85);
      (r, radius) = (_lerp(line, cap, k), lerpDouble(32, 20, k)!);
    } else {
      (r, radius) = (cap.translate(0, -70 * _seg(t, 0.85, 1)), 20);
    }
    final before = 1 - _seg(t, 0.30, 0.40);
    final after = t < 0.8 ? _seg(t, 0.38, 0.48) : 1 - _seg(t, 0.8, 1);
    return [
      if (before > 0) Positioned.fromRect(key: const ValueKey('l-gone-peeks'), rect: from, child: Stack(clipBehavior: Clip.none, children: _peeks(g.behind, before))),
      Positioned.fromRect(
        key: const ValueKey('l-leaving'),
        rect: r,
        child: IgnorePointer(
          child: Opacity(
            // With a card coming in, the line is gone before it moves.
            opacity: g.queued ? 1 - _seg(t, 0.68, _cleared) : (t < 0.85 ? 1 : 1 - _seg(t, 0.85, 1)),
            child: Container(
              clipBehavior: Clip.antiAlias,
              decoration: A.decoration.copyWith(borderRadius: BorderRadius.circular(radius)),
              child: Stack(
                children: [
                  if (before > 0)
                    Positioned(
                      left: 0,
                      top: 0,
                      width: from.width,
                      height: from.height,
                      child: Opacity(
                        opacity: before,
                        // Its ✕ stays drawn (the layer above takes no
                        // taps), and a preview opened to see all stays so.
                        child: AgentAskCard(
                          key: _keyOf(a['id'] as String),
                          state: _s!,
                          ask: a,
                          framed: true,
                          pos: g.pos,
                          total: g.total,
                          frozen: g.clock,
                          expanded: g.expanded,
                          onLater: () {},
                        ),
                      ),
                    ),
                  if (after > 0)
                    Positioned.fill(
                      child: Opacity(
                        opacity: after,
                        child: OverflowBox(
                          minWidth: lw,
                          maxWidth: lw,
                          child: _Result(key: const ValueKey('ask-result'), title: title, sub: sub, icon: icon, color: color),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
      // Alone on screen, it keeps the count it had until its card fades.
      if (_phase == _Phase.leaving && g.total > 1 && before > 0)
        Positioned(
          key: const ValueKey('l-gone-badge'),
          top: 10,
          right: 12 + mq.padding.right,
          child: Opacity(opacity: before, child: _Badge(g.total)),
        ),
    ];
  }

  /// Scene 9, right: the card shrinks into a chip at the bottom.
  List<Widget> _chip() {
    final a = _snap;
    if (a == null) return const [];
    final t = _leave.value;
    final from = _leaveFrom;
    final k = _seg(t, 0.2, 0.7);
    final r = _lerp(from, _chipRect, k);
    final before = 1 - _seg(t, 0.3, 0.4);
    final after = _seg(t, 0.5, 0.75);
    return [
      Positioned.fromRect(
        key: const ValueKey('l-chip'),
        rect: r,
        child: Opacity(
          opacity: _chipFade.value,
          child: GestureDetector(
            key: const ValueKey('ask-chip'),
            behavior: HitTestBehavior.opaque,
            onTap: _chipBack,
            child: Container(
              clipBehavior: Clip.antiAlias,
              decoration: A.decoration.copyWith(borderRadius: BorderRadius.circular(lerpDouble(A.radius, 22, k)!)),
              child: Stack(
                children: [
                  if (before > 0)
                    Positioned(
                      left: 0,
                      top: 0,
                      width: from.width,
                      height: from.height,
                      child: IgnorePointer(child: Opacity(opacity: before, child: AgentAskCard(key: _keyOf(a['id'] as String), state: _s!, ask: a, framed: true))),
                    ),
                  if (after > 0)
                    Positioned.fill(
                      child: Opacity(
                        opacity: after,
                        child: OverflowBox(
                          minWidth: 250,
                          maxWidth: 250,
                          child: Row(
                            mainAxisAlignment: MainAxisAlignment.center,
                            children: [
                              Container(
                                width: 24,
                                height: 24,
                                alignment: Alignment.center,
                                decoration: const BoxDecoration(color: Color(0x2E64A8FF), shape: BoxShape.circle),
                                child: const Icon(Icons.north_east_rounded, size: 14, color: A.blue),
                              ),
                              const SizedBox(width: 10),
                              Text('Opened on the PC', style: W.body(13.5, color: W.ink, weight: FontWeight.w600)),
                            ],
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    ];
  }
}

class _FrameClip extends CustomClipper<Path> {
  _FrameClip(this.rect, this.radius);
  final Rect rect;
  final double radius;

  @override
  Path getClip(Size size) => Path()..addRRect(RRect.fromRectAndRadius(rect, Radius.circular(radius)));

  @override
  bool shouldReclip(_FrameClip old) => old.rect != rect || old.radius != radius;
}

class _CapsuleBody extends StatelessWidget {
  const _CapsuleBody({required this.agent, required this.title, this.trailing, this.pulse = false, this.bare = false});
  final String agent, title;
  final String? trailing;
  final bool pulse, bare;

  @override
  Widget build(BuildContext context) => Container(
    height: 40,
    padding: const EdgeInsets.symmetric(horizontal: 6),
    decoration: bare
        ? null
        : BoxDecoration(
            color: Colors.black,
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: const Color(0x1FFFFFFF)),
            boxShadow: const [BoxShadow(color: Color(0x80000000), blurRadius: 30, offset: Offset(0, 10))],
          ),
    child: Row(
      children: [
        AgentGlyph(agent: agent, size: 28, round: true),
        const SizedBox(width: 10),
        if (pulse) ...[const _Pulse(), const SizedBox(width: 8)],
        Expanded(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(12.5))),
        if (trailing != null && trailing!.isNotEmpty) Padding(padding: const EdgeInsets.only(right: 10, left: 8), child: Text(trailing!, style: W.body(12, color: A.ink3))),
      ],
    ),
  );
}

/// A card waiting behind the front one: only its header shows.
class _Peek extends StatelessWidget {
  const _Peek({required this.ask, required this.dark});
  final Map<String, dynamic> ask;
  final double dark;

  @override
  Widget build(BuildContext context) => Container(
    foregroundDecoration: BoxDecoration(color: Colors.black.withValues(alpha: dark), borderRadius: BorderRadius.circular(A.radius)),
    decoration: A.decoration,
    padding: const EdgeInsets.fromLTRB(16, 12, 16, 6),
    alignment: Alignment.topLeft,
    child: Text(
      [agentName(ask), if ('${ask['project'] ?? ''}'.isNotEmpty) ask['project']].join(' · '),
      style: W.title(13),
    ),
  );
}

class _Badge extends StatelessWidget {
  const _Badge(this.n);
  final int n;

  @override
  Widget build(BuildContext context) => Container(
    key: const ValueKey('ask-badge'),
    padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
    decoration: BoxDecoration(color: A.amber, borderRadius: BorderRadius.circular(999)),
    child: Text('$n waiting', style: W.body(11, color: Colors.black, weight: FontWeight.w700)),
  );
}

class _Result extends StatelessWidget {
  const _Result({super.key, required this.title, required this.sub, required this.icon, required this.color});
  final String title, sub;
  final IconData icon;
  final Color color;

  static final titleStyle = W.body(15, color: W.ink, weight: FontWeight.w600);
  static final subStyle = W.body(12, color: A.ink3);

  /// Padding, icon and gap around the words.
  static const chrome = 18 + 30 + 10 + 18.0;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(horizontal: 18),
    child: Row(
      children: [
        Container(
          width: 30,
          height: 30,
          alignment: Alignment.center,
          decoration: BoxDecoration(color: color.withValues(alpha: 0.18), shape: BoxShape.circle),
          child: Icon(icon, size: 17, color: color),
        ),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: titleStyle),
              if (sub.isNotEmpty) Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: subStyle),
            ],
          ),
        ),
      ],
    ),
  );
}
