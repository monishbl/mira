// Smart Stack, app panels and the app widgets: batteries, truck telemetry, Minecraft,
// meeting. Their data are feeds from the PC (see the daemon's apps.rs);
// nothing here goes online.
import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'controls.dart' show kRoundControl;
import 'deck_state.dart';
import 'theme.dart';
import 'tiles.dart';

/// Which member of a Smart Stack matters now, by urgency: an AI question
/// waiting > a meeting on > CI failing > music playing. Null: none.
int? stackFocus(List<TileDef> items, {bool aiAsk = false, bool meeting = false, bool ciFailing = false, bool playing = false}) {
  int? find(bool Function(TileDef) f) {
    final i = items.indexWhere(f);
    return i < 0 ? null : i;
  }

  bool feed(TileDef t, String id) => t.kind == 'Feed' && t.metric == id;
  if (aiAsk) {
    final i = find((t) => t.kind == 'AiSessions' || t.kind == 'AiUsage' || t.kind == 'Glance');
    if (i != null) return i;
  }
  if (meeting) {
    final i = find((t) => feed(t, 'meeting'));
    if (i != null) return i;
  }
  if (ciFailing) {
    final i = find((t) => feed(t, 'github'));
    if (i != null) return i;
  }
  if (playing) {
    final i = find((t) => t.kind == 'NowPlaying' || t.kind == 'MusicView' || feed(t, 'queue'));
    if (i != null) return i;
  }
  return null;
}

/// [stackFocus] from what the phone knows right now.
int? stackFocusOf(List<TileDef> items, DeckState s) {
  List<Map> items0(String id) => ((s.feeds[id]?['items'] as List?) ?? const []).cast<Map>();
  return stackFocus(
    items,
    aiAsk: s.agentAsks.isNotEmpty,
    meeting: items0('meeting').isNotEmpty,
    ciFailing: items0('github').any((i) => i['accent'] == 'red' && '${i['trailing']}'.contains('checks')),
    playing: s.nowPlaying?.playing ?? false,
  );
}

/// One slot, several widgets: swipe up and down between them. With
/// auto-rotate on (Settings → Widgets) it turns to the one that starts
/// mattering, once per change, so a manual swipe isn't fought.
class SmartStackTile extends StatefulWidget {
  const SmartStackTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  State<SmartStackTile> createState() => _SmartStackTileState();
}

class _SmartStackTileState extends State<SmartStackTile> {
  late final PageController _pages;
  int _page = 0;
  int? _focus;

  @override
  void initState() {
    super.initState();
    _focus = stackFocusOf(widget.tile.stack, widget.state);
    _page = widget.state.stackAutoRotate ? (_focus ?? 0) : 0;
    _pages = PageController(initialPage: _page);
    widget.state.addListener(_onState);
  }

  @override
  void didUpdateWidget(SmartStackTile old) {
    super.didUpdateWidget(old);
    if (old.state != widget.state) {
      old.state.removeListener(_onState);
      widget.state.addListener(_onState);
    }
  }

  void _onState() {
    final f = stackFocusOf(widget.tile.stack, widget.state);
    if (f == _focus) return;
    _focus = f;
    if (f != null && f != _page && widget.state.stackAutoRotate && _pages.hasClients) {
      _pages.animateToPage(f, duration: W.medium, curve: W.ease);
    }
  }

  @override
  void dispose() {
    widget.state.removeListener(_onState);
    _pages.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final items = widget.tile.stack;
    if (items.isEmpty) {
      return Module(child: Center(child: Text('Empty Smart Stack', style: W.body(13, color: W.ink3))));
    }
    return Stack(children: [
      PageView.builder(
        controller: _pages,
        scrollDirection: Axis.vertical,
        itemCount: items.length,
        onPageChanged: (i) => setState(() => _page = i),
        itemBuilder: (context, i) => buildTile(items[i], widget.state),
      ),
      if (items.length > 1)
        Positioned(
          right: 4,
          top: 0,
          bottom: 0,
          child: IgnorePointer(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                for (var i = 0; i < items.length; i++)
                  AnimatedContainer(
                    duration: W.quick,
                    margin: const EdgeInsets.symmetric(vertical: 2),
                    width: 4,
                    height: i == _page ? 10 : 4,
                    decoration: BoxDecoration(color: i == _page ? W.ink : W.ink4, borderRadius: BorderRadius.circular(2)),
                  ),
              ],
            ),
          ),
        ),
    ]);
  }
}

