// Dot-matrix numbers (big readouts: clock, timers, stats, limits) and the
// tick-ruler slider face with its lime marker.

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'theme.dart';

/// 5×7 glyphs; '#' = lit dot.
const _glyphs = <String, List<String>>{
  '0': [' ### ', '#   #', '#  ##', '# # #', '##  #', '#   #', ' ### '],
  '1': ['  #  ', ' ##  ', '  #  ', '  #  ', '  #  ', '  #  ', ' ### '],
  '2': [' ### ', '#   #', '    #', '   # ', '  #  ', ' #   ', '#####'],
  '3': ['#####', '   # ', '  #  ', '   # ', '    #', '#   #', ' ### '],
  '4': ['   # ', '  ## ', ' # # ', '#  # ', '#####', '   # ', '   # '],
  '5': ['#####', '#    ', '#### ', '    #', '    #', '#   #', ' ### '],
  '6': ['  ## ', ' #   ', '#    ', '#### ', '#   #', '#   #', ' ### '],
  '7': ['#####', '    #', '   # ', '  #  ', ' #   ', ' #   ', ' #   '],
  '8': [' ### ', '#   #', '#   #', ' ### ', '#   #', '#   #', ' ### '],
  '9': [' ### ', '#   #', '#   #', ' ####', '    #', '   # ', ' ##  '],
  ':': ['     ', '  #  ', '  #  ', '     ', '  #  ', '  #  ', '     '],
  '.': ['     ', '     ', '     ', '     ', '     ', ' ##  ', ' ##  '],
  '%': ['##   ', '##  #', '   # ', '  #  ', ' #   ', '#  ##', '   ##'],
  '-': ['     ', '     ', '     ', '#####', '     ', '     ', '     '],
  '/': ['     ', '    #', '   # ', '  #  ', ' #   ', '#    ', '     '],
  '°': [' ##  ', '#  # ', ' ##  ', '     ', '     ', '     ', '     '],
  'k': ['#    ', '#    ', '#  # ', '# #  ', '##   ', '# #  ', '#  # '],
  'K': ['#   #', '#  # ', '# #  ', '##   ', '# #  ', '#  # ', '#   #'],
  'M': ['#   #', '## ##', '# # #', '# # #', '#   #', '#   #', '#   #'],
  'B': ['#### ', '#   #', '#   #', '#### ', '#   #', '#   #', '#### '],
  'G': [' ### ', '#   #', '#    ', '# ###', '#   #', '#   #', ' ### '],
  'h': ['#    ', '#    ', '# ## ', '##  #', '#   #', '#   #', '#   #'],
  'm': ['     ', '     ', '## # ', '# # #', '# # #', '# # #', '#   #'],
  's': ['     ', '     ', ' ####', '#    ', ' ### ', '    #', '#### '],
  'd': ['    #', '    #', ' ## #', '#  ##', '#   #', '#   #', ' ####'],
  'C': [' ### ', '#   #', '#    ', '#    ', '#    ', '#   #', ' ### '],
  ' ': ['     ', '     ', '     ', '     ', '     ', '     ', '     '],
};

/// Text in round LED dots. Characters without a glyph are skipped.
class DotMatrix extends StatelessWidget {
  const DotMatrix(this.text, {super.key, this.height = 40, this.color = Colors.white, this.ghost = false});
  final String text;
  final double height;
  final Color color;

  /// Show unlit dots faintly.
  final bool ghost;

  @override
  Widget build(BuildContext context) {
    final chars = text.split('').where(_glyphs.containsKey).toList();
    final cell = height / 7;
    final width = chars.fold<double>(0, (w, c) => w + (c == ':' || c == '.' ? 3 : 5) * cell + cell) - cell;
    return SizedBox(
      width: math.max(width, 0),
      height: height,
      child: CustomPaint(painter: _DotPainter(chars, cell, color, ghost)),
    );
  }
}

class _DotPainter extends CustomPainter {
  _DotPainter(this.chars, this.cell, this.color, this.ghost);
  final List<String> chars;
  final double cell;
  final Color color;
  final bool ghost;

  @override
  void paint(Canvas canvas, Size size) {
    final on = Paint()..color = color;
    final off = Paint()..color = color.withValues(alpha: 0.07);
    final r = cell * 0.38;
    var x0 = 0.0;
    for (final c in chars) {
      final g = _glyphs[c]!;
      final narrow = c == ':' || c == '.';
      for (var y = 0; y < 7; y++) {
        for (var x = narrow ? 1 : 0; x < (narrow ? 4 : 5); x++) {
          final lit = g[y][x] == '#';
          if (!lit && !ghost) continue;
          final cx = x0 + ((narrow ? x - 1 : x) + 0.5) * cell;
          canvas.drawCircle(Offset(cx, (y + 0.5) * cell), r, lit ? on : off);
        }
      }
      x0 += (narrow ? 3 : 5) * cell + cell;
    }
  }

  @override
  bool shouldRepaint(_DotPainter o) => o.chars.join() != chars.join() || o.color != color || o.cell != cell;
}

/// Tick ruler with a lime marker (slider face). [value] 0..1.
class RulerPainter extends CustomPainter {
  RulerPainter({required this.value, required this.vertical, required this.color, this.active = false});
  final double value;
  final bool vertical;
  final Color color;
  final bool active;

  @override
  void paint(Canvas canvas, Size size) {
    final len = vertical ? size.height : size.width;
    final cross = vertical ? size.width : size.height;
    const spacing = 9.0;
    final n = (len / spacing).floor();
    final step = len / n;
    final at = value.clamp(0.0, 1.0) * len;
    for (var i = 1; i < n; i++) {
      final p = i * step;
      final major = i % 5 == 0;
      final before = p <= at;
      final paint = Paint()
        ..color = before ? color.withValues(alpha: major ? 0.95 : 0.7) : color.withValues(alpha: major ? 0.32 : 0.18)
        ..strokeWidth = major ? 2.2 : 1.6
        ..strokeCap = StrokeCap.round;
      final h = cross * (major ? 0.42 : 0.26);
      final mid = cross / 2;
      if (vertical) {
        final y = size.height - p;
        canvas.drawLine(Offset(mid - h / 2, y), Offset(mid + h / 2, y), paint);
      } else {
        canvas.drawLine(Offset(p, mid - h / 2), Offset(p, mid + h / 2), paint);
      }
    }
    // Lime marker with a small pointer.
    final m = Paint()
      ..color = kLime
      ..strokeWidth = active ? 4 : 3.2
      ..strokeCap = StrokeCap.round;
    final mh = cross * 0.62;
    final mid = cross / 2;
    final tri = Path();
    const ts = 7.0;
    if (vertical) {
      final y = size.height - at;
      canvas.drawLine(Offset(mid - mh / 2, y), Offset(mid + mh / 2, y), m);
      tri
        ..moveTo(mid - mh / 2 - ts * 1.4, y - ts)
        ..lineTo(mid - mh / 2 - ts * 1.4, y + ts)
        ..lineTo(mid - mh / 2 - 2, y)
        ..close();
    } else {
      canvas.drawLine(Offset(at, mid - mh / 2), Offset(at, mid + mh / 2), m);
      tri
        ..moveTo(at - ts, mid - mh / 2 - ts * 1.4)
        ..lineTo(at + ts, mid - mh / 2 - ts * 1.4)
        ..lineTo(at, mid - mh / 2 - 2)
        ..close();
    }
    canvas.drawPath(tri, Paint()..color = kLime);
  }

  @override
  bool shouldRepaint(RulerPainter o) => o.value != value || o.vertical != vertical || o.color != color || o.active != active;
}
