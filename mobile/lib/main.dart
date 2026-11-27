import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'deck_state.dart';
import 'grid.dart';
import 'src/rust/frb_generated.dart';
import 'tiles.dart';
import 'touchpad.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init();
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
  WakelockPlus.enable(); // a desk panel should stay on
  runApp(const MiraApp());
}

class MiraApp extends StatelessWidget {
  const MiraApp({super.key});
  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Mira',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      brightness: Brightness.dark,
      scaffoldBackgroundColor: kBg,
      colorScheme: const ColorScheme.dark(primary: Colors.white, secondary: kAccent, surface: kTile),
      fontFamily: 'Roboto',
    ),
    home: const DeckScreen(),
  );
}

void applyOrientation(bool allowPortrait) => SystemChrome.setPreferredOrientations(
  allowPortrait ? [] : const [DeviceOrientation.landscapeLeft, DeviceOrientation.landscapeRight],
);

class DeckScreen extends StatefulWidget {
  /// [state] and [autoStart] exist for tests/previews that render the deck
  /// without a live link.
  const DeckScreen({super.key, this.state, this.autoStart = true});
  final DeckState? state;
  final bool autoStart;
  @override
  State<DeckScreen> createState() => _DeckScreenState();
}

class _DeckScreenState extends State<DeckScreen> {
  late final DeckState state = widget.state ?? DeckState();
  final pager = PageController();
  int page = 0;
  bool dragging = false; // a tile is being moved/resized: freeze paging
  int _errorSeen = 0;
  int _showSeen = 0;
  int _toastSeen = 0;
  int _bannerSeen = 0;

