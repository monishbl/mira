// Desktop widgets: the app dock (the PC's open windows), workspaces,
// clipboard history, snippets, the presentation remote and every
// display's brightness. All are feeds
// from the PC ("desktop:…"); taps go back as feed taps, and a long press
// on a row offers more (minimize / close a window, paste a snippet…).

import 'dart:async';

import 'package:flutter/material.dart';

import 'context_menu.dart';
import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'tiles.dart' show FeedTile, Module;

/// The widget for a `desktop:…` feed tile.
Widget desktopFeed(TileDef t, DeckState s) => switch (t.metric) {
  'desktop:windows' => DockTile(tile: t, state: s),
  'desktop:spaces' => SpacesTile(tile: t, state: s),
  'desktop:clipboard' => _ListTile(tile: t, state: s, icon: Icons.content_paste_rounded, menu: _clipMenu),
  'desktop:snippets' => _ListTile(tile: t, state: s, icon: Icons.short_text_rounded, menu: _snippetMenu),
  'desktop:presenter' => PresenterTile(tile: t, state: s),
  'desktop:brightness' => BrightnessTile(tile: t, state: s),
  _ => FeedTile(tile: t, state: s),
};

// ---- brightness ------------------------------------------------------------------

/// `key=value;…` from a feed item's `trailing`.
Map<String, String> trailingKeys(String? t) => {
  for (final kv in (t ?? '').split(';'))
    if (kv.contains('=')) kv.substring(0, kv.indexOf('=')): kv.substring(kv.indexOf('=') + 1),
};

/// Every display's brightness, a slider each: the laptop panel (backlight)
/// and monitors over DDC/CI. Monitors that can't be dimmed are listed
/// greyed with why. Drags go out as `bright:<target>=<0..1>` feed taps; the
/// PC applies the newest one (DDC is slow), and the slider keeps the
/// finger's value until the PC catches up.
class BrightnessTile extends StatefulWidget {
  const BrightnessTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  static const id = 'desktop:brightness';

  @override
  State<BrightnessTile> createState() => _BrightnessTileState();
}

class _BrightnessTileState extends State<BrightnessTile> {
  /// Values being dragged (target → 0..1), shown instead of the PC's.
  final _drag = <String, double>{};
  final _sent = <String, DateTime>{};

  void _send(String target, double v, {bool force = false}) {
    final now = DateTime.now();
    final last = _sent[target];
    // ~12 a second while dragging; the last one always goes.
    if (!force && last != null && now.difference(last).inMilliseconds < 80) return;
    _sent[target] = now;
    widget.state.feedTap(BrightnessTile.id, 'bright:$target=${v.toStringAsFixed(3)}');
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final f = widget.state.feeds[BrightnessTile.id];
      final items = _items(widget.state, BrightnessTile.id);
      final t = widget.tile;
      return Module(
        circle: false,
        padding: 14,
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          WHeader(icon: Icons.brightness_6_rounded, title: t.label.isNotEmpty ? t.label : 'Brightness', trailing: f?['status'] as String?),
          const SizedBox(height: 6),
          Expanded(
            child: items.isEmpty
                ? _Empty(f == null ? 'Waiting for the PC…' : 'No displays found')
                : ListView.builder(
                    padding: EdgeInsets.zero,
                    itemCount: items.length,
                    itemBuilder: (context, i) => _brightRow(items[i]),
                  ),
          ),
        ]),
      );
    },
  );

  Widget _brightRow(Map item) {
    final target = item['tap'] as String?;
    final keys = trailingKeys(item['trailing'] as String?);
    final pc = double.tryParse(keys['value'] ?? '');
    final v = (target == null ? null : _drag[target]) ?? pc;
    final enabled = target != null && v != null;
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, mainAxisSize: MainAxisSize.min, children: [
        Row(children: [
          Expanded(child: Text(item['title'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(13.5, color: enabled ? W.ink : W.ink3))),
          Text(enabled ? '${(v * 100).round()}%' : (item['sub'] as String? ?? ''), style: W.body(12, color: W.ink3)),
        ]),
        if (enabled)
          SliderTheme(
            data: SliderTheme.of(context).copyWith(
              activeTrackColor: W.yellow,
              thumbColor: Colors.white,
              inactiveTrackColor: W.control,
              overlayShape: SliderComponentShape.noOverlay,
              trackHeight: 6,
            ),
            child: Slider(
              value: v.clamp(0.0, 1.0),
              onChanged: (x) {
                setState(() => _drag[target] = x);
                _send(target, x);
              },
              onChangeEnd: (x) {
                _send(target, x, force: true);
                Fb.click();
                // Let the PC's value take over once it has caught up.
                Future.delayed(const Duration(milliseconds: 1500), () {
                  if (mounted) setState(() => _drag.remove(target));
                });
              },
            ),
          ),
      ]),
    );
  }
}

