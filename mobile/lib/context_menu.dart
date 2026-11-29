import 'dart:math' as math;

// Widget style: long-press a widget and a small menu grows beside it (like
// iOS's long-press menu): edit the screen, change the size, remove.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'theme.dart';
import 'feedback.dart';

class MenuItem {
  const MenuItem(this.label, this.icon, this.onTap, {this.danger = false, this.selected = false, this.enabled = true});
  final String label;
  final IconData icon;
  final VoidCallback onTap;
  final bool danger, selected, enabled;
}

/// Shows [items] next to [anchor] (a rect on screen).
Future<void> showContextMenu(BuildContext context, Rect anchor, List<MenuItem> items) {
  Fb.click();
  return Navigator.of(context).push(_MenuRoute(anchor: anchor, items: items));
}

class _MenuRoute extends PopupRoute<void> {
  _MenuRoute({required this.anchor, required this.items});
  final Rect anchor;
  final List<MenuItem> items;

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.45);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close menu';
  @override
  Duration get transitionDuration => const Duration(milliseconds: 340);
  @override
  Duration get reverseTransitionDuration => const Duration(milliseconds: 200);

  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final size = MediaQuery.sizeOf(context);
    // Kept inside the safe area (clear of the camera cutout).
    final pad = MediaQuery.paddingOf(context);
    const w = 236.0;
    // Never taller than the screen (long menus scroll).
    final maxH = math.max(60.0, size.height - pad.vertical - 16);
    final h = math.min(items.length * 46.0 + 12, maxH);
    // Beside the widget, on the side with room; vertically aligned with it.
    // (Clamps whose bounds could cross threw — a grey screen — so they're safe.)
    double fit(double v, double lo, double hi) => hi < lo ? lo : v.clamp(lo, hi);
    final right = anchor.right + 12 + w <= size.width - pad.right - 8;
    final left = right ? anchor.right + 12 : fit(anchor.left - 12 - w, pad.left + 8, size.width - pad.right - w - 8);
    final top = fit(anchor.top, pad.top + 8, size.height - pad.bottom - h - 8);
    final origin = right ? Alignment.topLeft : Alignment.topRight;
    return Stack(
      children: [
        Positioned(
          left: left,
          top: top,
          width: w,
          child: AnimatedBuilder(
            animation: a,
            builder: (context, child) {
              final t = W.spring.transform(a.value.clamp(0.0, 1.0));
              return Opacity(
                opacity: Curves.easeOut.transform(a.value.clamp(0.0, 1.0)),
                child: Transform.scale(scale: 0.6 + 0.4 * t, alignment: origin, child: child),
              );
            },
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
