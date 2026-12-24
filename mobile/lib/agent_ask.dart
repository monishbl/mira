// An AI agent asks something (a tool permission, one to four questions, a
// text answer, a plan to approve) and the phone answers it: the card
// (docs/design/ai-questions.html, scenes 3–7). The layer that brings it on
// screen, stacks several and says how they ended is ask_layer.dart.
//
// The PC waits 20 s for a touch on the phone, then up to two minutes; after
// that, or with "Open on PC", the terminal asks as usual. Nothing is ever
// decided without a tap here.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';

/// The design's palette for the card (a touch warmer than the widgets').
abstract final class A {
  static const card = Color(0xFF1C1C1F);
  static const raised = Color(0xFF2A2A2E);
  static const control = Color(0xFF323236);
  static const well = Color(0xFF0F0F11);
  static const hair = Color(0x14FFFFFF);
  static const edge = Color(0x1AFFFFFF);
  static const ink2 = Color(0xB8FFFFFF);
  static const ink3 = Color(0x7AFFFFFF);
  static const amber = Color(0xFFFFB340);
  static const green = Color(0xFF32D74B);
  static const red = Color(0xFFFF6961);
  static const blue = Color(0xFF64A8FF);
  static const danger = Color(0xFFFF8A80);
  static const sel = Color(0xFF333338);

  // Shell colours of the command preview.
  static const word = Color(0xFFFF9F6B);
  static const str = Color(0xFFA5D6A7);
  static const path = Color(0xFF8AB4FF);

  static const radius = 30.0;
  static const width = 600.0, wide = 680.0, plan = 728.0;

  static TextStyle mono(double size, {Color color = const Color(0xFFE8E8EA), double height = 1.55}) =>
      TextStyle(fontFamily: W.mono, fontSize: size, height: height, color: color);

  static final decoration = BoxDecoration(
    color: card,
    borderRadius: BorderRadius.circular(radius),
    border: Border.all(color: edge),
    boxShadow: const [BoxShadow(color: Color(0x8C000000), blurRadius: 60, offset: Offset(0, 24))],
  );
}

/// A short spring as a curve (stiffness 520, damping ratio 0.86: settled
/// in about 0.3 s), so a size change (a preview opened to see all, or
/// shrunk) moves like the card's other springs instead of snapping.
class AskSpring extends Curve {
  const AskSpring();
  static const duration = Duration(milliseconds: 300);
  static final _sim = SpringSimulation(SpringDescription.withDampingRatio(mass: 1, stiffness: 520, ratio: 0.86), 0, 1, 0);

  @override
  double transformInternal(double t) => _sim.x(t * duration.inMilliseconds / 1000);
}

/// [body] after [head] in one line of [maxWidth]: whole if it fits, else
/// with its middle cut ("Allow access to /home/…/mira/src"). A scope's
/// start and end say which it is (the tool, the last folders); the head
/// ("Always allow") always shows.
String fitMiddle(String head, String body, double maxWidth, TextStyle style, {TextScaler scaler = TextScaler.noScaling}) {
  final p = TextPainter(textDirection: TextDirection.ltr, textScaler: scaler, maxLines: 1);
  bool fits(String t) {
    p
      ..text = TextSpan(text: t, style: style)
      ..layout();
    return p.width <= maxWidth;
  }

  // More of the end than the start: a path's last folders, a rule's ":*".
  String cut(int keep) {
    final front = (keep * 0.4).floor();
    return '$head${body.substring(0, front)}…${body.substring(body.length - (keep - front))}';
  }

  try {
    if (body.isEmpty || fits('$head$body')) return '$head$body';
    if (!fits(cut(0))) return cut(0);
    var (lo, hi) = (0, body.length - 1);
    while (lo < hi) {
      final mid = (lo + hi + 1) ~/ 2;
      fits(cut(mid)) ? lo = mid : hi = mid - 1;
    }
    return cut(lo);
  } finally {
    p.dispose();
  }
}

String agentName(Map a) => switch ('${a['agent'] ?? 'claude'}') {
  'codex' => 'Codex',
  'opencode' => 'OpenCode',
  'gemini' => 'Gemini',
  'copilot' => 'Copilot',
  'claude' => 'Claude Code',
  'claude-desktop' => 'Claude',
  'cursor' => 'Cursor',
  'vscode' => 'VS Code',
  'windsurf' => 'Windsurf',
  'lmstudio' => 'LM Studio',
  // An app Mira doesn't know by name ("my-app").
  final o => o.isEmpty ? 'Claude Code' : o[0].toUpperCase() + o.substring(1).replaceAll('-', ' '),
};

/// The card's first line: which agent, which Claude Code profile, which
/// project ("Claude Code · sol · mira"). The profile matters when several
/// are in use: the same project can ask from two of them.
String askWho(Map a) => [
  agentName(a),
  if ('${a['profile'] ?? ''}'.isNotEmpty) a['profile'],
  if ('${a['project'] ?? ''}'.isNotEmpty) a['project'],
].join(' · ');

String _mmss(int s) => '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';

/// The order cards stack in, kept from [order] (the ids as the stack last
/// stood) so a card never moves once placed: asks still waiting keep their
/// places, new ones join oldest first at the back, except that a plan or a
/// question goes right behind the card in front ([front], else the first)
/// and the plans and questions already there, so it never waits behind
/// more than one permission prompt.
List<String> askStack(List<String> order, List<Map<String, dynamic>> asks, {String? front}) {
  final byId = {for (final a in asks) a['id'] as String: a};
  final l = [for (final id in order) if (byId.containsKey(id)) id];
  final fresh = [for (final a in asks) if (!l.contains(a['id'])) a]
    ..sort((a, b) => (a['since'] as num? ?? 0).compareTo(b['since'] as num? ?? 0));
  for (final a in fresh) {
    final id = a['id'] as String;
    if (a['kind'] == 'permission' || l.isEmpty) {
      l.add(id);
      continue;
    }
    var j = l.indexOf(front ?? '').clamp(0, l.length - 1) + 1;
    while (j < l.length && byId[l[j]]!['kind'] != 'permission') {
      j++;
    }
    l.insert(j, id);
  }
  return l;
}

/// [asks] stacked from scratch (see [askStack]).
List<Map<String, dynamic>> askOrder(List<Map<String, dynamic>> asks) {
  final byId = {for (final a in asks) a['id'] as String: a};
  return [for (final id in askStack(const [], asks)) byId[id]!];
}

/// Seconds an ask has waited on this phone, and seconds left until the PC
/// hands it back to the terminal (from when it got here, so the two
/// clocks needn't agree). [got] and [now] stop it for an ask that ended.
/// It counts down the ask's current step only: first the 10 s glance, then,
/// once the card was touched, each question's (and the review's) own two
/// minutes (see [DeckState.askSteps]).
(int waited, int left, int total) askClock(DeckState s, Map a, {int? got, int? now}) {
  now ??= askNow();
  got ??= s.askGot[a['id']] ?? now;
  final waited = ((now - got) ~/ 1000).clamp(0, 1 << 30);
  final st = s.askSteps[a['id']];
  final total = (st == null
          ? (a['until'] as num? ?? 0) - (a['since'] as num? ?? 0)
          : (st['until'] as num? ?? 0) - (st['since'] as num? ?? 0))
      .toInt()
      .clamp(1, 1 << 30);
  final from = st == null ? got : s.stepGot[a['id']] ?? got;
  final gone = ((now - from) ~/ 1000).clamp(0, 1 << 30);
  return (waited, (total - gone).clamp(0, total), total);
}

/// The agent's mark: Claude Code's spark, Codex's prompt.
class AgentGlyph extends StatelessWidget {
  const AgentGlyph({super.key, required this.agent, this.size = 30, this.round = false});
  final String agent;
  final double size;
  final bool round;

  @override
  Widget build(BuildContext context) {
    final colors = switch (agent) {
      'codex' => const [Color(0xFF6AA9FF), Color(0xFF3C6FD1)],
      'opencode' => const [Color(0xFF9A9AA2), Color(0xFF55555C)],
      'gemini' => const [Color(0xFF8E9BFF), Color(0xFF4C5BD4)],
      'copilot' => const [Color(0xFFB08CFF), Color(0xFF6E47C9)],
      != 'claude' && != 'claude-desktop' => const [Color(0xFF6FC3B2), Color(0xFF2F7F70)],
      _ => const [Color(0xFFE48B5C), Color(0xFFC0653D)],
    };
    return Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(round ? size / 2 : size / 3),
        gradient: LinearGradient(begin: const Alignment(-0.35, -1), end: const Alignment(0.35, 1), colors: colors),
      ),
      child: CustomPaint(painter: _GlyphPainter(agent)),
    );
  }
}

class _GlyphPainter extends CustomPainter {
  _GlyphPainter(this.agent);
  final String agent;

  @override
  void paint(Canvas canvas, Size size) {
    // The design's 24-unit icons, drawn at 17/30 of the badge.
    final k = size.width * 17 / 30 / 24;
    canvas.translate((size.width - 24 * k) / 2, (size.height - 24 * k) / 2);
    canvas.scale(k);
    final p = Paint()
      ..color = Colors.white
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2.2
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    final path = Path();
    if (agent != 'claude' && agent != 'claude-desktop') {
      path
        ..moveTo(4, 17)
        ..lineTo(10, 11)
        ..lineTo(4, 5)
        ..moveTo(12, 19)
        ..lineTo(20, 19);
    } else {
      for (final (a, b) in const [((12.0, 3.0), (12.0, 21.0)), ((3.0, 12.0), (21.0, 12.0)), ((5.6, 5.6), (18.4, 18.4)), ((18.4, 5.6), (5.6, 18.4))]) {
        path
          ..moveTo(a.$1, a.$2)
          ..lineTo(b.$1, b.$2);
      }
    }
    canvas.drawPath(path, p);
  }

