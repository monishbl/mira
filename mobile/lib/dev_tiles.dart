// Dev tools on the phone: a tile per dev task (start/stop + state), and
// the sheet with a task's / container's / service's controls and its last
// ~200 log lines (follows live while open).

import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'tiles.dart';
import 'morph.dart' show showSheet;
import 'zoom_morph.dart' show laidFor;

/// Feeds whose rows are dev targets (taps carry `toggle:<source>`).
bool isDevFeed(String id) => id.startsWith('dev:') || id.startsWith('task:');

/// `task:…` / `docker:…` / `service:…` from a row's `toggle:<source>` tap.
String? devSource(Map item) {
  final tap = item['tap'] as String?;
  return tap != null && tap.startsWith('toggle:') ? tap.substring(7) : null;
}

/// The feed row for a source (live state for the sheet).
Map? devItem(DeckState s, String source) {
  for (final f in s.feeds.values) {
    for (final i in ((f['items'] as List?) ?? const []).cast<Map>()) {
      if (i['tap'] == 'toggle:$source') return i;
    }
  }
  return null;
}

bool _isRunning(Map? item) {
  final t = item?['trailing'] as String? ?? '';
  return t == 'running' || t == 'restarting' || (item?['accent'] == 'green');
}

/// One dev task: name, state, last output line, start/stop button.
/// Tapping the tile opens its log.
class TaskTile extends StatelessWidget {
  const TaskTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final id = tile.metric ?? '';
    final f = state.feeds[id];
    final item = ((f?['items'] as List?) ?? const []).cast<Map>().firstOrNull;
    final title = (f?['title'] as String?) ?? (tile.label.isNotEmpty ? tile.label : id.replaceFirst('task:', ''));
    final status = (f?['status'] as String?) ?? 'not set up';
    final running = _isRunning(item);
    final accent = accentColor(item?['accent'] as String? ?? '');
    final source = item == null ? null : devSource(item);
    final line = item?['sub'] as String? ?? '';
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: source == null ? null : () => showDevSheet(context, state, feed: id, source: source, title: title),
      child: Module(
        circle: false,
        padding: 12,
        child: LayoutBuilder(builder: (context, c) {
          final short = laidFor(context, c).height < 80;
          final btn = math.min(c.maxHeight, 56.0).clamp(32.0, 56.0);
          final button = Semantics(
            button: true,
            label: running ? 'Stop $title' : 'Start $title',
            child: Material(
              color: running ? kRed.withValues(alpha: 0.18) : kGreen.withValues(alpha: 0.18),
              shape: const CircleBorder(),
              child: InkWell(
                customBorder: const CircleBorder(),
                onTap: item?['tap'] == null
                    ? null
                    : () {
                        HapticFeedback.lightImpact();
                        state.feedTap(id, item!['tap'] as String);
                      },
                child: SizedBox.square(
                  dimension: btn,
                  child: Icon(running ? Icons.stop_rounded : Icons.play_arrow_rounded,
                      color: running ? kRed : kGreen, size: btn * 0.55),
                ),
              ),
            ),
          );
          final head = Row(children: [
            Container(width: 8, height: 8, decoration: BoxDecoration(color: accent, shape: BoxShape.circle)),
            const SizedBox(width: 8),
            Expanded(
              child: Text(title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kText, fontWeight: FontWeight.w700, fontSize: 15)),
            ),
          ]);
          final sub = Text(
            short ? status : line,
            maxLines: short ? 1 : 3,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(color: kMuted, fontSize: 12, fontFamily: short ? null : 'monospace'),
          );
          return Row(children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisAlignment: short ? MainAxisAlignment.center : MainAxisAlignment.start,
                children: [
                  head,
                  if (!short) ...[
                    const SizedBox(height: 2),
                    Text(status, style: TextStyle(color: accent == kMuted ? kMuted : accent, fontSize: 12, fontWeight: FontWeight.w600)),
                    const SizedBox(height: 6),
                    Expanded(child: sub),
                  ] else
                    sub,
                ],
              ),
            ),
            const SizedBox(width: 8),
            button,
          ]);
        }),
      ),
    );
  }
}

/// Controls and live log for a dev target.
Future<void> showDevSheet(BuildContext context, DeckState state,
        {required String feed, required String source, required String title}) =>
    showSheet(
      context,
      scrollControlled: true,
      handle: false,
      builder: (_) => FractionallySizedBox(
        heightFactor: 0.85,
        child: DevSheet(state: state, feed: feed, source: source, title: title),
      ),
    );