List<Map> _items(DeckState s, String id) => ((s.feeds[id]?['items'] as List?) ?? const []).cast<Map>();

/// The rect of [context]'s widget on screen (where a menu grows from).
Rect _rectOf(BuildContext context) {
  final box = context.findRenderObject() as RenderBox?;
  if (box == null || !box.hasSize) return Rect.zero;
  return box.localToGlobal(Offset.zero) & box.size;
}

/// `win:focus:0x…` → `win:WHAT:0x…`.
String _winTap(String tap, String what) => tap.replaceFirst('win:focus:', 'win:$what:');

// ---- app dock ------------------------------------------------------------------

class DockTile extends StatelessWidget {
  const DockTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  static const _id = 'desktop:windows';

  void _menu(BuildContext context, Map item) {
    final tap = item['tap'] as String?;
    if (tap == null) return;
    void go(String what) => state.feedTap(_id, _winTap(tap, what));
    final hidden = item['trailing'] == 'hidden';
    showContextMenu(context, _rectOf(context), [
      MenuItem(hidden ? 'Show' : 'Focus', Icons.open_in_new_rounded, () => go('focus')),
      if (!hidden) MenuItem('Minimize', Icons.minimize_rounded, () => go('min')),
      MenuItem('Maximize', Icons.crop_square_rounded, () => go('max')),
      MenuItem('Left half', Icons.vertical_split_rounded, () => go('left')),
      MenuItem('Right half', Icons.vertical_split_outlined, () => go('right')),
      MenuItem('Fullscreen', Icons.fullscreen_rounded, () => go('full')),
      MenuItem('Close', Icons.close_rounded, () => go('close'), danger: true),
    ]);
  }

  @override
  Widget build(BuildContext context) {
    final f = state.feeds[_id];
    final items = _items(state, _id);
    return Module(
      circle: false,
      padding: 14,
      child: LayoutBuilder(builder: (context, c) {
        // Short and wide: a dock of icons. Taller: a list with titles.
        final dock = c.maxHeight < 150;
        return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          WHeader(icon: Icons.apps_rounded, title: tile.label.isNotEmpty ? tile.label : 'Apps', trailing: f?['status'] as String?),
          const SizedBox(height: 8),
          Expanded(
            child: f == null
                ? const _Empty('Waiting for the PC…')
                : items.isEmpty
                    ? const _Empty('No windows open')
                    : dock
                        ? ListView.separated(
                            scrollDirection: Axis.horizontal,
                            padding: EdgeInsets.zero,
                            itemCount: items.length,
                            separatorBuilder: (_, _) => const SizedBox(width: 10),
                            itemBuilder: (context, i) => Builder(
                              builder: (context) => _DockIcon(
                                item: items[i],
                                state: state,
                                size: (c.maxHeight - 32 - 10).clamp(20.0, 64.0),
                                onTap: () => state.feedTap(_id, items[i]['tap'] as String),
                                onLong: () => _menu(context, items[i]),
                              ),
                            ),
                          )
                        : ListView.separated(
                            padding: EdgeInsets.zero,
                            itemCount: items.length,
                            separatorBuilder: (_, _) => const SizedBox(height: 6),
                            itemBuilder: (context, i) => Builder(
                              builder: (context) => _Row(
                                item: items[i],
                                leading: _AppIcon(state: state, item: items[i], size: 30),
                                onTap: () => state.feedTap(_id, items[i]['tap'] as String),
                                onLong: () => _menu(context, items[i]),
                              ),
                            ),
                          ),
          ),
        ]);
      }),
    );
  }
}

class _AppIcon extends StatelessWidget {
  const _AppIcon({required this.state, required this.item, required this.size});
  final DeckState state;
  final Map item;
  final double size;

  @override
  Widget build(BuildContext context) {
    final key = item['image'] as String?;
    final img = key == null ? null : state.cover(key);
    final name = (item['sub'] as String? ?? '?').trim();
    return SizedBox.square(
      dimension: size,
      child: img != null
          ? Image(image: img, width: size, height: size, fit: BoxFit.contain, filterQuality: FilterQuality.medium, gaplessPlayback: true)
          : Container(
              decoration: BoxDecoration(color: W.raised, borderRadius: BorderRadius.circular(size * 0.26)),
              alignment: Alignment.center,
              child: Text(name.isEmpty ? '?' : name.characters.first.toUpperCase(), style: W.title(size * 0.45)),
            ),
    );
  }
}