/// Feed widgets with their own look; others are plain lists.
Widget feedWidget(TileDef t, DeckState s) => switch (t.metric) {
  'peripherals' => BatteriesTile(state: s),
  'ets2' => TruckTile(state: s),
  'minecraft' => MinecraftTile(state: s),
  'meeting' => MeetingTile(state: s),
  _ => FeedTile(tile: t, state: s),
};

List<Map> _items(DeckState s, String id) => ((s.feeds[id]?['items'] as List?) ?? const []).cast<Map>();
String? _status(DeckState s, String id) => s.feeds[id]?['status'] as String?;

Color _accent(Object? a) => switch (a) {
  'red' => W.red,
  'orange' => W.orange,
  'green' => W.green,
  'blue' => W.teal,
  _ => W.ink,
};

Widget _empty(String text, [IconData? icon]) => Center(
  child: Column(mainAxisSize: MainAxisSize.min, children: [
    if (icon != null) Icon(icon, color: W.ink4, size: 28),
    if (icon != null) const SizedBox(height: 6),
    Text(text, textAlign: TextAlign.center, style: W.body(13, color: W.ink3)),
  ]),
);

// ---- batteries -------------------------------------------------------------

IconData _deviceIcon(String kind) => switch (kind) {
  'mouse' => Icons.mouse_rounded,
  'keyboard' => Icons.keyboard_rounded,
  'headset' => Icons.headset_rounded,
  'speaker' => Icons.speaker_rounded,
  'gamepad' => Icons.sports_esports_rounded,
  'pen' => Icons.edit_rounded,
  'phone' => Icons.smartphone_rounded,
  _ => Icons.devices_other_rounded,
};

class BatteriesTile extends StatelessWidget {
  const BatteriesTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final items = _items(state, 'peripherals');
    return Module(
      circle: false,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(icon: Icons.battery_std_rounded, title: 'Batteries', trailing: _status(state, 'peripherals')),
        const SizedBox(height: 8),
        Expanded(
          child: state.feeds['peripherals'] == null
              ? _empty('Waiting for the PC…', Icons.battery_unknown_rounded)
              : items.isEmpty
                  ? _empty('No wireless devices', Icons.battery_unknown_rounded)
                  : LayoutBuilder(builder: (context, c) {
                      final size = math.min(c.maxHeight, 86.0);
                      return ListView(
                        scrollDirection: Axis.horizontal,
                        padding: EdgeInsets.zero,
                        children: [for (final i in items) _Ring(item: i, size: size)],
                      );
                    }),
        ),
      ]),
    );
  }
}

class _Ring extends StatelessWidget {
  const _Ring({required this.item, required this.size});
  final Map item;
  final double size;

  @override
  Widget build(BuildContext context) {
    final pct = double.tryParse('${item['trailing']}'.replaceAll('%', ''));
    final kind = '${item['tap'] ?? ''}'.replaceFirst('kind:', '');
    final color = item['accent'] == '' || item['accent'] == null ? W.green : _accent(item['accent']);
    final ring = math.max(28.0, size - 26);
    return Padding(
      padding: const EdgeInsets.only(right: 12),
      child: SizedBox(
        width: math.max(ring, 56),
        child: Column(children: [
          SizedBox(
            width: ring,
            height: ring,
            child: Stack(alignment: Alignment.center, children: [
              SizedBox.expand(
                child: CircularProgressIndicator(
                  value: (pct ?? 0) / 100,
                  strokeWidth: 4,
                  backgroundColor: W.control,
                  color: color,
                ),
              ),
              Icon(_deviceIcon(kind), size: ring * 0.38, color: W.ink),
            ]),
          ),
          const SizedBox(height: 4),
          Text(pct == null ? '${item['title']}' : '${pct.round()}%',
              maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(12)),
          if (pct != null && size > 60)
            Text('${item['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(10, color: W.ink3)),
        ]),
      ),
    );
  }
}

// ---- ETS2 / ATS ------------------------------------------------------------

