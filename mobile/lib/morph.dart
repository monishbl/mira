// Sheets, menus, popovers and dialogs grow out of what you touched and
// close back into it (an origin-aware spring). The thing you touched is
// found from the last finger-down (or given as a rect); if it's gone by the
// time the sheet closes (removed, scrolled away), the sheet sinks away
// with a gentle rise/fall instead.
//
// Cheap by design: [MorphFrom] repaints from the route's animation without
// rebuilding or relaying out anything (one transform, one clip and one
// opacity layer while moving; none at rest).

import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/rendering.dart';

import 'feedback.dart';
import 'theme.dart';

// ---- the spring ------------------------------------------------------------------------------

/// A spring as a curve over [seconds]: response [response] s, damping
/// [ratio] (1 = no overshoot). Ends exactly at 1.
class SpringCurve extends Curve {
  const SpringCurve({this.response = 0.42, this.ratio = 0.86, this.seconds = 0.56});
  final double response, ratio, seconds;

  @override
  double transformInternal(double t) {
    final k = math.pow(2 * math.pi / response, 2).toDouble();
    final sim = SpringSimulation(SpringDescription.withDampingRatio(mass: 1, stiffness: k, ratio: ratio), 0, 1, 0);
    return sim.x(t * seconds);
  }
}

/// Opening: a spring with a hint of life. Closing: quick, landing softly
/// back in the origin.
const kMorphIn = SpringCurve();
const kMorphOut = Cubic(0.5, 0, 0.75, 0.2); // ease-in: decelerates into the origin as t falls
const kMorphInDuration = Duration(milliseconds: 560);
const kMorphOutDuration = Duration(milliseconds: 300);

/// Widgets moving or resizing on the grid.
const kTileSpring = SpringCurve(response: 0.34, ratio: 0.8, seconds: 0.38);

/// A route that morphs: [morph] is its animation, spring in, soft out.
mixin MorphRoute<T> on TransitionRoute<T> {
  CurvedAnimation? _morph;
  Animation<double> get morph => _morph ??= CurvedAnimation(parent: animation!, curve: kMorphIn, reverseCurve: kMorphOut);

  @override
  Duration get transitionDuration => kMorphInDuration;
  @override
  Duration get reverseTransitionDuration => kMorphOutDuration;

  @override
  void dispose() {
    _morph?.dispose();
    super.dispose();
  }
}

// ---- where the finger was --------------------------------------------------------------------

/// The last finger-down on screen (logical px) and when.
abstract final class LastTouch {
  static Offset? at;
  static int viewId = 0;
  static DateTime? when;
  static bool _on = false;

  /// Starts listening (idempotent). DeckScreen calls it at start; every
  /// show… call does too.
  static void install() {
    if (_on) return;
    _on = true;
    GestureBinding.instance.pointerRouter.addGlobalRoute(_route);
  }

  static void _route(PointerEvent e) {
    if (e is! PointerDownEvent) return;
    at = e.position;
    viewId = e.viewId;
    when = DateTime.now();
  }

  /// Fresh: within the last [max] (a sheet opened by a tap, not a timer).
  static Offset? recent([Duration max = const Duration(milliseconds: 1500)]) {
    final w = when;
    if (w == null || DateTime.now().difference(w) > max) return null;
    return at;
  }
}

/// Where a morph comes from and goes back to. Tracks a live render box when
/// it can (it may move or go away while the sheet is up).
class MorphOrigin {
  MorphOrigin._(this._box, this._rect, this.radius);
  final RenderBox? _box;
  final Rect? _rect;

  /// The origin's corner radius.
  final double radius;

  /// A fixed rect (no tracking).
  factory MorphOrigin.rect(Rect r, {double radius = 22}) => MorphOrigin._(null, r, radius);

  /// The box at the last touch: the innermost one at least finger-sized
  /// (a row, a button, a widget), not a whole screen. With [rect], the box
  /// whose rect matches it (so a removed widget is noticed); else that
  /// rect, fixed. Null: no recent touch and no rect.
  static MorphOrigin? fromTouch({Rect? rect, double radius = 22}) {
    final at = LastTouch.recent();
    RenderBox? box;
    if (at != null) {
      final hit = HitTestResult();
      try {
        WidgetsBinding.instance.hitTestInView(hit, at, LastTouch.viewId);
      } catch (_) {}
      final screen = _screen();
      for (final e in hit.path) {
        final t = e.target;
        if (t is! RenderBox || !t.hasSize || !t.attached) continue;
        final r = globalRect(t);
        if (rect != null) {
          if ((r.left - rect.left).abs() < 1.5 && (r.top - rect.top).abs() < 1.5 && (r.width - rect.width).abs() < 1.5 && (r.height - rect.height).abs() < 1.5) {
            box = t;
            break;
          }
          continue;
        }
        if (r.width < 32 || r.height < 28) continue; // an icon or a label: its row/button is next
        if (screen != null && r.width * r.height > screen.width * screen.height * 0.6) break; // the page itself
        box = t;
        break;
      }
    }
    if (box != null) return MorphOrigin._(box, null, radius);
    if (rect != null) return MorphOrigin._(null, rect, radius);
    return null;
  }