  @override
  bool shouldRepaint(_GlyphPainter old) => old.agent != agent;
}

/// Dictation with Android's on-device speech recognizer (Speech.kt).
/// Hidden where the phone has none: a network recognizer would send the
/// audio online, and the phone never goes online.
class Dictation {
  static const _ch = MethodChannel('mira/speech');
  static Future<bool>? _available;
  static void Function(String text, bool done)? _onWords;
  static VoidCallback? _onEnd;

  static Future<bool> get available => _available ??= _ch
      .invokeMethod<bool>('available')
      .then((v) => v ?? false)
      .catchError((_) => false);

  static Future<void> start({required void Function(String text, bool done) onWords, required VoidCallback onEnd}) async {
    _onWords = onWords;
    _onEnd = onEnd;
    _ch.setMethodCallHandler((call) async {
      switch (call.method) {
        case 'words':
          final m = Map<String, dynamic>.from(call.arguments as Map);
          _onWords?.call('${m['text']}', m['final'] == true);
        case 'end':
          _onEnd?.call();
          _onWords = null;
          _onEnd = null;
      }
    });
    await _ch.invokeMethod('start').catchError((_) => onEnd());
  }

  static void stop() => _ch.invokeMethod('stop').catchError((_) => null);
}

/// A text entry the card shows: what it's for, its field, what Send does.
class _Entry {
  _Entry({required this.purpose, required this.prompt, required this.hint, required this.onSend, this.lines = 1, this.sendLabel = 'Send'});
  final String purpose, prompt, hint, sendLabel;
  final int lines;
  final void Function(String text) onSend;
  final controller = TextEditingController();

  // Its own focus: two steps' fields share the tree while they cross-fade.
  final focus = FocusNode();
}

/// The answer card for one ask.
class AgentAskCard extends StatefulWidget {
  const AgentAskCard({
    super.key,
    required this.state,
    required this.ask,
    this.pos = 0,
    this.total = 1,
    this.onLater,
    this.onOpenOnPc,
    this.framed = false,
    this.docked = false,
    this.typing,
    this.onExpand,
    this.expanded = false,
    this.frozen,
  });
  final DeckState state;
  final Map<String, dynamic> ask;

  /// Its place in the stack ("1 of 3").
  final int pos, total;

  /// ✕: put it away (it keeps waiting).
  final VoidCallback? onLater;

  /// "Open on PC" (the layer shows where it went); null: hand it over now.
  final VoidCallback? onOpenOnPc;

  /// The layer draws the frame (while it morphs): no background here.
  final bool framed;

  /// Typing in landscape: one compact row above the keyboard.
  final bool docked;

  /// Set while one of its fields has the keyboard.
  final ValueNotifier<bool>? typing;

  /// Show a long preview on the whole screen (or back).
  final ValueChanged<bool>? onExpand;
  final bool expanded;

  /// An ask that ended: its clock as it last stood (it no longer counts).
  final (int waited, int left, int total)? frozen;

  @override
  State<AgentAskCard> createState() => _AgentAskCardState();
}

class _AgentAskCardState extends State<AgentAskCard> {
  Timer? _tick;
  // Every entry a field was shown for: disposed with the card, since an
  // outgoing step can still hold its field after the entry is dropped.
  final _shown = <_Entry>{};
  bool _mic = false, _listening = false;

  // Permission.
  _Entry? _deny;
  bool _scopesOpen = false;
  int _scope = 0;

  // Questions: the step shown (== count: the review), picks and own
  // answers per question, and which way the last step went.
  int _step = 0, _dir = 1;
  late final List<Set<String>> _picks;
  late final List<_Entry?> _other;
  Timer? _advance;

  // Plan.
  _Entry? _feedback;

  // Options show their whole descriptions.
  bool _details = false;