  @override
  void initState() {
    super.initState();
    state.addListener(_onState);
    if (!widget.autoStart) return;
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      await state.loadPrefs();
      applyOrientation(state.allowPortrait);
      if (!mounted) return;
      final v = View.of(context);
      final shortest = v.physicalSize.shortestSide / v.devicePixelRatio;
      state.start(
        screenW: v.physicalSize.width.round(),
        screenH: v.physicalSize.height.round(),
        form: shortest >= 600 ? 'tablet' : 'phone',
      );
    });
  }

  @override
  void dispose() {
    state.removeListener(_onState);
    super.dispose();
  }

  void _onState() {
    if (state.errorSeq != _errorSeen && mounted) {
      _errorSeen = state.errorSeq;
      HapticFeedback.heavyImpact();
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(state.lastError ?? 'Edit failed'), behavior: SnackBarBehavior.floating),
      );
    }
    if (state.toastSeq != _toastSeen && mounted) {
      _toastSeen = state.toastSeq;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(state.lastToast ?? ''),
          behavior: SnackBarBehavior.floating,
          duration: const Duration(seconds: 3),
        ),
      );
    }
    if (state.bannerSeq != _bannerSeen && mounted) {
      _bannerSeen = state.bannerSeq;
      final n = state.banner!;
      final m = ScaffoldMessenger.of(context);
      m.hideCurrentMaterialBanner();
      m.showMaterialBanner(
        MaterialBanner(
          backgroundColor: kTileHi,
          leading: const Icon(Icons.notifications_rounded, color: kOrange),
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text('${n['app']} · ${n['title']}',
                  maxLines: 1, overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kText, fontWeight: FontWeight.w700)),
              if ((n['body'] as String).isNotEmpty)
                Text(n['body'], maxLines: 2, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted)),
            ],
          ),
          actions: [TextButton(onPressed: m.hideCurrentMaterialBanner, child: const Text('Dismiss'))],
        ),
      );
      Future.delayed(const Duration(seconds: 5), () {
        if (mounted && state.bannerSeq == _bannerSeen) m.hideCurrentMaterialBanner();
      });
    }
    final pages = state.layout?.pages.length ?? 0;
    if (pages > 0 && page >= pages) setState(() => page = pages - 1);
    // The PC switched apps and a screen follows that app.
    if (state.showSeq != _showSeen) {
      _showSeen = state.showSeq;
      final i = state.layout?.pages.indexWhere((p) => p.id == state.showPageId) ?? -1;
      if (i >= 0 && i != page && !state.editing && !dragging && pager.hasClients) {
        pager.animateToPage(i, duration: const Duration(milliseconds: 380), curve: Curves.easeInOutCubic);
      }
    }
  }

  String? get _pageId {
    final l = state.layout;
    if (l == null || l.pages.isEmpty) return null;
    return l.pages[page.clamp(0, l.pages.length - 1)].id;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: ListenableBuilder(
          listenable: state,
          builder: (context, _) {
            final layout = state.layout;
            return Padding(
              padding: const EdgeInsets.fromLTRB(14, 4, 14, 6),
              child: Column(
                children: [
                  _TopStrip(
                    state: state,
                    onAdd: () => _gallery(context),
                    onScreens: () => _screens(context),
                    onSettings: () => _settings(context),
                  ),
                  const SizedBox(height: 6),
                  Expanded(
                    child: layout == null
                        ? _Waiting(state: state)
                        : PageView.builder(
                            controller: pager,
                            physics: dragging ? const NeverScrollableScrollPhysics() : const PageScrollPhysics(),
                            itemCount: layout.pages.length,
                            onPageChanged: (i) => setState(() => page = i),
                            itemBuilder: (context, i) => DeckGrid(
                              layout: layout,
                              page: layout.pages[i],
                              state: state,
                              onDragging: (d) => setState(() => dragging = d),
                            ),
                          ),
                  ),
                  if (layout != null && layout.pages.length > 1)
                    _Dots(
                      count: layout.pages.length,
                      index: page,
                      onTap: (i) =>
                          pager.animateToPage(i, duration: const Duration(milliseconds: 280), curve: Curves.easeOut),
                    ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }

  void _gallery(BuildContext context) {
    final pageId = _pageId;
    if (pageId == null) return;
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => _Gallery(state: state, pageId: pageId),
    );
  }

  void _screens(BuildContext context) => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    showDragHandle: true,
    isScrollControlled: true,
    builder: (_) => _ScreensSheet(state: state),
  );

  void _settings(BuildContext context) => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (_) => _Settings(state: state),
  );
}

// ---- top strip & page dots ---------------------------------------------------------

class _TopStrip extends StatelessWidget {
  const _TopStrip({required this.state, required this.onAdd, required this.onScreens, required this.onSettings});
  final DeckState state;
  final VoidCallback onAdd, onScreens, onSettings;

  @override
  Widget build(BuildContext context) {
    if (state.editing) {
      return SizedBox(
        height: 40,
        child: Row(
          children: [
            FilledButton.tonalIcon(
              onPressed: onAdd,
              icon: const Icon(Icons.add_rounded),
              label: const Text('Add control'),
              style: FilledButton.styleFrom(backgroundColor: kTileHi, foregroundColor: kText),
            ),
            const SizedBox(width: 8),
            TextButton.icon(
              onPressed: onScreens,
              icon: const Icon(Icons.view_carousel_rounded),
              label: const Text('Screens'),
              style: TextButton.styleFrom(foregroundColor: kText),
            ),
            const Expanded(
              child: Text(
                'Drag to move · corner to resize',
                maxLines: 1,
                textAlign: TextAlign.right,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(color: kMuted, fontSize: 12),
              ),
            ),
            const SizedBox(width: 12),
            FilledButton(
              onPressed: () {
                HapticFeedback.selectionClick();
                state.setEditing(false);
              },
              style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
              child: const Text('Done', style: TextStyle(fontWeight: FontWeight.w700)),
            ),
          ],
        ),
      );
    }
    final (icon, color) = switch (state.path) {
      LinkPath.usb => (Icons.usb_rounded, kGreen),
      LinkPath.wifi => (Icons.wifi_rounded, const Color(0xFF64D2FF)),
      LinkPath.remote => (Icons.public_rounded, kOrange),
      LinkPath.offline => (Icons.link_off_rounded, kRed),
    };
    return SizedBox(
      height: 32,
      child: Row(
        children: [
          Icon(icon, size: 15, color: color),
          if (state.path == LinkPath.usb && state.wifiUp) ...[
            const SizedBox(width: 4),
            Icon(Icons.wifi_rounded, size: 13, color: color.withValues(alpha: 0.5)),
          ],
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              state.host ?? (state.path == LinkPath.offline ? 'Offline' : ''),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(color: kMuted, fontSize: 12.5, fontWeight: FontWeight.w600),
            ),
          ),
          _iconBtn(Icons.mouse_rounded, 'Touchpad & keyboard', () {
            Navigator.of(context).push(MaterialPageRoute(builder: (_) => const TouchpadScreen()));
          }),
          _iconBtn(Icons.edit_rounded, 'Edit screens', () {
            HapticFeedback.mediumImpact();
            state.setEditing(true);
          }),
          _iconBtn(Icons.tune_rounded, 'Settings', onSettings),
        ],
      ),
    );
  }

  Widget _iconBtn(IconData i, String tip, VoidCallback onTap) => IconButton(
    tooltip: tip,
    onPressed: onTap,
    visualDensity: VisualDensity.compact,
    iconSize: 20,
    icon: Icon(i, color: kMuted),
  );
}