  static Size? _screen() {
    final views = WidgetsBinding.instance.platformDispatcher.views;
    if (views.isEmpty) return null;
    final v = views.first;
    return v.physicalSize / v.devicePixelRatio;
  }

  /// Where it is now on screen; null when it's gone (detached, collapsed).
  Rect? get current {
    final b = _box;
    if (b == null) return _rect;
    if (!b.attached || !b.hasSize || b.size.isEmpty) return null;
    return globalRect(b);
  }
}

/// [box]'s rect on screen (logical px).
Rect globalRect(RenderBox box) => MatrixUtils.transformRect(box.getTransformTo(null), Offset.zero & box.size);

// ---- the morph -------------------------------------------------------------------------------

/// Paints [child] growing out of [origin] as [animation] goes 0 → 1 (and
/// shrinking back into it as it returns). The shape grows from the
/// origin's rect with a [surface] fill while the content fades in over it.
/// No origin (or it's gone by the time it closes): a gentle rise.
class MorphFrom extends SingleChildRenderObjectWidget {
  const MorphFrom({super.key, required this.animation, required this.origin, this.surface = const Color(0xFF161618), this.radius = 32, super.child});
  final Animation<double> animation;
  final MorphOrigin? origin;
  final Color surface;
  final double radius;

  @override
  RenderMorph createRenderObject(BuildContext context) => RenderMorph(animation: animation, origin: origin, surface: surface, radius: radius);

  @override
  void updateRenderObject(BuildContext context, RenderMorph renderObject) => renderObject
    ..animation = animation
    ..origin = origin
    ..surface = surface
    ..radius = radius;
}

/// How a morph is drawn right now.
enum MorphMode { rest, grow, rise }

class RenderMorph extends RenderProxyBox {
  RenderMorph({required Animation<double> animation, MorphOrigin? origin, required Color surface, required double radius})
    // ignore: prefer_initializing_formals
    : _animation = animation,
      // ignore: prefer_initializing_formals
      _origin = origin,
      // ignore: prefer_initializing_formals
      _surface = surface,
      // ignore: prefer_initializing_formals
      _radius = radius;

  Animation<double> _animation;
  set animation(Animation<double> v) {
    if (identical(v, _animation)) return;
    if (attached) {
      _animation.removeListener(_tick);
      _animation.removeStatusListener(_status);
    }
    _animation = v;
    if (attached) {
      v.addListener(_tick);
      v.addStatusListener(_status);
    }
    _tick();
  }

  MorphOrigin? _origin;
  set origin(MorphOrigin? v) {
    if (identical(v, _origin)) return;
    _origin = v;
    _last = null;
    markNeedsPaint();
  }

  Color _surface;
  set surface(Color v) {
    if (v == _surface) return;
    _surface = v;
    markNeedsPaint();
  }

  double _radius;
  set radius(double v) {
    if (v == _radius) return;
    _radius = v;
    markNeedsPaint();
  }

  /// The origin's last known rect (kept if it goes away mid-flight, so the
  /// motion never jumps from grow to rise halfway).
  Rect? _last;

  /// Whether this run (open or close) grows from the origin; decided when
  /// it starts.
  bool _grow = true;

  /// For tests and the frame probe: how it's drawn now.
  MorphMode get mode => !_moving ? MorphMode.rest : (_grow && _last != null ? MorphMode.grow : MorphMode.rise);

  /// The origin rect being used (global), if growing.
  Rect? get originRect => _grow ? _last : null;