  Map<String, dynamic> get a => widget.ask;
  String get id => a['id'] as String;
  String get kind => a['kind'] as String? ?? 'permission';
  List<Map<String, dynamic>> get _qs => [for (final q in (a['questions'] as List? ?? const [])) Map<String, dynamic>.from(q)];
  (int, int, int) get _clock => widget.frozen ?? askClock(widget.state, a);
  List<Map<String, dynamic>> get _scopes => [for (final s in (a['scopes'] as List? ?? const [])) Map<String, dynamic>.from(s)];

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => mounted && shownAt(context) ? setState(() {}) : null);
    _picks = [for (final _ in _qs) <String>{}];
    _other = List.filled(_qs.length, null, growable: false);
    // A question with nothing to pick is a text answer.
    for (final (i, q) in _qs.indexed) {
      if ((q['options'] as List? ?? const []).isEmpty || q['text'] == true) _other[i] = _textEntry(i, q, text: true);
    }
    // Another phone may have got further already; follow its moves. Any
    // card may go to the terminal ("Both").
    if (kind == 'question') _takeSteps();
    _wasTerm = _inTerminal;
    widget.state.addListener(_stateChanged);
    Dictation.available.then((v) {
      if (mounted && v) setState(() => _mic = true);
    });
  }

  @override
  void dispose() {
    widget.state.removeListener(_stateChanged);
    _tick?.cancel();
    _advance?.cancel();
    if (_listening) Dictation.stop();
    widget.typing?.value = false;
    for (final e in {..._shown, ..._other, _deny, _feedback}.nonNulls) {
      e.controller.dispose();
      e.focus.dispose();
    }
    super.dispose();
  }

  void _unfocus() {
    for (final e in _shown) {
      e.focus.unfocus();
    }
  }

  void _focusChanged() {
    widget.typing?.value = _shown.any((e) => e.focus.hasFocus);
    if (mounted) setState(() {});
  }

  void _send(Object answer) {
    Fb.click();
    _unfocus();
    widget.state.answerAsk(id, answer);
  }

  void _openOnPc() {
    Fb.click();
    _unfocus();
    if (widget.onOpenOnPc != null) return widget.onOpenOnPc!();
    widget.state.focusAsk(id);
    widget.state.answerAsk(id, 'OpenOnPc');
  }

  /// The field being typed in now, if any.
  _Entry? get _entry => switch (kind) {
    'permission' => _deny,
    'plan' => _feedback,
    _ => _step < _qs.length ? _other[_step] : null,
  };

  // ---------------------------------------------------------------- layout

  /// Claude Code's own box has this ask now ("Both": the glance ran out
  /// untouched): the card only says so, and folds once it's answered there.
  bool get _inTerminal => widget.frozen == null && widget.state.askInTerminal.contains(id);
  bool _wasTerm = false;

  @override
  Widget build(BuildContext context) {
    final entry = _entry;
    final Widget body;
    if (_inTerminal) {
      body = _terminal();
    } else if (widget.docked && entry != null) {
      body = _compact(entry);
    } else {
      body = switch (kind) {
        'plan' => _plan(),
        'question' => _question(),
        _ => _permission(),
      };
    }
    // Any finger on the card (a pick, a scroll, the keyboard's field)
    // keeps the ask on the phone past its 10 s glance, except ✕: putting
    // it away must not hold the terminal up for two more minutes.
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (_) {
        if (!_laterDown && widget.frozen == null) widget.state.touchAsk(id);
        _laterDown = false;
      },
      child: Container(
        key: const ValueKey('ask-card'),
        clipBehavior: Clip.antiAlias,
        decoration: widget.framed ? BoxDecoration(borderRadius: BorderRadius.circular(A.radius)) : A.decoration,
        child: Material(type: MaterialType.transparency, child: body),
      ),
    );
  }

  // Set by ✕'s own pointer-down, which comes before the card's.
  bool _laterDown = false;

  Widget _head({String? who, String? sub, bool timer = true}) {
    final (waited, left, total) = _clock;
    final title = '${a['session_title'] ?? ''}';
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 6),
      child: Row(
        children: [
          AgentGlyph(agent: '${a['agent'] ?? 'claude'}'),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  who ?? askWho(a),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: W.title(14, weight: FontWeight.w600),
                ),
                Text(
                  sub ?? [if (title.isNotEmpty) '“$title”', 'waiting ${_mmss(waited)}'].join(' · '),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: W.body(12, color: A.ink3),
                ),
              ],
            ),
          ),
          if (widget.total > 1) ...[const SizedBox(width: 8), _Chip('${widget.pos + 1} of ${widget.total}', key: const ValueKey('ask-pos'))],
          if (timer) ...[const SizedBox(width: 8), _Ring(left: left, total: total)],
          if (widget.onLater != null) ...[
            const SizedBox(width: 8),
            Listener(
              onPointerDown: (_) => _laterDown = true,
              child: _Round(
                key: const ValueKey('ask-later'),
                size: 34,
                onTap: () {
                  Fb.tick();
                  _unfocus();
                  widget.onLater!();
                },
                child: const Icon(Icons.close_rounded, size: 16, color: A.ink2),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _actions(List<Widget> children) => Padding(
    padding: const EdgeInsets.fromLTRB(16, 12, 16, 14),
    child: Row(children: [for (final (i, w) in children.indexed) ...[if (i > 0 && w is! Spacer) const SizedBox(width: 8), w]]),
  );

  /// [compact]: only its icon, to leave the row's room to the scope.
  Widget _pcButton({bool compact = false}) => Semantics(
    label: compact ? 'Open on PC' : null,
    child: _Btn(
      key: const ValueKey('ask-pc'),
      label: compact ? '' : 'Open on PC',
      icon: Icons.desktop_windows_outlined,
      style: _B.ghost,
      onTap: _openOnPc,
    ),
  );

  /// The text field of [e], with the mic when the phone can dictate.
  Widget _field(_Entry e, {bool autofocus = false, bool mic = true}) {
    if (_shown.add(e)) e.focus.addListener(_focusChanged);
    final field = TextField(
      controller: e.controller,
      focusNode: e.focus,
      autofocus: autofocus,
      minLines: e.lines,
      maxLines: e.lines == 1 ? 1 : e.lines + 2,
      style: W.body(14, color: W.ink),
      cursorColor: Colors.white,
      textInputAction: e.lines == 1 ? TextInputAction.send : TextInputAction.newline,
      onChanged: (_) => setState(() {}),
      onSubmitted: (t) => t.trim().isEmpty ? null : e.onSend(t.trim()),
      decoration: InputDecoration(
        isDense: true,
        hintText: e.hint,
        hintStyle: W.body(14, color: A.ink3),
        filled: true,
        fillColor: A.well,
        contentPadding: EdgeInsets.symmetric(horizontal: 14, vertical: e.lines == 1 ? 13 : 10),
        enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(14), borderSide: const BorderSide(color: A.hair)),
        focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(14), borderSide: const BorderSide(color: Color(0x33FFFFFF))),
      ),
    );
    if (!mic || !_mic) return field;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [Expanded(child: field), const SizedBox(width: 8), _micButton(e)],
    );
  }

  Widget _micButton(_Entry e) => _Round(
    key: const ValueKey('ask-mic'),
    size: 44,
    color: _listening ? Colors.white : A.raised,
    onTap: () {
      Fb.tick();
      if (_listening) return Dictation.stop();
      final before = e.controller.text.trim();
      setState(() => _listening = true);
      Dictation.start(
        // Words stream in live after what was typed.
        onWords: (t, _) {
          if (!mounted) return;
          e.controller.text = [if (before.isNotEmpty) before, t].join(' ');
          setState(() {});
        },
        onEnd: () {
          if (mounted) setState(() => _listening = false);
        },
      );
    },
    child: Icon(Icons.mic_none_rounded, size: 19, color: _listening ? Colors.black : W.ink),
  );

  /// Scene 6: question + field + Send in one row, docked above the keyboard.
  Widget _compact(_Entry e) => Column(
    key: const ValueKey('ask-compact'),
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _head(
        who: e.prompt,
        sub: [askWho(a), e.purpose].join(' · '),
        timer: false,
      ),
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 0, 16, 14),
        child: Row(
          children: [
            Expanded(child: _field(e, mic: false)),
            const SizedBox(width: 8),
            _sendButton(e),
          ],
        ),
      ),
    ],
  );

  Widget _sendButton(_Entry e, {_B style = _B.primary}) {
    final text = e.controller.text.trim();
    return _Btn(
      key: const ValueKey('ask-send'),
      label: e.sendLabel,
      style: style,
      onTap: text.isEmpty ? null : () => e.onSend(text),
    );
  }

  Widget _scroll(Widget child) => Flexible(
    child: SingleChildScrollView(padding: const EdgeInsets.fromLTRB(18, 2, 18, 0), child: child),
  );

  // ------------------------------------------------------------- terminal

  /// The card once Claude Code's own box has the ask: what it asks, and
  /// that it's answered at the PC. No buttons and no clock: nothing here
  /// reaches it any more.
  Widget _terminal() {
    final heads = [for (final q in _qs) '${q['header'] ?? ''}'.trim()]..removeWhere((h) => h.isEmpty);
    final what = switch (kind) {
      'question' when _qs.length == 1 => '${_qs.first['question']}',
      'question' => heads.isEmpty ? '${a['title'] ?? ''}' : heads.join(' · '),
      'plan' => 'Plan ready for review',
      _ => '${a['title'] ?? ''}',
    };
    return Column(
      key: const ValueKey('ask-in-terminal'),
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _head(timer: false),
        Padding(
          padding: const EdgeInsets.fromLTRB(18, 2, 18, 16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(what, maxLines: 3, overflow: TextOverflow.ellipsis, style: W.title(17)),
              const SizedBox(height: 10),
              Row(
                children: [
                  const Icon(Icons.desktop_windows_outlined, size: 16, color: A.amber),
                  const SizedBox(width: 8),
                  Expanded(child: Text('Answering in the terminal', style: W.body(13, color: A.ink2))),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }

  // ------------------------------------------------------------ permission

  /// "Run this command?", "Edit main.dart?"…
  Widget _permTitle() {
    final tool = '${a['tool']}';
    final file = '${a['file'] ?? ''}'.split('/').last;
    final style = W.title(19);
    final m = A.mono(16, color: W.ink, height: 1.2);
    InlineSpan f(String pre, String name) => TextSpan(children: [TextSpan(text: pre), TextSpan(text: name, style: m), const TextSpan(text: '?')]);
    final span = switch (tool) {
      'Bash' || 'PowerShell' => const TextSpan(text: 'Run this command?'),
      'Edit' || 'MultiEdit' || 'NotebookEdit' when file.isNotEmpty => f('Edit ', file),
      'Write' when file.isNotEmpty => f('Write to ', file),
      'WebFetch' => const TextSpan(text: 'Fetch this page?'),
      'WebSearch' => const TextSpan(text: 'Search the web?'),
      _ => TextSpan(text: '${a['title']}?'),
    };
    return Padding(padding: const EdgeInsets.only(top: 2, bottom: 8), child: Text.rich(span, style: style, maxLines: 2, overflow: TextOverflow.ellipsis));
  }

  Widget _permission() {
    final tool = '${a['tool']}';
    final why = '${a['why'] ?? ''}';
    final said = '${a['title'] ?? ''}';
    final shell = tool == 'Bash' || tool == 'PowerShell';
    final risky = a['risk'] == 'danger';
    final preview = '${a['preview'] ?? ''}';
    final isDiff = const {'Edit', 'MultiEdit', 'Write'}.contains(tool);
    final scopes = _scopes;
    final deny = _deny;
    final cwd = '${a['cwd'] ?? ''}';
    return LayoutBuilder(builder: (context, box) {
    final twoRows = _twoRows(context, box.maxWidth - 32, scopes, risky);
    final denyBtn = _Btn(
      key: const ValueKey('ask-deny'),
      label: 'Deny…',
      style: _B.danger,
      onTap: () {
        Fb.tick();
        setState(() {
          _scopesOpen = false;
          _deny = _Entry(
            purpose: 'Deny',
            prompt: 'Tell ${agentName(a).split(' ').first} what to do instead',
            hint: 'Tell ${agentName(a).split(' ').first} what to do instead (optional)',
            sendLabel: 'Deny',
            onSend: (t) => _send({'DenyWith': t}),
          );
        });
      },
    );
    final allowBtn = _Btn(key: const ValueKey('ask-allow'), label: risky ? 'Allow once' : 'Allow', style: _B.primary, onTap: () => _send('Allow'));
    return Stack(
      children: [
        Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            _head(),
            _scroll(
              Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  _permTitle(),
                  if (why.isNotEmpty)
                    Padding(padding: const EdgeInsets.only(bottom: 8), child: Text(why, key: const ValueKey('ask-why'), style: W.body(13, color: A.ink2)))
                  else if (shell && said.isNotEmpty && said != 'Run a command')
                    Padding(padding: const EdgeInsets.only(bottom: 8), child: Text(said, style: W.body(13, color: A.ink3))),
                  if (preview.isNotEmpty)
                    GestureDetector(
                      onTap: widget.onExpand == null ? null : () => widget.onExpand!(!widget.expanded),
                      child: isDiff
                          ? AskDiff(text: preview, file: '${a['file'] ?? ''}', adds: (a['adds'] as num? ?? 0).toInt(), dels: (a['dels'] as num? ?? 0).toInt(), full: widget.expanded)
                          : _CmdBlock(text: preview, shell: shell, full: widget.expanded),
                    ),
                  Padding(
                    padding: const EdgeInsets.only(top: 8, bottom: 2),
                    child: Wrap(
                      spacing: 6,
                      runSpacing: 6,
                      children: [
                        _Chip(tool),
                        if (risky) _Chip('${a['risk_label']}', tone: _Tone.risk, key: const ValueKey('ask-risk')),
                        if (cwd.isNotEmpty) _Chip(cwd),
                        if (a['risk'] == 'safe') _Chip('${a['risk_label']}', tone: _Tone.ok, key: const ValueKey('ask-risk')),
                        if (a['risk'] == '' && '${a['risk_label'] ?? ''}'.isNotEmpty) _Chip('${a['risk_label']}'),
                      ],
                    ),
                  ),
                  if (deny != null) Padding(padding: const EdgeInsets.only(top: 8), child: _field(deny, autofocus: true)),
                ],
              ),
            ),
            if (deny != null)
              _actions([
                _pcButton(),
                const Spacer(),
                _Btn(key: const ValueKey('ask-deny-back'), label: 'Back', onTap: () => setState(() => _deny = null)),
                _Btn(
                  key: const ValueKey('ask-deny-send'),
                  label: 'Deny',
                  style: _B.danger,
                  onTap: () {
                    final t = deny.controller.text.trim();
                    _send(t.isEmpty ? 'Deny' : {'DenyWith': t});
                  },
                ),
              ])
            else if (twoRows)
              // A narrow card (a phone held upright): "Always allow …" gets
              // a row of its own, so its scope reads; Allow stays bottom
              // right, under the thumb.
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 12, 16, 14),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(mainAxisAlignment: MainAxisAlignment.end, children: [Flexible(child: _always(scopes))]),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        _pcButton(compact: !_rowFits(context, box.maxWidth - 32, risky)),
                        const Spacer(),
                        denyBtn,
                        const SizedBox(width: 8),
                        allowBtn,
                      ],
                    ),
                  ],
                ),
              )
            else
              // The right group packs to the right. "Always allow …" takes
              // the room it needs: when the row is short, Open on PC shrinks
              // to its icon first, then the scope gives way in its middle.
              _actions([
                _pcButton(compact: !_actionsFit(context, box.maxWidth - 32, scopes, risky)),
                Expanded(
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.end,
                    children: [
                      denyBtn,
                      if (scopes.isNotEmpty || a['can_always'] == true) ...[const SizedBox(width: 8), Flexible(child: _always(scopes))],
                      const SizedBox(width: 8),
                      allowBtn,
                    ],
                  ),
                ),
              ]),
          ],
        ),
        // Above the split button, kept inside the card between the header
        // (the ring and ✕ end 48 dp down and stay in sight) and the top of
        // the buttons (58 dp up, or 110 with them on two rows); a long list
        // scrolls. The card clips:
        // anything outside it would be cut off.
        if (_scopesOpen)
          Positioned.fill(
            child: Padding(
              padding: EdgeInsets.fromLTRB(16, 52, 16, twoRows ? 110 : 58),
              child: Align(alignment: Alignment.bottomRight, child: _scopeMenu(scopes)),
            ),
          ),
      ],
    );
    });
  }

  double _w(BuildContext context, String label, {IconData? icon, _B style = _B.plain, _Split? split}) => _Btn.widthOf(context, label, icon: icon, style: style, split: split);

  /// Whether Open on PC (spelled out), Deny… and Allow fit in [room].
  bool _rowFits(BuildContext context, double room, bool risky) =>
      _w(context, 'Open on PC', icon: Icons.desktop_windows_outlined, style: _B.ghost) + 8 + _w(context, 'Deny…') + 8 + _w(context, risky ? 'Allow once' : 'Allow') <= room;

  /// Whether "Always allow …" needs a row of its own: in one row with the
  /// others (Open on PC as its icon) it would have under 150 dp, too little
  /// to say what it allows.
  bool _twoRows(BuildContext context, double room, List<Map<String, dynamic>> scopes, bool risky) {
    if (scopes.isEmpty && a['can_always'] != true) return false;
    final rest = _w(context, '', icon: Icons.desktop_windows_outlined, style: _B.ghost) + 8 + _w(context, 'Deny…') + 8 + _w(context, risky ? 'Allow once' : 'Allow') + 8;
    return room - rest < 150;
  }

  /// Whether the permission buttons fit in [room] with "Open on PC" spelled
  /// out and the chosen scope whole.
  bool _actionsFit(BuildContext context, double room, List<Map<String, dynamic>> scopes, bool risky) {
    double w(String label, {IconData? icon, _B style = _B.plain, _Split? split}) => _Btn.widthOf(context, label, icon: icon, style: style, split: split);
    var need = w('Open on PC', icon: Icons.desktop_windows_outlined, style: _B.ghost) + 8 + w('Deny…') + 8 + w(risky ? 'Allow once' : 'Allow');
    if (scopes.isNotEmpty || a['can_always'] == true) {
      final label = scopes.isEmpty ? 'Always allow' : alwaysLabel('${scopes[_scope.clamp(0, scopes.length - 1)]['label'] ?? ''}');
      need += 8 + (scopes.length > 1 ? w(label, split: _Split.left) + 1 + w('', icon: Icons.keyboard_arrow_down_rounded, split: _Split.right) : w(label));
    }
    return need <= room;
  }

  /// What "Always allow" says for a scope: plain for the narrowest (this
  /// exact command), else the rule it adds ("Always allow rm:*").
  static String alwaysLabel(String scope) {
    final (head, body) = alwaysParts(scope);
    return '$head$body';
  }

  /// [alwaysLabel] as the words that always show and the scope that may
  /// give way in its middle when the button is short of room.
  static (String, String) alwaysParts(String scope) {
    if (scope.isEmpty || scope.startsWith('This exact') || scope.startsWith('These ')) return ('Always allow', '');
    for (final h in const ['Allow access to ', 'Allow ', 'Switch to ']) {
      if (scope.startsWith(h)) return (h, scope.substring(h.length));
    }
    if (scope.startsWith('Every ')) return ('Always allow every ', scope.substring(6));
    return ('Always allow ', scope);
  }

  /// "Always allow ▾": the narrowest of the agent's suggestions; the arrow
  /// picks another (the button then says which, and sends it).
  Widget _always(List<Map<String, dynamic>> scopes) {
    if (scopes.isEmpty) return _Btn(key: const ValueKey('ask-always'), label: 'Always allow', onTap: () => _send('AlwaysAllow'));
    final s = scopes[_scope.clamp(0, scopes.length - 1)];
    final (head, body) = alwaysParts('${s['label'] ?? ''}');
    final main = _Btn(
      key: const ValueKey('ask-always'),
      label: '$head$body',
      keep: head.length,
      split: scopes.length > 1 ? _Split.left : null,
      onTap: () => _send({'AlwaysAllowAt': s['index']}),
    );
    if (scopes.length == 1) return main;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(child: main),
        const SizedBox(width: 1),
        _Btn(
          key: const ValueKey('ask-scopes'),
          label: '',
          icon: Icons.keyboard_arrow_down_rounded,
          split: _Split.right,
          onTap: () {
            Fb.tick();
            setState(() => _scopesOpen = !_scopesOpen);
          },
        ),
      ],
    );
  }

  Widget _scopeMenu(List<Map<String, dynamic>> scopes) => Container(
    key: const ValueKey('ask-scope-menu'),
    width: 290,
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(
      color: const Color(0xFF2C2C30),
      borderRadius: BorderRadius.circular(18),
      border: Border.all(color: A.hair),
      boxShadow: const [BoxShadow(color: Color(0x80000000), blurRadius: 34, offset: Offset(0, 14))],
    ),
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(6),
      child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final (i, s) in scopes.indexed)
          _Option(
            key: ValueKey('ask-scope-$i'),
            label: '${s['label']}',
            sub: '${s['detail']}',
            on: i == _scope,
            flat: true,
            // A long path stays a row, not a wall of text.
            lines: 2,
            // Only picks: the split button sends it.
            onTap: () {
              Fb.tick();
              setState(() {
                _scope = i;
                _scopesOpen = false;
              });
            },
          ),
      ],
      ),
    ),
  );

  // ------------------------------------------------------------- questions

  _Entry _textEntry(int i, Map<String, dynamic> q, {bool text = false}) => _Entry(
    purpose: text ? 'Answer' : 'Other answer',
    prompt: '${q['question']}',
    hint: text ? 'Type or dictate your answer…' : 'Your own answer…',
    lines: text ? 3 : 1,
    onSend: (_) => _next(),
  );

  /// An open question: nothing to pick, or the agent marks it as asking
  /// for words (then its options are quick replies).
  bool _isText(int i) => (_qs[i]['options'] as List? ?? const []).isEmpty || _qs[i]['text'] == true;

  /// Question [i]'s answer as Claude Code takes it (labels joined by
  /// commas), or null while it has none.
  String? _answer(int i) {
    final q = _qs[i];
    final typed = _other[i]?.controller.text.trim() ?? '';
    final labels = [
      for (final o in (q['options'] as List? ?? const []))
        if (_picks[i].contains(o['label'])) '${o['label']}',
    ];
    if (typed.isNotEmpty) return q['multi'] == true ? [...labels, typed].join(', ') : typed;
    return labels.isEmpty ? null : labels.join(', ');
  }

  void _go(int step) {
    _advance?.cancel();
    _unfocus();
    setState(() {
      _dir = step >= _step ? 1 : -1;
      _step = step;
    });
    _report();
  }

  /// Tells the PC where the user is (it starts this step's own countdown,
  /// shows it in the terminal, and keeps the answers if time runs out).
  void _report() => widget.state.askProgress(id, _step, [
    for (final (i, q) in _qs.indexed)
      if (_answer(i) case final ans?) ['${q['question']}', ans],
  ]);

  int _moved = 0;

  void _stateChanged() {
    if (!mounted) return;
    final term = _inTerminal;
    if (term != _wasTerm) {
      _wasTerm = term;
      if (term) _unfocus();
      setState(() {});
    }
    if (kind != 'question' || (widget.state.askMoved[id] ?? 0) == _moved) return;
    _advance?.cancel();
    setState(_takeSteps);
  }

  /// Takes the step and answers another phone got to.
  void _takeSteps() {
    final st = widget.state.askSteps[id];
    _moved = widget.state.askMoved[id] ?? 0;
    if (st == null) return;
    for (final pair in st['answers'] as List? ?? const []) {
      final i = _qs.indexWhere((q) => q['question'] == pair[0]);
      final ans = '${pair[1]}';
      if (i < 0 || _answer(i) == ans) continue;
      final q = _qs[i];
      final labels = {for (final o in (q['options'] as List? ?? const [])) '${o['label']}'};
      final parts = q['multi'] == true ? ans.split(', ') : [ans];
      _picks[i].clear();
      if (!_isText(i) && parts.every(labels.contains)) {
        _picks[i].addAll(parts);
        _other[i] = null;
      } else {
        (_other[i] ??= _textEntry(i, q, text: _isText(i))).controller.text = ans;
      }
    }
    final step = ((st['step'] as num?)?.toInt() ?? 0).clamp(0, _qs.length);
    if (step != _step) {
      _dir = step >= _step ? 1 : -1;
      _step = step;
    }
  }

  /// After question [_step]: the next one, the review, or (one question)
  /// the answer itself.
  void _next() {
    if (_answer(_step) == null) return;
    if (_qs.length == 1) return _sendAnswers();
    Fb.tick();
    _go(_step + 1);
  }

  void _sendAnswers() {
    if (!_qs.indexed.every((e) => _answer(e.$1) != null)) return;
    _send({
      'Answers': [for (final (i, q) in _qs.indexed) [q['question'] as String, _answer(i)!]],
    });
  }

  Widget _question() {
    final n = _qs.length;
    final review = _step >= n;
    final (waited, _, _) = _clock;
    final content = review ? _review() : _ask(_step);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _head(sub: '${n > 1 ? 'asks $n questions' : 'asks you'} · waiting ${_mmss(waited)}'),
        if (n > 1) _steps(),
        Flexible(
          child: AnimatedSize(
            duration: const Duration(milliseconds: 420),
            curve: const Cubic(0.2, 0.9, 0.25, 1.12),
            alignment: Alignment.topCenter,
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 280),
              layoutBuilder: (cur, prev) => Stack(alignment: Alignment.topCenter, children: [...prev, ?cur]),
              transitionBuilder: (child, t) {
                // Scene 4: in from the side it's going, out the other way,
                // 24 dp each. Linear switcher curves and the ease applied
                // here per side: a front-loaded curve run in reverse kept
                // the outgoing step still until the end, so both titles sat
                // at one x. Staggered, never crossed: the outgoing step is
                // gone (opacity 0) by 40 %, only then the incoming rises;
                // two half-faded titles over each other read as a smudge.
                final incoming = child.key == ValueKey('ask-step-$_step');
                const gap = 0.4;
                return AnimatedBuilder(
                  animation: t,
                  builder: (context, c) {
                    final p = incoming ? t.value : 1 - t.value;
                    final q = incoming ? ((p - gap) / (1 - gap)).clamp(0.0, 1.0) : (p / gap).clamp(0.0, 1.0);
                    final k = const Cubic(0.25, 0.8, 0.25, 1).transform(q);
                    final dx = incoming ? 24 * _dir * (1 - k) : -24 * _dir * k;
                    final o = incoming ? Curves.easeOut.transform(q) : 1 - q;
                    return Opacity(opacity: o, child: Transform.translate(offset: Offset(dx, 0), child: c));
                  },
                  child: child,
                );
              },
              child: KeyedSubtree(key: ValueKey('ask-step-$_step'), child: SingleChildScrollView(padding: const EdgeInsets.fromLTRB(18, 2, 18, 0), child: content)),
            ),
          ),
        ),
        review ? _reviewActions() : _stepActions(_step),
      ],
    );
  }

  Widget _steps() => Padding(
    padding: const EdgeInsets.fromLTRB(18, 2, 18, 8),
    child: SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      child: Row(
        children: [
          for (final (i, q) in [..._qs, {'header': 'Review'}].indexed) ...[
            if (i > 0) const SizedBox(width: 6),
            GestureDetector(
              key: ValueKey('ask-stepchip-$i'),
              onTap: i < _step || (i < _qs.length && _answer(i) != null) ? () => _go(i) : null,
              child: _StepChip(
                label: '${q['header'] ?? ''}'.isEmpty ? 'Question ${i + 1}' : '${q['header']}',
                on: i == _step,
                done: i < _qs.length && i != _step && _answer(i) != null,
              ),
            ),
          ],
        ],
      ),
    ),
  );

  static final _rec = RegExp(r'\s*\(recommended\)\s*', caseSensitive: false);

  Widget _ask(int i) {
    final q = _qs[i];
    final multi = q['multi'] == true;
    final opts = [for (final o in (q['options'] as List? ?? const [])) Map<String, dynamic>.from(o)];
    final other = _other[i];
    final text = _isText(i);
    final head = '${q['header'] ?? ''}'.trim();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // One question: its header ("MUSIC SOURCE") says what it's about,
        // as the step chips do for several.
        if (_qs.length == 1 && head.isNotEmpty)
          Padding(padding: const EdgeInsets.only(top: 2, bottom: 4), child: Text(head.toUpperCase(), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(10.5))),
        Padding(padding: const EdgeInsets.only(top: 2, bottom: 10), child: Text('${q['question']}', style: W.title(19))),
        if (!text)
          LayoutBuilder(
            builder: (context, c) {
              // Two columns where each gets a readable line (landscape, a
              // tablet); one under the other on a phone held upright.
              final cols = c.maxWidth >= 440 ? 2 : 1;
              final w = (c.maxWidth - 8 * (cols - 1)) / cols;
              // Descriptions are the small print: two lines each, the rest
              // behind "More detail" (four long ones would need a scroll).
              final cut = !_details && opts.any((o) => _Option.cuts(context, '${o['description'] ?? ''}', w));
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      for (final o in opts)
                        SizedBox(
                          width: w,
                          child: _Option(
                            key: ValueKey('ask-opt-${o['label']}'),
                            label: '${o['label']}'.replaceAll(_rec, ' ').trim(),
                            sub: '${o['description'] ?? ''}',
                            subLines: _details ? null : _Option.subMax,
                            recommended: _rec.hasMatch('${o['label']}'),
                            multi: multi,
                            on: _picks[i].contains(o['label']),
                            onTap: () => _pick(i, '${o['label']}'),
                          ),
                        ),
                    ],
                  ),
                  if (cut || _details) _detailsToggle(),
                ],
              );
            },
          ),
        if (other != null) Padding(padding: EdgeInsets.only(top: text ? 0 : 8), child: _field(other, autofocus: !text)),
        if (text && opts.isNotEmpty) _quick(i, opts),
      ],
    );
  }

  /// "More detail" / "Less detail": every option's whole description.
  Widget _detailsToggle() => Align(
    alignment: Alignment.centerRight,
    child: GestureDetector(
      key: const ValueKey('ask-details'),
      behavior: HitTestBehavior.opaque,
      onTap: () {
        Fb.tick();
        setState(() => _details = !_details);
      },
      child: Padding(
        padding: const EdgeInsets.fromLTRB(12, 6, 4, 0),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(_details ? 'Less detail' : 'More detail', style: W.body(12.5, color: A.ink2, weight: FontWeight.w600)),
            const SizedBox(width: 2),
            Icon(_details ? Icons.keyboard_arrow_up_rounded : Icons.keyboard_arrow_down_rounded, size: 18, color: A.ink2),
          ],
        ),
      ),
    ),
  );

  /// Scene 5's quick replies: one tap answers.
  Widget _quick(int i, List<Map<String, dynamic>> opts) => Padding(
    padding: const EdgeInsets.only(top: 8),
    child: Wrap(
      spacing: 6,
      runSpacing: 6,
      children: [
        for (final o in opts)
          GestureDetector(
            key: ValueKey('ask-quick-${o['label']}'),
            onTap: () {
              _other[i]!.controller.text = '${o['label']}';
              _next();
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
              decoration: BoxDecoration(color: A.raised, borderRadius: BorderRadius.circular(999)),
              child: Text('${o['label']}', style: W.body(13, color: A.ink2)),
            ),
          ),
      ],
    ),
  );

  void _pick(int i, String label) {
    Fb.tick();
    final multi = _qs[i]['multi'] == true;
    setState(() {
      if (multi) {
        _picks[i].contains(label) ? _picks[i].remove(label) : _picks[i].add(label);
      } else {
        _picks[i]
          ..clear()
          ..add(label);
        // A pick replaces a typed answer.
        if (_other[i] != null && !_isText(i)) {
          _other[i] = null;
          _unfocus();
        }
      }
    });
    _report();
    if (!multi) {
      // Single choice: on to the next step a beat later (you see the tick).
      _advance?.cancel();
      _advance = Timer(const Duration(milliseconds: 250), () {
        if (mounted && _step == i) _next();
      });
    }
  }

  Widget _stepActions(int i) {
    final multi = _qs[i]['multi'] == true;
    final ready = _answer(i) != null;
    final text = _isText(i);
    final last = _qs.length == 1;
    final hasOther = _other[i] != null;
    return _actions([
      if (text) ...[if (_mic) _micButton(_other[i]!), _pcButton()]
      else
        _Btn(
          key: const ValueKey('ask-other'),
          label: 'Other…',
          style: _B.ghost,
          onTap: () {
            Fb.tick();
            setState(() {
              if (hasOther) {
                _other[i] = null;
                _unfocus();
              } else {
                _other[i] = _textEntry(i, _qs[i]);
                if (!multi) _picks[i].clear();
              }
            });
          },
        ),
      const Spacer(),
      if (i > 0) _Btn(key: const ValueKey('ask-back'), label: 'Back', onTap: () => _go(i - 1)),
      if (multi || hasOther || text)
        _Btn(
          key: const ValueKey('ask-next'),
          label: last ? 'Send' : 'Next',
          style: _B.primary,
          onTap: ready ? _next : null,
        ),
    ]);
  }

  Widget _review() => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Padding(padding: const EdgeInsets.only(top: 2, bottom: 8), child: Text('Send these answers?', style: W.title(19))),
      for (final (i, q) in _qs.indexed)
        Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: Container(
            padding: const EdgeInsets.only(left: 12),
            constraints: const BoxConstraints(minHeight: 40),
            decoration: BoxDecoration(color: A.raised, borderRadius: BorderRadius.circular(14)),
            child: Row(
              children: [
                Text('${q['header'] ?? ''}'.isEmpty ? 'Question ${i + 1}' : '${q['header']}', style: W.body(13.5, color: A.ink3)),
                const SizedBox(width: 12),
                Expanded(
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 9),
                    child: Text(_answer(i) ?? '—', maxLines: 2, overflow: TextOverflow.ellipsis, style: W.body(13.5, color: W.ink, weight: FontWeight.w600)),
                  ),
                ),
                GestureDetector(
                  key: ValueKey('ask-change-$i'),
                  behavior: HitTestBehavior.opaque,
                  onTap: () => _go(i),
                  child: Padding(padding: const EdgeInsets.fromLTRB(16, 11, 12, 11), child: Text('Change', style: W.body(13, color: A.blue, weight: FontWeight.w600))),
                ),
              ],
            ),
          ),
        ),
    ],
  );

  Widget _reviewActions() => _actions([
    _pcButton(),
    const Spacer(),
    _Btn(key: const ValueKey('ask-back'), label: 'Back', onTap: () => _go(_qs.length - 1)),
    _Btn(key: const ValueKey('ask-send-all'), label: 'Send answers', style: _B.primary, onTap: _sendAnswers),
  ]);

  // ------------------------------------------------------------------ plan

  Widget _plan() {
    final plan = '${a['preview'] ?? ''}';
    final steps = RegExp(r'^\s*\d+[.)]\s', multiLine: true).allMatches(plan).length;
    final (waited, _, _) = _clock;
    final title = '${a['session_title'] ?? ''}';
    final fb = _feedback;
    final body = Container(
      decoration: BoxDecoration(color: A.well, borderRadius: BorderRadius.circular(18), border: Border.all(color: A.hair)),
      clipBehavior: Clip.antiAlias,
      child: SelectionArea(
        child: SingleChildScrollView(
          key: const ValueKey('ask-plan-body'),
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
          child: PlanMarkdown(plan),
        ),
      ),
    );
    final pc = _Btn(key: const ValueKey('ask-pc'), label: 'Open on PC', icon: Icons.desktop_windows_outlined, style: _B.ghost, grow: true, onTap: _openOnPc);
    final auto = _Btn(key: const ValueKey('ask-approve-auto'), label: 'Approve · auto-accept edits', style: _B.primary, grow: true, onTap: () => _send('ApproveAcceptEdits'));
    final ask = _Btn(key: const ValueKey('ask-approve'), label: 'Approve · ask before edits', grow: true, onTap: () => _send('Approve'));
    final keep = _Btn(
      key: const ValueKey('ask-keep'),
      label: 'Keep planning…',
      grow: true,
      onTap: () {
        Fb.tick();
        setState(() {
          _feedback = _Entry(
            purpose: 'Keep planning',
            prompt: 'What should change in the plan?',
            hint: 'What to change (optional)',
            lines: 3,
            onSend: (t) => _send({'KeepPlanningWith': t}),
          );
        });
      },
    );
    Widget feedback(_Entry fb) => Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text('What should change?', style: W.body(13, color: A.ink2)),
        const SizedBox(height: 8),
        Flexible(child: _field(fb, autofocus: true, mic: false)),
        const SizedBox(height: 8),
        Row(
          children: [
            if (_mic) ...[_micButton(fb), const SizedBox(width: 8)],
            Expanded(child: _Btn(key: const ValueKey('ask-keep-back'), label: 'Back', grow: true, onTap: () => setState(() => _feedback = null))),
            const SizedBox(width: 8),
            Expanded(
              child: _Btn(
                key: const ValueKey('ask-keep-send'),
                label: 'Send',
                style: _B.primary,
                grow: true,
                onTap: () {
                  final t = fb.controller.text.trim();
                  _send(t.isEmpty ? 'KeepPlanning' : {'KeepPlanningWith': t});
                },
              ),
            ),
          ],
        ),
      ],
    );
    return LayoutBuilder(
      builder: (context, c) {
        // A plan is a document: it takes the height there is (up to a
        // tablet's comfortable reading block), not a fixed 330 dp.
        // Upright, the plan reads full width and the buttons go under it.
        final narrow = c.maxWidth < 560;
        final cap = narrow ? 680.0 : 540.0;
        return SizedBox(
          height: c.maxHeight.isFinite ? c.maxHeight.clamp(0, cap).toDouble() : 330,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _head(
                who: '${askWho(a)} — plan ready',
                sub: [if (title.isNotEmpty) '“$title”', if (steps > 0) '$steps steps', 'waiting ${_mmss(waited)}'].join(' · '),
              ),
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 14),
                  child: narrow
                      ? Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            Expanded(child: body),
                            const SizedBox(height: 12),
                            if (fb != null)
                              feedback(fb)
                            else ...[
                              ask,
                              const SizedBox(height: 8),
                              Row(children: [Expanded(child: pc), const SizedBox(width: 8), Expanded(child: keep)]),
                              const SizedBox(height: 8),
                              auto,
                            ],
                          ],
                        )
                      : Row(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            Expanded(flex: 14, child: body),
                            const SizedBox(width: 14),
                            Expanded(
                              flex: 10,
                              // The answers sit at the bottom, under the
                              // thumb of a phone held sideways, Approve
                              // lowest.
                              child: fb != null
                                  ? Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [Flexible(child: feedback(fb))])
                                  : Column(
                                      crossAxisAlignment: CrossAxisAlignment.stretch,
                                      children: [
                                        const Spacer(),
                                        pc,
                                        const SizedBox(height: 4),
                                        keep,
                                        const SizedBox(height: 8),
                                        ask,
                                        const SizedBox(height: 8),
                                        auto,
                                      ],
                                    ),
                            ),
                          ],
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

