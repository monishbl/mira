// AI agents asking something (a permission prompt, a question, a plan to
// approve), answered from the phone. The PC waits about two minutes; after
// that, or with "Open on PC", the terminal asks as usual.

import 'dart:async';

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'wsheets.dart' show showBigCard;

/// The deck the pop-up layer follows (it sits above every route, the
/// screensaver too, so it can't find the deck through the tree).
final askHost = ValueNotifier<DeckState?>(null);

/// The answer card for one ask.
class AgentAskCard extends StatefulWidget {
  const AgentAskCard({super.key, required this.state, required this.ask, this.onHide, this.more = 0});
  final DeckState state;
  final Map<String, dynamic> ask;

  /// Put it away (pop-up only).
  final VoidCallback? onHide;

  /// How many more are waiting behind this one.
  final int more;

  @override
  State<AgentAskCard> createState() => _AgentAskCardState();
}

class _AgentAskCardState extends State<AgentAskCard> {
  /// Picked labels per question; typed answers per question.
  final Map<String, Set<String>> _picked = {};
  final Map<String, TextEditingController> _typed = {};
  Timer? _tick;

  Map<String, dynamic> get a => widget.ask;
  String get id => a['id'] as String;
  List<Map<String, dynamic>> get _questions => [for (final q in (a['questions'] as List? ?? const [])) Map<String, dynamic>.from(q)];

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => mounted ? setState(() {}) : null);
  }

  @override
  void dispose() {
    _tick?.cancel();
    for (final c in _typed.values) {
      c.dispose();
    }
    super.dispose();
  }

  void _send(Object answer) {
    Fb.click();
    widget.state.answerAsk(id, answer);
  }

  /// Seconds until the terminal takes over (from when it reached the phone,
  /// so the two clocks needn't agree).
  int get _left {
    final total = ((a['until'] as num? ?? 0) - (a['since'] as num? ?? 0)).toInt();
    final got = widget.state.askGot[id] ?? DateTime.now().millisecondsSinceEpoch;
    return (total - (DateTime.now().millisecondsSinceEpoch - got) ~/ 1000).clamp(0, total);
  }

  String? _answerOf(Map<String, dynamic> q) {
    final text = _typed[q['question']]?.text.trim() ?? '';
    if (text.isNotEmpty) return text;
    final p = _picked[q['question']];
    return p == null || p.isEmpty ? null : p.join(', ');
  }

  void _sendAnswers() {
    final qs = _questions;
    final answers = [for (final q in qs) [q['question'] as String, _answerOf(q) ?? '']];
    _send({'Answers': answers});
  }

  @override
  Widget build(BuildContext context) {
    final kind = a['kind'] as String? ?? 'permission';
    final (icon, color) = switch (kind) {
      'question' => (Icons.help_outline_rounded, W.blue),
      'plan' => (Icons.checklist_rounded, W.purple),
      _ => (Icons.shield_outlined, W.orange),
    };
    final project = '${a['project'] ?? ''}';
    final left = _left;
    final preview = '${a['preview'] ?? ''}';
    return Container(
      padding: const EdgeInsets.all(16),
      decoration: ShapeDecoration(
        color: const Color(0xFF1C1C1F),
        shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(26), side: BorderSide(color: color.withValues(alpha: 0.45))),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Container(
                width: 30,
                height: 30,
                decoration: ShapeDecoration(color: color, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(8))),
                child: Icon(icon, size: 18, color: Colors.white),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  [if (project.isNotEmpty) project, 'Claude Code', if (widget.more > 0) '+${widget.more} more'].join(' · ').toUpperCase(),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: W.eyebrow(11),
                ),
              ),
              Text(left >= 60 ? '${left ~/ 60}:${(left % 60).toString().padLeft(2, '0')}' : '${left}s', style: W.body(12, color: W.ink3)),
              if (widget.onHide != null)
                IconButton(
                  key: const ValueKey('ask-hide'),
                  visualDensity: VisualDensity.compact,
                  onPressed: () {
                    Fb.tick();
                    widget.onHide!();
                  },
                  icon: const Icon(Icons.close_rounded, color: W.ink3, size: 20),
                ),
            ],
          ),
          const SizedBox(height: 10),
          Text('${a['title'] ?? ''}', maxLines: 2, overflow: TextOverflow.ellipsis, style: W.title(18)),
          if (kind == 'permission' && '${a['tool']}'.isNotEmpty)
            Padding(padding: const EdgeInsets.only(top: 2), child: Text('${a['tool']}', style: W.body(13, color: W.ink3))),
          if (preview.isNotEmpty) ...[
            const SizedBox(height: 10),
            _Preview(text: preview, diff: kind == 'permission'),
          ],
          if (kind == 'question') ...[for (final q in _questions) _question(q)],
          const SizedBox(height: 14),
          ..._buttons(kind),
        ],
      ),
    );
  }

  Widget _question(Map<String, dynamic> q) {
    final text = q['question'] as String;
    final multi = q['multi'] == true;
    // One single-choice question: a tap is the answer.
    final instant = !multi && _questions.length == 1;
    final picked = _picked.putIfAbsent(text, () => {});
    final typed = _typed.putIfAbsent(text, () => TextEditingController());
    return Padding(
      padding: const EdgeInsets.only(top: 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if ('${q['header']}'.isNotEmpty) Text('${q['header']}'.toUpperCase(), style: W.eyebrow(10.5)),
          Text(text, style: W.body(15, color: W.ink, weight: FontWeight.w500)),
          const SizedBox(height: 8),
          for (final o in (q['options'] as List? ?? const []))
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: _Choice(
                key: ValueKey('ask-opt-${o['label']}'),
                label: '${o['label']}',
                sub: '${o['description'] ?? ''}',
                on: picked.contains(o['label']),
                onTap: () {
                  final l = '${o['label']}';
                  if (instant) return _send({'Answers': [[text, l]]});
                  Fb.tick();
                  setState(() {
                    if (multi) {
                      picked.contains(l) ? picked.remove(l) : picked.add(l);
                    } else {
                      picked
                        ..clear()
                        ..add(l);
                    }
                    typed.clear();
                  });
                },
              ),
            ),
          // Claude Code always lets you type your own answer.
          TextField(
            key: ValueKey('ask-text-$text'),
            controller: typed,
            style: W.body(15, color: W.ink),
            textInputAction: TextInputAction.send,
            onChanged: (_) => setState(() {}),
            onSubmitted: (_) => _answerOf(q) != null && _questions.every((x) => _answerOf(x) != null) ? _sendAnswers() : null,
            decoration: InputDecoration(
              isDense: true,
              hintText: 'Or type an answer',
              hintStyle: W.body(15, color: W.ink4),
              filled: true,
              fillColor: W.row,
              border: OutlineInputBorder(borderRadius: BorderRadius.circular(14), borderSide: BorderSide.none),
            ),
          ),
        ],
      ),
    );
  }

  List<Widget> _buttons(String kind) {
    final pc = _Button(key: const ValueKey('ask-pc'), label: 'Open on PC', icon: Icons.desktop_windows_rounded, onTap: () => _send('OpenOnPc'));
    Widget row(List<Widget> c) => Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Row(children: [for (final (i, w) in c.indexed) ...[if (i > 0) const SizedBox(width: 8), Expanded(child: w)]]),
    );
    switch (kind) {
      case 'question':
        final ready = _questions.every((q) => _answerOf(q) != null);
        final instant = _questions.length == 1 && _questions.first['multi'] != true;
        return [
          if (!instant || (_typed.values.any((c) => c.text.trim().isNotEmpty)))
            row([_Button(key: const ValueKey('ask-send'), label: 'Send', primary: true, onTap: ready ? _sendAnswers : null)]),
          row([_Button(key: const ValueKey('ask-skip'), label: 'Skip', onTap: () => _send('Deny')), pc]),
        ];
      case 'plan':
        return [
          row([
            _Button(key: const ValueKey('ask-keep'), label: 'Keep planning', onTap: () => _send('KeepPlanning')),
            _Button(key: const ValueKey('ask-approve'), label: 'Approve', primary: true, onTap: () => _send('Approve')),
          ]),
          row([pc]),
        ];
      default:
        return [
          row([
            _Button(key: const ValueKey('ask-deny'), label: 'Deny', danger: true, onTap: () => _send('Deny')),
            _Button(key: const ValueKey('ask-allow'), label: 'Allow', primary: true, onTap: () => _send('Allow')),
          ]),
          row([
            if (a['can_always'] == true) _Button(key: const ValueKey('ask-always'), label: 'Always allow', onTap: () => _send('AlwaysAllow')),
            pc,
          ]),
        ];
    }
  }
}