  bool _moving = false;
  Matrix4? _matrix;

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _animation.addListener(_tick);
    _animation.addStatusListener(_status);
    _status(_animation.status);
    _tick();
  }

  @override
  void detach() {
    _animation.removeListener(_tick);
    _animation.removeStatusListener(_status);
    super.detach();
  }

  void _status(AnimationStatus s) {
    // Each run looks again: is the origin still there?
    if (s == AnimationStatus.forward || s == AnimationStatus.reverse) {
      final r = _origin?.current;
      _grow = r != null && !r.isEmpty;
      if (r != null) _last = r;
    }
  }

  void _tick() {
    final v = _animation.value;
    final moving = (v - 1).abs() > 1e-4 || _animation.status == AnimationStatus.reverse;
    if (moving != _moving) {
      _moving = moving;
      markNeedsCompositingBitsUpdate();
    }
    markNeedsPaint();
  }

  @override
  bool get alwaysNeedsCompositing => child != null && _moving;

  @override
  bool get isRepaintBoundary => false;

  final _transform = LayerHandle<TransformLayer>();
  final _clip = LayerHandle<ClipRRectLayer>();
  final _opacity = LayerHandle<OpacityLayer>();

  @override
  void dispose() {
    _transform.layer = null;
    _clip.layer = null;
    _opacity.layer = null;
    super.dispose();
  }

  static double _smooth(double a, double b, double x) {
    final t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    return t * t * (3 - 2 * t);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    final c = child;
    if (c == null) return;
    if (!_moving) {
      _matrix = null;
      _transform.layer = null;
      _clip.layer = null;
      _opacity.layer = null;
      context.paintChild(c, offset);
      return;
    }
    final p = _animation.value;
    final size = this.size;
    final full = Offset.zero & size;
    if (_grow) {
      final now = _origin?.current;
      if (now != null && !now.isEmpty) _last = now;
    }
    final o = _grow ? _last : null;
    if (o == null) {
      // Gentle rise: up a little, from a touch smaller, fading in.
      final q = p.clamp(0.0, 1.2);
      final s = 0.96 + 0.04 * q;
      final m = Matrix4.identity()
        ..translateByDouble(size.width / 2, size.height / 2 + (1 - q) * 28, 0, 1)
        ..scaleByDouble(s, s, 1, 1)
        ..translateByDouble(-size.width / 2, -size.height / 2, 0, 1);
      _matrix = m;
      _clip.layer = null;
      _transform.layer = context.pushTransform(needsCompositing, offset, m, (ctx, off) {
        _opacity.layer = ctx.pushOpacity(off, (255 * p.clamp(0.0, 1.0)).round(), (ctx2, off2) => ctx2.paintChild(c, off2), oldLayer: _opacity.layer);
      }, oldLayer: _transform.layer);
      return;
    }
    // The origin in local coordinates.
    final self = MatrixUtils.transformPoint(getTransformTo(null), Offset.zero);
    final ol = o.shift(-self);
    final r = Rect.lerp(ol, full, p)!;
    // Content scale: just enough to cover the shape (so the shape never
    // shows past the content's edges; it crops it instead), 1 at rest.
    final s = math.max(0.05, math.max(r.width / size.width, r.height / size.height));
    final m = Matrix4.identity()
      ..translateByDouble(r.center.dx, r.center.dy, 0, 1)
      ..scaleByDouble(s, s, 1, 1)
      ..translateByDouble(-size.width / 2, -size.height / 2, 0, 1);
    _matrix = m;
    final clip = Rect.fromCenter(center: full.center, width: r.width / s, height: r.height / s);
    final radius = (_origin!.radius + (_radius - _origin!.radius) * p.clamp(0.0, 1.0)) / s;
    final rrect = RRect.fromRectAndRadius(clip, Radius.circular(math.max(0, radius)));
    // The shape is there at once (a quick fade for its very first frames);
    // the content fades in over it and goes first when closing.
    final shapeA = _smooth(0, 0.12, p);
    final contentA = _smooth(0.08, 0.5, p);
    _transform.layer = context.pushTransform(needsCompositing, offset, m, (ctx, off) {
      _clip.layer = ctx.pushClipRRect(needsCompositing, off, full, rrect, (ctx2, off2) {
        ctx2.canvas.drawRRect(rrect.shift(off2), Paint()..color = _surface.withValues(alpha: _surface.a * shapeA));
        _opacity.layer = ctx2.pushOpacity(off2, (255 * contentA).round(), (ctx3, off3) => ctx3.paintChild(c, off3), oldLayer: _opacity.layer);
      }, oldLayer: _clip.layer);
    }, oldLayer: _transform.layer);
  }

  @override
  void applyPaintTransform(RenderBox child, Matrix4 transform) {
    final m = _moving ? _matrix : null;
    if (m != null) transform.multiply(m);
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) {
    final m = _moving ? _matrix : null;
    if (m == null) return super.hitTestChildren(result, position: position);
    return result.addWithPaintTransform(transform: m, position: position, hitTest: (result, position) => super.hitTestChildren(result, position: position));
  }
}

// ---- a bottom sheet and a popup --------------------------------------------------------------