class _Dots extends StatelessWidget {
  const _Dots({required this.count, required this.index, required this.onTap});
  final int count, index;
  final ValueChanged<int> onTap;
  @override
  Widget build(BuildContext context) => SizedBox(
    height: 22,
    child: Row(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        for (var i = 0; i < count; i++)
          GestureDetector(
            onTap: () => onTap(i),
            behavior: HitTestBehavior.opaque,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 6),
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 200),
                width: i == index ? 18 : 7,
                height: 7,
                decoration: BoxDecoration(
                  color: i == index ? Colors.white : Colors.white30,
                  borderRadius: BorderRadius.circular(4),
                ),
              ),
            ),
          ),
      ],
    ),
  );
}

// ---- grid with iOS-style edit mode ---------------------------------------------------

class DeckGrid extends StatefulWidget {
  const DeckGrid({super.key, required this.layout, required this.page, required this.state, required this.onDragging});
  final DeckLayout layout;
  final PageDef page;
  final DeckState state;
  final ValueChanged<bool> onDragging;
  @override
  State<DeckGrid> createState() => _DeckGridState();
}

class _DeckGridState extends State<DeckGrid> with SingleTickerProviderStateMixin {
  static const gap = 12.0;
  late final AnimationController _jiggle = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 260),
  );

  // Active gesture
  String? _id;
  bool _resizing = false;
  Offset _delta = Offset.zero;
  List<TileDef>? _preview; // others' positions while dragging

  @override
  void dispose() {
    _jiggle.dispose();
    super.dispose();
  }

  void _syncJiggle(bool editing) {
    if (editing && !_jiggle.isAnimating) {
      _jiggle.repeat(reverse: true);
    } else if (!editing && _jiggle.isAnimating) {
      _jiggle.stop();
      _jiggle.value = 0.5;
    }
  }

  (int, int, int, int) _target(TileDef t, double cw, double ch) {
    final sx = cw + gap, sy = ch + gap;
    if (_resizing) {
      final w = ((t.w * sx + _delta.dx) / sx).round().clamp(1, widget.layout.cols - t.x);
      final h = ((t.h * sy + _delta.dy) / sy).round().clamp(1, widget.layout.rows - t.y);
      return (t.x, t.y, w, h);
    }
    final x = ((t.x * sx + _delta.dx) / sx).round().clamp(0, widget.layout.cols - t.w);
    final y = ((t.y * sy + _delta.dy) / sy).round().clamp(0, widget.layout.rows - t.h);
    return (x, y, t.w, t.h);
  }

  void _start(TileDef t, bool resize) {
    HapticFeedback.selectionClick();
    setState(() {
      _id = t.id;
      _resizing = resize;
      _delta = Offset.zero;
      _preview = null;
    });
    widget.onDragging(true);
  }

  void _update(TileDef t, Offset d, double cw, double ch) {
    _delta += d;
    final (x, y, w, h) = _target(t, cw, ch);
    final p = placeTile(widget.page.tiles, t.id, x, y, w, h, widget.layout.cols, widget.layout.rows);
    setState(() => _preview = p ?? _preview);
  }

  void _end(TileDef t, double cw, double ch) {
    final (x, y, w, h) = _target(t, cw, ch);
    final p = placeTile(widget.page.tiles, t.id, x, y, w, h, widget.layout.cols, widget.layout.rows);
    if (p == null) {
      HapticFeedback.heavyImpact(); // no room: snap back
    } else {
      final changed = <TileDef>[];
      for (final n in p) {
        final o = widget.page.tiles.firstWhere((e) => e.id == n.id);
        if (o.x != n.x || o.y != n.y || o.w != n.w || o.h != n.h) {
          o
            ..x = n.x
            ..y = n.y
            ..w = n.w
            ..h = n.h;
          changed.add(o);
        }
      }
      if (changed.isNotEmpty) {
        HapticFeedback.lightImpact();
        widget.state.place(widget.page.id, changed);
      }
    }
    setState(() {
      _id = null;
      _preview = null;
      _delta = Offset.zero;
    });
    widget.onDragging(false);
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final l = widget.layout;
      final editing = widget.state.editing;
      // Landscape-first: portrait shows the grid transposed (read-only).
      final portrait = c.maxHeight > c.maxWidth && l.cols > l.rows;
      final canEdit = editing && !portrait;
      _syncJiggle(canEdit);
      final cols = portrait ? l.rows : l.cols, rows = portrait ? l.cols : l.rows;
      final cw = (c.maxWidth - gap * (cols - 1)) / cols;
      final ch = (c.maxHeight - gap * (rows - 1)) / rows;
      Rect rectOf(int x, int y, int w, int h) {
        final (rx, ry, rw, rh) = portrait ? (y, x, h, w) : (x, y, w, h);
        return Rect.fromLTWH(rx * (cw + gap), ry * (ch + gap), rw * cw + (rw - 1) * gap, rh * ch + (rh - 1) * gap);
      }

      final tiles = widget.page.tiles;
      final shown = _preview ?? tiles;
      return GestureDetector(
        behavior: HitTestBehavior.translucent,
        onLongPress: portrait
            ? null
            : () {
                HapticFeedback.mediumImpact();
                widget.state.setEditing(true);
              },
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            // Fills the page so long-press works on empty space.
            const Positioned.fill(child: SizedBox.expand()),
            if (canEdit)
              for (var y = 0; y < rows; y++)
                for (var x = 0; x < cols; x++)
                  Positioned.fromRect(
                    rect: rectOf(x, y, 1, 1),
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        borderRadius: BorderRadius.circular(18),
                        border: Border.all(color: Colors.white10),
                      ),
                    ),
                  ),
            if (portrait && editing)
              const Center(child: Text('Rotate to landscape to edit', style: TextStyle(color: kMuted))),
            for (final t in tiles) _tile(t, shown, rectOf, cw, ch, canEdit),
          ],
        ),
      );
    },
  );

  Widget _tile(
    TileDef t,
    List<TileDef> shown,
    Rect Function(int, int, int, int) rectOf,
    double cw,
    double ch,
    bool canEdit,
  ) {
    final active = _id == t.id;
    final s = shown.firstWhere((e) => e.id == t.id, orElse: () => t);
    var rect = active ? rectOf(t.x, t.y, t.w, t.h) : rectOf(s.x, s.y, s.w, s.h);
    if (active && !_resizing) rect = rect.shift(_delta);
    if (active && _resizing) {
      rect = Rect.fromLTWH(
        rect.left,
        rect.top,
        math.max(cw * 0.6, rect.width + _delta.dx),
        math.max(ch * 0.6, rect.height + _delta.dy),
      );
    }
    Widget child = buildTile(t, widget.state);
    if (canEdit) {
      final phase = (t.id.hashCode % 7) / 7;
      child = AnimatedBuilder(
        animation: _jiggle,
        builder: (_, w) => Transform.rotate(
          angle: active ? 0 : (math.sin((_jiggle.value + phase) * math.pi * 2) * 0.012),
          child: w,
        ),
        child: IgnorePointer(child: child),
      );
      child = Stack(
        clipBehavior: Clip.none,
        children: [
          Positioned.fill(
            child: GestureDetector(
              onPanStart: (_) => _start(t, false),
              onPanUpdate: (d) => _update(t, d.delta, cw, ch),
              onPanEnd: (_) => _end(t, cw, ch),
              child: AnimatedScale(
                scale: active ? 1.06 : 1,
                duration: const Duration(milliseconds: 120),
                child: child,
              ),
            ),
          ),
          // Remove badge
          Positioned(
            left: -8,
            top: -8,
            child: GestureDetector(
              onTap: () {
                HapticFeedback.mediumImpact();
                widget.state.removeTile(widget.page.id, t.id);
              },
              child: Container(
                width: 28,
                height: 28,
                decoration: const BoxDecoration(color: Color(0xFF8E8E93), shape: BoxShape.circle),
                child: const Icon(Icons.remove_rounded, size: 20, color: Colors.black),
              ),
            ),
          ),
          // Resize handle
          Positioned(
            right: -6,
            bottom: -6,
            child: GestureDetector(
              onPanStart: (_) => _start(t, true),
              onPanUpdate: (d) => _update(t, d.delta, cw, ch),
              onPanEnd: (_) => _end(t, cw, ch),
              child: Container(
                width: 30,
                height: 30,
                decoration: const BoxDecoration(
                  color: Colors.white,
                  shape: BoxShape.circle,
                  boxShadow: [BoxShadow(color: Colors.black54, blurRadius: 6)],
                ),
                child: const Icon(Icons.open_in_full_rounded, size: 16, color: Colors.black),
              ),
            ),
          ),
        ],
      );
    }
    return AnimatedPositioned(
      key: ValueKey(t.id),
      duration: active ? Duration.zero : const Duration(milliseconds: 220),
      curve: Curves.easeOutCubic,
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
      child: child,
    );
  }
}

