// "Add a widget": a big card over the deck. Widgets | Apps & integrations
// at the top, a rail of categories (the PC's own) on the left and a grid
// of live previews; an app shows its panel (all its controls in one tile)
// apart from its single tiles. Tap a card to drop the widget in at its
// natural size (or the largest free area, if that doesn't fit); hold it to
// drag it onto the deck (the card fades out of the way while the finger is
// down).

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'morph.dart';
import 'grid.dart' show naturalSize, naturalSpot;
import 'theme.dart';
import 'tiles.dart' show buildTile, kindIcon;

/// Opens the picker for [pageId]. With [at] (a tapped empty cell) a tap
/// places into the largest free area covering that cell.
/// It grows out of [origin] (else what was touched).
Future<void> showPicker(BuildContext context, DeckState state, String pageId, {(int, int)? at, Rect? origin}) {
  Fb.tick();
  LastTouch.install();
  final route = _PickerRoute(state: state, pageId: pageId, at: at, origin: MorphOrigin.fromTouch(rect: origin, radius: 18));
  return Navigator.of(context).push<void>(route);
}

/// Categories of Mira's own widgets, in rail order. Every other catalog
/// category is an app or integration (Discord, OBS, a plugin…); the PC
/// splits on the same list (catalog.rs `BUILT_IN`).
const builtInCategories = [
  'Media', 'Audio', 'System', 'Info', 'Time', 'Desktop', 'Power & focus', 'Input', 'Tools', 'Phone media', 'Notes', 'Custom',
];

/// Apps in rail order when present; others (plugins) follow by name.
const _appOrder = ['Discord', 'Meetings', 'OBS', 'Streams', 'Home Assistant', 'Radio', 'AI', 'Dev', 'Games'];

/// Apps Mira can connect to, and what to set up for each (shown under
/// "Set up more" while they offer nothing).
const knownApps = {
  'Discord': 'Discord desktop app',
  'OBS': 'OBS WebSocket',
  'Streams': 'Twitch or YouTube',
  'Home Assistant': 'Home Assistant',
  'Radio': 'internet radio stations',
  'Dev': 'GitHub',
};

bool isAppCategory(String c) => !builtInCategories.contains(c);

/// A category's name in the picker.
String categoryLabel(String c) => switch (c) {
  'Info' => 'Weather',
  'Phone media' => 'Phone',
  'Streams' => 'Twitch & YouTube',
  'Dev' => 'Developer',
  'AI' => 'AI agents',
  _ => c,
};

IconData categoryIcon(String c) => switch (c) {
  'All' => Icons.apps_rounded,
  'Media' => Icons.music_note_rounded,
  'Audio' => Icons.volume_up_rounded,
  'System' => Icons.memory_rounded,
  'Info' => Icons.wb_sunny_rounded,
  'Time' => Icons.timer_rounded,
  'Desktop' => Icons.desktop_windows_rounded,
  'Power & focus' => Icons.bolt_rounded,
  'Input' => Icons.keyboard_rounded,
  'Tools' => Icons.handyman_rounded,
  'Phone media' => Icons.smartphone_rounded,
  'Notes' => Icons.checklist_rounded,
  'Custom' => Icons.tune_rounded,
  'Discord' => Icons.headset_mic_rounded,
  'Meetings' => Icons.video_call_rounded,
  'OBS' => Icons.videocam_rounded,
  'Streams' => Icons.live_tv_rounded,
  'Home Assistant' => Icons.home_rounded,
  'Radio' => Icons.radio_rounded,
  'AI' => Icons.auto_awesome_rounded,
  'Dev' => Icons.code_rounded,
  'Games' => Icons.sports_esports_rounded,
  _ => Icons.extension_rounded, // a plugin
};

/// One control per tile (a button or toggle); else a panel or widget.
bool isSingleTile(CatalogEntry e) => (e.kind == 'Button' || e.kind == 'Toggle') && e.w * e.h <= 2;

/// The categories of [catalog] in one section ([apps] or Mira's own), in rail order.
List<String> pickerCategories(Iterable<CatalogEntry> catalog, {required bool apps}) {
  final present = {for (final e in catalog) e.category};
  if (!apps) return [for (final c in builtInCategories) if (present.contains(c)) c];
  final others = present.where((c) => isAppCategory(c) && !_appOrder.contains(c)).toList()..sort();
  return [for (final c in _appOrder) if (present.contains(c)) c, ...others];
}

