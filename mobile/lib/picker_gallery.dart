// "Add a widget": a big card over the deck with fixed filter chips and a
// 4-across grid of live previews. Tap a card to drop the widget into the
// largest free area of the screen; hold it to drag it onto the deck (the
// card fades out of the way while the finger is down).

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'grid.dart' show largestFree, minSize;
import 'theme.dart';
import 'tiles.dart' show buildTile, kindIcon;

/// Opens the picker for [pageId]. With [at] (a tapped empty cell) a tap
/// places into the largest free area covering that cell.
Future<void> showPicker(BuildContext context, DeckState state, String pageId, {(int, int)? at}) {
  Fb.tick();
  final route = _PickerRoute(state: state, pageId: pageId, at: at);
  return Navigator.of(context).push<void>(route);
}

/// The filter chips, in order.
const pickerChips = ['All', 'Music', 'Weather', 'Time', 'PC stats', 'Controls', 'Lists', 'AI', 'Phone', 'Plugins', 'Custom'];

/// Which chip a catalog entry belongs to (null: only under All).
String? pickerChipOf(CatalogEntry e) {
  if (e.category == 'Custom') return 'Custom';
  return switch (e.kind) {
    'NowPlaying' || 'MusicView' || 'Mixer' => 'Music',
    'Weather' || 'WeatherView' => 'Weather',
    'Clock' || 'Timer' || 'Pomodoro' || 'Stopwatch' => 'Time',
    'Stat' => 'PC stats',
    'Button' || 'Toggle' || 'Slider' || 'Touchpad' || 'Controls' => 'Controls',
    'Notifications' || 'Notes' || 'Feed' || 'Glance' || 'Display' => 'Lists',
    'AiSessions' || 'AiUsage' => 'AI',
    'PhoneMic' || 'PhoneCamera' || 'PcAudioHere' => 'Phone',
    'Plugin' => 'Plugins',
    _ => null,
  };
}

/// Where a tap places [e] on [page]: the largest free area (covering [at]
/// when given), as (x, y, w, h); null when it's smaller than the widget's
/// minimum (or nothing is free).
(int, int, int, int)? pickerSpot(CatalogEntry e, PageDef page, int cols, int rows, {(int, int)? at}) {
  final r = largestFree(page.tiles, cols, rows, contains: at);
  if (r == null) return null;
  final (mw, mh) = minSize(e.kind);
  return r.$3 >= mw && r.$4 >= mh ? r : null;
}

// ---- the route ---------------------------------------------------------------------------------

/// Like the big card (wsheets showBigCard) but it can step aside mid-drag:
/// the card and the dimming barrier fade out and stop taking touches, so
/// the deck's drop target under the finger gets the drag.
class _PickerRoute extends PopupRoute<void> {
  _PickerRoute({required this.state, required this.pageId, this.at});
  final DeckState state;
  final String pageId;
  final (int, int)? at;

  /// True while a card is being dragged out.
  final hidden = ValueNotifier(false);

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.6);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close';
  @override
  Duration get transitionDuration => const Duration(milliseconds: 380);
  @override
  Duration get reverseTransitionDuration => const Duration(milliseconds: 240);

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
    );
  }

  @override
  Widget buildTransitions(BuildContext context, Animation<double> a, Animation<double> s, Widget child) {
    final t = CurvedAnimation(parent: a, curve: W.ease, reverseCurve: Curves.easeInCubic);
    return AnimatedBuilder(
      animation: t,
      child: child,
      builder: (context, child) => Transform.scale(
        scale: 0.94 + 0.06 * t.value,
        child: Opacity(opacity: t.value.clamp(0.0, 1.0), child: child),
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
  String chip = 'All';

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
      final present = {for (final c in s.catalog) ?pickerChipOf(c)};
      final chips = [for (final c in pickerChips) if (c == 'All' || present.contains(c)) c];
      final current = chips.contains(chip) ? chip : 'All';
      final all = s.catalog.where((c) => current == 'All' || pickerChipOf(c) == current).toList();
      final items = all.where((c) => !s.unsupported.contains(c.id)).toList();
      final missing = all.where((c) => s.unsupported.contains(c.id)).toList();
      final page = s.layout?.pages.where((p) => p.id == widget.pageId).firstOrNull;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Header (fixed).
          Padding(
            padding: const EdgeInsets.fromLTRB(22, 18, 14, 8),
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
                _CloseButton(onTap: widget.route.close),
              ],
            ),
          ),
          // Filter chips (fixed, scroll sideways).
          SizedBox(
            height: 34,
            child: ListView(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.symmetric(horizontal: _side),
              children: [
                for (final c in chips)
                  Padding(
                    padding: const EdgeInsets.only(right: 6),
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: () {
                        if (c == current) return;
                        Fb.tick();
                        setState(() => chip = c);
                      },
                      child: AnimatedContainer(
                        duration: W.quick,
                        padding: const EdgeInsets.symmetric(horizontal: 14),
                        alignment: Alignment.center,
                        decoration: ShapeDecoration(color: c == current ? Colors.white : W.raised, shape: const StadiumBorder()),
                        child: Text(c, style: W.body(13, color: c == current ? Colors.black : W.ink2, weight: FontWeight.w600)),
                      ),
                    ),
                  ),
              ],
            ),
          ),
          const SizedBox(height: 10),
          // The grid (scrolls).
          Expanded(
            child: LayoutBuilder(
              builder: (context, box) {
                final cardW = (box.maxWidth - 2 * _side - 3 * _gap) / 4;
                final extent = cardW * 0.62 + 30; // preview + name
                SliverGridDelegate grid() => SliverGridDelegateWithFixedCrossAxisCount(
                  crossAxisCount: 4,
                  crossAxisSpacing: _gap,
                  mainAxisSpacing: 14,
                  mainAxisExtent: extent,
                );
                return CustomScrollView(
                  key: ValueKey(current),
                  slivers: [
                    SliverPadding(
                      padding: const EdgeInsets.fromLTRB(_side, 4, _side, 0),
                      sliver: SliverGrid(
                        gridDelegate: grid(),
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
                    if (missing.isNotEmpty) ...[
                      SliverPadding(
                        padding: const EdgeInsets.fromLTRB(_side + 6, 26, _side, 12),
                        sliver: SliverToBoxAdapter(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text('NOT SUPPORTED BY ${(s.host ?? 'THIS PC').toUpperCase()}', style: W.eyebrow(11)),
                              const SizedBox(height: 4),
                              Text('This computer doesn\'t report what these need.', style: W.body(12.5, color: W.ink3)),
                            ],
                          ),
                        ),
                      ),
                      SliverPadding(
                        padding: const EdgeInsets.symmetric(horizontal: _side),
                        sliver: SliverIgnorePointer(
                          sliver: SliverOpacity(
                            opacity: 0.4,
                            sliver: SliverGrid(
                              gridDelegate: grid(),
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
                    ],
                    const SliverToBoxAdapter(child: SizedBox(height: 24)),
                  ],
                );
              },
            ),
          ),
        ],
      );
    },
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
            // Feeds and Smart Stacks need their arguments (which feed, which widgets).
            const {'Feed', 'Stack'}.contains(e.kind) && e.kindJson != null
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
