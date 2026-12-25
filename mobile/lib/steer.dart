// Working with AI sessions on the PC: send the next message, stop, start a
// task. Shown only when the PC's user switched it on in the panel. What a
// session can take comes from the PC (AiSteering); nothing is guessed here.

import 'package:flutter/material.dart';

import 'ai_screen.dart' show openAiSession;
import 'ask_layer.dart' show openAsks;
import 'deck_state.dart';
import 'theme.dart';
import 'voice.dart';
import 'wsheets.dart' show WGroup, WSheet, showCard;

String aiToolName(String tool) => switch (tool) {
  'claude' => 'Claude Code',
  'opencode' => 'OpenCode',
  _ => tool,
};

/// A tap on a list row that the phone handles itself: `ask:<id>` opens the
/// waiting questions, `ai:<session>` that session. False: it's the PC's.
bool openRow(BuildContext context, DeckState state, String tap) {
  if (tap.startsWith('ask:')) {
    if (!state.agentAsks.any((a) => 'ask:${a['id']}' == tap)) return false;
    openAsks(context);
    return true;
  }
  if (tap.startsWith('person:')) {
    final p = tap.split(':');
    if (p.length != 4) return false;
    final row = ((state.feeds['discord']?['items'] as List?) ?? const []).cast<Map>().where((i) => i['tap'] == tap).firstOrNull;
    showCard<void>(context, builder: (_) => _PersonCard(state: state, id: p[1], name: '${row?['title'] ?? 'Voice'}', volume: double.tryParse(p[2]) ?? 100, hushed: p[3] == '1'));
    return true;
  }
  if (!tap.startsWith('ai:')) return false;
  final id = tap.substring(3);
  final known = ((state.ai?['sessions'] as List?) ?? const []).any((s) => (s as Map)['id'] == id);
  if (known) {
    openAiSession(context, state, id);
  } else {
    showSteerCard(context, state, id);
  }
  return true;
}

/// How loud one person in the Discord call is, for you only.
class _PersonCard extends StatefulWidget {
  const _PersonCard({required this.state, required this.id, required this.name, required this.volume, required this.hushed});
  final DeckState state;
  final String id, name;
  final double volume;
  final bool hushed;
  @override
  State<_PersonCard> createState() => _PersonCardState();
}

class _PersonCardState extends State<_PersonCard> {
  late double _v = widget.volume.clamp(0, 200);
  late bool _hushed = widget.hushed;

  @override
  Widget build(BuildContext context) => WSheet(
    title: widget.name,
    subtitle: 'Only what you hear changes',
    children: [
      Row(
        children: [
          Expanded(
            child: Slider(
              value: _v,
              max: 200,
              divisions: 40,
              label: '${_v.round()} %',
              onChanged: (v) => setState(() => _v = v),
              onChangeEnd: (v) => widget.state.feedTap('discord', 'volume:${widget.id}:${v.round()}'),
            ),
          ),
          SizedBox(width: 56, child: Text('${_v.round()} %', textAlign: TextAlign.right, style: W.body(15, color: W.ink))),
        ],
      ),
      SwitchListTile(
        title: Text('Silence for me', style: W.body(15, color: W.ink)),
        value: _hushed,
        onChanged: (on) {
          setState(() => _hushed = on);
          widget.state.feedTap('discord', 'hush:${widget.id}:${on ? 1 : 0}');
        },
      ),
    ],
  );
}

/// A session without a detail page of its own (OpenCode).
Future<void> showSteerCard(BuildContext context, DeckState state, String id) => showCard<void>(
  context,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final t = state.steerTarget(id);
      return WSheet(
        title: t == null ? 'AI session' : '${t['title']}',
        subtitle: t == null ? null : aiToolName('${t['tool']}'),
        children: [
          if (t != null)
            SteerBar(state: state, id: id)
          else
            Padding(
              padding: const EdgeInsets.all(12),
              child: Text(
                state.steering?['on'] == true
                    ? 'This session isn’t open on the PC any more.'
                    : 'To write to it from here, switch on “Work with AI from the phone” in Mira’s panel on the PC (Apps & services → AI & coding).',
                style: W.body(14, color: W.ink2),
              ),
            ),
        ],
      );
    },
  ),
);

