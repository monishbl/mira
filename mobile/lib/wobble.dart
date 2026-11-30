// Edit mode's wobble, done at paint time: the tile turns a little each frame
// without being rebuilt or laid out.
//
// It was an AnimatedBuilder around Transform.rotate. Rebuilding it every
// frame, inside the grid's LayoutBuilder, made the grid lay out every frame,
// and that repainted the whole screen: ~270-350 render objects a frame for
// as long as edit mode was on. This listens to the animation itself and
// only asks for a repaint, which its RepaintBoundary keeps to the turn.

import 'dart:math' as math;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// Turns [child] by `sin((animation + phase) · 2π) · amp` radians about its
/// centre (amp 0: still).
class Wobble extends SingleChildRenderObjectWidget {
  const Wobble({super.key, required this.animation, required this.phase, required this.amp, super.child});
  final Animation<double> animation;
  final double phase, amp;

  @override
  RenderWobble createRenderObject(BuildContext context) => RenderWobble(animation, phase, amp);

  @override
  void updateRenderObject(BuildContext context, RenderWobble renderObject) => renderObject
    ..animation = animation
    ..phase = phase
    ..amp = amp;
}

class RenderWobble extends RenderProxyBox {
  RenderWobble(this._animation, this._phase, this._amp);

  Animation<double> _animation;
  set animation(Animation<double> a) {
    if (a == _animation) return;
    if (attached) _animation.removeListener(markNeedsPaint);
    _animation = a;
    if (attached) a.addListener(markNeedsPaint);
    markNeedsPaint();
  }

  double _phase, _amp;
  set phase(double v) {
    if (v == _phase) return;
    _phase = v;
    markNeedsPaint();
  }

  set amp(double v) {
    if (v == _amp) return;
    _amp = v;
    markNeedsPaint();
  }

  double get angle => _amp == 0 ? 0 : math.sin((_animation.value + _phase) * math.pi * 2) * _amp;

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _animation.addListener(markNeedsPaint);
  }

  @override
  void detach() {
    _animation.removeListener(markNeedsPaint);
    super.detach();
  }

  Matrix4 get _matrix {
    final c = size.center(Offset.zero);
    return Matrix4.translationValues(c.dx, c.dy, 0)
      ..rotateZ(angle)
      ..translateByDouble(-c.dx, -c.dy, 0, 1);
  }

  @override
  bool get alwaysNeedsCompositing => child != null;

  @override
  void paint(PaintingContext context, Offset offset) {
    if (child == null) return;
    final a = angle;
    if (a == 0) {
      layer = null;
      context.paintChild(child!, offset);
      return;
    }
    layer = context.pushTransform(needsCompositing, offset, _matrix, super.paint, oldLayer: layer as TransformLayer?);
  }

  @override
  void applyPaintTransform(RenderBox child, Matrix4 transform) {
    if (angle != 0) transform.multiply(_matrix);
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) => result.addWithPaintTransform(
    transform: angle == 0 ? null : _matrix,
    position: position,
    hitTest: (result, position) => super.hitTestChildren(result, position: position),
  );
}