/// A Widget-style bottom sheet: grows out of what was touched (or rises),
/// drag it down or tap outside to close. Drop-in for showModalBottomSheet.
Future<T?> showSheet<T>(
  BuildContext context, {
  required WidgetBuilder builder,
  bool scrollControlled = false,
  bool handle = true,
  double maxWidth = 640,
  Color color = const Color(0xFF1C1C1E),
  Rect? origin,
}) {
  LastTouch.install();
  Fb.tick();
  return Navigator.of(context).push<T>(
    _SheetRoute<T>(builder: builder, scrollControlled: scrollControlled, handle: handle, maxWidth: maxWidth, color: color, origin: MorphOrigin.fromTouch(rect: origin)),
  );
}

class _SheetRoute<T> extends PopupRoute<T> with MorphRoute<T> {
  _SheetRoute({required this.builder, required this.scrollControlled, required this.handle, required this.maxWidth, required this.color, required this.origin});
  final WidgetBuilder builder;
  final bool scrollControlled, handle;
  final double maxWidth;
  final Color color;
  final MorphOrigin? origin;

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.5);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close';
  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final mq = MediaQuery.of(context);
    final maxH = scrollControlled ? mq.size.height - mq.padding.top - 8 : mq.size.height * 9 / 16;
    const shape = RoundedSuperellipseBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(28)));
    return Align(
      alignment: Alignment.bottomCenter,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: math.min(maxWidth, mq.size.width), maxHeight: maxH),
        child: MorphFrom(
          animation: morph,
          origin: origin,
          surface: color,
          radius: 28,
          child: _DragDown(
            child: Material(
              color: color,
              shape: shape,
              clipBehavior: Clip.antiAlias,
              child: MediaQuery.removePadding(
                context: context,
                removeTop: true,
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (handle)
                      Center(
                        child: Container(
                          margin: const EdgeInsets.fromLTRB(0, 10, 0, 14),
                          width: 36,
                          height: 5,
                          decoration: const ShapeDecoration(color: W.ink4, shape: StadiumBorder()),
                        ),
                      ),
                    Flexible(child: Builder(builder: builder)),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Drag the sheet down to close it (follows the finger, springs back).
class _DragDown extends StatefulWidget {
  const _DragDown({required this.child});
  final Widget child;
  @override
  State<_DragDown> createState() => _DragDownState();
}

class _DragDownState extends State<_DragDown> with SingleTickerProviderStateMixin {
  late final _dy = AnimationController.unbounded(vsync: this);

  @override
  void dispose() {
    _dy.dispose();
    super.dispose();
  }

  void _settle(double v) {
    final h = (context.size?.height ?? 300);
    if (_dy.value > h * 0.3 || v > 700) {
      Navigator.of(context).maybePop();
      return;
    }
    final k = math.pow(2 * math.pi / 0.38, 2).toDouble();
    _dy.animateWith(SpringSimulation(SpringDescription.withDampingRatio(mass: 1, stiffness: k, ratio: 0.82), _dy.value, 0, v));
  }

  @override
  Widget build(BuildContext context) => GestureDetector(
    onVerticalDragUpdate: (d) {
      _dy.stop();
      // Down follows the finger; up resists.
      final next = _dy.value + d.delta.dy;
      _dy.value = next < 0 ? next * 0.25 : next;
    },
    onVerticalDragEnd: (d) => _settle(d.primaryVelocity ?? 0),
    child: AnimatedBuilder(
      animation: _dy,
      child: widget.child,
      builder: (context, child) => Transform.translate(offset: Offset(0, _dy.value), child: child),
    ),
  );
}

/// A small centred popup card (a dialog): grows out of what was touched.
Future<T?> showPopup<T>(BuildContext context, {required WidgetBuilder builder, double maxWidth = 380, Rect? origin}) {
  LastTouch.install();
  Fb.tick();
  return Navigator.of(context).push<T>(_PopupRoute<T>(builder: builder, maxWidth: maxWidth, origin: MorphOrigin.fromTouch(rect: origin)));
}

class _PopupRoute<T> extends PopupRoute<T> with MorphRoute<T> {
  _PopupRoute({required this.builder, required this.maxWidth, required this.origin});
  final WidgetBuilder builder;
  final double maxWidth;
  final MorphOrigin? origin;

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.55);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close';
  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final mq = MediaQuery.of(context);
    return Padding(
      padding: EdgeInsets.fromLTRB(16 + mq.padding.left, 12 + mq.padding.top, 16 + mq.padding.right, 12 + math.max(mq.padding.bottom, mq.viewInsets.bottom)),
      child: Center(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxWidth),
          child: MorphFrom(
            animation: morph,
            origin: origin,
            surface: const Color(0xFF1C1C1E),
            radius: 28,
            child: Material(
              color: const Color(0xFF1C1C1E),
              shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(28), side: const BorderSide(color: W.hairline)),
              clipBehavior: Clip.antiAlias,
              child: Builder(builder: builder),
            ),
          ),
        ),
      ),
    );
  }
}
