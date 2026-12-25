// A PC notification opened on the phone: its text, and what the PC says can
// be done with it from here (`NotifControls`): its buttons, a typed reply,
// dismissing it. Only what really works on that PC is shown.

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'voice.dart';
import 'wsheets.dart' show WGroup, WSheet, showCard;

Future<void> showNotification(BuildContext context, DeckState state, Map<String, dynamic> n) =>
    showCard<void>(context, builder: (_) => _NotifCard(state: state, n: n));

class _NotifCard extends StatefulWidget {
  const _NotifCard({required this.state, required this.n});
  final DeckState state;
  final Map<String, dynamic> n;
  @override
  State<_NotifCard> createState() => _NotifCardState();
}

class _NotifCardState extends State<_NotifCard> {
  final _reply = TextEditingController();

  @override
  void dispose() {
    _reply.dispose();
    super.dispose();
  }

  void _act(Map c, String act, [String text = '']) {
    if (widget.state.refused()) return;
    Fb.click();
    widget.state.actOnNotification(c, act, text);
    Navigator.pop(context);
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final n = widget.n;
      final c = widget.state.controlOf(n);
      final buttons = ((c?['buttons'] as List?) ?? const []).cast<Map>();
      return WSheet(
        title: '${n['title']}',
        subtitle: '${n['app']}',
        action: c == null
            ? null
            : TextButton(onPressed: () => _act(c, 'dismiss'), child: const Text('Dismiss')),
        children: [
          if ('${n['body']}'.isNotEmpty)
            Padding(padding: const EdgeInsets.fromLTRB(4, 0, 4, 12), child: Text('${n['body']}', style: W.body(15.5, color: W.ink))),
          if (c != null && buttons.isNotEmpty)
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final b in buttons)
                  FilledButton(
                    onPressed: () => _act(c, '${b['key']}'),
                    style: FilledButton.styleFrom(backgroundColor: W.control, foregroundColor: W.ink),
                    child: Text('${b['label']}'),
                  ),
              ],
            ),
          if (c != null && c['reply'] == true) ...[
            const SizedBox(height: 12),
            WGroup(
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(14, 4, 8, 4),
                  child: Row(
                    children: [
                      Expanded(
                        child: TextField(
                          key: const ValueKey('notif-reply'),
                          controller: _reply,
                          minLines: 1,
                          maxLines: 3,
                          style: W.body(15.5, color: W.ink),
                          decoration: InputDecoration(border: InputBorder.none, hintText: 'Reply', hintStyle: W.body(15.5, color: W.ink3)),
                        ),
                      ),
                      const SizedBox(width: 8),
                      MicButton(state: widget.state, controller: _reply, size: 44),
                      const SizedBox(width: 8),
                      IconButton.filled(
                        tooltip: 'Send',
                        style: IconButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
                        onPressed: () => _reply.text.trim().isEmpty ? null : _act(c, 'reply', _reply.text.trim()),
                        icon: const Icon(Icons.arrow_upward_rounded),
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ],
          if (c == null)
            Padding(padding: const EdgeInsets.fromLTRB(4, 0, 4, 4), child: Text('Not showing on the PC any more, or the PC can’t change it from here.', style: W.body(13, color: W.ink3))),
        ],
      );
    },
  );
}