/// [entries] of one app, panels and widgets first, then its single tiles.
(List<CatalogEntry>, List<CatalogEntry>) panelsAndTiles(Iterable<CatalogEntry> entries) {
  final panels = <CatalogEntry>[], tiles = <CatalogEntry>[];
  for (final e in entries) {
    (isSingleTile(e) ? tiles : panels).add(e);
  }
  return (panels, tiles);
}

/// Where a tap places [e] on [page], as (x, y, w, h): at its natural size
/// (the catalog's) covering [at] when given; if that doesn't fit, the
/// largest free area cut to that size. Null: no room for even its minimum.
(int, int, int, int)? pickerSpot(CatalogEntry e, PageDef page, int cols, int rows, {(int, int)? at}) {
  final (nw, nh) = naturalSize(e.kind, e.w, e.h, cols, rows);
  return naturalSpot(page.tiles, e.kind, nw, nh, cols, rows, at: at);
}

// ---- the route ---------------------------------------------------------------------------------

/// Like the big card (wsheets showBigCard) but it can step aside mid-drag:
/// the card and the dimming barrier fade out and stop taking touches, so
/// the deck's drop target under the finger gets the drag.
class _PickerRoute extends PopupRoute<void> with MorphRoute<void> {
  _PickerRoute({required this.state, required this.pageId, this.at, this.origin});
  final DeckState state;
  final String pageId;
  final (int, int)? at;
  final MorphOrigin? origin;