/// The command / diff / plan, monospace, scrolling when long.
class _Preview extends StatelessWidget {
  const _Preview({required this.text, required this.diff});
  final String text;
  final bool diff;

  @override
  Widget build(BuildContext context) {
    final mono = TextStyle(fontFamily: W.mono, fontSize: 12.5, height: 1.35, color: W.ink2);
    return ConstrainedBox(
      constraints: const BoxConstraints(maxHeight: 220),
      child: Container(
        padding: const EdgeInsets.all(10),
        decoration: BoxDecoration(color: Colors.black.withValues(alpha: 0.35), borderRadius: BorderRadius.circular(14)),
        child: SingleChildScrollView(
          child: Text.rich(
            TextSpan(children: [
              for (final l in text.split('\n'))
                TextSpan(
                  text: '$l\n',
                  style: diff && l.startsWith('+ ')
                      ? mono.copyWith(color: W.green)
                      : diff && l.startsWith('- ')
                      ? mono.copyWith(color: W.red)
                      : mono,
                ),
            ]),
          ),
        ),
      ),
    );
  }
}

class _Choice extends StatelessWidget {
  const _Choice({super.key, required this.label, required this.sub, required this.on, required this.onTap});
  final String label, sub;
  final bool on;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: onTap,
    child: AnimatedContainer(
      duration: W.quick,
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: on ? W.blue.withValues(alpha: 0.22) : W.row,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: on ? W.blue : Colors.transparent),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(label, style: W.body(15, color: W.ink, weight: FontWeight.w600)),
          if (sub.isNotEmpty) Text(sub, style: W.body(12.5, color: W.ink3)),
        ],
      ),
    ),
  );
}

