// Layout borders (Settings → About), like Pesticide for the web: every box on
// screen gets an outline coloured by what kind of thing it is, so shifts,
// stray paddings and leftover layers show while things move.
//
//   window      red      the screen and its safe-area insets (dashed band)
//   root        white    the app's root
//   route/modal magenta  each page, view, sheet or menu on the navigator
//   pages       cyan     scrollers and page views
//   surface     orange   clipped/shaped surfaces (widgets, cards, pills)
//   moving      yellow   transforms (anything scaled, slid or rotated)
//   layer       green    repaint boundaries (separately cached layers)
//   layout      blue     plain rows, columns, stacks, paddings (faint)

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';

final layoutBorders = ValueNotifier<bool>(false);

enum _Kind { root, route, pages, surface, moving, layer, layout }

const _colors = {
  _Kind.root: Color(0xFFFFFFFF),
  _Kind.route: Color(0xFFFF3BD4),
  _Kind.pages: Color(0xFF2EE6FF),
  _Kind.surface: Color(0xFFFF9F0A),
  _Kind.moving: Color(0xFFFFE600),
  _Kind.layer: Color(0xFF30D158),
  _Kind.layout: Color(0x664D8DFF),
};

_Kind? _kindOf(RenderObject r, RenderObject? parent) {
  final t = r.runtimeType.toString();
  if (parent != null && parent.runtimeType.toString() == '_RenderTheater') return _Kind.route;
  if (t.contains('Viewport')) return _Kind.pages;
  if (t.startsWith('RenderClip') || t.startsWith('RenderPhysical') || t == 'RenderBackdropFilter') return _Kind.surface;
  if (r is RenderDecoratedBox) return _Kind.surface;
  if (r is RenderTransform || t == 'RenderFractionalTranslation') return _Kind.moving;
  if (r is RenderRepaintBoundary) return _Kind.layer;
  if (r is RenderFlex || r is RenderStack || r is RenderPadding || r is RenderPositionedBox) return _Kind.layout;
  return null;
}

/// Not painted at all (so it must not get outlines either).
bool _hidden(RenderObject r) {
  if (r is RenderOffstage && r.offstage) return true;
  if (r is RenderOpacity && r.opacity == 0) return true;
  if (r is RenderAnimatedOpacity && r.opacity.value == 0) return true;
  if (r is RenderSliverOpacity && r.opacity == 0) return true;
  // Visibility(maintainSize) hidden: laid out, not painted.
  if (r.runtimeType.toString().contains('Visibility')) {
    try {
      if ((r as dynamic).visible == false) return true;
    } catch (_) {}
  }
  return false;
}

class LayoutBorders extends StatefulWidget {
  const LayoutBorders({super.key});
  @override
  State<LayoutBorders> createState() => _LayoutBordersState();
}

class _LayoutBordersState extends State<LayoutBorders> with SingleTickerProviderStateMixin {
  late final Ticker _t = createTicker((_) => _repaint.value++);
  final _repaint = ValueNotifier<int>(0);

  @override
  void initState() {
    super.initState();
    _t.start(); // redraw every frame (a lazy field alone never started it)
  }

  @override
  void dispose() {
    _t.dispose();
    _repaint.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final mq = MediaQuery.of(context);
    return IgnorePointer(
      child: Stack(
        fit: StackFit.expand,
        children: [
          CustomPaint(painter: _Borders(_repaint, mq.padding, mq.viewPadding)),
          Positioned(left: 8, bottom: 6, child: _legend()),
        ],
      ),
    );
  }

  Widget _legend() => Container(
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
    decoration: BoxDecoration(color: const Color(0xCC000000), borderRadius: BorderRadius.circular(8)),
    child: Wrap(
      spacing: 8,
      children: [
        _chip('window', const Color(0xFFFF453A)),
        for (final e in _colors.entries) _chip(e.key.name, e.value.withValues(alpha: 1)),
      ],
    ),
  );

  Widget _chip(String name, Color c) => Text(
    name,
    style: TextStyle(color: c, fontSize: 10, fontFamily: 'JetBrainsMono', decoration: TextDecoration.none, fontWeight: FontWeight.w600),
  );
}

class _Borders extends CustomPainter {
  _Borders(Listenable repaint, this.padding, this.viewPadding) : super(repaint: repaint);
  final EdgeInsets padding, viewPadding;

  @override
  void paint(Canvas canvas, Size size) {
    // The window and its insets: safe area (solid) and system UI (dashed band).
    final win = Offset.zero & size;
    final red = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2
      ..color = const Color(0xFFFF453A);
    canvas.drawRect(win.deflate(1), red);
    canvas.drawRect(padding.deflateRect(win), red..strokeWidth = 1);
    final band = Paint()..color = const Color(0x33FF453A);
    final v = viewPadding;
    if (v.top > 0) canvas.drawRect(Rect.fromLTWH(0, 0, size.width, v.top), band);
    if (v.bottom > 0) canvas.drawRect(Rect.fromLTWH(0, size.height - v.bottom, size.width, v.bottom), band);
    if (v.left > 0) canvas.drawRect(Rect.fromLTWH(0, 0, v.left, size.height), band);
    if (v.right > 0) canvas.drawRect(Rect.fromLTWH(size.width - v.right, 0, v.right, size.height), band);

    final root = WidgetsBinding.instance.rootElement?.renderObject;
    if (root == null) return;
    final paint = Paint()..style = PaintingStyle.stroke;
    var budget = 4000; // never stall on a huge tree
    var first = true;
    void visit(RenderObject r, RenderObject? parent, int depth) {
      if (budget-- <= 0) return;
      if (r is RenderBox && r.hasSize && r.attached) {
        final k = first ? _Kind.root : _kindOf(r, parent);
        first = false;
        if (k != null) {
          try {
            final m = r.getTransformTo(null);
            final rect = MatrixUtils.transformRect(m, Offset.zero & r.size);
            if (rect.width > 1 && rect.height > 1 && rect.overlaps(win.inflate(40))) {
              paint
                ..color = _colors[k]!
                ..strokeWidth = k == _Kind.layout ? 0.6 : (k == _Kind.route || k == _Kind.root ? 2.0 : 1.2);
              canvas.drawRect(rect.deflate(0.5), paint);
            }
          } catch (_) {}
        }
      }
      // Skip what isn't painted: offstage, fully transparent, hidden.
      if (_hidden(r)) return;
      r.visitChildren((c) => visit(c, r, depth + 1));
    }

    visit(root, null, 0);
  }

  @override
  bool shouldRepaint(_Borders old) => true;
}