  /// True while a card is being dragged out.
  final hidden = ValueNotifier(false);

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.6);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close';

  @override
  Widget buildModalBarrier() => ValueListenableBuilder<bool>(
    valueListenable: hidden,
    child: super.buildModalBarrier(),
    builder: (context, h, child) => IgnorePointer(
      ignoring: h,
      child: AnimatedOpacity(opacity: h ? 0 : 1, duration: W.quick, child: child),
    ),
  );

  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final mq = MediaQuery.of(context);
    return ValueListenableBuilder<bool>(
      valueListenable: hidden,
      builder: (context, h, child) => IgnorePointer(
        ignoring: h,
        child: AnimatedOpacity(opacity: h ? 0 : 1, duration: W.quick, child: child),
      ),
      child: Padding(
        padding: EdgeInsets.fromLTRB(12 + mq.padding.left, 10 + mq.padding.top, 12 + mq.padding.right, 10 + mq.padding.bottom),
        child: MorphFrom(
          animation: morph,
          origin: origin,
          child: _SwipeAway(
            child: Glass(
              tint: look.glass == 'all' ? const Color(0x99161618) : const Color(0xFF161618),
              overImagery: false,
              shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(32), side: const BorderSide(color: W.hairline)),
              child: ClipRSuperellipse(
                borderRadius: BorderRadius.circular(32),
                child: Material(
                  type: MaterialType.transparency,
                  child: _Picker(state: state, pageId: pageId, at: at, route: this),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  /// Closes the picker if it's still open (top or not).
  void close() {
    final nav = navigator;
    if (nav == null || !isActive) return;
    isCurrent ? nav.pop() : nav.removeRoute(this);
  }

  @override
  void dispose() {
    hidden.dispose();
    super.dispose();
  }
}

/// Swipe the card right to close it (follows the finger).
class _SwipeAway extends StatefulWidget {
  const _SwipeAway({required this.child});
  final Widget child;
  @override
  State<_SwipeAway> createState() => _SwipeAwayState();
}

class _SwipeAwayState extends State<_SwipeAway> {
  double _dx = 0;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onHorizontalDragUpdate: (d) => setState(() => _dx = math.max(0, _dx + d.delta.dx)),
    onHorizontalDragEnd: (d) {
      if (_dx > 120 || (d.primaryVelocity ?? 0) > 600) {
        Navigator.of(context).pop();
      } else {
        setState(() => _dx = 0);
      }
    },
    child: AnimatedContainer(
      duration: _dx == 0 ? W.medium : Duration.zero,
      curve: W.spring,
      transform: Matrix4.translationValues(_dx, 0, 0),
      child: widget.child,
    ),
  );
}

// ---- the picker --------------------------------------------------------------------------------

class _Picker extends StatefulWidget {
  const _Picker({required this.state, required this.pageId, required this.route, this.at});
  final DeckState state;
  final String pageId;
  final (int, int)? at;
  final _PickerRoute route;
  @override
  State<_Picker> createState() => _PickerState();
}

class _PickerState extends State<_Picker> {
  /// Apps & integrations (else Mira's own widgets).
  bool apps = false;

  /// The chosen category per section ('All' = every one, under headings).
  final cat = <bool, String>{false: 'All', true: 'All'};

  static const _gap = 12.0, _side = 16.0;

  void _place(CatalogEntry e) {
    final s = widget.state;
    final l = s.layout;
    final page = l?.pages.where((p) => p.id == widget.pageId).firstOrNull;
    final spot = page == null ? null : pickerSpot(e, page, l!.cols, l.rows, at: widget.at);
    if (spot != null) {
      Fb.click();
      s.addControlAt(widget.pageId, e.id, spot.$1, spot.$2, spot.$3, spot.$4);
    } else {
      // No free area big enough here: let the PC find a spot (or say no room).
      Fb.bump();
      s.addControl(widget.pageId, e.id, at: widget.at);
    }
    widget.route.close();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final s = widget.state;
      final cats = pickerCategories(s.catalog, apps: apps);
      final current = cats.contains(cat[apps]) ? cat[apps]! : 'All';
      final page = s.layout?.pages.where((p) => p.id == widget.pageId).firstOrNull;
      final notSetUp = [for (final a in knownApps.keys) if (!s.catalog.any((e) => e.category == a)) a];
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Header (fixed).
          Padding(
            padding: const EdgeInsets.fromLTRB(22, 18, 14, 10),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text('Add a widget', style: W.title(24, weight: FontWeight.w700)),
                      if (page != null)
                        Padding(
                          padding: const EdgeInsets.only(top: 2),
                          child: Text('To “${page.name}”. Tap to add, hold to place it yourself.', style: W.body(13, color: W.ink3)),
                        ),
                    ],
                  ),
                ),
                _Sections(
                  apps: apps,
                  onChanged: (v) {
                    if (v == apps) return;
                    Fb.tick();
                    setState(() => apps = v);
                  },
                ),
                const SizedBox(width: 12),
                _CloseButton(onTap: widget.route.close),
              ],
            ),
          ),
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // The category rail.
                SizedBox(
                  width: 176,
                  child: ListView(
                    padding: const EdgeInsets.fromLTRB(12, 2, 4, 20),
                    children: [
                      for (final c in ['All', ...cats])
                        _RailItem(
                          label: c == 'All' ? (apps ? 'All apps' : 'All widgets') : categoryLabel(c),
                          icon: categoryIcon(c),
                          count: c == 'All'
                              ? s.catalog.where((e) => isAppCategory(e.category) == apps).length
                              : s.catalog.where((e) => e.category == c).length,
                          selected: c == current,
                          onTap: () {
                            if (c == current) return;
                            Fb.tick();
                            setState(() => cat[apps] = c);
                          },
                        ),
                    ],
                  ),
                ),
                Expanded(
                  child: LayoutBuilder(
                    builder: (context, box) => _content(s, cats, current, notSetUp, box.maxWidth),
                  ),
                ),
              ],
            ),
          ),
        ],
      );
    },
  );

  Widget _content(DeckState s, List<String> cats, String current, List<String> notSetUp, double width) {
    final cols = math.max(2, ((width - 2 * _side + _gap) / (150 + _gap)).floor());
    final cardW = (width - 2 * _side - (cols - 1) * _gap) / cols;
    final grid = SliverGridDelegateWithFixedCrossAxisCount(
      crossAxisCount: cols,
      crossAxisSpacing: _gap,
      mainAxisSpacing: 14,
      mainAxisExtent: cardW * 0.62 + 30, // preview + name
    );
    // Single buttons need less room: more across.
    final denseCols = cols + 2;
    final denseW = (width - 2 * _side - (denseCols - 1) * _gap) / denseCols;
    final dense = SliverGridDelegateWithFixedCrossAxisCount(
      crossAxisCount: denseCols,
      crossAxisSpacing: _gap,
      mainAxisSpacing: 14,
      mainAxisExtent: denseW * 0.8 + 30,
    );
    bool ok(CatalogEntry e) => !s.unsupported.contains(e.id);
    final slivers = <Widget>[];
    void heading(String title, {String? sub, IconData? icon, bool first = false}) => slivers.add(
      SliverPadding(
        padding: EdgeInsets.fromLTRB(_side + 4, first ? 2 : 22, _side, 10),
        sliver: SliverToBoxAdapter(child: _Heading(title: title, sub: sub, icon: icon)),
      ),
    );
    void cards(List<CatalogEntry> items) {
      if (items.isEmpty) return;
      slivers.add(
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: _side),
          sliver: SliverGrid(
            gridDelegate: items.every(isSingleTile) ? dense : grid,
            delegate: SliverChildBuilderDelegate(
              (context, i) => _PickerCard(
                entry: items[i],
                state: s,
                onTap: () => _place(items[i]),
                onDragStart: () => widget.route.hidden.value = true,
                onDragEnd: () {
                  widget.route.hidden.value = false;
                  widget.route.close();
                },
              ),
              childCount: items.length,
            ),
          ),
        ),
      );
    }

    // An app: its panel(s) first, then each control as a tile of its own.
    void app(String c, {required bool named, required bool first}) {
      final (panels, tiles) = panelsAndTiles(s.catalog.where((e) => e.category == c && ok(e)));
      if (panels.isEmpty && tiles.isEmpty) return;
      if (named) heading(categoryLabel(c), icon: categoryIcon(c), first: first);
      if (panels.isNotEmpty && tiles.isNotEmpty) {
        slivers.add(_subHeading('PANEL', 'Its controls together in one tile', top: named ? 0 : 2));
      }
      cards(panels);
      if (panels.isNotEmpty && tiles.isNotEmpty) {
        slivers.add(_subHeading('SINGLE TILES', 'One control per tile, to place where you like', top: 18));
      }
      cards(tiles);
    }

    final shown = current == 'All' ? cats : [current];
    for (var i = 0; i < shown.length; i++) {
      final c = shown[i];
      if (isAppCategory(c)) {
        app(c, named: current == 'All', first: i == 0);
      } else {
        final items = s.catalog.where((e) => e.category == c && ok(e)).toList();
        if (items.isEmpty) continue;
        if (current == 'All') heading(categoryLabel(c), icon: categoryIcon(c), first: i == 0);
        if (current != 'All' && i == 0) slivers.add(const SliverToBoxAdapter(child: SizedBox(height: 4)));
        cards(items);
      }
    }
    if (slivers.isEmpty) {
      slivers.add(
        SliverFillRemaining(
          hasScrollBody: false,
          child: Center(child: Text(apps ? 'No apps connected yet' : 'Nothing here', style: W.body(14, color: W.ink3))),
        ),
      );
    }

    // What this PC can't run, greyed.
    final missing = s.catalog.where((e) => shown.contains(e.category) && !ok(e)).toList();
    if (missing.isNotEmpty) {
      heading('Not supported by ${s.host ?? 'this PC'}', sub: 'This computer doesn\'t report what these need.');
      slivers.add(
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: _side),
          sliver: SliverIgnorePointer(
            sliver: SliverOpacity(
              opacity: 0.4,
              sliver: SliverGrid(
                gridDelegate: grid,
                delegate: SliverChildBuilderDelegate(
                  (context, i) => ColorFiltered(
                    colorFilter: const ColorFilter.matrix([0.33, 0.33, 0.33, 0, 0, 0.33, 0.33, 0.33, 0, 0, 0.33, 0.33, 0.33, 0, 0, 0, 0, 0, 1, 0]),
                    child: _PickerCard(entry: missing[i], state: s),
                  ),
                  childCount: missing.length,
                ),
              ),
            ),
          ),
        ),
      );
    }
    // Apps that could be here once connected on the PC.
    if (apps && current == 'All' && notSetUp.isNotEmpty) {
      heading('Set up more', sub: 'Connect these in the PC\'s admin panel → Integrations.');
      slivers.add(
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: _side),
          sliver: SliverToBoxAdapter(
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final a in notSetUp)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                    decoration: ShapeDecoration(color: W.raised.withValues(alpha: 0.5), shape: const StadiumBorder()),
                    child: Row(mainAxisSize: MainAxisSize.min, children: [
                      Icon(categoryIcon(a), size: 16, color: W.ink3),
                      const SizedBox(width: 6),
                      Text(categoryLabel(a), style: W.body(13, color: W.ink2, weight: FontWeight.w600)),
                      Text('  ·  ${knownApps[a]}', style: W.body(12, color: W.ink3)),
                    ]),
                  ),
              ],
            ),
          ),
        ),
      );
    }
    slivers.add(const SliverToBoxAdapter(child: SizedBox(height: 24)));
    return CustomScrollView(key: ValueKey('$apps/$current'), slivers: slivers);
  }

  Widget _subHeading(String title, String sub, {double top = 0}) => SliverPadding(
    padding: EdgeInsets.fromLTRB(_side + 4, top, _side, 8),
    sliver: SliverToBoxAdapter(
      child: Row(children: [
        Text(title, style: W.eyebrow(11, color: W.ink2)),
        const SizedBox(width: 8),
        Flexible(child: Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3))),
      ]),
    ),
  );
}