// ------------------------------------------------------------------ parts

enum _B { plain, primary, danger, ghost }

enum _Split { left, right }

/// A 44 dp pill button.
class _Btn extends StatefulWidget {
  const _Btn({super.key, required this.label, this.icon, required this.onTap, this.style = _B.plain, this.grow = false, this.split, this.keep});
  final String label;

  /// Set: the first [keep] characters always show, the rest gives way in
  /// its middle (see [fitMiddle]) instead of being cut at the end.
  final int? keep;

  static const textStyle = TextStyle(fontFamily: W.sans, fontSize: 14.5, fontWeight: FontWeight.w600);

  static (double, double) _pads(_B style, _Split? split) {
    if (split == _Split.left) return (18, 14);
    final pad = switch ((style, split)) {
      (_, _Split.right) => 12.0,
      (_B.ghost, _) => 10.0,
      _ => 18.0,
    };
    return (pad, pad);
  }

  /// The width a button needs to show all of [label].
  static double widthOf(BuildContext context, String label, {IconData? icon, _B style = _B.plain, _Split? split}) {
    final (l, r) = _pads(style, split);
    var w = l + r;
    if (icon != null) w += label.isEmpty ? 20 : 16 + 6;
    if (label.isNotEmpty) {
      final p = TextPainter(
        text: TextSpan(text: label, style: DefaultTextStyle.of(context).style.merge(textStyle)),
        textDirection: TextDirection.ltr,
        textScaler: MediaQuery.textScalerOf(context),
        maxLines: 1,
      )..layout();
      w += p.width.ceilToDouble() + 1;
      p.dispose();
    }
    return w;
  }
  final IconData? icon;
  final VoidCallback? onTap;
  final _B style;
  final bool grow;
  final _Split? split;