/// The message line of a session, with Stop while it works. Nothing at all
/// when the PC doesn't offer it.
class SteerBar extends StatefulWidget {
  const SteerBar({super.key, required this.state, required this.id});
  final DeckState state;
  final String id;
  @override
  State<SteerBar> createState() => _SteerBarState();
}

class _SteerBarState extends State<SteerBar> {
  final _text = TextEditingController();
  bool _busy = false;
  String _note = '';
  bool _bad = false;

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  Future<void> _do(String op) async {
    final text = _text.text.trim();
    if (_busy || (op == 'send' && text.isEmpty)) return;
    setState(() {
      _busy = true;
      _note = '';
    });
    final (ok, said) = await widget.state.aiSteer(op, widget.id, op == 'send' ? text : '');
    if (!mounted) return;
    setState(() {
      _busy = false;
      _bad = !ok;
      _note = said;
      // Kept when it failed: nobody types it twice.
      if (ok && op == 'send') _text.clear();
    });
    widget.state.requestAiDetail(widget.id);
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final t = widget.state.steerTarget(widget.id);
      if (t == null) return const SizedBox.shrink();
      final send = t['send'] == true, stop = t['stop'] == true;
      final why = '${t['why'] ?? ''}';
      final note = _note.isNotEmpty ? _note : why;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (note.isNotEmpty)
            Padding(
              padding: const EdgeInsets.fromLTRB(4, 0, 4, 6),
              child: Text(note, style: W.body(12.5, color: _note.isNotEmpty && _bad ? W.orange : W.ink2)),
            ),
          // One tap puts the words in the box; Send still sends them.
          // (Not above a keyboard: there's little room there.)
          if (send && !_busy && MediaQuery.viewInsetsOf(context).bottom == 0 && MediaQuery.sizeOf(context).height >= 340)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (final (name, words) in _kAsks)
                      Padding(
                        padding: const EdgeInsets.only(right: 8),
                        child: ActionChip(label: Text(name), onPressed: () => _text.text = words),
                      ),
                  ],
                ),
              ),
            ),
          if (send || stop)
            LayoutBuilder(
              builder: (context, box) {
                final field = DecoratedBox(
                  decoration: BoxDecoration(color: W.control, borderRadius: BorderRadius.circular(18)),
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 14),
                    child: TextField(
                      key: const ValueKey('steer-text'),
                      controller: _text,
                      minLines: 1,
                      // A phone on its side has little left above the keyboard.
                      maxLines: MediaQuery.sizeOf(context).height < 500 ? 2 : 4,
                      textCapitalization: TextCapitalization.sentences,
                      style: W.body(15, color: W.ink),
                      decoration: InputDecoration(border: InputBorder.none, hintText: 'Message', hintStyle: W.body(15, color: W.ink3)),
                    ),
                  ),
                );
                final buttons = [
                  if (send && !_busy) ...[MicButton(state: widget.state, controller: _text), const SizedBox(width: 8)],
                  if (stop) _Round(label: 'Stop', icon: Icons.stop_rounded, color: W.red, onTap: _busy ? null : () => _do('stop')),
                  if (stop && send) const SizedBox(width: 8),
                  if (send)
                    _busy
                        ? const SizedBox.square(dimension: 48, child: Padding(padding: EdgeInsets.all(13), child: CircularProgressIndicator(strokeWidth: 2.5)))
                        : _Round(label: 'Send', icon: Icons.arrow_upward_rounded, color: Colors.white, onTap: () => _do('send')),
                ];
                // A narrow card (portrait): the buttons go below.
                if (send && box.maxWidth < 280) {
                  return Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [field, const SizedBox(height: 8), Row(mainAxisAlignment: MainAxisAlignment.end, children: buttons)],
                  );
                }
                return Row(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [if (send) Expanded(child: field) else const Spacer(), const SizedBox(width: 8), ...buttons],
                );
              },
            ),
        ],
      );
    },
  );
}