// ---- add-control gallery --------------------------------------------------------------

class _Gallery extends StatelessWidget {
  const _Gallery({required this.state, required this.pageId});
  final DeckState state;
  final String pageId;

  @override
  Widget build(BuildContext context) {
    final byCat = <String, List<CatalogEntry>>{};
    for (final c in state.catalog) {
      byCat.putIfAbsent(c.category, () => []).add(c);
    }
    return SizedBox(
      height: MediaQuery.of(context).size.height * 0.85,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 24),
        children: [
          const Text('Add a control', style: TextStyle(color: kText, fontSize: 20, fontWeight: FontWeight.w700)),
          const SizedBox(height: 4),
          const Text(
            'Goes to the first free spot on this screen. Custom buttons are set up in the admin panel.',
            style: TextStyle(color: kMuted),
          ),
          for (final MapEntry(key: cat, value: items) in byCat.entries) ...[
            const SizedBox(height: 18),
            Text(
              cat.toUpperCase(),
              style: const TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1),
            ),
            const SizedBox(height: 10),
            Wrap(
              spacing: 12,
              runSpacing: 12,
              children: [
                for (final c in items)
                  _GalleryItem(
                    entry: c,
                    onTap: () {
                      HapticFeedback.lightImpact();
                      state.addControl(pageId, c.id);
                      Navigator.pop(context);
                    },
                  ),
              ],
            ),
          ],
        ],
      ),
    );
  }
}