class _DockIcon extends StatelessWidget {
  const _DockIcon({required this.item, required this.state, required this.size, required this.onTap, required this.onLong});
  final Map item;
  final DeckState state;
  final double size;
  final VoidCallback onTap, onLong;

  @override
  Widget build(BuildContext context) {
    final focused = item['accent'] == 'blue';
    final hidden = item['trailing'] == 'hidden';
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () {
        Fb.click();
        onTap();
      },
      onLongPress: onLong,
      child: SizedBox(
        width: size + 8,
        child: Column(mainAxisSize: MainAxisSize.min, children: [
          Opacity(opacity: hidden ? 0.45 : 1, child: _AppIcon(state: state, item: item, size: size)),
          const SizedBox(height: 4),
          // The focused window's dot, like a dock.
          Container(
            width: 5,
            height: 5,
            decoration: BoxDecoration(color: focused ? W.ink : Colors.transparent, shape: BoxShape.circle),
          ),
        ]),
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.item, this.leading, this.onTap, this.onLong});
  final Map item;
  final Widget? leading;
  final VoidCallback? onTap, onLong;

  @override
  Widget build(BuildContext context) {
    final sub = item['sub'] as String? ?? '';
    final trailing = item['trailing'] as String? ?? '';
    final on = item['accent'] == 'blue';
    return Material(
      color: on ? W.rowHi : W.row,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap == null
            ? null
            : () {
                Fb.click();
                onTap!();
              },
        onLongPress: onLong,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          child: Row(children: [
            if (leading != null) ...[leading!, const SizedBox(width: 10)],
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                Text(item['title'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                if (sub.isNotEmpty) Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
              ]),
            ),
            if (trailing.isNotEmpty) ...[
              const SizedBox(width: 8),
              Text(trailing, style: W.body(12, color: W.ink3)),
            ],
          ]),
        ),
      ),
    );
  }
}

class _Empty extends StatelessWidget {
  const _Empty(this.text);
  final String text;
  @override
  Widget build(BuildContext context) => Center(child: Text(text, textAlign: TextAlign.center, style: W.body(13, color: W.ink3)));
}

// ---- workspaces -------------------------------------------------------------------

class SpacesTile extends StatelessWidget {
  const SpacesTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  static const _id = 'desktop:spaces';

  @override
  Widget build(BuildContext context) {
    final f = state.feeds[_id];
    final items = _items(state, _id);
    return Module(
      circle: false,
      padding: 14,
      child: LayoutBuilder(builder: (context, c) {
        final pills = c.maxHeight < 150;
        return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          WHeader(icon: Icons.space_dashboard_rounded, title: tile.label.isNotEmpty ? tile.label : 'Desktops', trailing: f?['status'] as String?),
          const SizedBox(height: 8),
          Expanded(
            child: items.isEmpty
                ? _Empty(f == null ? 'Waiting for the PC…' : ((f['status'] as String?)?.isNotEmpty == true ? f['status'] : 'No desktops'))
                : pills
                    ? Row(children: [
                        for (final it in items)
                          Expanded(
                            child: Padding(
                              padding: const EdgeInsets.symmetric(horizontal: 3),
                              child: _SpacePill(item: it, onTap: () => state.feedTap(_id, it['tap'] as String)),
                            ),
                          ),
                      ])
                    : ListView.separated(
                        padding: EdgeInsets.zero,
                        itemCount: items.length,
                        separatorBuilder: (_, _) => const SizedBox(height: 6),
                        itemBuilder: (context, i) => _Row(item: items[i], onTap: () => state.feedTap(_id, items[i]['tap'] as String)),
                      ),
          ),
        ]);
      }),
    );
  }
}