const _kAsks = [
  ('What changed?', 'Summarise what you changed in this session, file by file, in a few short lines.'),
  ('Run the tests', 'Run the tests for what you changed and tell me the result.'),
  ('Commit', 'Commit the changes from this session with a clear message. Do not push.'),
  ('Open pull request', 'Commit the changes from this session, push the branch and open a pull request with a short description.'),
];

class _Round extends StatelessWidget {
  const _Round({required this.label, required this.icon, required this.color, this.onTap});
  final String label;
  final IconData icon;
  final Color color;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    label: label,
    button: true,
    onTap: onTap,
    excludeSemantics: true,
    child: Material(
      color: color,
      shape: const CircleBorder(),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap,
        child: SizedBox.square(dimension: 48, child: Icon(icon, color: color == Colors.white ? Colors.black : Colors.white)),
      ),
    ),
  );
}

/// Starts a task in one of the projects picked in the panel.
Future<void> showNewTask(BuildContext context, DeckState state) => showCard<void>(context, builder: (_) => _NewTask(state: state));

class _NewTask extends StatefulWidget {
  const _NewTask({required this.state});
  final DeckState state;
  @override
  State<_NewTask> createState() => _NewTaskState();
}

class _NewTaskState extends State<_NewTask> {
  final _text = TextEditingController();
  String? _project;
  bool _busy = false;
  String _error = '';

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  Future<void> _start(String project) async {
    if (_busy || _text.text.trim().isEmpty) return;
    setState(() {
      _busy = true;
      _error = '';
    });
    final (ok, said) = await widget.state.aiSteer('start', project, _text.text.trim());
    if (!mounted) return;
    if (ok) return Navigator.pop(context);
    setState(() {
      _busy = false;
      _error = said;
    });
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final projects = widget.state.steerProjects;
      final picked = projects.where((p) => p['id'] == _project).firstOrNull ?? projects.firstOrNull;
      return WSheet(
        title: 'New task',
        subtitle: switch (picked?['tool']) {
          'claude' => 'Asks before it acts, except for what your own rules allow',
          'opencode' => 'Follows OpenCode’s own settings: it may act without asking',
          _ => null,
        },
        action: FilledButton(
          onPressed: _busy || picked == null ? null : () => _start('${picked['id']}'),
          style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
          child: Text(_busy ? 'Starting…' : 'Start'),
        ),
        children: [
          if (_error.isNotEmpty) Padding(padding: const EdgeInsets.fromLTRB(4, 0, 4, 8), child: Text(_error, style: W.body(13, color: W.orange))),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final p in projects)
                ChoiceChip(
                  label: Text('${p['name']} · ${aiToolName('${p['tool']}')}'),
                  selected: identical(p, picked),
                  showCheckmark: false,
                  selectedColor: Colors.white,
                  backgroundColor: W.control,
                  side: BorderSide.none,
                  labelStyle: W.body(14, color: identical(p, picked) ? Colors.black : W.ink),
                  onSelected: (_) => setState(() => _project = '${p['id']}'),
                ),
            ],
          ),
          const SizedBox(height: 12),
          WGroup(
            children: [
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    Expanded(
                      child: TextField(
                        key: const ValueKey('task-text'),
                        controller: _text,
                        autofocus: true,
                        minLines: 2,
                        maxLines: 6,
                        textCapitalization: TextCapitalization.sentences,
                        style: W.body(15.5, color: W.ink),
                        decoration: InputDecoration(border: InputBorder.none, hintText: 'What should it do?', hintStyle: W.body(15.5, color: W.ink3)),
                      ),
                    ),
                    MicButton(state: widget.state, controller: _text),
                  ],
                ),
              ),
            ],
          ),
        ],
      );
    },
  );
}