class _GalleryItem extends StatelessWidget {
  const _GalleryItem({required this.entry, required this.onTap});
  final CatalogEntry entry;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) {
    const unit = 20.0;
    final w = entry.w * unit, h = entry.h * unit;
    final round = entry.w == entry.h && entry.w == 1;
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(16),
      child: Container(
        width: 150,
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(color: kTileHi, borderRadius: BorderRadius.circular(16)),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SizedBox(
              height: 4 * unit,
              child: Center(
                child: Container(
                  width: w,
                  height: h,
                  decoration: BoxDecoration(
                    color: const Color(0xFF3A3A3C),
                    shape: round ? BoxShape.circle : BoxShape.rectangle,
                    borderRadius: round ? null : BorderRadius.circular(10),
                  ),
                  child: Icon(kindIcon(entry.kind, entry.icon), size: 16, color: kText),
                ),
              ),
            ),
            const SizedBox(height: 8),
            Text(entry.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kText)),
            Text('${entry.w}×${entry.h}', style: const TextStyle(color: kMuted, fontSize: 12)),
          ],
        ),
      ),
    );
  }
}

// ---- screens manager -------------------------------------------------------------------

class _ScreensSheet extends StatelessWidget {
  const _ScreensSheet({required this.state});
  final DeckState state;