/// Widgets | Apps.
class _Sections extends StatelessWidget {
  const _Sections({required this.apps, required this.onChanged});
  final bool apps;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) => Container(
    height: 36,
    padding: const EdgeInsets.all(3),
    decoration: const ShapeDecoration(color: W.raised, shape: StadiumBorder()),
    child: Row(mainAxisSize: MainAxisSize.min, children: [
      for (final (v, label) in [(false, 'Widgets'), (true, 'Apps & integrations')])
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => onChanged(v),
          child: AnimatedContainer(
            duration: W.quick,
            padding: const EdgeInsets.symmetric(horizontal: 16),
            alignment: Alignment.center,
            decoration: ShapeDecoration(color: v == apps ? Colors.white : Colors.transparent, shape: const StadiumBorder()),
            child: Text(label, style: W.body(13, color: v == apps ? Colors.black : W.ink2, weight: FontWeight.w600)),
          ),
        ),
    ]),
  );
}

/// One row of the category rail.
class _RailItem extends StatelessWidget {
  const _RailItem({required this.label, required this.icon, required this.count, required this.selected, required this.onTap});
  final String label;
  final IconData icon;
  final int count;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 2),
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: onTap,
      child: AnimatedContainer(
        duration: W.quick,
        height: 40,
        padding: const EdgeInsets.symmetric(horizontal: 12),
        decoration: ShapeDecoration(
          color: selected ? Colors.white : Colors.transparent,
          shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14)),
        ),
        child: Row(children: [
          Icon(icon, size: 18, color: selected ? Colors.black : W.ink2),
          const SizedBox(width: 10),
          Expanded(
            child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(13.5, color: selected ? Colors.black : W.ink, weight: FontWeight.w600)),
          ),
          Text('$count', style: W.body(12, color: selected ? Colors.black54 : W.ink3)),
        ]),
      ),
    ),
  );
}

