// Audio widgets fed by the PC: the soundboard (a grid of clips) and app
// audio routing (which output each app plays on). Both are list feeds
// (`Feed` tiles with feed "soundboard" / "audio:routes"), so they need no
// wire changes: taps go back as feed taps.

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'tiles.dart' show Module, kTile, kMuted;

/// The soundboard: one pad per clip (green while it plays), and a stop pad.
class SoundboardTile extends StatelessWidget {
  const SoundboardTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['soundboard'];
    final items = ((f?['items'] as List?) ?? const []).cast<Map>();
    final playing = items.any((i) => i['accent'] == 'green');
    return Module(
      circle: false,
      padding: 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          WHeader(
            icon: Icons.graphic_eq_rounded,
            title: tile.label.isNotEmpty ? tile.label : 'Soundboard',
            trailing: f?['status'] as String?,
            action: _StopButton(active: playing, onTap: () => state.feedTap('soundboard', 'stop')),
          ),
          const SizedBox(height: 8),
          Expanded(
            child: f == null
                ? const Center(child: Text('Not set up — see Audio in the admin panel', textAlign: TextAlign.center, style: TextStyle(color: kMuted)))
                : items.isEmpty
                ? const Center(child: Text('Add clips in the admin panel', textAlign: TextAlign.center, style: TextStyle(color: kMuted)))
                : LayoutBuilder(builder: (context, c) {
                    // As many columns as fit pads at least ~84 px wide.
                    final cols = (c.maxWidth / 84).floor().clamp(1, 6);
                    final rows = (items.length / cols).ceil();
                    final pad = ((c.maxHeight - (rows - 1) * 6) / rows).clamp(44.0, 96.0);
                    return GridView.builder(
                      padding: EdgeInsets.zero,
                      itemCount: items.length,
                      gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                        crossAxisCount: cols,
                        mainAxisSpacing: 6,
                        crossAxisSpacing: 6,
                        mainAxisExtent: pad,
                      ),
                      itemBuilder: (context, i) => _Pad(
                        item: items[i],
                        onTap: items[i]['tap'] == null ? null : () => state.feedTap('soundboard', items[i]['tap'] as String),
                      ),
                    );
                  }),
          ),
        ],
      ),
    );
  }
}

class _StopButton extends StatelessWidget {
  const _StopButton({required this.active, required this.onTap});
  final bool active;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: () {
      Fb.click();
      onTap();
    },
    child: Padding(
      padding: const EdgeInsets.only(left: 8),
      child: Icon(Icons.stop_circle_rounded, size: 22, color: active ? W.red : W.ink3),
    ),
  );
}

class _Pad extends StatelessWidget {
  const _Pad({required this.item, this.onTap});
  final Map item;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final on = item['accent'] == 'green';
    final sub = item['sub'] as String? ?? '';
    return AnimatedContainer(
      duration: W.quick,
      decoration: BoxDecoration(
        color: on ? W.green.withValues(alpha: 0.28) : W.row,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: on ? W.green : Colors.transparent, width: 1.5),
      ),
      child: Material(
        type: MaterialType.transparency,
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: onTap == null
              ? null
              : () {
                  Fb.click();
                  onTap!();
                },
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Icon(on ? Icons.stop_rounded : Icons.play_arrow_rounded, size: 18, color: on ? W.green : W.ink3),
                const SizedBox(height: 2),
                Text(item['title'] as String? ?? '',
                    maxLines: 2, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: W.title(13)),
                if (sub.isNotEmpty)
                  Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(10, color: W.ink3)),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// A playing app's routing row, from its feed tap `stream:<index>:<sink>`.
class RouteStream {
  RouteStream(this.index, this.sink);
  final String index, sink;

  static RouteStream? parse(String? tap) {
    if (tap == null || !tap.startsWith('stream:')) return null;
    final rest = tap.substring(7);
    final i = rest.indexOf(':');
    if (i <= 0) return null;
    return RouteStream(rest.substring(0, i), rest.substring(i + 1));
  }

  /// The tap that moves it to output `sinkId` (`out:<name>`).
  String moveTo(String sinkId) => 'move:$index:${sinkId.startsWith('out:') ? sinkId.substring(4) : sinkId}';
}

/// Outputs an app can move to: the PC's real ones (not Mira's virtual sinks).
List<AudioStream> routeOutputs(Audio a) => [for (final o in a.outputs) if (!o.id.startsWith('out:mira_')) o];

/// Apps playing audio and the output each plays on; a tap picks another.
class RoutesTile extends StatelessWidget {
  const RoutesTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['audio:routes'];
    final items = ((f?['items'] as List?) ?? const []).cast<Map>();
    return Module(
      circle: false,
      padding: 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          WHeader(icon: Icons.alt_route_rounded, title: tile.label.isNotEmpty ? tile.label : 'App audio', trailing: f?['status'] as String?),
          const SizedBox(height: 8),
          Expanded(
            child: items.isEmpty
                ? const Center(child: Text('Nothing is playing', style: TextStyle(color: kMuted)))
                : ListView.separated(
                    padding: EdgeInsets.zero,
                    itemCount: items.length,
                    separatorBuilder: (_, _) => const SizedBox(height: 6),
                    itemBuilder: (context, i) {
                      final it = items[i];
                      final r = RouteStream.parse(it['tap'] as String?);
                      return Material(
                        color: W.row,
                        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
                        clipBehavior: Clip.antiAlias,
                        child: InkWell(
                          onTap: r == null ? null : () => _pick(context, it['title'] as String? ?? '', r),
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                            child: Row(children: [
                              const Icon(Icons.apps_rounded, size: 18, color: W.ink2),
                              const SizedBox(width: 10),
                              Expanded(
                                child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                                  Text(it['title'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                                  Text(it['sub'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
                                ]),
                              ),
                              const Icon(Icons.chevron_right_rounded, color: W.ink3),
                            ]),
                          ),
                        ),
                      );
                    },
                  ),
          ),
        ],
      ),
    );
  }

  void _pick(BuildContext context, String app, RouteStream r) {
    Fb.click();
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      builder: (ctx) => ListenableBuilder(
        listenable: state,
        builder: (ctx, _) {
          final outs = routeOutputs(state.audio);
          return SafeArea(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text('Play $app on', style: W.title(17)),
                const SizedBox(height: 10),
                for (final o in outs)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Icon(Icons.speaker_rounded, color: o.id == 'out:${r.sink}' ? W.green : W.ink2),
                    title: Text(o.label, style: W.title(15, weight: FontWeight.w500)),
                    trailing: o.id == 'out:${r.sink}' ? const Icon(Icons.check_rounded, color: W.green) : null,
                    onTap: () {
                      Fb.click();
                      state.feedTap('audio:routes', r.moveTo(o.id));
                      Navigator.of(ctx).pop();
                    },
                  ),
              ]),
            ),
          );
        },
      ),
    );
  }
}
