import 'dart:math' as math;

// Widget style: long-press a widget and a small menu grows beside it (like
// iOS's long-press menu): edit the screen, change the size, remove.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'theme.dart';
import 'feedback.dart';
import 'morph.dart';

class MenuItem {
  const MenuItem(this.label, this.icon, this.onTap, {this.danger = false, this.selected = false, this.enabled = true}) : custom = null, height = 46;

  /// A row drawn by [custom] (given a close-the-menu callback), [height] tall.
  const MenuItem.custom(Widget Function(VoidCallback close) this.custom, {this.height = 46})
    : label = '',
      icon = Icons.circle,
      onTap = _none,
      danger = false,
      selected = false,
      enabled = true;
  final String label;
  final IconData icon;
  final VoidCallback onTap;
  final bool danger, selected, enabled;
  final Widget Function(VoidCallback close)? custom;
  final double height;
  static void _none() {}
}

/// Shows [items] next to [anchor] (a rect on screen); the menu grows out
/// of it and shrinks back into it.
Future<void> showContextMenu(BuildContext context, Rect anchor, List<MenuItem> items, {double width = 236}) {
  Fb.click();
  LastTouch.install();
  final radius = math.min(30.0, anchor.shortestSide * 0.28);
  return Navigator.of(context).push(_MenuRoute(anchor: anchor, items: items, width: width, origin: MorphOrigin.fromTouch(rect: anchor, radius: radius)));
}

class _MenuRoute extends PopupRoute<void> with MorphRoute<void> {
  _MenuRoute({required this.anchor, required this.items, required this.width, required this.origin});
  final Rect anchor;
  final List<MenuItem> items;
  final double width;
  final MorphOrigin? origin;

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.45);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close menu';

  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final size = MediaQuery.sizeOf(context);
    // Kept inside the safe area (clear of the camera cutout).
    final pad = MediaQuery.paddingOf(context);
    final w = width;
    // Never taller than the screen (long menus scroll).
    final maxH = math.max(60.0, size.height - pad.vertical - 16);
    final h = math.min(items.fold(0.0, (a, i) => a + i.height) + 12, maxH);
    // Beside the widget, on the side with room; vertically aligned with it.
    // (Clamps whose bounds could cross threw — a grey screen — so they're safe.)
    double fit(double v, double lo, double hi) => hi < lo ? lo : v.clamp(lo, hi);
    final right = anchor.right + 12 + w <= size.width - pad.right - 8;
    final left = right ? anchor.right + 12 : fit(anchor.left - 12 - w, pad.left + 8, size.width - pad.right - w - 8);
    final top = fit(anchor.top, pad.top + 8, size.height - pad.bottom - h - 8);
    return Stack(
      children: [
        Positioned(
          left: left,
          top: top,
          width: w,
          child: MorphFrom(
            animation: morph,
            origin: origin,
            surface: const Color(0xF2242427),
            radius: 20,
            child: Material(
              type: MaterialType.transparency,
              child: Container(
                padding: const EdgeInsets.symmetric(vertical: 6),
                decoration: ShapeDecoration(
                  color: const Color(0xF2242427),
                  shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(20), side: const BorderSide(color: W.hairline)),
                  shadows: const [BoxShadow(color: Color(0x99000000), blurRadius: 30, offset: Offset(0, 12))],
                ),
                constraints: BoxConstraints(maxHeight: maxH),
                child: SingleChildScrollView(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (final (i, it) in items.indexed) ...[
                        if (i > 0 && items[i - 1].danger != it.danger) const Divider(height: 9, thickness: 0.5, color: W.hairline),
                        if (it.custom case final c?)
                          SizedBox(height: it.height, child: c(() => Navigator.of(context).pop()))
                        else
                          _Row(item: it),
                      ],
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.item});
  final MenuItem item;

  @override
  Widget build(BuildContext context) {
    final color = !item.enabled ? W.ink4 : (item.danger ? W.red : W.ink);
    return InkWell(
      onTap: !item.enabled
          ? null
          : () {
              Fb.tick();
              Navigator.of(context).pop();
              item.onTap();
            },
      child: SizedBox(
        height: 44,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16),
          child: Row(
            children: [
              Expanded(child: Text(item.label, style: W.body(15, color: color, weight: FontWeight.w500))),
              if (item.selected) const Icon(Icons.check_rounded, size: 18, color: W.ink2) else Icon(item.icon, size: 19, color: color),
            ],
          ),
        ),
      ),
    );
  }
}

/// The long-press menu's sizes, drawn as the grid shapes they'd take (on a
/// faint grid of the biggest one), the current one filled white. Dimmed:
/// no room for it here.
class SizeChoices extends StatelessWidget {
  const SizeChoices({super.key, required this.shapes, required this.current, required this.onPick});

  /// (w, h, has room).
  final List<(int, int, bool)> shapes;
  final (int, int) current;
  final void Function(int w, int h) onPick;

  static const height = 58.0;

  @override
  Widget build(BuildContext context) {
    final gw = shapes.fold(1, (a, s) => math.max(a, s.$1));
    final gh = shapes.fold(1, (a, s) => math.max(a, s.$2));
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 8),
      child: Row(
        children: [
          for (final (w, h, ok) in shapes)
            Expanded(
              child: _SizeChip(
                w: w,
                h: h,
                gw: gw,
                gh: gh,
                selected: w == current.$1 && h == current.$2,
                enabled: ok,
                onTap: () => onPick(w, h),
              ),
            ),
        ],
      ),
    );
  }
}