  @override
  State<_Btn> createState() => _BtnState();
}

class _BtnState extends State<_Btn> {
  bool _down = false;

  @override
  Widget build(BuildContext context) {
    final (bg, fg) = switch (widget.style) {
      _B.primary => (Colors.white, Colors.black),
      _B.danger => (A.raised, A.danger),
      _B.ghost => (Colors.transparent, A.ink2),
      _B.plain => (A.raised, W.ink),
    };
    final r = const Radius.circular(999);
    final radius = switch (widget.split) {
      _Split.left => BorderRadius.horizontal(left: r),
      _Split.right => BorderRadius.horizontal(right: r),
      null => BorderRadius.all(r),
    };
    final (padL, padR) = _Btn._pads(widget.style, widget.split);
    final style = _Btn.textStyle.copyWith(color: fg);
    final keep = widget.keep;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: widget.onTap == null ? null : (_) => setState(() => _down = true),
      onTapUp: (_) => setState(() => _down = false),
      onTapCancel: () => setState(() => _down = false),
      onTap: widget.onTap,
      child: AnimatedScale(
        scale: _down ? 0.97 : 1,
        duration: W.quick,
        child: AnimatedOpacity(
          duration: W.quick,
          opacity: widget.onTap == null ? 0.4 : 1,
          child: Container(
            height: 44,
            padding: EdgeInsets.only(left: padL, right: padR),
            decoration: BoxDecoration(color: bg, borderRadius: radius),
            child: Row(
              mainAxisSize: widget.grow ? MainAxisSize.max : MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                if (widget.icon != null) ...[Icon(widget.icon, size: widget.label.isEmpty ? 20 : 16, color: fg), if (widget.label.isNotEmpty) const SizedBox(width: 6)],
                if (widget.label.isNotEmpty)
                  Flexible(
                    child: keep == null || keep >= widget.label.length
                        ? Text(widget.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: style)
                        : LayoutBuilder(
                            builder: (context, c) => Text(
                              fitMiddle(
                                widget.label.substring(0, keep),
                                widget.label.substring(keep),
                                c.maxWidth,
                                DefaultTextStyle.of(context).style.merge(style),
                                scaler: MediaQuery.textScalerOf(context),
                              ),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: style,
                            ),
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

class _Round extends StatelessWidget {
  const _Round({super.key, required this.child, required this.onTap, this.size = 30, this.color = A.raised});
  final Widget child;
  final VoidCallback onTap;
  final double size;
  final Color color;

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: onTap,
    child: AnimatedContainer(
      duration: W.quick,
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(color: color, shape: BoxShape.circle),
      child: child,
    ),
  );
}

enum _Tone { plain, risk, ok }

class _Chip extends StatelessWidget {
  const _Chip(this.text, {super.key, this.tone = _Tone.plain});
  final String text;
  final _Tone tone;

  @override
  Widget build(BuildContext context) {
    final (bg, fg) = switch (tone) {
      _Tone.risk => (const Color(0x29FF6961), const Color(0xFFFFB0AB)),
      _Tone.ok => (const Color(0x2432D74B), const Color(0xFF9BE8A8)),
      _Tone.plain => (A.raised, A.ink2),
    };
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(999)),
      child: Text(text, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: fg)),
    );
  }
}

class _StepChip extends StatelessWidget {
  const _StepChip({required this.label, required this.on, required this.done});
  final String label;
  final bool on, done;

  static double _contrast(Color a, Color b) {
    final (x, y) = (a.computeLuminance(), b.computeLuminance());
    return x > y ? (x + 0.05) / (y + 0.05) : (y + 0.05) / (x + 0.05);
  }

  // The fill fades between dark and white; the words take whichever of
  // their two colours stands out more from the fill at that moment, so
  // they always read (switched at once, black on a still-dark pill or
  // light on a still-white one, the chip blinked empty for a few frames).
  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
    tween: Tween(end: on ? 1 : 0),
    duration: W.quick,
    builder: (context, v, _) {
      final bg = Color.lerp(A.raised, Colors.white, v)!;
      final off = done ? W.ink : A.ink3;
      final light = _contrast(Colors.black, bg) >= _contrast(Color.alphaBlend(off, bg), bg);
      return Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(999)),
        child: Text.rich(
          TextSpan(children: [
            if (done) const TextSpan(text: '✓ ', style: TextStyle(color: A.green)),
            TextSpan(text: label),
          ]),
          style: W.body(12, color: light ? Colors.black : off, weight: light ? FontWeight.w600 : FontWeight.w400),
        ),
      );
    },
  );
}

/// The hand-off countdown: a ring that empties until the terminal asks.
class _Ring extends StatelessWidget {
  const _Ring({required this.left, required this.total});
  final int left, total;

