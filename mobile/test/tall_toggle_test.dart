// A plain toggle placed 1 cell wide and 2 tall used to squeeze its name
// beside the icon until only one letter showed; it must stack instead.
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/wtiles.dart';

// The real phone in landscape is about 941×423 dp; screens are padded 6 px a
// side and the grid has 12 px gaps (main.dart). An 8×4 grid, as grid_test
// uses, gives the narrow cells where the squeeze shows.
const _screen = Size(941 - 12, 423);
const _gap = 12.0, _cols = 8, _rows = 4;
final _cw = (_screen.width - _gap * (_cols - 1)) / _cols;
final _ch = (_screen.height - _gap * (_rows - 1)) / _rows;

RenderParagraph _para(WidgetTester t, String text) => t.renderObject<RenderParagraph>(find.text(text));

void main() {
  testWidgets('a tall 1×2 toggle shows its whole label under the icon', (t) async {
    final size = Size(_cw, 2 * _ch + _gap);
    await t.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox.fromSize(
            size: size,
            child: const WControl(icon: Icons.mic_off_rounded, label: 'Mute', sub: 'Off', on: false, pressed: false, round: false),
          ),
        ),
      ),
    ));

    // Ellipsised text reports it exceeded its lines: the old row layout did.
    for (final s in ['Mute', 'Off']) {
      final p = _para(t, s);
      expect(p.didExceedMaxLines, isFalse, reason: '"$s" is cut off');
      expect(p.size.width, greaterThanOrEqualTo(p.getMaxIntrinsicWidth(double.infinity) - 0.5), reason: '"$s" is narrower than its text');
    }
    final icon = t.getRect(find.byIcon(Icons.mic_off_rounded));
    final label = t.getRect(find.text('Mute'));
    expect(icon.bottom, lessThanOrEqualTo(label.top), reason: 'the label sits under the icon');
  });

  testWidgets('a wide 2×1 toggle keeps the icon beside the label', (t) async {
    await t.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox(
            width: 2 * _cw + _gap,
            height: _ch,
            child: const WControl(icon: Icons.mic_off_rounded, label: 'Mute', sub: 'Off', on: false, pressed: false, round: false),
          ),
        ),
      ),
    ));
    final icon = t.getRect(find.byIcon(Icons.mic_off_rounded));
    final label = t.getRect(find.text('Mute'));
    expect(icon.right, lessThanOrEqualTo(label.left));
  });
}