class _SpacePill extends StatelessWidget {
  const _SpacePill({required this.item, required this.onTap});
  final Map item;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final on = item['accent'] == 'blue';
    final title = (item['title'] as String? ?? '').replaceFirst('Desktop ', '');
    final n = item['trailing'] as String? ?? '';
    return GestureDetector(
      onTap: () {
        Fb.click();
        onTap();
      },
      child: AnimatedContainer(
        duration: W.quick,
        decoration: BoxDecoration(color: on ? W.ink : W.control, borderRadius: BorderRadius.circular(16)),
        alignment: Alignment.center,
        child: FittedBox(
          fit: BoxFit.scaleDown,
          child: Padding(
            padding: const EdgeInsets.all(6),
            child: Column(mainAxisSize: MainAxisSize.min, children: [
              Text(title, style: W.title(20, color: on ? Colors.black : W.ink)),
              if (n.isNotEmpty) Text('$n win', style: W.body(10, color: on ? Colors.black54 : W.ink3)),
            ]),
          ),
        ),
      ),
    );
  }
}

// ---- clipboard history and snippets ------------------------------------------------------

typedef _Menu = List<MenuItem> Function(DeckState s, String feed, Map item);

List<MenuItem> _clipMenu(DeckState s, String feed, Map item) {
  final tap = item['tap'] as String;
  return [
    MenuItem('Copy on the PC', Icons.content_copy_rounded, () => s.feedTap(feed, tap)),
    MenuItem('Paste on the PC', Icons.content_paste_go_rounded, () => s.feedTap(feed, tap.replaceFirst('clip:', 'clip:paste:'))),
    MenuItem('Clear history', Icons.delete_sweep_rounded, () => s.feedTap(feed, 'clip:clear'), danger: true),
  ];
}

List<MenuItem> _snippetMenu(DeckState s, String feed, Map item) {
  final tap = item['tap'] as String;
  return [
    MenuItem('Copy on the PC', Icons.content_copy_rounded, () => s.feedTap(feed, tap)),
    MenuItem('Paste on the PC', Icons.content_paste_go_rounded, () => s.feedTap(feed, tap.replaceFirst('snip:', 'snip:paste:'))),
  ];
}

class _ListTile extends StatelessWidget {
  const _ListTile({required this.tile, required this.state, required this.icon, required this.menu});
  final TileDef tile;
  final DeckState state;
  final IconData icon;
  final _Menu menu;

  @override
  Widget build(BuildContext context) {
    final id = tile.metric!;
    final f = state.feeds[id];
    final items = _items(state, id);
    return Module(
      circle: false,
      padding: 14,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(icon: icon, title: tile.label.isNotEmpty ? tile.label : (f?['title'] as String? ?? ''), trailing: f?['status'] as String?),
        const SizedBox(height: 8),
        Expanded(
          child: items.isEmpty
              ? _Empty(f == null ? 'Waiting for the PC…' : 'Nothing yet')
              : ListView.separated(
                  padding: EdgeInsets.zero,
                  itemCount: items.length,
                  separatorBuilder: (_, _) => const SizedBox(height: 6),
                  itemBuilder: (context, i) => Builder(
                    builder: (context) => _Row(
                      item: items[i],
                      onTap: () => state.feedTap(id, items[i]['tap'] as String),
                      onLong: () => showContextMenu(context, _rectOf(context), menu(state, id, items[i])),
                    ),
                  ),
                ),
        ),
      ]),
    );
  }
}

// ---- presentation remote ---------------------------------------------------------------

/// The talk timer, shared by the tile and the full view (runs on the phone).
class TalkClock extends ChangeNotifier {
  TalkClock._();
  static final instance = TalkClock._();

  Duration _done = Duration.zero;
  DateTime? _since;
  Timer? _tick;

  bool get running => _since != null;
  Duration get elapsed => _done + (_since == null ? Duration.zero : DateTime.now().difference(_since!));

  void toggle() {
    if (running) {
      _done = elapsed;
      _since = null;
      _tick?.cancel();
    } else {
      _since = DateTime.now();
      _tick = Timer.periodic(const Duration(seconds: 1), (_) => notifyListeners());
    }
    notifyListeners();
  }

  void reset() {
    _tick?.cancel();
    _since = null;
    _done = Duration.zero;
    notifyListeners();
  }

  String get text {
    final e = elapsed;
    final h = e.inHours, m = e.inMinutes % 60, s = e.inSeconds % 60;
    String two(int v) => v.toString().padLeft(2, '0');
    return h > 0 ? '$h:${two(m)}:${two(s)}' : '${two(m)}:${two(s)}';
  }
}

void _pres(DeckState s, String key) {
  Fb.click();
  s.feedTap('desktop:presenter', 'pres:$key');
}