  @override
  Widget build(BuildContext context) => SizedBox(
    key: const ValueKey('ask-timer'),
    width: 34,
    height: 34,
    child: CustomPaint(
      painter: _RingPainter(left / total),
      // "1:56" as the design has it (mono), on one line inside the ring's
      // hole (19 of its 25 dp, for air): with a large system font it
      // shrinks to fit rather than wrapping or losing its minutes. Bright
      // enough to read at arm's length on a desk; amber in the last 10 s.
      child: Center(
        child: SizedBox(
          width: 19,
          height: 19,
          child: FittedBox(
            fit: BoxFit.scaleDown,
            child: Text(
              left >= 60 ? _mmss(left) : '$left',
              key: const ValueKey('ask-timer-label'),
              maxLines: 1,
              softWrap: false,
              style: A.mono(left >= 60 ? 9.5 : 11.5, color: left <= 10 ? A.amber : A.ink2, height: 1).copyWith(fontWeight: FontWeight.w600, letterSpacing: -0.5),
            ),
          ),
        ),
      ),
    ),
  );
}

class _RingPainter extends CustomPainter {
  _RingPainter(this.f);
  final double f;

  @override
  void paint(Canvas canvas, Size size) {
    final r = Rect.fromCircle(center: size.center(Offset.zero), radius: 14.5);
    final p = Paint()
      ..style = PaintingStyle.stroke
      ..strokeCap = StrokeCap.round
      ..strokeWidth = 2.75;
    canvas.drawArc(r, 0, 6.2832, false, p..color = const Color(0xFF3A3A3E));
    canvas.drawArc(r, -1.5708, 6.2832 * f.clamp(0, 1), false, p..color = A.amber);
  }