  Future<String?> _ask(BuildContext context, String title, String initial) {
    final ctl = TextEditingController(text: initial);
    return showDialog<String>(
      context: context,
      builder: (c) => AlertDialog(
        backgroundColor: kTile,
        title: Text(title),
        content: TextField(controller: ctl, autofocus: true, onSubmitted: (v) => Navigator.pop(c, v)),
        actions: [
          TextButton(onPressed: () => Navigator.pop(c), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(c, ctl.text), child: const Text('Save')),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final pages = state.layout?.pages ?? const <PageDef>[];
      return SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text('Screens', style: TextStyle(color: kText, fontSize: 20, fontWeight: FontWeight.w700)),
            Text(
              state.focusedApp == null
                  ? 'Link a screen to a PC app and it shows up when you switch to that app.'
                  : 'Focused on your PC now: ${state.focusedApp}. Tap the app icon on a screen to link it.',
              style: const TextStyle(color: kMuted),
            ),
            const SizedBox(height: 8),
            for (var i = 0; i < pages.length; i++)
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: CircleAvatar(
                  backgroundColor: kTileHi,
                  child: Text('${i + 1}', style: const TextStyle(color: kText)),
                ),
                title: Text(pages[i].name, style: const TextStyle(color: kText)),
                subtitle: Text(
                  [
                    '${pages[i].tiles.length} controls',
                    if (pages[i].apps.isNotEmpty) 'follows ${pages[i].apps.join(', ')}',
                    'tap to rename',
                  ].join(' · '),
                  style: const TextStyle(color: kMuted),
                ),
                onTap: () async {
                  final n = await _ask(context, 'Rename screen', pages[i].name);
                  if (n != null && n.trim().isNotEmpty) state.renamePage(pages[i].id, n.trim());
                },
                trailing: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    IconButton(
                      tooltip: pages[i].apps.isNotEmpty
                          ? 'Stop following ${pages[i].apps.join(', ')}'
                          : (state.focusedApp == null
                                ? 'Focus an app on the PC to link it'
                                : 'Show when ${state.focusedApp} is focused'),
                      onPressed: pages[i].apps.isNotEmpty
                          ? () => state.setPageApps(pages[i].id, [])
                          : (state.focusedApp == null
                                ? null
                                : () => state.setPageApps(pages[i].id, [state.focusedApp!])),
                      icon: Icon(
                        pages[i].apps.isNotEmpty ? Icons.link_off_rounded : Icons.app_shortcut_rounded,
                        color: pages[i].apps.isNotEmpty ? kOrange : null,
                      ),
                    ),
                    IconButton(
                      tooltip: 'Move left',
                      onPressed: i == 0 ? null : () => state.movePage(pages[i].id, i - 1),
                      icon: const Icon(Icons.chevron_left_rounded),
                    ),
                    IconButton(
                      tooltip: 'Move right',
                      onPressed: i == pages.length - 1 ? null : () => state.movePage(pages[i].id, i + 1),
                      icon: const Icon(Icons.chevron_right_rounded),
                    ),
                    IconButton(
                      tooltip: 'Delete',
                      onPressed: pages.length <= 1 ? null : () => state.removePage(pages[i].id),
                      icon: const Icon(Icons.delete_outline_rounded, color: kRed),
                    ),
                  ],
                ),
              ),
            const SizedBox(height: 8),
            FilledButton.tonalIcon(
              onPressed: () async {
                final n = await _ask(context, 'New screen', 'Screen ${pages.length + 1}');
                if (n != null && n.trim().isNotEmpty) state.addPage(n.trim());
              },
              icon: const Icon(Icons.add_rounded),
              label: const Text('Add screen'),
            ),
          ],
        ),
      );
    },
  );
}