/// A section heading in the grid: an icon, the name, and a quiet note.
class _Heading extends StatelessWidget {
  const _Heading({required this.title, this.sub, this.icon});
  final String title;
  final String? sub;
  final IconData? icon;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      Row(children: [
        if (icon != null) ...[Icon(icon, size: 18, color: W.ink2), const SizedBox(width: 8)],
        Flexible(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(17, weight: FontWeight.w700))),
      ]),
      if (sub != null) Padding(padding: const EdgeInsets.only(top: 2), child: Text(sub!, style: W.body(12.5, color: W.ink3))),
    ],
  );
}

class _CloseButton extends StatelessWidget {
  const _CloseButton({required this.onTap});
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: Container(
      width: 34,
      height: 34,
      decoration: const BoxDecoration(color: W.raised, shape: BoxShape.circle),
      child: const Icon(Icons.close_rounded, size: 19, color: W.ink2),
    ),
  );
}

// ---- a card --------------------------------------------------------------------------------------

/// One grid cell's size for the live preview, before it's scaled to fit.
const _cell = 90.0;

/// The real widget for [e] at its natural size, not taking touches.
Widget pickerPreview(CatalogEntry e, DeckState s) => IgnorePointer(
  child: SizedBox(
    width: e.w * _cell,
    height: e.h * _cell,
    // Kinds that need data that doesn't exist until placed (a checklist, a
    // plugin card, a webhook value) show their icon instead of an error.
    child: const {'Notes', 'Plugin', 'Display'}.contains(e.kind)
        ? Surface(child: Center(child: Icon(kindIcon(e.kind, e.icon), color: W.ink2, size: 34)))
        : buildTile(
            // Feeds, Smart Stacks and panels need their arguments (which feed, which widgets, which buttons).
            const {'Feed', 'Stack', 'Panel'}.contains(e.kind) && e.kindJson != null
                ? TileDef.ofKind('gallery-${e.id}', 0, 0, e.w, e.h, e.name, e.icon, e.kindJson!)
                : TileDef('gallery-${e.id}', 0, 0, e.w, e.h, e.name, e.icon, e.kind, _metricFor(e)),
            s),
  ),
);