  @override
  bool shouldRepaint(_RingPainter old) => old.f != f;
}

/// An answer to pick: tick (or checkbox), label, description.
class _Option extends StatefulWidget {
  const _Option({super.key, required this.label, required this.sub, required this.on, required this.onTap, this.multi = false, this.recommended = false, this.flat = false, this.lines, this.subLines});
  final String label, sub;
  final bool on, multi, recommended, flat;

  /// Most lines for the label and for the description (null: all).
  final int? lines;

  /// Most lines for the description alone (else [lines]).
  final int? subLines;
  final VoidCallback onTap;

  static const subMax = 2;
  static final subStyle = W.body(12, color: A.ink3);

  /// Whether [sub] in an option [width] wide runs past [subMax] lines.
  static bool cuts(BuildContext context, String sub, double width) {
    if (sub.isEmpty) return false;
    final p = TextPainter(
      text: TextSpan(text: sub, style: DefaultTextStyle.of(context).style.merge(subStyle)),
      textDirection: TextDirection.ltr,
      textScaler: MediaQuery.textScalerOf(context),
      maxLines: subMax,
    )..layout(maxWidth: (width - 12 * 2 - 3 - 20 - 10).clamp(1, double.infinity));
    final cut = p.didExceedMaxLines;
    p.dispose();
    return cut;
  }

  @override
  State<_Option> createState() => _OptionState();
}

class _OptionState extends State<_Option> {
  bool _down = false;

  @override
  Widget build(BuildContext context) {
    final on = widget.on;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: (_) => setState(() => _down = true),
      onTapUp: (_) => setState(() => _down = false),
      onTapCancel: () => setState(() => _down = false),
      onTap: widget.onTap,
      child: AnimatedScale(
        scale: _down ? 0.98 : 1,
        duration: const Duration(milliseconds: 150),
        curve: const Cubic(0.2, 0.9, 0.25, 1.12),
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 150),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          decoration: BoxDecoration(
            color: widget.flat ? Colors.transparent : (on ? A.sel : A.raised),
            borderRadius: BorderRadius.circular(18),
            border: Border.all(color: on && !widget.flat ? Colors.white : Colors.transparent, width: 1.5),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              AnimatedContainer(
                duration: const Duration(milliseconds: 150),
                width: 20,
                height: 20,
                margin: const EdgeInsets.only(top: 1),
                decoration: BoxDecoration(
                  color: on ? Colors.white : Colors.transparent,
                  borderRadius: BorderRadius.circular(widget.multi ? 6 : 10),
                  border: Border.all(color: on ? Colors.white : A.ink3, width: 1.5),
                ),
                child: on ? const Icon(Icons.check_rounded, size: 14, color: Colors.black) : null,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text.rich(
                      TextSpan(children: [
                        TextSpan(text: widget.label),
                        if (widget.recommended)
                          const TextSpan(
                            text: '  RECOMMENDED',
                            style: TextStyle(fontSize: 9.5, fontWeight: FontWeight.w600, letterSpacing: 0.4, color: A.amber),
                          ),
                      ]),
                      maxLines: widget.lines,
                      overflow: widget.lines == null ? null : TextOverflow.ellipsis,
                      style: W.body(14, color: W.ink, weight: FontWeight.w600),
                    ),
                    if (widget.sub.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 2),
                        child: Text(
                          widget.sub,
                          maxLines: widget.subLines ?? widget.lines,
                          overflow: (widget.subLines ?? widget.lines) == null ? null : TextOverflow.ellipsis,
                          style: _Option.subStyle,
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

/// A shell command, coloured like a terminal: commands, strings, paths.
List<TextSpan> shellSpans(String text) {
  final base = A.mono(12.5);
  final out = <TextSpan>[];
  final re = RegExp(r'''(\s+)|(#[^\n]*)|('[^']*'?|"(?:\\.|[^"\\])*"?)|(&&|\|\||[|;&()]|[<>]+)|([^\s'"|;&()<>]+)''');
  var start = true;
  for (final m in re.allMatches(text)) {
    final t = m[0]!;
    Color? c;
    if (m[1] != null) {
      if (t.contains('\n')) start = true;
    } else if (m[2] != null) {
      c = A.ink3;
    } else if (m[3] != null) {
      c = A.str;
      start = false;
    } else if (m[4] != null) {
      c = A.ink3;
      start = !t.startsWith('<') && !t.startsWith('>');
    } else if (start) {
      c = A.word;
      // sudo / env / X=1 lead to the command itself.
      start = t == 'sudo' || t == 'env' || (t.contains('=') && !t.startsWith('-'));
    } else if (t == '--') {
      c = A.str;
    } else if (t.contains('/') || t.startsWith('~') || t.startsWith('.')) {
      c = A.path;
    }
    out.add(TextSpan(text: t, style: c == null ? base : base.copyWith(color: c)));
  }
  return out;
}

class _CmdBlock extends StatelessWidget {
  const _CmdBlock({required this.text, required this.shell, required this.full});
  final String text;
  final bool shell, full;

  @override
  Widget build(BuildContext context) {
    final spans = shell ? shellSpans(text) : [TextSpan(text: text, style: A.mono(12.5))];
    final body = Text.rich(TextSpan(children: spans), key: const ValueKey('ask-cmd'));
    // Over six lines it scrolls, fading at the bottom; tap for all of it.
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(color: A.well, borderRadius: BorderRadius.circular(16), border: Border.all(color: A.hair)),
      // Opening and shrinking move on the card's short spring.
      child: AskReveal(
        full: full,
        folded: 6 * 12.5 * 1.55,
        // Settled shut, it scrolls.
        shut: ConstrainedBox(
          constraints: const BoxConstraints(maxHeight: 6 * 12.5 * 1.55),
          child: ShaderMask(
            shaderCallback: (r) => const LinearGradient(
              begin: Alignment.topCenter,
              end: Alignment.bottomCenter,
              colors: [Colors.white, Colors.white, Colors.transparent],
              stops: [0, 0.8, 1],
            ).createShader(r),
            blendMode: BlendMode.dstIn,
            child: SingleChildScrollView(child: body),
          ),
        ),
        child: body,
      ),
    );
  }
}

/// An edit as a coloured diff with line numbers and +/− counts (the PC
/// sends "- ", "+ ", "  " lines and "@@ old new" where a part starts).
class AskDiff extends StatelessWidget {
  const AskDiff({super.key, required this.text, required this.file, required this.adds, required this.dels, this.full = false});
  final String text, file;
  final int adds, dels;
  final bool full;

  @override
  Widget build(BuildContext context) {
    final rows = <Widget>[];
    var (o, n) = (0, 0);
    for (final l in text.split('\n')) {
      if (l.isEmpty) continue;
      if (l.startsWith('@@ ')) {
        final p = l.substring(3).split(' ');
        o = (int.tryParse(p.first) ?? 1) - 1;
        n = (int.tryParse(p.length > 1 ? p[1] : p.first) ?? 1) - 1;
        if (rows.isNotEmpty) rows.add(Padding(padding: const EdgeInsets.symmetric(horizontal: 12), child: Text('⋯', style: A.mono(12, color: A.ink3, height: 1.6))));
        continue;
      }
      final k = l[0];
      final t = l.length > 2 ? l.substring(2) : '';
      final num = switch (k) {
        '-' => ++o,
        '+' => ++n,
        _ => (++o, ++n).$2,
      };
      final (bg, fg) = switch (k) {
        '+' => (const Color(0x1F32D74B), const Color(0xFFB7F0C1)),
        '-' => (const Color(0x1FFF6961), const Color(0xFFFFC2BD)),
        _ => (Colors.transparent, const Color(0xFFE8E8EA)),
      };
      rows.add(Container(
        color: bg,
        padding: const EdgeInsets.symmetric(horizontal: 12),
        child: Row(
          children: [
            SizedBox(width: 30, child: Text('$num', style: A.mono(12, color: A.ink3, height: 1.6))),
            Expanded(child: Text('${k == ' ' ? ' ' : k} $t', maxLines: 1, softWrap: false, overflow: TextOverflow.clip, style: A.mono(12, color: fg, height: 1.6))),
          ],
        ),
      ));
    }
    return Container(
      key: const ValueKey('ask-diff'),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(color: A.well, borderRadius: BorderRadius.circular(16), border: Border.all(color: A.hair)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
            decoration: const BoxDecoration(border: Border(bottom: BorderSide(color: A.hair))),
            child: Row(
              children: [
                Expanded(child: Text(file, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: A.ink2))),
                Text.rich(
                  TextSpan(children: [
                    TextSpan(text: '+$adds', style: const TextStyle(color: A.green, fontWeight: FontWeight.w700)),
                    const TextSpan(text: ' '),
                    TextSpan(text: '−$dels', style: const TextStyle(color: A.red, fontWeight: FontWeight.w700)),
                    TextSpan(text: full ? ' · tap to shrink' : ' · tap to see all'),
                  ]),
                  style: W.body(12, color: A.ink2),
                ),
              ],
            ),
          ),
          // "Tap to see all" / "tap to shrink" move on the card's short
          // spring instead of snapping.
          // (Its height alone springs: the card's width springs with it,
          // and the rows follow that at once.)
          AskReveal(
            full: full,
            folded: 4 * 12 * 1.6 + 8,
            child: Padding(padding: const EdgeInsets.symmetric(vertical: 4), child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: rows)),
          ),
        ],
      ),
    );
  }
}

/// A plan's markdown: headings, lists, code, bold. Small on purpose
/// (plans are short documents; no package for this).
class PlanMarkdown extends StatelessWidget {
  const PlanMarkdown(this.text, {super.key});
  final String text;