// ---- waiting & settings ---------------------------------------------------------------------

class _Waiting extends StatelessWidget {
  const _Waiting({required this.state});
  final DeckState state;
  @override
  Widget build(BuildContext context) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const SizedBox(width: 28, height: 28, child: CircularProgressIndicator(strokeWidth: 2.5, color: Colors.white)),
        const SizedBox(height: 18),
        const Text(
          'Looking for your PC…',
          style: TextStyle(color: kText, fontSize: 17, fontWeight: FontWeight.w600),
        ),
        const SizedBox(height: 6),
        Text(
          state.lanUrls.isEmpty
              ? 'Connect over USB once (USB debugging on) and Mira\nremembers your PC for Wi-Fi.'
              : 'Trying USB and ${state.lanUrls.length} Wi-Fi address(es).',
          textAlign: TextAlign.center,
          style: const TextStyle(color: kMuted),
        ),
      ],
    ),
  );
}

class _Settings extends StatefulWidget {
  const _Settings({required this.state});
  final DeckState state;
  @override
  State<_Settings> createState() => _SettingsState();
}

class _SettingsState extends State<_Settings> {
  final addr = TextEditingController();
  final pairAddr = TextEditingController();
  final pairCode = TextEditingController();
  String? pairMsg;
  bool pairing = false;

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    return Padding(
      padding: EdgeInsets.fromLTRB(20, 0, 20, 20 + MediaQuery.of(context).viewInsets.bottom),
      child: ListenableBuilder(
        listenable: s,
        builder: (context, _) => SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text('Connection', style: TextStyle(color: kText, fontSize: 18, fontWeight: FontWeight.w700)),
              const SizedBox(height: 12),
              _kv('PC', s.host ?? '—'),
              _kv('USB', s.usbUp ? (s.path == LinkPath.usb ? 'connected · active' : 'connected') : 'not connected'),
              _kv(
                'Wi-Fi',
                s.wifiUp ? (s.path == LinkPath.wifi ? 'connected · active' : 'connected · standby') : 'not connected',
              ),
              _kv('Layout', s.layout == null ? '—' : '${s.layout!.form} · ${s.layout!.cols}×${s.layout!.rows}'),
              const SizedBox(height: 12),
              const Text('PCs', style: TextStyle(color: kMuted, fontWeight: FontWeight.w600)),
              for (final pc in s.pcs)
                ListTile(
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  leading: Icon(
                    pc.key == s.activePc ? Icons.radio_button_checked_rounded : Icons.radio_button_off_rounded,
                    color: pc.key == s.activePc ? kGreen : kMuted,
                  ),
                  title: Text(pc.name, style: const TextStyle(color: kText)),
                  subtitle: Text(pc.urls.isEmpty ? 'USB only' : pc.urls.first.replaceAll('ws://', '').replaceAll(':7701/link', ''),
                      style: const TextStyle(color: kMuted)),
                  onTap: pc.key == s.activePc ? null : () => s.switchPc(pc.key),
                  trailing: IconButton(
                    tooltip: 'Forget',
                    icon: const Icon(Icons.close_rounded, color: kMuted),
                    onPressed: () => s.forgetPc(pc.key),
                  ),
                ),
              if (s.pcs.length > 1)
                const Text('Tap a PC to switch. Plugging in USB switches to that PC automatically.',
                    style: TextStyle(color: kMuted, fontSize: 12)),
              const SizedBox(height: 8),
              const Text('Known PC addresses', style: TextStyle(color: kMuted, fontWeight: FontWeight.w600)),
              for (final u in s.lanUrls)
                Text(u, style: const TextStyle(color: kText, fontFamily: 'monospace', fontSize: 12.5)),
              if (s.lanUrls.isEmpty)
                const Text('None yet: plug in USB once, or add one below.', style: TextStyle(color: kMuted)),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: addr,
                      style: const TextStyle(color: kText),
                      decoration: const InputDecoration(hintText: 'PC IP, e.g. 192.168.1.20', isDense: true),
                    ),
                  ),
                  const SizedBox(width: 10),
                  FilledButton(
                    onPressed: () {
                      if (addr.text.trim().isNotEmpty) s.addPcAddress(addr.text.trim());
                      addr.clear();
                    },
                    child: const Text('Add'),
                  ),
                ],
              ),
              TextButton(onPressed: s.forgetPcAddresses, child: const Text('Forget addresses')),
              const Divider(color: kLine),
              const Text('Pair with code (no USB)', style: TextStyle(color: kText, fontWeight: FontWeight.w700)),
              const Text(
                'On the PC: admin panel → Devices → Show pairing code. Wi-Fi is encrypted and only paired phones get in.',
                style: TextStyle(color: kMuted),
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: pairAddr,
                      style: const TextStyle(color: kText),
                      decoration: const InputDecoration(hintText: 'PC address', isDense: true),
                    ),
                  ),
                  const SizedBox(width: 10),
                  SizedBox(
                    width: 120,
                    child: TextField(
                      controller: pairCode,
                      keyboardType: TextInputType.number,
                      style: const TextStyle(color: kText, letterSpacing: 2),
                      decoration: const InputDecoration(hintText: 'Code', isDense: true),
                    ),
                  ),
                  const SizedBox(width: 10),
                  FilledButton(
                    onPressed: pairing
                        ? null
                        : () async {
                            setState(() {
                              pairing = true;
                              pairMsg = null;
                            });
                            final e = await s.pairWithCode(pairAddr.text.trim(), pairCode.text.trim());
                            setState(() {
                              pairing = false;
                              pairMsg = e ?? 'Paired. Connected over encrypted Wi-Fi.';
                            });
                          },
                    child: Text(pairing ? '…' : 'Pair'),
                  ),
                ],
              ),
              if (pairMsg != null) Padding(padding: const EdgeInsets.only(top: 6), child: Text(pairMsg!, style: const TextStyle(color: kMuted))),
              _kv('Security', s.pcKey == null ? 'not paired yet (plug in USB once)' : 'paired · Wi-Fi encrypted'),
              const Divider(color: kLine),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: s.stayConnected,
                onChanged: s.setStayConnected,
                title: const Text('Stay connected with the screen off', style: TextStyle(color: kText)),
                subtitle: const Text(
                  'Shows a quiet notification while Mira runs in the background.',
                  style: TextStyle(color: kMuted),
                ),
              ),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: s.allowPortrait,
                onChanged: (v) {
                  s.setAllowPortrait(v);
                  applyOrientation(v);
                },
                title: const Text('Allow portrait', style: TextStyle(color: kText)),
                subtitle: const Text(
                  'Mira is designed for landscape, like StandBy. Portrait shows the grid rotated.',
                  style: TextStyle(color: kMuted),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _kv(String k, String v) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 3),
    child: Row(
      children: [
        SizedBox(width: 70, child: Text(k, style: const TextStyle(color: kMuted))),
        Expanded(child: Text(v, style: const TextStyle(color: kText))),
      ],
    ),
  );
}