class _PickerCard extends StatelessWidget {
  const _PickerCard({required this.entry, required this.state, this.onTap, this.onDragStart, this.onDragEnd});
  final CatalogEntry entry;
  final DeckState state;
  final VoidCallback? onTap, onDragStart, onDragEnd;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, box) {
      final previewH = box.maxHeight - 30;
      final card = Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            decoration: ShapeDecoration(
              color: W.raised.withValues(alpha: 0.35),
              shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(20)),
            ),
            padding: const EdgeInsets.all(8),
            child: SizedBox(height: previewH - 16, child: FittedBox(fit: BoxFit.scaleDown, child: pickerPreview(entry, state))),
          ),
          const SizedBox(height: 8),
          Text(entry.name, maxLines: 1, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: W.body(13, color: W.ink, weight: FontWeight.w600)),
        ],
      );
      if (onTap == null) return card;
      // The feedback: the preview at the card's size, under the finger.
      final scale = math.min((box.maxWidth - 16) / (entry.w * _cell), (previewH - 16) / (entry.h * _cell)).clamp(0.0, 1.0);
      return LongPressDraggable<CatalogEntry>(
        data: entry,
        dragAnchorStrategy: (d, context, position) => Offset(entry.w * _cell * scale / 2, entry.h * _cell * scale / 2),
        feedback: Material(
          type: MaterialType.transparency,
          child: SizedBox(
            width: entry.w * _cell * scale,
            height: entry.h * _cell * scale,
            child: FittedBox(child: pickerPreview(entry, state)),
          ),
        ),
        childWhenDragging: Opacity(opacity: 0.3, child: card),
        onDragStarted: () {
          Fb.tick();
          onDragStart?.call();
        },
        onDragEnd: (_) => onDragEnd?.call(),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onTap,
          child: card,
        ),
      );
    },
  );
}

/// The kind argument the preview needs: a stat's metric, a weather or
/// music view.
String? _metricFor(CatalogEntry e) => switch (e.kind) {
  'Stat' => _metricOf(e.id),
  'WeatherView' => _viewOf(e.id),
  'MusicView' => _musicOf(e.id),
  _ => null,
};

/// Gallery id → the music view it shows.
String _musicOf(String id) => switch (id) {
  'music_viz' || 'music_viz_s' => 'visualizer',
  'music_lyrics' || 'music_lyrics_l' => 'lyrics',
  'music_upnext' || 'music_upnext_m' => 'upnext',
  _ => 'vinyl',
};

/// Gallery id → the weather view it shows.
String _viewOf(String id) => switch (id) {
  'weather_sun' => 'sun',
  'weather_hourly' => 'hourly',
  'weather_week' || 'weather_week_l' => 'week',
  'weather_text' => 'text',
  _ => 'sky',
};

/// Gallery id → the stat it shows.
String _metricOf(String id) => switch (id) {
  'memory' => 'mem',
  'network' => 'net',
  'cpu_temp' || 'cores' || 'gpu' || 'fans' || 'battery' || 'temps' => id,
  _ => 'cpu',
};