class DevSheet extends StatefulWidget {
  const DevSheet({super.key, required this.state, required this.feed, required this.source, required this.title});
  final DeckState state;
  final String feed, source, title;
  @override
  State<DevSheet> createState() => _DevSheetState();
}

class _DevSheetState extends State<DevSheet> {
  @override
  void initState() {
    super.initState();
    widget.state.requestLogs(widget.source);
  }

  @override
  void dispose() {
    widget.state.stopLogs();
    super.dispose();
  }

  void _op(String op) {
    HapticFeedback.lightImpact();
    widget.state.feedTap(widget.feed, '$op:${widget.source}');
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    return SafeArea(
      top: false,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(18, 10, 18, 12),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Center(
            child: Container(
                width: 36, height: 5, decoration: BoxDecoration(color: kTileHi, borderRadius: BorderRadius.circular(3))),
          ),
          const SizedBox(height: 12),
          ListenableBuilder(
            listenable: s,
            builder: (context, _) {
              final item = devItem(s, widget.source);
              final running = _isRunning(item);
              final kind = widget.source.split(':').first;
              return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Row(children: [
                  Container(
                    width: 10,
                    height: 10,
                    decoration: BoxDecoration(color: accentColor(item?['accent'] as String? ?? ''), shape: BoxShape.circle),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(widget.title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(color: kText, fontSize: 20, fontWeight: FontWeight.w700)),
                  ),
                  Text(item?['trailing'] as String? ?? '', style: const TextStyle(color: kMuted)),
                ]),
                const SizedBox(height: 4),
                Text(
                  switch (kind) { 'task' => 'Task', 'docker' => 'Container', 'server' => 'Dev server', _ => 'Service' },
                  style: const TextStyle(color: kMuted, fontSize: 12),
                ),
                const SizedBox(height: 12),
                // Somebody else started it: it can only be stopped.
                if (kind == 'server')
                  item == null
                      ? const Text('Stopped', style: TextStyle(color: kMuted, fontWeight: FontWeight.w700))
                      : _SheetButton(icon: Icons.stop_rounded, label: 'Stop', color: kRed, onTap: () => _op('stop'))
                else Row(children: [
                  Expanded(
                    child: _SheetButton(
                      icon: running ? Icons.stop_rounded : Icons.play_arrow_rounded,
                      label: running ? 'Stop' : 'Start',
                      color: running ? kRed : kGreen,
                      onTap: () => _op(running ? 'stop' : 'start'),
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: _SheetButton(
                        icon: Icons.restart_alt_rounded, label: 'Restart', color: kOrange, onTap: () => _op('restart')),
                  ),
                ]),
              ]);
            },
          ),
          const SizedBox(height: 14),
          Expanded(
            child: Container(
              decoration: BoxDecoration(color: kBg, borderRadius: BorderRadius.circular(14)),
              padding: const EdgeInsets.all(10),
              child: ListenableBuilder(
                listenable: s.logsTick,
                builder: (context, _) {
                  final log = s.logs[widget.source];
                  if (log == null) {
                    return const Center(child: CircularProgressIndicator(strokeWidth: 2));
                  }
                  if (log.lines.isEmpty) {
                    return const Center(child: Text('No output yet', style: TextStyle(color: kMuted)));
                  }
                  final lines = log.lines;
                  // Newest at the bottom, kept in view.
                  return ListView.builder(
                    reverse: true,
                    itemCount: lines.length,
                    itemBuilder: (context, i) => SelectableText(
                      lines[lines.length - 1 - i],
                      style: const TextStyle(color: kText, fontFamily: 'monospace', fontSize: 11.5, height: 1.35),
                    ),
                  );
                },
              ),
            ),
          ),
        ]),
      ),
    );
  }
}

class _SheetButton extends StatelessWidget {
  const _SheetButton({required this.icon, required this.label, required this.color, required this.onTap});
  final IconData icon;
  final String label;
  final Color color;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Material(
        color: color.withValues(alpha: 0.16),
        borderRadius: BorderRadius.circular(14),
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: onTap,
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 12),
            child: Row(mainAxisAlignment: MainAxisAlignment.center, children: [
              Icon(icon, color: color),
              const SizedBox(width: 6),
              Text(label, style: TextStyle(color: color, fontWeight: FontWeight.w700)),
            ]),
          ),
        ),
      );
}