class TruckTile extends StatelessWidget {
  const TruckTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['ets2'];
    final items = _items(state, 'ets2');
    Map? by(String t) => items.where((i) => '${i['title']}'.startsWith(t)).firstOrNull;
    final speed = by('Speed'), gear = by('Gear'), fuel = by('Fuel'), job = by('Job');
    return Module(
      circle: false,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(icon: Icons.local_shipping_rounded, title: (f?['title'] as String?) ?? 'Truck', trailing: f?['status'] as String?),
        const SizedBox(height: 6),
        Expanded(
          child: speed == null
              ? _empty(f == null ? 'Waiting for the PC…' : 'Start the game and its telemetry server\n(set up in the PC’s admin panel)', Icons.local_shipping_outlined)
              : LayoutBuilder(builder: (context, c) {
                  final big = math.min(c.maxHeight * 0.45, c.maxWidth * 0.28);
                  final pct = (double.tryParse('${fuel?['trailing']}'.replaceAll('%', '')) ?? 0) / 100;
                  return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Row(crossAxisAlignment: CrossAxisAlignment.end, children: [
                      Expanded(
                        child: FittedBox(
                          fit: BoxFit.scaleDown,
                          alignment: Alignment.bottomLeft,
                          child: Row(crossAxisAlignment: CrossAxisAlignment.end, children: [
                            Text('${speed['trailing']}', style: W.display(big, color: _accent(speed['accent']))),
                            const SizedBox(width: 6),
                            Padding(
                              padding: EdgeInsets.only(bottom: big * 0.15),
                              child: Text('${speed['sub']}', style: W.body(12, color: W.ink3)),
                            ),
                          ]),
                        ),
                      ),
                      const SizedBox(width: 8),
                      if (gear != null)
                        Container(
                          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                          decoration: BoxDecoration(color: W.raised, borderRadius: BorderRadius.circular(12)),
                          child: Text('${gear['trailing']}', style: W.title(big * 0.5)),
                        ),
                    ]),
                    const Spacer(),
                    if (fuel != null) ...[
                      Row(children: [
                        const Icon(Icons.local_gas_station_rounded, size: 14, color: W.ink3),
                        const SizedBox(width: 6),
                        Expanded(
                          child: ClipRRect(
                            borderRadius: BorderRadius.circular(4),
                            child: LinearProgressIndicator(value: pct, minHeight: 8, backgroundColor: W.control, color: fuel['accent'] == '' ? W.green : _accent(fuel['accent'])),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text('${fuel['trailing']}', style: W.body(12)),
                      ]),
                      const SizedBox(height: 6),
                    ],
                    if (job != null)
                      Text('${'${job['title']}'.replaceFirst('Job: ', '')} · ${job['trailing']}',
                          maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12.5, color: W.ink2)),
                  ]);
                }),
        ),
      ]),
    );
  }
}

// ---- Minecraft --------------------------------------------------------------

class MinecraftTile extends StatelessWidget {
  const MinecraftTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final items = _items(state, 'minecraft');
    final head = items.firstOrNull;
    final players = items.skip(1).toList();
    return Module(
      circle: false,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(icon: Icons.grass_rounded, title: 'Minecraft', trailing: _status(state, 'minecraft')),
        const SizedBox(height: 8),
        if (head == null)
          Expanded(child: _empty('Waiting for the PC…', Icons.grass_rounded))
        else ...[
          Row(children: [
            Container(width: 8, height: 8, decoration: BoxDecoration(color: _accent(head['accent']), shape: BoxShape.circle)),
            const SizedBox(width: 8),
            Expanded(child: Text('${head['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(15))),
            Text('${head['trailing']}', style: W.title(15)),
          ]),
          Text('${head['sub']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
          const SizedBox(height: 8),
          Expanded(
            child: Wrap(spacing: 6, runSpacing: 6, clipBehavior: Clip.hardEdge, children: [
              for (final p in players)
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                  decoration: BoxDecoration(color: W.row, borderRadius: BorderRadius.circular(10)),
                  child: Text('${p['title']}', style: W.body(12.5, color: W.ink)),
                ),
            ]),
          ),
        ],
      ]),
    );
  }
}

// ---- meeting ---------------------------------------------------------------

class MeetingTile extends StatelessWidget {
  const MeetingTile({super.key, required this.state});
  final DeckState state;