  static final _inline = RegExp(r'`([^`]+)`|\*\*([^*]+)\*\*|__([^_]+)__');

  TextSpan _spans(String s, TextStyle base) {
    final out = <InlineSpan>[];
    var at = 0;
    for (final m in _inline.allMatches(s)) {
      if (m.start > at) out.add(TextSpan(text: s.substring(at, m.start)));
      if (m[1] != null) {
        out.add(TextSpan(text: m[1], style: A.mono(11.5, color: A.amber, height: 1.4)));
      } else {
        out.add(TextSpan(text: m[2] ?? m[3], style: const TextStyle(color: W.ink, fontWeight: FontWeight.w600)));
      }
      at = m.end;
    }
    if (at < s.length) out.add(TextSpan(text: s.substring(at)));
    return TextSpan(style: base, children: out);
  }

  @override
  Widget build(BuildContext context) {
    final base = W.body(13, color: A.ink2).copyWith(height: 1.45);
    final out = <Widget>[];
    final code = <String>[];
    var inCode = false;
    for (final raw in text.split('\n')) {
      if (raw.trimLeft().startsWith('```')) {
        if (inCode) {
          out.add(Container(
            margin: const EdgeInsets.symmetric(vertical: 4),
            padding: const EdgeInsets.all(8),
            decoration: BoxDecoration(color: A.raised, borderRadius: BorderRadius.circular(10)),
            child: Text(code.join('\n'), style: A.mono(11.5, color: const Color(0xFFE8E8EA), height: 1.45)),
          ));
          code.clear();
        }
        inCode = !inCode;
        continue;
      }
      if (inCode) {
        code.add(raw);
        continue;
      }
      final l = raw.trimRight();
      final h = RegExp(r'^(#{1,6})\s+(.*)$').firstMatch(l);
      final bullet = RegExp(r'^(\s*)[-*+]\s+(.*)$').firstMatch(l);
      final num = RegExp(r'^(\s*)(\d+)[.)]\s+(.*)$').firstMatch(l);
      if (l.isEmpty) {
        out.add(const SizedBox(height: 6));
      } else if (h != null) {
        out.add(Padding(
          padding: EdgeInsets.only(top: out.isEmpty ? 0 : 6, bottom: 4),
          child: Text.rich(_spans(h[2]!, W.title(h[1]!.length <= 1 ? 15 : 14))),
        ));
      } else if (bullet != null || num != null) {
        final indent = ((bullet ?? num)![1]!.length / 2).floor() * 14.0;
        final mark = bullet != null ? '•' : '${num![2]}.';
        out.add(Padding(
          padding: EdgeInsets.only(left: indent, top: 2, bottom: 2),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(width: 20, child: Text(mark, style: base.copyWith(color: A.ink3))),
              Expanded(child: Text.rich(_spans(bullet != null ? bullet[2]! : num![3]!, base))),
            ],
          ),
        ));
      } else {
        out.add(Text.rich(_spans(l, base)));
      }
    }
    if (code.isNotEmpty) out.add(Text(code.join('\n'), style: A.mono(11.5)));
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: out);
  }
}

/// Opens [child] from its first [folded] dp to all of it, and back, on the
/// card's short spring. Only the height moves: AnimatedSize would also
/// chase the width, and while the card widens (to see all) it gives up and
/// snaps. Settled shut, [shut] stands in if given (a block that scrolls).
class AskReveal extends StatefulWidget {
  const AskReveal({super.key, required this.full, required this.folded, required this.child, this.shut});
  final bool full;
  final double folded;
  final Widget child;
  final Widget? shut;

  @override
  State<AskReveal> createState() => _AskRevealState();
}

class _AskRevealState extends State<AskReveal> with SingleTickerProviderStateMixin {
  late final _t = AnimationController(vsync: this, duration: AskSpring.duration, value: widget.full ? 1 : 0);

  @override
  void didUpdateWidget(AskReveal old) {
    super.didUpdateWidget(old);
    if (old.full != widget.full) _t.animateTo(widget.full ? 1 : 0, curve: const AskSpring());
  }

  @override
  void dispose() {
    _t.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _t,
    builder: (context, _) {
      if (widget.shut != null && !widget.full && !_t.isAnimating && _t.value == 0) return widget.shut!;
      // A preview taller than the screen springs toward the screen's
      // height (the card stops there), so the move takes the whole spring.
      return _Reveal(t: _t.value, folded: widget.folded, cap: _t.isAnimating ? MediaQuery.sizeOf(context).height : double.infinity, child: widget.child);
    },
  );
}

class _Reveal extends SingleChildRenderObjectWidget {
  const _Reveal({required this.t, required this.folded, required this.cap, super.child});
  final double t, folded, cap;

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderReveal(t, folded, cap);

  @override
  void updateRenderObject(BuildContext context, _RenderReveal r) => r
    ..t = t
    ..folded = folded
    ..cap = cap;
}

class _RenderReveal extends RenderProxyBox {
  _RenderReveal(this._t, this._folded, this._cap);
  double _t, _folded, _cap;
  double _full = 0;

  set cap(double v) {
    if (v == _cap) return;
    _cap = v;
    markNeedsLayout();
  }

  set t(double v) {
    if (v == _t) return;
    _t = v;
    markNeedsLayout();
  }

  set folded(double v) {
    if (v == _folded) return;
    _folded = v;
    markNeedsLayout();
  }

  @override
  void performLayout() {
    final c = child;
    if (c == null) {
      size = constraints.smallest;
      return;
    }
    c.layout(constraints.copyWith(minHeight: 0, maxHeight: double.infinity), parentUsesSize: true);
    _full = c.size.height;
    final shut = _full < _folded ? _full : _folded;
    final to = _full < _cap ? _full : (_cap < shut ? shut : _cap);
    final h = shut + (to - shut) * _t;
    size = constraints.constrain(Size(c.size.width, h < 0 ? 0 : h));
  }

  @override
  double computeMinIntrinsicHeight(double width) => _h(super.computeMinIntrinsicHeight(width));

  @override
  double computeMaxIntrinsicHeight(double width) => _h(super.computeMaxIntrinsicHeight(width));

  double _h(double full) {
    final shut = full < _folded ? full : _folded;
    return shut + (full - shut) * _t.clamp(0, 1);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    if (child == null) return;
    if (size.height < _full) {
      _clip.layer = context.pushClipRect(needsCompositing, offset, Offset.zero & size, super.paint, oldLayer: _clip.layer);
    } else {
      _clip.layer = null;
      super.paint(context, offset);
    }
  }

  final _clip = LayerHandle<ClipRectLayer>();

  @override
  void dispose() {
    _clip.layer = null;
    super.dispose();
  }
}