class _Button extends StatelessWidget {
  const _Button({super.key, required this.label, this.icon, required this.onTap, this.primary = false, this.danger = false});
  final String label;
  final IconData? icon;
  final VoidCallback? onTap;
  final bool primary, danger;

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: onTap,
    child: AnimatedOpacity(
      duration: W.quick,
      opacity: onTap == null ? 0.4 : 1,
      child: Container(
        height: 46,
        alignment: Alignment.center,
        decoration: ShapeDecoration(
          color: primary ? Colors.white : W.raised,
          shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14)),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (icon != null) ...[Icon(icon, size: 17, color: primary ? Colors.black : W.ink2), const SizedBox(width: 6)],
            Text(
              label,
              style: W.body(15, color: primary ? Colors.black : (danger ? W.red : W.ink), weight: FontWeight.w600),
            ),
          ],
        ),
      ),
    ),
  );
}

/// Opens the oldest ask (or the one with [id]) as a big card; used by the
/// AI widget's "needs an answer" strip.
Future<void> showAsk(BuildContext context, DeckState state, [String? id]) => showBigCard<void>(
  context,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final asks = state.agentAsks;
      final a = asks.where((x) => x['id'] == id).firstOrNull ?? asks.firstOrNull;
      if (a == null) {
        // Answered (here or anywhere): close.
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (context.mounted) Navigator.of(context).maybePop();
        });
        return const SizedBox.shrink();
      }
      return SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: AgentAskCard(key: ValueKey(a['id']), state: state, ask: a, more: asks.length - 1),
      );
    },
  ),
);

/// The AI widget's attention strip: "Claude needs an answer".
class AskStrip extends StatelessWidget {
  const AskStrip({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final asks = state.agentAsks;
    if (asks.isEmpty) return const SizedBox.shrink();
    final first = asks.first;
    return GestureDetector(
      key: const ValueKey('ask-strip'),
      behavior: HitTestBehavior.opaque,
      onTap: () => showAsk(context, state),
      child: Container(
        margin: const EdgeInsets.only(bottom: 10),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
        decoration: BoxDecoration(color: W.orange.withValues(alpha: 0.2), borderRadius: BorderRadius.circular(14), border: Border.all(color: W.orange.withValues(alpha: 0.6))),
        child: Row(
          children: [
            const Icon(Icons.notifications_active_rounded, color: W.orange, size: 18),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                asks.length == 1 ? '${first['title']} · ${first['project']}' : '${asks.length} answers needed',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: W.body(13.5, color: W.ink, weight: FontWeight.w600),
              ),
            ),
            Text('Answer', style: W.body(13.5, color: W.orange, weight: FontWeight.w700)),
          ],
        ),
      ),
    );
  }
}

/// The pop-up: the oldest unanswered ask, over whatever is showing.
class AgentAskLayer extends StatelessWidget {
  const AgentAskLayer({super.key});

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<DeckState?>(
    valueListenable: askHost,
    builder: (context, state, _) => state == null
        ? const SizedBox.shrink()
        : ListenableBuilder(
            listenable: state,
            builder: (context, _) {
              final shown = state.asksPopUp ? state.agentAsks.where((a) => !state.asksHidden.contains(a['id'])).toList() : const <Map<String, dynamic>>[];
              final a = shown.firstOrNull;
              final mq = MediaQuery.of(context);
              return AnimatedSwitcher(
                duration: W.medium,
                switchInCurve: W.ease,
                transitionBuilder: (child, t) => FadeTransition(
                  opacity: t,
                  child: SlideTransition(position: Tween(begin: const Offset(0, -0.08), end: Offset.zero).animate(t), child: child),
                ),
                child: a == null
                    ? const SizedBox.shrink(key: ValueKey('none'))
                    // Its own Overlay and Material: this sits above the
                    // Navigator, and the text field needs both.
                    : Overlay.wrap(
                        key: const ValueKey('ask-layer'),
                        child: Material(
                          type: MaterialType.transparency,
                          child: Stack(
                        children: [
                          const Positioned.fill(child: ModalBarrier(color: Color(0x99000000), dismissible: false)),
                          Positioned.fill(
                            child: Padding(
                              padding: EdgeInsets.fromLTRB(12 + mq.padding.left, 10 + mq.padding.top, 12 + mq.padding.right, 10 + mq.viewInsets.bottom),
                              child: Align(
                                alignment: Alignment.topCenter,
                                child: ConstrainedBox(
                                  constraints: const BoxConstraints(maxWidth: 620),
                                  child: SingleChildScrollView(
                                    child: AgentAskCard(
                                      key: ValueKey(a['id']),
                                      state: state,
                                      ask: a,
                                      more: shown.length - 1,
                                      onHide: () => state.hideAsk(a['id'] as String),
                                    ),
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ],
                      ),
                        ),
                      ),
              );
            },
          ),
  );
}