  static IconData _icon(String tap) => switch (tap) {
    'mute' => Icons.mic_off_rounded,
    'camera' => Icons.videocam_off_rounded,
    'hand' => Icons.back_hand_rounded,
    'leave' => Icons.call_end_rounded,
    _ => Icons.circle,
  };

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['meeting'];
    final items = _items(state, 'meeting');
    return Module(
      circle: false,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(icon: Icons.groups_rounded, title: items.isEmpty ? 'Meeting' : '${f?['title']}', trailing: f?['status'] as String?),
        const SizedBox(height: 8),
        Expanded(
          child: items.isEmpty
              ? _empty('No meeting right now', Icons.groups_outlined)
              : Row(
                  mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                  children: [
                    for (final i in items)
                      Flexible(
                        child: LayoutBuilder(builder: (context, c) {
                          final d = math.min(math.min(c.maxWidth, c.maxHeight - 18), 64.0).clamp(28.0, 64.0);
                          final red = i['accent'] == 'red';
                          return Column(mainAxisAlignment: MainAxisAlignment.center, children: [
                            Material(
                              color: red ? W.red : W.raised,
                              shape: const CircleBorder(),
                              child: InkWell(
                                customBorder: const CircleBorder(),
                                onTap: () => state.feedTap('meeting', '${i['tap']}'),
                                child: SizedBox(width: d, height: d, child: Icon(_icon('${i['tap']}'), color: W.ink, size: d * 0.45)),
                              ),
                            ),
                            const SizedBox(height: 4),
                            Text('${i['title']}', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11, color: W.ink3)),
                          ]);
                        }),
                      ),
                  ],
                ),
        ),
      ]),
    );
  }
}

// ---- app panel ----------------------------------------------------------------------------------

/// How a panel of [n] parts fills [width] x [height]: (columns, rows), the
/// grid whose cells come out largest, so the buttons are as big as they
/// can be. Ties go to fewer rows (wider cells take a label beside the icon).
(int, int) panelGrid(int n, double width, double height, {double gap = 8}) {
  if (n <= 0) return (1, 1);
  var best = (n, 1);
  var bestSide = -1.0;
  for (var cols = 1; cols <= n; cols++) {
    final rows = (n / cols).ceil();
    if ((cols - 1) * rows >= n) continue; // a column to spare: same grid, narrower
    final cw = (width - gap * (cols - 1)) / cols, ch = (height - gap * (rows - 1)) / rows;
    final side = math.min(cw, ch);
    if (side > bestSide + 0.5) {
      bestSide = side;
      best = (cols, rows);
    }
  }
  return best;
}

/// An app's panel: its buttons and toggles in one tile (OBS, Home
/// Assistant, a plugin…). Each part presses and lights by its own id, like
/// a tile of its own; a header names the app when there's room.
class PanelTile extends StatelessWidget {
  const PanelTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final parts = tile.stack;
    return Module(
      circle: false,
      padding: 10,
      child: LayoutBuilder(builder: (context, c) {
        final header = c.maxHeight > 130 && tile.label.isNotEmpty;
        final h = c.maxHeight - (header ? 30 : 0);
        if (parts.isEmpty) {
          return Center(child: Text('No buttons', style: W.body(13, color: W.ink3)));
        }
        const gap = 8.0;
        final (cols, rows) = panelGrid(parts.length, c.maxWidth, h, gap: gap);
        final cw = (c.maxWidth - gap * (cols - 1)) / cols, ch = (h - gap * (rows - 1)) / rows;
        // Wide cells: a pill with the label beside the icon; else round.
        final wide = cw > ch * 1.6;
        return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          if (header) ...[WHeader(title: tile.label, icon: Icons.dashboard_rounded), const SizedBox(height: 6)],
          for (var r = 0; r < rows; r++) ...[
            if (r > 0) const SizedBox(height: gap),
            SizedBox(
              height: ch,
              child: Row(children: [
                for (var col = 0; col < cols; col++) ...[
                  if (col > 0) const SizedBox(width: gap),
                  SizedBox(
                    width: cw,
                    child: r * cols + col < parts.length ? _part(parts[r * cols + col], wide) : null,
                  ),
                ],
              ]),
            ),
          ],
        ]);
      }),
    );
  }

  Widget _part(TileDef p, bool wide) {
    // Sized as a 1x1 (round) or 2x1 (pill) tile so PressTile draws it so.
    final t = TileDef(p.id, 0, 0, wide ? 2 : 1, 1, p.label, p.icon, p.kind, p.metric);
    // Marked so holding a button (push to talk) doesn't open the panel's menu.
    final button = MetaData(
      metaData: kRoundControl,
      behavior: HitTestBehavior.translucent,
      child: PressTile(tile: t, state: state, toggle: p.kind == 'Toggle'),
    );
    if (wide) return button;
    // Round buttons are icon only: the name goes under it (several Home
    // Assistant lights share one icon).
    return Column(children: [
      Expanded(child: button),
      const SizedBox(height: 4),
      Text(p.label, maxLines: 1, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: W.body(11, color: W.ink2)),
    ]);
  }
}