class PresenterTile extends StatelessWidget {
  const PresenterTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['desktop:presenter'];
    return Module(
      circle: false,
      padding: 14,
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        WHeader(
          icon: Icons.slideshow_rounded,
          title: tile.label.isNotEmpty ? tile.label : 'Presenter',
          trailing: f?['status'] as String?,
          action: GestureDetector(
            onTap: () {
              Fb.click();
              Navigator.of(context).push(MaterialPageRoute(builder: (_) => PresenterScreen(state: state)));
            },
            child: const Padding(padding: EdgeInsets.only(left: 6), child: Icon(Icons.open_in_full_rounded, size: 16, color: W.ink2)),
          ),
        ),
        const SizedBox(height: 8),
        Expanded(
          child: Row(children: [
            Expanded(child: _PresButton(icon: Icons.chevron_left_rounded, onTap: () => _pres(state, 'prev'))),
            const SizedBox(width: 8),
            Expanded(flex: 2, child: _PresButton(icon: Icons.chevron_right_rounded, label: 'Next', primary: true, onTap: () => _pres(state, 'next'))),
          ]),
        ),
        const SizedBox(height: 8),
        SizedBox(
          height: 34,
          child: Row(children: [
            Expanded(child: _PresButton(icon: Icons.dark_mode_rounded, label: 'Black', onTap: () => _pres(state, 'black'))),
            const SizedBox(width: 8),
            Expanded(child: _ClockChip()),
          ]),
        ),
      ]),
    );
  }
}

class _PresButton extends StatelessWidget {
  const _PresButton({required this.icon, required this.onTap, this.label, this.primary = false});
  final IconData icon;
  final String? label;
  final bool primary;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Material(
    color: primary ? W.ink : W.control,
    borderRadius: BorderRadius.circular(16),
    clipBehavior: Clip.antiAlias,
    child: InkWell(
      onTap: onTap,
      child: Center(
        child: FittedBox(
          fit: BoxFit.scaleDown,
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            Icon(icon, size: 28, color: primary ? Colors.black : W.ink),
            if (label != null) ...[const SizedBox(width: 4), Text(label!, style: W.title(15, color: primary ? Colors.black : W.ink))],
          ]),
        ),
      ),
    ),
  );
}

class _ClockChip extends StatelessWidget {
  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: TalkClock.instance,
    builder: (context, _) {
      final c = TalkClock.instance;
      return GestureDetector(
        onTap: () {
          Fb.click();
          c.toggle();
        },
        onLongPress: () {
          Fb.bump();
          c.reset();
        },
        child: Container(
          decoration: BoxDecoration(color: c.running ? W.green.withValues(alpha: 0.25) : W.control, borderRadius: BorderRadius.circular(16)),
          alignment: Alignment.center,
          child: Text(c.text, style: W.title(15).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
        ),
      );
    },
  );
}

/// The whole screen as a clicker: most of it is "next", like a remote.
class PresenterScreen extends StatelessWidget {
  const PresenterScreen({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => Scaffold(
    backgroundColor: W.canvas,
    body: SafeArea(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: ListenableBuilder(
          listenable: state,
          builder: (context, _) {
            final status = state.feeds['desktop:presenter']?['status'] as String? ?? '';
            return Column(children: [
              Row(children: [
                IconButton(onPressed: () => Navigator.of(context).pop(), icon: const Icon(Icons.close_rounded, color: W.ink2)),
                Expanded(child: Text(status, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(13, color: W.ink3))),
                SizedBox(width: 120, height: 44, child: _ClockChip()),
              ]),
              const SizedBox(height: 12),
              Expanded(
                child: Row(children: [
                  Expanded(child: _PresButton(icon: Icons.chevron_left_rounded, label: 'Back', onTap: () => _pres(state, 'prev'))),
                  const SizedBox(width: 12),
                  Expanded(flex: 3, child: _PresButton(icon: Icons.chevron_right_rounded, label: 'Next', primary: true, onTap: () => _pres(state, 'next'))),
                ]),
              ),
              const SizedBox(height: 12),
              SizedBox(
                height: 56,
                child: Row(children: [
                  Expanded(child: _PresButton(icon: Icons.play_arrow_rounded, label: 'Start', onTap: () => _pres(state, 'start'))),
                  const SizedBox(width: 12),
                  Expanded(child: _PresButton(icon: Icons.dark_mode_rounded, label: 'Black', onTap: () => _pres(state, 'black'))),
                  const SizedBox(width: 12),
                  Expanded(child: _PresButton(icon: Icons.stop_rounded, label: 'End', onTap: () => _pres(state, 'end'))),
                ]),
              ),
            ]);
          },
        ),
      ),
    ),
  );
}
