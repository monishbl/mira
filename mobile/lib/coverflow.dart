// Cover-flow carousel for the play queue (refs: 3D card stack with the
// current track in front). Swipe to browse; tap a cover to jump to it.

import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'theme.dart';

class CoverFlow extends StatefulWidget {
  const CoverFlow({super.key, required this.state, required this.feedId, required this.items});
  final DeckState state;
  final String feedId;
  final List<Map> items;
  @override
  State<CoverFlow> createState() => _CoverFlowState();
}

class _CoverFlowState extends State<CoverFlow> {
  PageController? _pc;
  double _fraction = 0;
  double _page = 0;

  /// Narrow tiles show one big cover with peeks; wide ones show a row.
  PageController _controller(double fraction) {
    if (_pc == null || (fraction - _fraction).abs() > 0.01) {
      final page = _page.round();
      _pc?.dispose();
      _fraction = fraction;
      _pc = PageController(viewportFraction: fraction, initialPage: page)
        ..addListener(() => setState(() => _page = _pc!.page ?? 0));
    }
    return _pc!;
  }

  @override
  void dispose() {
    _pc?.dispose();
    super.dispose();
  }

  Widget _cover(Map it, double side) {
    final url = it['image'] as String?;
    final look = MiraLook.of(context);
    final hsl = HSLColor.fromColor(look.seed);
    final fallback = DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [hsl.withLightness(0.4).toColor(), hsl.withLightness(0.15).toColor()],
        ),
      ),
      child: const Center(child: Icon(Icons.music_note_rounded, color: Colors.white38, size: 36)),
    );
    return ClipRRect(
      borderRadius: BorderRadius.circular(side * 0.08),
      child: url == null
          ? fallback
          : Image.network(url, fit: BoxFit.cover, errorBuilder: (_, _, _) => fallback, gaplessPlayback: true),
    );
  }

  @override
  Widget build(BuildContext context) {
    final items = widget.items;
    return LayoutBuilder(builder: (context, c) {
      final ratio = c.maxWidth / math.max(1, c.maxHeight);
      final fraction = ratio < 1.3 ? 0.62 : (ratio < 2.5 ? 0.42 : 0.26);
      final pc = _controller(fraction);
      final side = math.min(c.maxHeight * 0.66, c.maxWidth * fraction * 0.95);
      final current = _page.round().clamp(0, math.max(0, items.length - 1)).toInt();
      final it = items.isEmpty ? null : items[current];
      return Column(children: [
        Expanded(
          child: PageView.builder(
            controller: pc,
            itemCount: items.length,
            padEnds: true,
            itemBuilder: (context, i) {
              final d = (i - _page).clamp(-3.0, 3.0);
              final front = d.abs() < 0.5;
              // Neighbours turn away and shrink, like the reference.
              final m = Matrix4.identity()
                ..setEntry(3, 2, 0.0012)
                ..rotateY(-d * 0.55)
                ..scaleByDouble(1 - d.abs() * 0.12, 1 - d.abs() * 0.12, 1, 1);
              return Center(
                child: GestureDetector(
                  onTap: () {
                    if (!front) {
                      pc.animateToPage(i, duration: const Duration(milliseconds: 320), curve: Curves.easeOutCubic);
                      return;
                    }
                    final tap = items[i]['tap'] as String?;
                    if (tap != null) {
                      HapticFeedback.lightImpact();
                      widget.state.feedTap(widget.feedId, tap);
                    }
                  },
                  child: Transform(
                    alignment: Alignment.center,
                    transform: m,
                    child: Opacity(
                      opacity: (1 - d.abs() * 0.22).clamp(0.3, 1.0),
                      child: Container(
                        width: side,
                        height: side,
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(side * 0.08),
                          boxShadow: [BoxShadow(color: Colors.black.withValues(alpha: 0.5), blurRadius: 18, offset: const Offset(0, 8))],
                        ),
                        child: _cover(items[i], side),
                      ),
                    ),
                  ),
                ),
              );
            },
          ),
        ),
        const SizedBox(height: 6),
        if (it != null) ...[
          Text(it['title'] ?? '', maxLines: 1, overflow: TextOverflow.ellipsis,
              style: const TextStyle(color: Colors.white, fontWeight: FontWeight.w600, fontSize: 14)),
          Text(
            [(it['sub'] as String? ?? '').replaceFirst('Now playing · ', ''), it['trailing'] ?? ''].where((s) => s.isNotEmpty).join(' · '),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(color: Colors.white.withValues(alpha: 0.6), fontSize: 12),
          ),
        ],
      ]);
    });
  }
}