class _SizeChip extends StatefulWidget {
  const _SizeChip({required this.w, required this.h, required this.gw, required this.gh, required this.selected, required this.enabled, required this.onTap});
  final int w, h, gw, gh;
  final bool selected, enabled;
  final VoidCallback onTap;
  @override
  State<_SizeChip> createState() => _SizeChipState();
}

class _SizeChipState extends State<_SizeChip> {
  bool _down = false;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    selected: widget.selected,
    enabled: widget.enabled,
    label: 'Size ${widget.w} by ${widget.h}',
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: widget.enabled ? (_) => setState(() => _down = true) : null,
      onTapCancel: () => setState(() => _down = false),
      onTapUp: widget.enabled ? (_) => setState(() => _down = false) : null,
      onTap: !widget.enabled
          ? Fb.bump
          : () {
              Fb.tick();
              widget.onTap();
            },
      child: AnimatedScale(
        scale: _down ? 0.86 : 1,
        duration: const Duration(milliseconds: 260),
        curve: _down ? Curves.easeOut : W.spring,
        child: Center(
          child: CustomPaint(
            size: ShapePainter.sizeFor(widget.gw, widget.gh),
            painter: ShapePainter(w: widget.w, h: widget.h, gw: widget.gw, gh: widget.gh, selected: widget.selected, enabled: widget.enabled),
          ),
        ),
      ),
    ),
  );
}

/// A w×h shape on a gw×gh grid of little cells.
class ShapePainter extends CustomPainter {
  const ShapePainter({required this.w, required this.h, required this.gw, required this.gh, required this.selected, required this.enabled});
  final int w, h, gw, gh;
  final bool selected, enabled;

  static const cell = 7.0, gap = 2.0;
  static Size sizeFor(int gw, int gh) => Size(gw * cell + (gw - 1) * gap, gh * cell + (gh - 1) * gap);

  @override
  void paint(Canvas canvas, Size size) {
    // The grid it sits on, faint.
    final dot = Paint()..color = const Color(0x14FFFFFF);
    for (var y = 0; y < gh; y++) {
      for (var x = 0; x < gw; x++) {
        canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(x * (cell + gap), y * (cell + gap), cell, cell), const Radius.circular(2)), dot);
      }
    }
    final r = Rect.fromLTWH(0, 0, w * cell + (w - 1) * gap, h * cell + (h - 1) * gap);
    final radius = Radius.circular(math.min(r.shortestSide * 0.3, 6));
    final color = selected ? W.ink : (enabled ? const Color(0x80FFFFFF) : const Color(0x26FFFFFF));
    canvas.drawRRect(RRect.fromRectAndRadius(r, radius), Paint()..color = color);
  }

  @override
  bool shouldRepaint(ShapePainter o) => o.w != w || o.h != h || o.gw != gw || o.gh != gh || o.selected != selected || o.enabled != enabled;
}
