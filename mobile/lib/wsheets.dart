// Widget style sheets: a floating card that slides in from the right (the
// landscape take on iOS sheets), with grouped inset lists like iOS
// Settings. Used for Settings, sound, the widget gallery, screens and the
// edit-a-tile sheet.

import 'dart:math' as math;

import 'package:flutter/cupertino.dart' show CupertinoSwitch;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'debug_borders.dart';
import 'pairing.dart';
import 'power.dart';
import 'theme.dart';
import 'wtiles.dart' show looksOf, playerName;
import 'feedback.dart';
import 'morph.dart';
import 'fullscreen.dart' show cityOf, pickWorldCity;
import 'picker_gallery.dart' show showPicker;
import 'screen_timeout.dart';
import 'setup.dart' show setupPerms, oemBackgroundNote;
import 'phone_sync.dart';

// ---- the card --------------------------------------------------------------------------------

/// Shows [builder] in a card on the right; drag it right or tap outside to
/// close. It grows out of [origin] (else what was touched) and shrinks back.
Future<T?> showCard<T>(BuildContext context, {required WidgetBuilder builder, double maxWidth = 520, Rect? origin}) {
  Fb.tick();
  LastTouch.install();
  return Navigator.of(context).push<T>(_CardRoute<T>(builder: builder, maxWidth: maxWidth, origin: MorphOrigin.fromTouch(rect: origin)));
}

/// A near-fullscreen popup: centred over the dimmed deck with a small
/// margin, grows out of what was touched and shrinks back into it; tap
/// outside or swipe it right to close.
Future<T?> showBigCard<T>(BuildContext context, {required WidgetBuilder builder, Rect? origin}) {
  Fb.tick();
  LastTouch.install();
  return Navigator.of(context).push<T>(_BigCardRoute<T>(builder: builder, origin: MorphOrigin.fromTouch(rect: origin)));
}

class _BigCardRoute<T> extends PopupRoute<T> with MorphRoute<T> {
  _BigCardRoute({required this.builder, this.origin});
  final WidgetBuilder builder;
  final MorphOrigin? origin;

  @override
  Color? get barrierColor => Colors.black.withValues(alpha: 0.6);
  @override
  bool get barrierDismissible => true;
  @override
  String? get barrierLabel => 'Close';

  @override
  Widget buildPage(BuildContext context, Animation<double> a, Animation<double> s) {
    final mq = MediaQuery.of(context);
    return Padding(
      // Clear of the camera cutout (unless edge to edge is on), even margins.
      padding: EdgeInsets.fromLTRB(12 + mq.padding.left, 10 + mq.padding.top, 12 + mq.padding.right, 10 + mq.padding.bottom),
      child: MorphFrom(
        animation: morph,
        origin: origin,
        child: _Draggable(
          route: this,
          child: Glass(
            tint: look.glass == 'all' ? const Color(0x99161618) : const Color(0xFF161618),
            overImagery: false,
            shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(32), side: const BorderSide(color: W.hairline)),
            child: ClipRSuperellipse(
              borderRadius: BorderRadius.circular(32),
              child: Material(type: MaterialType.transparency, child: Builder(builder: builder)),
            ),
          ),
        ),
      ),
    );
  }
}

class _CardRoute<T> extends PopupRoute<T> with MorphRoute<T> {
  _CardRoute({required this.builder, required this.maxWidth, this.origin});
  final WidgetBuilder builder;
  final double maxWidth;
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
    final w = math.min(mq.size.width * 0.5, maxWidth);
    return Padding(
      padding: EdgeInsets.fromLTRB(0, 10 + mq.padding.top, 10 + mq.padding.right, 10 + mq.padding.bottom),
      child: Align(
        alignment: Alignment.centerRight,
        child: SizedBox(
          width: w,
          child: MorphFrom(
            animation: morph,
            origin: origin,
            child: _Draggable(
              route: this,
              child: Glass(
                // Solid unless real blur is on (a see-through card without blur is just noise).
                tint: look.glass == 'all' ? const Color(0x99161618) : const Color(0xFF161618),
                overImagery: false,
                shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(32), side: const BorderSide(color: W.hairline)),
                child: Material(type: MaterialType.transparency, child: Builder(builder: builder)),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Drag the card to the right to dismiss it (follows the finger).
class _Draggable extends StatefulWidget {
  const _Draggable({required this.route, required this.child});
  final ModalRoute route;
  final Widget child;
  @override
  State<_Draggable> createState() => _DraggableState();
}

class _DraggableState extends State<_Draggable> {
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

/// A sheet's body: a title (and close button), then scrolling content.
class WSheet extends StatelessWidget {
  const WSheet({super.key, required this.title, this.subtitle, required this.children, this.action});
  final String title;
  final String? subtitle;
  final List<Widget> children;
  final Widget? action;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(22, 18, 14, 8),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(title, style: W.title(24, weight: FontWeight.w700)),
                  if (subtitle != null) Padding(padding: const EdgeInsets.only(top: 2), child: Text(subtitle!, style: W.body(13, color: W.ink3))),
                ],
              ),
            ),
            ?action,
            const SizedBox(width: 6),
            _RoundButton(icon: Icons.close_rounded, onTap: () => Navigator.of(context).pop()),
          ],
        ),
      ),
      Expanded(
        child: ListView(padding: const EdgeInsets.fromLTRB(16, 6, 16, 24), children: children),
      ),
    ],
  );
}

class _RoundButton extends StatelessWidget {
  const _RoundButton({required this.icon, required this.onTap});
  final IconData icon;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => GestureDetector(
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: Container(
      width: 34,
      height: 34,
      decoration: const BoxDecoration(color: W.raised, shape: BoxShape.circle),
      child: Icon(icon, size: 19, color: W.ink2),
    ),
  );
}

// ---- grouped lists ----------------------------------------------------------------------------

/// An inset group of rows, with an optional caps title above and a note below.
class WGroup extends StatelessWidget {
  const WGroup({super.key, this.title, this.footer, required this.children});
  final String? title, footer;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 22),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (title != null) Padding(padding: const EdgeInsets.fromLTRB(14, 0, 14, 8), child: Text(title!.toUpperCase(), style: W.eyebrow(11))),
        DecoratedBox(
          decoration: ShapeDecoration(color: const Color(0xFF222225), shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(18))),
          child: Column(
            children: [
              for (final (i, c) in children.indexed) ...[
                if (i > 0) const Padding(padding: EdgeInsets.only(left: 56), child: Divider(height: 0.5, thickness: 0.5, color: W.hairline)),
                c,
              ],
            ],
          ),
        ),
        if (footer != null) Padding(padding: const EdgeInsets.fromLTRB(14, 8, 14, 0), child: Text(footer!, style: W.body(12.5, color: W.ink3))),
      ],
    ),
  );
}

/// An iOS Settings row: a coloured icon tile, title (+ subtitle), and a
/// trailing control or value.
class WRow extends StatelessWidget {
  const WRow({super.key, this.icon, this.iconColor = W.raised, required this.title, this.sub, this.trailing, this.value, this.onTap, this.danger = false, this.chevron = false});
  final IconData? icon;
  final Color iconColor;
  final String title;
  final String? sub, value;
  final Widget? trailing;
  final VoidCallback? onTap;
  final bool danger, chevron;

  @override
  Widget build(BuildContext context) => InkWell(
    onTap: onTap == null
        ? null
        : () {
            Fb.tick();
            onTap!();
          },
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 50),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
        child: Row(
          children: [
            if (icon != null) ...[
              Container(
                width: 30,
                height: 30,
                decoration: ShapeDecoration(color: iconColor, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(8))),
                child: Icon(icon, size: 18, color: Colors.white),
              ),
              const SizedBox(width: 12),
            ],
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Text(title, style: W.body(15.5, color: danger ? W.red : W.ink, weight: FontWeight.w500)),
                  if (sub != null && sub!.isNotEmpty) Text(sub!, style: W.body(12.5, color: W.ink3)),
                ],
              ),
            ),
            if (value != null) Padding(padding: const EdgeInsets.only(left: 8), child: Text(value!, style: W.body(14.5, color: W.ink3))),
            if (trailing != null) Padding(padding: const EdgeInsets.only(left: 10), child: trailing),
            if (chevron) const Padding(padding: EdgeInsets.only(left: 6), child: Icon(Icons.chevron_right_rounded, color: W.ink4)),
          ],
        ),
      ),
    ),
  );
}

/// An Apple-style switch.
Widget wSwitch(bool value, ValueChanged<bool> onChanged) =>
    CupertinoSwitch(value: value, onChanged: onChanged, activeTrackColor: W.green);

/// A segmented control: a white pill slides to the chosen option.
class WSegments<T> extends StatelessWidget {
  const WSegments({super.key, required this.value, required this.options, required this.onChanged});
  final T value;
  final Map<T, String> options;
  final ValueChanged<T> onChanged;

  @override
  Widget build(BuildContext context) {
    final keys = options.keys.toList();
    final i = math.max(0, keys.indexOf(value));
    return Container(
      height: 36,
      padding: const EdgeInsets.all(3),
      decoration: ShapeDecoration(color: const Color(0xFF151517), shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(12))),
      child: LayoutBuilder(
        builder: (context, c) {
          final w = c.maxWidth / keys.length;
          return Stack(
            children: [
              AnimatedPositioned(
                duration: W.medium,
                curve: W.spring,
                left: w * i,
                top: 0,
                bottom: 0,
                width: w,
                child: DecoratedBox(
                  decoration: ShapeDecoration(
                    color: W.raised,
                    shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(9)),
                    shadows: const [BoxShadow(color: Color(0x66000000), blurRadius: 6, offset: Offset(0, 2))],
                  ),
                ),
              ),
              Row(
                children: [
                  for (final k in keys)
                    Expanded(
                      child: GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTap: () {
                          Fb.tick();
                          onChanged(k);
                        },
                        child: Center(
                          child: Text(
                            options[k]!,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: W.body(13, color: k == value ? W.ink : W.ink3, weight: k == value ? FontWeight.w600 : FontWeight.w500),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ],
          );
        },
      ),
    );
  }
}

/// "AI questions go to" (stored on the PC, see DeckState.askRoute).
const askRouteNames = {'both': 'Both', 'phone_first': 'Phone first', 'terminal': 'Terminal', 'phone': 'Phone'};

/// One line on what [route] does.
String askRouteLine(String route) => switch (route) {
  'both' => 'Both: Claude Code\'s own box and the phone. At once in kitty, tmux or WezTerm (answer either); elsewhere the phone for 10 s, then the box. Permission prompts: phone first.',
  'phone_first' => 'The phone for 10 s; touch the card for 2 min per question',
  'terminal' => 'Only the terminal; the phone shows a short note',
  'phone' => 'The phone, 2 min per question, then the terminal',
  _ => '',
};

/// A row holding a title and, under it, a full-width segmented control.
class WChoiceRow<T> extends StatelessWidget {
  const WChoiceRow({super.key, required this.icon, required this.iconColor, required this.title, this.sub, required this.value, required this.options, required this.onChanged, this.swatch});
  final IconData icon;
  final Color iconColor;
  final String title;
  final String? sub;
  final T value;
  final Map<T, String> options;
  final ValueChanged<T> onChanged;

  /// Draw each option as a small picture (the setting's name, e.g.
  /// 'gradient'), picked by tapping it, instead of a segmented control.
  final String? swatch;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 10),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        WRow(icon: icon, iconColor: iconColor, title: title, sub: sub),
        Padding(
          padding: const EdgeInsets.fromLTRB(56, 0, 14, 0),
          child: swatch == null
              ? WSegments<T>(value: value, options: options, onChanged: onChanged)
              : Wrap(
                  spacing: 10,
                  runSpacing: 10,
                  children: [
                    for (final e in options.entries)
                      _OptionTile(
                        label: e.value,
                        selected: e.key == value,
                        onTap: () => onChanged(e.key),
                        painter: _Swatch(swatch!, '${e.key}'),
                      ),
                  ],
                ),
        ),
      ],
    ),
  );
}

class _OptionTile extends StatelessWidget {
  const _OptionTile({required this.label, required this.selected, required this.onTap, required this.painter});
  final String label;
  final bool selected;
  final VoidCallback onTap;
  final CustomPainter painter;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        AnimatedContainer(
          duration: W.quick,
          width: 76,
          height: 52,
          padding: const EdgeInsets.all(2),
          decoration: ShapeDecoration(
            shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14), side: BorderSide(color: selected ? Colors.white : W.hairline, width: selected ? 2 : 1)),
          ),
          child: ClipRSuperellipse(borderRadius: BorderRadius.circular(11), child: CustomPaint(painter: painter, child: const SizedBox.expand())),
        ),
        const SizedBox(height: 5),
        Text(label, style: W.body(12, color: selected ? W.ink : W.ink3, weight: selected ? FontWeight.w600 : FontWeight.w500)),
      ],
    ),
  );
}

/// Little drawings of what each Look option does.
class _Swatch extends CustomPainter {
  _Swatch(this.kind, this.option);
  final String kind, option;

  static void _card(Canvas c, Rect r, {Color fill = const Color(0xFF1C1C1F), double radius = 7}) =>
      c.drawRRect(RRect.fromRectAndRadius(r, Radius.circular(radius)), Paint()..color = fill);

  static void _glow(Canvas c, Rect r, Color col, double a, {Alignment at = const Alignment(0, 1.2), double radius = 1.1}) => c.drawRRect(
    RRect.fromRectAndRadius(r, const Radius.circular(7)),
    Paint()..shader = RadialGradient(center: at, radius: radius, colors: [col.withValues(alpha: a), col.withValues(alpha: 0)]).createShader(r),
  );

  @override
  void paint(Canvas c, Size s) {
    final w = s.width, h = s.height;
    c.drawRect(Offset.zero & s, Paint()..color = const Color(0xFF0A0A0B));
    final a = Rect.fromLTWH(w * 0.08, h * 0.14, w * 0.4, h * 0.72), b = Rect.fromLTWH(w * 0.52, h * 0.14, w * 0.4, h * 0.72);
    switch (kind) {
      case 'gradient':
        _card(c, a);
        _card(c, b);
        final k = switch (option) { 'subtle' => 0.35, 'vivid' => 0.75, 'full' => 0.95, _ => 0.0 };
        if (option == 'full') {
          for (final (r, col) in [(a, W.indigo), (b, W.orange)]) {
            _glow(c, r, col, k, at: const Alignment(-0.6, -0.4), radius: 1.2);
            _glow(c, r, HSLColor.fromColor(col).withHue((HSLColor.fromColor(col).hue + 40) % 360).toColor(), k * 0.7, at: const Alignment(0.7, 0.8));
          }
        } else if (k > 0) {
          _glow(c, a, W.indigo, k);
          _glow(c, b, W.orange, k);
        }
      case 'mode':
        _card(c, a);
        _card(c, b);
        _glow(c, a, W.indigo, 0.7);
        if (option == 'dynamic') {
          _glow(c, b, const Color(0xFFFF9F43), 0.85, at: const Alignment(-0.6, -0.4), radius: 1.3);
          _glow(c, b, const Color(0xFF5AC8FA), 0.6, at: const Alignment(0.7, 0.8));
        } else {
          _glow(c, b, W.indigo, 0.7);
        }
      case 'canvas':
        if (option == 'wallpaper') {
          c.drawRect(Offset.zero & s, Paint()..shader = RadialGradient(center: const Alignment(-0.8, -1), radius: 1.4, colors: [const Color(0x889B5DE5), const Color(0x009B5DE5)]).createShader(Offset.zero & s));
        }
        _card(c, a.deflate(3));
        _card(c, b.deflate(3));
      case 'glass':
        // Album art with a control on it.
        c.drawRect(Offset.zero & s, Paint()..shader = const LinearGradient(colors: [Color(0xFFE85D75), Color(0xFF6A4CFF)]).createShader(Offset.zero & s));
        final pill = RRect.fromRectAndRadius(Rect.fromLTWH(w * 0.15, h * 0.32, w * 0.7, h * 0.36), Radius.circular(h));
        if (option == 'never') {
          c.drawRRect(pill, Paint()..color = const Color(0xCC1C1C1F));
        } else {
          c.drawRRect(pill, Paint()..color = const Color(0x55FFFFFF));
          c.drawRRect(pill.deflate(1), Paint()
            ..color = const Color(0x33FFFFFF)
            ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 3));
          if (option == 'all') _card(c, Rect.fromLTWH(w * 0.62, 0, w * 0.38, h), fill: const Color(0x66FFFFFF), radius: 0);
        }
      case 'motion':
        _card(c, a);
        _glow(c, a, W.indigo, 0.8);
        _card(c, b);
        _glow(c, b, W.orange, 0.8, at: option == 'living' ? const Alignment(0.6, 0.6) : const Alignment(0, 1.2));
        if (option == 'living') {
          final p = Paint()
            ..color = Colors.white70
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.2;
          c.drawArc(Rect.fromCircle(center: b.center, radius: h * 0.18), -2.4, 2.2, false, p);
          c.drawArc(Rect.fromCircle(center: a.center, radius: h * 0.18), 0.6, 2.2, false, p);
        }
      case 'effects':
        _card(c, Rect.fromLTWH(w * 0.08, h * 0.14, w * 0.84, h * 0.72), fill: const Color(0xFF26364D));
        final cloud = Paint()..color = option == 'true' ? Colors.white : Colors.white54;
        for (final (x, y, r) in [(0.4, 0.42, 0.13), (0.52, 0.36, 0.16), (0.63, 0.44, 0.12)]) {
          c.drawCircle(Offset(w * x, h * y), h * r, cloud);
        }
        if (option == 'true') {
          final rain = Paint()
            ..color = const Color(0xFF9CC9FF)
            ..strokeWidth = 1.3
            ..strokeCap = StrokeCap.round;
          for (var i = 0; i < 5; i++) {
            final x = w * (0.36 + i * 0.07);
            c.drawLine(Offset(x, h * 0.6), Offset(x - 2, h * 0.74), rain);
          }
        }
      case 'saver':
        final secs = int.tryParse(option) ?? 0;
        // A dimmer screen the sooner it sleeps; "Never" stays bright.
        final dim = secs == 0 ? 0.0 : (0.75 - secs / 300).clamp(0.3, 0.7);
        _card(c, a);
        _card(c, b);
        c.drawRect(Offset.zero & s, Paint()..color = Colors.black.withValues(alpha: dim));
        final tp = TextPainter(text: TextSpan(text: secs == 0 ? '☀' : '☾', style: TextStyle(fontSize: h * 0.42, color: secs == 0 ? W.yellow : Colors.white70)), textDirection: TextDirection.ltr)..layout();
        tp.paint(c, Offset((w - tp.width) / 2, (h - tp.height) / 2));
        tp.dispose();
      case 'night':
        final col = option == 'off' ? Colors.white : const Color(0xFFFF4A3A);
        final tp = TextPainter(text: TextSpan(text: '22:40', style: TextStyle(fontFamily: W.sans, fontSize: h * 0.4, fontWeight: FontWeight.w300, color: col.withValues(alpha: option == 'off' ? 0.9 : 0.75))), textDirection: TextDirection.ltr)..layout();
        tp.paint(c, Offset((w - tp.width) / 2, (h - tp.height) / 2));
        tp.dispose();
    }
  }

  @override
  bool shouldRepaint(_Swatch old) => old.kind != kind || old.option != option;
}

// ---- sound -----------------------------------------------------------------------------------

/// Which player the deck controls, and where the PC plays it.
void showSoundSheet(BuildContext context, DeckState s) {
  s.requestPlayers();
  showCard<void>(
    context,
    builder: (context) => ListenableBuilder(
      listenable: s,
      builder: (context, _) => WSheet(
        title: 'Sound',
        children: [
          WGroup(
            title: 'Playing from',
            children: [
              for (final p in s.players)
                WRow(
                  icon: p['playing'] == true ? Icons.graphic_eq_rounded : Icons.music_note_rounded,
                  iconColor: p['playing'] == true ? W.green : W.raised,
                  title: playerName(p['id'] as String),
                  sub: [p['title'], p['artist']].where((x) => (x as String).isNotEmpty).join(' · '),
                  trailing: p['id'] == s.currentPlayer ? const Icon(Icons.check_rounded, color: W.blue) : null,
                  onTap: () => s.selectPlayer(p['id'] as String),
                ),
              if (s.players.isEmpty) const WRow(title: 'Looking for players…'),
            ],
          ),
          WGroup(
            title: 'Output',
            children: [
              for (final o in s.audio.outputs)
                WRow(
                  icon: o.label.toLowerCase().contains('head') ? Icons.headphones_rounded : Icons.speaker_rounded,
                  iconColor: W.indigo,
                  title: o.label,
                  trailing: o.isDefault ? const Icon(Icons.check_rounded, color: W.blue) : null,
                  onTap: () => s.setDefaultAudio(o.id),
                ),
              if (s.audio.outputs.isEmpty) const WRow(title: 'No outputs reported by the PC'),
            ],
          ),
        ],
      ),
    ),
  );
}

// ---- widget gallery -----------------------------------------------------------------------------

/// Add a widget or control to [pageId]: the picker (picker_gallery.dart) —
/// live previews, tap to drop into the largest free area (covering [at]
/// when given), hold to drag onto the deck. [fits] is no longer used:
/// sizes are free, anything can be resized after.
void showWidgetGallery(BuildContext context, DeckState state, String pageId, {(int, int)? at, bool Function(CatalogEntry)? fits, Rect? origin}) =>
    showPicker(context, state, pageId, at: at, origin: origin);

// ---- edit a tile ----------------------------------------------------------------------------------

/// Tap a tile in edit mode: name, size, screen, remove.
void showTileCard(
  BuildContext context, {
  required DeckState state,
  required TileDef tile,
  required PageDef page,
  required DeckLayout layout,
  required bool Function(int w, int h) onResize,
  required VoidCallback onRemove,
}) => showCard<void>(
  context,
  builder: (context) => _TileCard(state: state, tile: tile, page: page, layout: layout, onResize: onResize, onRemove: onRemove),
);

class _TileCard extends StatefulWidget {
  const _TileCard({required this.state, required this.tile, required this.page, required this.layout, required this.onResize, required this.onRemove});
  final DeckState state;
  final TileDef tile;
  final PageDef page;
  final DeckLayout layout;
  final bool Function(int w, int h) onResize;
  final VoidCallback onRemove;
  @override
  State<_TileCard> createState() => _TileCardState();
}

class _TileCardState extends State<_TileCard> {
  late final name = TextEditingController(text: widget.tile.label);
  String? error;

  @override
  void dispose() {
    _save();
    name.dispose();
    super.dispose();
  }

  void _save() {
    final v = name.text.trim();
    if (v != widget.tile.label) widget.state.setTileLabel(widget.tile.id, v);
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.tile, l = widget.layout;
    const controls = {'Button', 'Toggle', 'Slider', 'Touchpad', 'PhoneMic', 'PhoneCamera', 'PcAudioHere'};
    final sizes = controls.contains(t.kind)
        ? const [('1×1', 1, 1), ('2×1', 2, 1), ('1×2', 1, 2), ('2×2', 2, 2)]
        : const [('Small', 2, 2), ('Medium', 4, 2), ('Large', 4, 4), ('Wide', 8, 4)];
    final others = l.pages.where((p) => p.id != widget.page.id).toList();
    return WSheet(
      title: t.label.isEmpty ? t.kind : t.label,
      subtitle: 'Actions are set in the admin panel',
      children: [
        WGroup(
          title: 'Name',
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
              child: TextField(
                controller: name,
                style: W.body(15.5, color: W.ink),
                decoration: const InputDecoration(border: InputBorder.none, hintText: 'Name'),
                onSubmitted: (_) => _save(),
              ),
            ),
          ],
        ),
        WGroup(
          title: 'Size',
          footer: error,
          children: [
            for (final (label, w, h) in sizes)
              if (w <= l.cols && h <= l.rows)
                WRow(
                  icon: Icons.crop_free_rounded,
                  iconColor: W.indigo,
                  title: label,
                  value: '$w×$h',
                  trailing: t.w == w && t.h == h ? const Icon(Icons.check_rounded, color: W.blue) : null,
                  onTap: () {
                    if (widget.onResize(w, h)) {
                      Navigator.pop(context);
                    } else {
                      Fb.bump();
                      setState(() => error = 'No room for $label on this screen.');
                    }
                  },
                ),
          ],
        ),
        if (looksOf(t.kind, t.metric) case (final cur, final looks))
          WGroup(
            title: 'Look',
            children: [
              for (final (id, name, icon) in looks)
                WRow(
                  icon: icon,
                  iconColor: W.purple,
                  title: name,
                  trailing: cur == id ? const Icon(Icons.check_rounded, color: W.blue) : null,
                  onTap: () {
                    widget.state.setTileView(t.id, id);
                    Navigator.pop(context);
                  },
                ),
            ],
          ),
        if (others.isNotEmpty)
          WGroup(
            title: 'Move to screen',
            children: [
              for (final p in others)
                WRow(
                  icon: Icons.arrow_forward_rounded,
                  iconColor: W.teal,
                  title: p.name,
                  chevron: true,
                  onTap: () {
                    widget.state.moveTileToPage(t.id, p.id);
                    Navigator.pop(context);
                  },
                ),
            ],
          ),
        WGroup(
          children: [
            WRow(
              icon: Icons.delete_rounded,
              iconColor: W.red,
              title: 'Remove',
              danger: true,
              onTap: () {
                Navigator.pop(context);
                widget.onRemove();
              },
            ),
          ],
        ),
      ],
    );
  }
}

// ---- home screen templates --------------------------------------------------------------------

/// Asks before a template replaces the home screen (or undo puts it back).
Future<void> _confirmTemplate(BuildContext context, DeckState s, Map t) async {
  final undo = '${t['tap']}' == 'undo';
  final ok = await showCard<bool>(
    context,
    builder: (context) => WSheet(
      title: undo ? 'Undo the template?' : 'Use “${t['title']}”?',
      action: FilledButton(
        onPressed: () => Navigator.pop(context, true),
        style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
        child: Text(undo ? 'Undo' : 'Apply'),
      ),
      children: [
        WGroup(
          footer: undo
              ? 'Your home screen goes back to how it was before the last template.'
              : 'Your home screen’s widgets are replaced with: ${t['sub']}. The current one is kept; undo it here any time.',
          children: const [],
        ),
      ],
    ),
  );
  if (ok == true) s.applyTemplate('${t['tap']}');
}

// ---- screens -------------------------------------------------------------------------------------

Future<String?> askText(BuildContext context, String title, String initial, {String? hint, String done = 'Save', TextInputType? type}) => showCard<String>(
  context,
  builder: (context) {
    final ctl = TextEditingController(text: initial);
    return WSheet(
      title: title,
      action: FilledButton(
        onPressed: () => Navigator.pop(context, ctl.text),
        style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
        child: Text(done),
      ),
      children: [
        WGroup(
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
              child: TextField(
                controller: ctl,
                autofocus: true,
                keyboardType: type,
                autocorrect: type == null,
                style: W.body(15.5, color: W.ink),
                decoration: InputDecoration(border: InputBorder.none, hintText: hint, hintStyle: W.body(15.5, color: W.ink3)),
                onSubmitted: (v) => Navigator.pop(context, v),
              ),
            ),
          ],
        ),
      ],
    );
  },
);

void showScreensCard(BuildContext context, DeckState state) => showCard<void>(
  context,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final pages = state.layout?.pages.where((p) => p.name.toLowerCase() != 'core' && !(p.tiles.isNotEmpty && p.tiles.every((t) => t.kind == 'Glance'))).toList() ?? const <PageDef>[];
      // Screens in order, each followed by the pages under it.
      final ordered = [
        for (final p in pages.where((p) => !state.isSubPage(p.id))) ...[p, ...pages.where((x) => state.pageParents[x.id] == p.id)],
      ];
      return WSheet(
        title: 'Screens',
        subtitle: state.focusedApp == null ? 'Link a screen to a PC app and it shows up when you switch to it.' : 'Focused on your PC: ${state.focusedApp}',
        children: [
          WGroup(
            children: [
              for (final p in ordered)
                WRow(
                  icon: p.id == 'home' ? Icons.home_rounded : (state.isSubPage(p.id) ? Icons.subdirectory_arrow_right_rounded : Icons.dashboard_rounded),
                  iconColor: p.id == 'home' ? W.blue : W.raised,
                  title: state.isSubPage(p.id) ? '   ${p.name}' : p.name,
                  sub: ['${p.tiles.length} items', if (p.apps.isNotEmpty) 'follows ${p.apps.join(', ')}'].join(' · '),
                  onTap: () async {
                    final n = await askText(context, 'Rename screen', p.name);
                    if (n != null && n.trim().isNotEmpty) state.renamePage(p.id, n.trim());
                  },
                  trailing: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      _Mini(
                        icon: p.apps.isNotEmpty ? Icons.link_off_rounded : Icons.app_shortcut_rounded,
                        color: p.apps.isNotEmpty ? W.orange : null,
                        onTap: p.apps.isNotEmpty
                            ? () => state.setPageApps(p.id, [])
                            : (state.focusedApp == null ? null : () => state.setPageApps(p.id, [state.focusedApp!])),
                      ),
                      if (!state.isSubPage(p.id))
                        _Mini(
                          icon: Icons.playlist_add_rounded,
                          onTap: () async {
                            final n = await askText(context, 'New page under ${p.name}', '${p.name} ${state.subPages(p.id).length + 2}');
                            if (n != null && n.trim().isNotEmpty) state.addPageBelow(n.trim(), p.id);
                          },
                        ),
                      _Mini(icon: Icons.chevron_left_rounded, onTap: pages.indexOf(p) == 0 ? null : () => state.movePage(p.id, pages.indexOf(p) - 1)),
                      _Mini(icon: Icons.chevron_right_rounded, onTap: pages.indexOf(p) == pages.length - 1 ? null : () => state.movePage(p.id, pages.indexOf(p) + 1)),
                      _Mini(icon: Icons.delete_outline_rounded, color: W.red, onTap: pages.length <= 1 ? null : () => state.removePage(p.id)),
                    ],
                  ),
                ),
            ],
          ),
          WGroup(
            children: [
              WRow(
                icon: Icons.add_rounded,
                iconColor: W.green,
                title: 'Add screen',
                onTap: () async {
                  final n = await askText(context, 'New screen', 'Screen ${pages.length + 1}');
                  if (n != null && n.trim().isNotEmpty) state.addPage(n.trim());
                },
              ),
            ],
          ),
        ],
      );
    },
  ),
);

/// One music service: what the PC sees, a Connect button when that can
/// work, else the steps to take in the app first.
class _MusicService extends StatelessWidget {
  const _MusicService({required this.m, required this.onConnect});
  final Map<String, dynamic> m;
  final VoidCallback onConnect;

  @override
  Widget build(BuildContext context) {
    final state = m['state'] as String? ?? '';
    final name = m['name'] as String? ?? '';
    final guide = (m['guide'] as String? ?? '').split('\n').where((l) => l.trim().isNotEmpty).toList();
    final live = state == 'connected' || state == 'found' || state == 'setup';
    final row = WRow(
      icon: Icons.music_note_rounded,
      iconColor: live
          ? switch (m['id']) {
              'spotify' => W.green,
              'mpd' => W.indigo,
              _ => W.red,
            }
          : W.raised,
      title: state == 'found' ? '$name found' : name,
      sub: m['detail'] as String?,
      value: switch (state) {
        'connected' => 'Connected',
        _ => null,
      },
      trailing: m['can_connect'] == true
          ? FilledButton(
              onPressed: onConnect,
              style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, visualDensity: VisualDensity.compact),
              child: const Text('Connect'),
            )
          : (state == 'connected' ? const Icon(Icons.check_rounded, color: W.green) : null),
    );
    // The PC sends a guide whenever there's something to do first (an app
    // setting, Spotify's client id while "absent"): show it in any state.
    if (guide.isEmpty) return row;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        row,
        Padding(
          padding: const EdgeInsets.fromLTRB(56, 0, 14, 10),
          child: Text(guide.join('\n'), style: W.body(12.5, color: W.ink3).copyWith(height: 1.4)),
        ),
      ],
    );
  }
}

class _Mini extends StatelessWidget {
  const _Mini({required this.icon, this.onTap, this.color});
  final IconData icon;
  final VoidCallback? onTap;
  final Color? color;
  @override
  Widget build(BuildContext context) => IconButton(
    visualDensity: VisualDensity.compact,
    onPressed: onTap,
    icon: Icon(icon, size: 20, color: onTap == null ? W.ink4 : (color ?? W.ink2)),
  );
}

// ---- settings -------------------------------------------------------------------------------------

void showWidgetSettings(BuildContext context, DeckState state, {required void Function(bool) onPortrait}) => showBigCard<void>(
  context,
  builder: (context) => _Settings(state: state, onPortrait: onPortrait),
);

class _Settings extends StatefulWidget {
  const _Settings({required this.state, required this.onPortrait});
  final DeckState state;
  final void Function(bool) onPortrait;
  @override
  State<_Settings> createState() => _SettingsState();
}

class _SettingsState extends State<_Settings> {
  final addr = TextEditingController();
  final pairAddr = TextEditingController();
  final pairCode = TextEditingController();
  String? pairMsg;
  bool pairing = false, showPair = false;
  late final AppLifecycleListener _life;

  @override
  void initState() {
    super.initState();
    _recheck();
    widget.state.startDiscovery();
    _life = AppLifecycleListener(onResume: _recheck);
  }

  /// Back from a system settings page: what's allowed now.
  void _recheck() {
    widget.state.checkReopen();
    widget.state.checkPerms();
    widget.state.phoneSync.refresh();
  }

  @override
  void dispose() {
    widget.state.stopDiscovery();
    _life.dispose();
    addr.dispose();
    pairAddr.dispose();
    pairCode.dispose();
    super.dispose();
  }

  Widget _field(TextEditingController c, String hint, {TextInputType? type, double? width}) => SizedBox(
    width: width,
    child: TextField(
      controller: c,
      keyboardType: type,
      style: W.body(15, color: W.ink),
      decoration: InputDecoration(border: InputBorder.none, hintText: hint, hintStyle: W.body(15, color: W.ink3), isDense: true),
    ),
  );

  /// Settings → Screensaver: how bright, burn-in care.
  List<Widget> _saverOptions(DeckState s) => [
    WChoiceRow<double>(
      icon: Icons.brightness_low_rounded,
      iconColor: W.yellow,
      title: 'Brightness',
      sub: 'How bright the screen is while it shows',
      value: s.saverBrightness,
      options: {
        // A level saved that isn't one of these still shows as picked.
        if (!const [0.03, 0.08, 0.12, 0.25, 0.5].contains(s.saverBrightness)) s.saverBrightness: '${(s.saverBrightness * 100).round()} %',
        0.03: 'Dimmest',
        0.08: 'Dim',
        0.12: 'Low',
        0.25: 'Medium',
        0.5: 'Bright',
      },
      onChanged: (v) => s.setSaver(brightness: v),
    ),
    WRow(
      icon: Icons.open_with_rounded,
      iconColor: W.teal,
      title: 'Pixel shift',
      sub: 'Moves it a few pixels every minute, so nothing burns in',
      trailing: wSwitch(s.saverShift, (v) => s.setSaver(shift: v)),
    ),
  ];

  /// Settings → Screensaver → Night: dimmer, red, the clock only.
  Widget _nightGroup(DeckState s) {
    s.checkLightSensor();
    final sensor = s.hasLightSensor == true;
    final byHours = s.saverNight == 'hours' || (s.saverNight == 'dark' && !sensor);
    String hh(int h) => '${h.toString().padLeft(2, '0')}:00';
    // In order through the night (20:00 … 00:00 … 09:00).
    Map<int, String> hours(List<int> hs, int cur) => {
      for (final h in ({...hs, cur}.toList()..sort((a, b) => (a + 12) % 24 - (b + 12) % 24))) h: hh(h),
    };
    return WGroup(
      title: 'Night',
      footer: 'At night the screensaver is dimmer and red, and shows only the clock.',
      children: [
        WChoiceRow<String>(
          icon: Icons.nights_stay_rounded,
          iconColor: W.red,
          title: 'Night mode',
          sub: switch (s.saverNight) {
            'off' => 'Never',
            'dark' => sensor ? 'When the room is dark (light sensor)' : 'No light sensor on this phone: by the hours',
            _ => 'Between the hours below',
          },
          value: s.saverNight,
          options: {
            'off': 'Off',
            'hours': 'By the hours',
            if (sensor || s.saverNight == 'dark') 'dark': 'Dark room',
          },
          onChanged: (v) => s.setSaver(night: v),
        ),
        if (byHours) ...[
          WChoiceRow<int>(
            icon: Icons.bedtime_rounded,
            iconColor: W.indigo,
            title: 'From',
            value: s.nightFrom,
            options: hours(const [20, 21, 22, 23, 0], s.nightFrom),
            onChanged: (v) => s.setSaver(from: v),
          ),
          WChoiceRow<int>(
            icon: Icons.wb_twilight_rounded,
            iconColor: W.orange,
            title: 'Until',
            value: s.nightTo,
            options: hours(const [5, 6, 7, 8, 9], s.nightTo),
            onChanged: (v) => s.setSaver(to: v),
          ),
        ],
      ],
    );
  }

  /// Settings → Continuity: the phone's notifications on the PC, the PC's
  /// clipboard here.
  Widget _continuity(PhoneSync p) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      WGroup(
        title: 'Notifications on the PC',
        footer: 'Calls, texts and your apps’ notifications show on the PC while it’s linked. Nothing is kept on the PC after the link goes. '
            'Android asks you to allow “Notification access” for Mira; some phones first need “Allow restricted settings” in Mira’s app info.',
        children: [
          WRow(
            key: const ValueKey('sync-notifs'),
            icon: Icons.notifications_active_rounded,
            iconColor: W.red,
            title: 'Send notifications to the PC',
            sub: p.enabled && !p.access ? 'Waiting for Android’s notification access' : 'Not Mira’s own, ongoing or silent ones (calls always)',
            trailing: wSwitch(p.enabled, p.setEnabled),
          ),
          WRow(
            icon: Icons.verified_user_rounded,
            iconColor: W.indigo,
            title: 'Notification access',
            value: p.access ? 'Allowed' : 'Not allowed',
            chevron: true,
            onTap: p.openAccess,
          ),
          WRow(
            icon: Icons.clear_all_rounded,
            iconColor: W.orange,
            title: 'Dismissed on the PC, gone here too',
            sub: 'Off: the phone keeps them',
            trailing: wSwitch(p.dismiss, p.setDismiss),
          ),
          WRow(
            icon: Icons.fiber_new_rounded,
            iconColor: W.green,
            title: 'New apps',
            sub: 'Apps you haven’t switched yet',
            trailing: wSwitch(p.newApps, p.setNewApps),
          ),
        ],
      ),
      if (p.apps.isNotEmpty)
        WGroup(
          title: 'Apps',
          footer: 'Apps appear here once they’ve shown a notification.',
          children: [
            for (final a in p.apps)
              WRow(key: ValueKey('sync-app-${a.package}'), title: a.name, sub: a.package, trailing: wSwitch(a.on, (v) => p.setApp(a.package, v))),
          ],
        ),
      WGroup(
        title: 'Clipboard',
        footer: 'Text you copy on the PC lands on this phone’s clipboard when “Clipboard to phone” is on in Mira’s admin panel (Files). Password managers’ copies are never sent.',
        children: [
          WRow(
            icon: Icons.content_paste_rounded,
            iconColor: W.teal,
            title: 'Take the PC’s clipboard',
            trailing: wSwitch(p.clipboard, p.setClipboard),
          ),
        ],
      ),
    ],
  );

  static const _cats = [
    ('look', 'Look', Icons.palette_rounded, W.purple),
    ('screen', 'Screen & power', Icons.bolt_rounded, W.green),
    ('saver', 'Screensaver', Icons.bedtime_rounded, W.orange),
    ('widgets', 'Widgets', Icons.widgets_rounded, W.blue),
    ('connection', 'Connection', Icons.wifi_rounded, W.teal),
    ('notifs', 'PC notifications', Icons.notifications_rounded, W.red),
    ('continuity', 'Continuity', Icons.devices_rounded, W.purple),
    ('permissions', 'Permissions', Icons.verified_user_rounded, W.indigo),
    ('about', 'About', Icons.info_outline_rounded, W.ink3),
  ];
  String cat = 'look';

  List<Widget> _groups(BuildContext context, DeckState s) {
    final u = s.appUpdate;
    return switch (cat) {
      'look' => [
          WGroup(
            title: 'Look',
            children: [
              WChoiceRow(
                icon: Icons.blur_on_rounded,
                iconColor: W.indigo,
                title: 'Motion',
                sub: 'Gentle living: glows drift and breathe slowly',
                value: s.motion,
                options: const {'static': 'Still', 'living': 'Gentle living'},
                onChanged: (v) => s.setLook(motion: v),
              ),
              WChoiceRow(
                icon: Icons.gradient_rounded,
                iconColor: W.orange,
                title: 'Gradients',
                sub: 'Off: flat widgets, no glows or blur (lightest on the phone)',
                value: s.gradient,
                options: const {'off': 'Off', 'subtle': 'Subtle', 'vivid': 'Vivid', 'full': 'Full'},
                onChanged: (v) => s.setLook(gradient: v),
              ),
              WChoiceRow(
                icon: Icons.auto_awesome_mosaic_rounded,
                iconColor: W.red,
                title: 'Colour mode',
                sub: 'Dynamic: weather and music get richer colour',
                value: s.gradientMode,
                options: const {'uniform': 'Uniform', 'dynamic': 'Dynamic'},
                onChanged: (v) => s.setLook(gradientMode: v),
              ),
              WChoiceRow<bool>(
                icon: Icons.cloudy_snowing,
                iconColor: W.teal,
                title: 'Widget effects',
                sub: 'Animated sky, spinning vinyl, visualizer',
                value: s.effects,
                options: const {true: 'On', false: 'Off'},
                onChanged: (v) => s.setLook(effects: v),
              ),
              WChoiceRow(icon: Icons.wallpaper_rounded, iconColor: W.teal, title: 'Canvas', sub: 'Behind the widgets', value: s.canvas, options: const {'black': 'Black', 'wallpaper': 'Dynamic'}, onChanged: (v) => s.setLook(canvas: v)),
              WChoiceRow(
                icon: Icons.lens_blur_rounded,
                iconColor: W.blue,
                title: 'Glass',
                sub: 'Real blur uses more battery',
                value: s.glass,
                options: const {'never': 'Never', 'imagery': 'Over art', 'all': 'Everywhere'},
                onChanged: (v) => s.setLook(glass: v),
              ),
            ],
          ),
      ],
      'screen' => [
          WGroup(
            title: 'Display',
            children: [
              WChoiceRow<int>(
                icon: Icons.speed_rounded,
                iconColor: W.blue,
                title: 'Frame rate',
                sub: 'While you use it; idle drops to 60 Hz and effects sleep after 15 s',
                value: s.frameRate,
                options: const {60: '60', 90: '90', 120: '120'},
                onChanged: s.setFrameRate,
              ),
              WRow(icon: Icons.bolt_rounded, iconColor: W.green, title: 'Right now', trailing: PowerLine(state: s)),
              WRow(
                icon: Icons.fullscreen_rounded,
                iconColor: W.teal,
                title: 'Use the area by the camera',
                sub: 'Widgets run edge to edge, past the camera cutout',
                trailing: wSwitch(s.edgeToEdge, s.setEdgeToEdge),
              ),
              WRow(
                icon: Icons.screen_rotation_rounded,
                iconColor: W.raised,
                title: 'Allow portrait',
                sub: 'Mira is designed for landscape',
                trailing: wSwitch(s.allowPortrait, (v) {
                  s.setAllowPortrait(v);
                  widget.onPortrait(v);
                }),
              ),
              WRow(
                icon: Icons.power_rounded,
                iconColor: W.green,
                title: 'Stay connected with the screen off',
                sub: 'Shows a quiet notification',
                trailing: wSwitch(s.stayConnected, s.setStayConnected),
              ),
              WRow(
                key: const ValueKey('sleep-with-pc'),
                icon: Icons.bedtime_off_rounded,
                iconColor: W.indigo,
                title: 'Sleep with the PC',
                sub: s.stayConnected
                    ? 'Screen off while the PC is locked, asleep or idle; on again when you’re back'
                    : 'Needs “Stay connected with the screen off”',
                trailing: wSwitch(s.sleepWithPc, s.setSleepWithPc),
              ),
              if (s.sleepWithPc)
                WChoiceRow<int>(
                  key: const ValueKey('screen-off-after'),
                  icon: Icons.timer_rounded,
                  iconColor: W.orange,
                  title: 'Turn the screen off after',
                  sub: 'Black at once; off after this long with no touches. Your own timeout comes back when Mira lights',
                  value: s.screenOffAfter,
                  options: screenOffChoices,
                  onChanged: s.setScreenOffAfter,
                ),
              if (needsWriteSettings(sleepWithPc: s.sleepWithPc, chosenMs: s.screenOffAfter, canWrite: s.canWriteSettings))
                WRow(
                  key: const ValueKey('screen-off-allow'),
                  icon: Icons.settings_suggest_rounded,
                  iconColor: W.red,
                  title: 'Let Mira turn the screen off on time',
                  sub: 'Until then Android’s own screen timeout turns it off. Allow “Modify system settings”',
                  chevron: true,
                  onTap: () => s.askPerm('writeSettings'),
                ),
              // Android blocks an app from coming back to the front while
              // the screen is off unless it may "display over other apps":
              // without it an update in the dark leaves the link down and
              // the phone can't wake itself when the PC is back.
              if (s.sleepWithPc && !s.canReopen)
                WRow(
                  key: const ValueKey('sleep-reopen'),
                  icon: Icons.open_in_new_rounded,
                  iconColor: W.red,
                  title: 'Let Mira come back by itself',
                  sub: 'Needed to wake with the PC after an update or when Android closed it. Allow “Display over other apps”',
                  chevron: true,
                  onTap: s.allowReopen,
                ),
            ],
          ),
          WGroup(
            title: 'Feedback',
            footer: 'Every tap, swipe and slide. Sliders tick every 5 %.',
            children: [
              _FeedbackSlider(icon: Icons.vibration_rounded, color: W.purple, title: 'Haptics', value: Fb.haptic, onChanged: (v) => s.setFeedback(haptic: v)),
              _FeedbackSlider(icon: Icons.volume_up_rounded, color: W.blue, title: 'Sound', value: Fb.sound, onChanged: (v) => s.setFeedback(sound: v)),
            ],
          ),
      ],
      'saver' => [
          WGroup(
            title: 'Screensaver',
            footer: 'While it shows, the screen dims and redraws about once a second.',
            children: [
              WChoiceRow(
                icon: Icons.bedtime_rounded,
                iconColor: W.orange,
                title: 'Screensaver',
                sub: 'Meeting, Discord, music or clock; swipe across',
                value: s.dimAfter,
                options: const {0: 'Never', 15: '15 s', 30: '30 s', 60: '1 min', 120: '2 min'},
                onChanged: s.setDimAfter,
              ),
              ..._saverOptions(s),
            ],
          ),
          _nightGroup(s),
      ],
      'widgets' => [
          WGroup(
            title: 'Smart Stack',
            footer: 'Swipe up and down in a Smart Stack. Auto-rotate turns it to what matters: an AI question, a meeting, failing checks, music playing.',
            children: [
              WRow(
                icon: Icons.layers_rounded,
                iconColor: W.indigo,
                title: 'Auto-rotate',
                trailing: wSwitch(s.stackAutoRotate, s.setStackAutoRotate),
              ),
            ],
          ),
          if (s.templates.isNotEmpty)
            WGroup(
              title: 'Home screen templates',
              footer: 'Replaces the widgets on your home screen. The old one is kept, so you can undo.',
              children: [
                for (final t in s.templates)
                  WRow(
                    icon: '${t['tap']}' == 'undo' ? Icons.undo_rounded : Icons.dashboard_customize_rounded,
                    iconColor: '${t['tap']}' == 'undo' ? W.orange : W.blue,
                    title: '${t['title']}',
                    sub: '${t['sub']}',
                    chevron: true,
                    onTap: () => _confirmTemplate(context, s, t),
                  ),
              ],
            ),
          WGroup(
            title: 'AI agent questions',
            footer: 'When Claude Code asks for permission, asks a question or has a plan ready (connect it in the PC’s admin panel, Integrations). With no AI widget on any screen, questions always pop up.',
            children: [
              WChoiceRow<String>(
                icon: Icons.auto_awesome_rounded,
                iconColor: W.orange,
                title: 'Show them',
                value: s.askMode,
                options: const {'popup': 'Pop-up card', 'widget': 'In the AI widget'},
                onChanged: s.setAskMode,
              ),
              if (s.askMode == 'popup')
                WRow(icon: Icons.volume_up_rounded, iconColor: W.red, title: 'Soft sound', trailing: wSwitch(s.askSound, s.setAskSound)),
              // Stored on the PC (since 1.14): hidden until it says.
              if (s.askRoute case final route?) ...[
                WChoiceRow<String>(
                  key: const ValueKey('ask-route'),
                  icon: Icons.alt_route_rounded,
                  iconColor: W.blue,
                  title: 'AI questions go to',
                  sub: askRouteLine(route),
                  value: route,
                  options: askRouteNames,
                  onChanged: (v) => s.setAskRoute(v),
                ),
                for (final (profile, own) in s.askRouteProfiles)
                  WChoiceRow<String>(
                    key: ValueKey('ask-route-$profile'),
                    icon: Icons.person_rounded,
                    iconColor: W.indigo,
                    title: 'Profile $profile',
                    sub: own.isEmpty ? 'Default: ${askRouteNames[route] ?? route}' : askRouteLine(own),
                    value: own,
                    options: {'': 'Default', ...askRouteNames},
                    onChanged: (v) => s.setAskRoute(v, profile: profile),
                  ),
              ],
            ],
          ),
          WGroup(
            title: 'World clocks',
            footer: 'Shown on the clock’s world face.',
            children: [
              for (final id in s.worldCities)
                WRow(icon: Icons.public_rounded, iconColor: W.teal, title: cityOf(id), trailing: _Mini(icon: Icons.close_rounded, onTap: () => s.setWorldCities([...s.worldCities]..remove(id)))),
              WRow(icon: Icons.add_rounded, iconColor: W.blue, title: 'Add a city', chevron: true, onTap: () => pickWorldCity(context, s)),
            ],
          ),
          // Hidden until the PC lists them (not connected, or older than 1.11).
          if (s.musicServices.isNotEmpty)
            WGroup(
              title: 'Music services',
              footer: 'For the queue and lyrics.',
              children: [for (final m in s.musicServices) _MusicService(m: m, onConnect: () => s.musicConnect(m['id'] as String))],
            ),
      ],
      'connection' => [
          if (u != null)
            WGroup(
              title: 'Update',
              footer: s.canReopen ? null : 'Tip: allow Mira to reopen itself after updating (tap the row below).',
              children: [
                WRow(
                  icon: Icons.system_update_rounded,
                  iconColor: W.green,
                  title: 'Mira ${u['version']} is ready',
                  sub: s.updateError ??
                      (s.updateProgress != null
                          ? 'Getting it from your PC… ${(s.updateProgress! * 100).round()}%'
                          : 'From your PC · ${((u['size'] as num) / 1e6).toStringAsFixed(1)} MB'),
                  trailing: FilledButton(
                    onPressed: s.updateProgress == null ? s.installUpdate : null,
                    style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, visualDensity: VisualDensity.compact),
                    child: const Text('Update'),
                  ),
                ),
                if (!s.canReopen) WRow(icon: Icons.open_in_new_rounded, iconColor: W.blue, title: 'Reopen Mira by itself after updating', chevron: true, onTap: s.allowReopen),
              ],
            ),
          WGroup(
            title: 'Connection',
            footer: s.pcs.length > 1 ? 'Tap a PC to switch. Plugging in USB switches to that PC.' : null,
            children: [
              WRow(icon: Icons.usb_rounded, iconColor: s.usbUp ? W.green : W.raised, title: 'USB', value: s.usbUp ? (s.path == LinkPath.usb ? 'Active' : 'Connected') : 'Not connected'),
              if (s.tetherOn || s.tetherUp)
                WRow(
                  icon: Icons.cable_rounded,
                  iconColor: s.tetherUp ? W.green : W.raised,
                  title: 'USB tethering',
                  value: s.tetherUp ? (s.path == LinkPath.tether ? 'Active' : 'Standby') : 'Looking for your PC',
                ),
              WRow(
                icon: s.lanVia == 'ethernet' ? Icons.settings_ethernet_rounded : Icons.wifi_rounded,
                iconColor: s.wifiUp ? W.blue : W.raised,
                title: s.lanVia == 'ethernet' ? 'Ethernet' : 'Wi‑Fi',
                value: s.wifiUp ? (s.path == LinkPath.wifi || s.path == LinkPath.ethernet ? 'Active' : 'Standby') : 'Not connected',
              ),
              WRow(icon: Icons.lock_rounded, iconColor: s.pcKey == null ? W.orange : W.green, title: 'Security', value: s.pcKey == null ? 'Not paired' : 'Encrypted'),
              WRow(
                icon: Icons.vpn_lock_rounded,
                iconColor: s.tailscale ? W.indigo : W.raised,
                title: 'Remote over Tailscale',
                sub: s.tailscale
                    ? (s.lanUrls.any(DeckState.isTailnetUrl) ? 'Reaches your PC on your tailnet, never the internet' : 'Plug in USB once so the PC can tell its Tailscale address')
                    : 'Off: only USB and your Wi‑Fi',
                trailing: wSwitch(s.tailscale, s.setTailscale),
              ),
              if (s.pcs.length > 1)
                WRow(
                  icon: Icons.devices_other_rounded,
                  iconColor: W.purple,
                  title: 'Follow my other PCs too',
                  sub: 'AI questions and notifications from all of them, over your Wi‑Fi. Tap a PC below to switch to it.',
                  trailing: wSwitch(s.watchOthers, s.setWatchOthers),
                ),
              for (final pc in s.pcs)
                WRow(
                  icon: Icons.computer_rounded,
                  iconColor: pc.key == s.activePc ? W.blue : W.raised,
                  title: pc.name,
                  sub: '${s.asksOn(pc.key) > 0 ? '${s.asksOn(pc.key)} waiting for you · ' : s.othersUp.contains(pc.key) ? 'Followed · ' : ''}${pc.urls.isEmpty ? 'USB only' : pc.urls.first.replaceAll('ws://', '').replaceAll(':7701/link', '')} · key ${spacedFingerprint(pc.fingerprint)}',
                  trailing: _Mini(
                    icon: Icons.close_rounded,
                    onTap: () async {
                      final ok = await showDialog<bool>(
                        context: context,
                        builder: (c) => AlertDialog(
                          title: Text('Forget ${pc.name}?'),
                          content: const Text('This phone disconnects and stops trusting this PC, and the PC removes this phone too. To use it again, pair again with a code.'),
                          actions: [
                            TextButton(onPressed: () => Navigator.pop(c, false), child: const Text('Keep')),
                            TextButton(onPressed: () => Navigator.pop(c, true), child: const Text('Forget this PC')),
                          ],
                        ),
                      );
                      if (ok == true) await s.forgetPc(pc.key);
                    },
                  ),
                  onTap: pc.key == s.activePc ? null : () => s.switchPc(pc.key),
                ),
            ],
          ),
          WGroup(
            title: 'PCs on this network',
            footer: 'Tap a PC to pair: this phone shows a code, you type it on the PC. Paired PCs connect by themselves.',
            children: [FoundPcList(state: s, onPairing: () => Navigator.of(context).maybePop())],
          ),
          WGroup(
            title: 'Add a PC',
            footer: 'Pair by address, or plug in USB and tap Pair over USB: either way the phone shows a code to type on the PC. USB and Wi‑Fi are encrypted; only paired phones get in.',
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 6, 8, 6),
                child: Row(
                  children: [
                    Expanded(child: _field(addr, 'PC address, e.g. 192.168.1.20')),
                    TextButton(
                      onPressed: () {
                        if (addr.text.trim().isNotEmpty) s.addPcAddress(addr.text.trim());
                        addr.clear();
                      },
                      child: const Text('Add'),
                    ),
                    TextButton(
                      onPressed: () {
                        final a = addr.text.trim();
                        if (a.isEmpty) return;
                        addr.clear();
                        s.pairWith(a);
                        Navigator.of(context).maybePop();
                      },
                      child: const Text('Pair'),
                    ),
                  ],
                ),
              ),
              WRow(
                icon: Icons.usb_rounded,
                iconColor: W.blue,
                title: 'Pair over USB',
                sub: 'Plug in the cable: this phone shows a code to type on the PC',
                onTap: () async {
                  if (await askPairOverUsb(context, s) && context.mounted) Navigator.of(context).maybePop();
                },
              ),
              WRow(icon: Icons.pin_rounded, iconColor: W.purple, title: 'Pair with a code from an older PC', sub: 'Mira before 1.13 shows the code on the PC', chevron: !showPair, onTap: () => setState(() => showPair = !showPair)),
              if (showPair)
                Padding(
                  padding: const EdgeInsets.fromLTRB(14, 4, 8, 8),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Expanded(child: _field(pairAddr, 'PC address')),
                          _field(pairCode, 'Code', type: TextInputType.number, width: 90),
                          TextButton(
                            onPressed: pairing
                                ? null
                                : () async {
                                    setState(() {
                                      pairing = true;
                                      pairMsg = null;
                                    });
                                    final e = await s.pairWithCode(pairAddr.text.trim(), pairCode.text.trim());
                                    if (mounted) {
                                      setState(() {
                                        pairing = false;
                                        pairMsg = e ?? 'Paired. Connected over encrypted Wi‑Fi.';
                                      });
                                    }
                                  },
                            child: Text(pairing ? '…' : 'Pair'),
                          ),
                        ],
                      ),
                      if (pairMsg != null) Text(pairMsg!, style: W.body(12.5, color: W.ink3)),
                    ],
                  ),
                ),
              if (s.lanUrls.isNotEmpty) WRow(icon: Icons.delete_sweep_rounded, iconColor: W.red, title: 'Forget saved addresses', sub: s.lanUrls.join('\n'), onTap: s.forgetPcAddresses),
            ],
          ),
      ],
      'notifs' => [
          WGroup(
            title: 'From the PC',
            footer: 'For every PC this phone is paired with. Mira’s own messages still show.',
            children: [
              WChoiceRow<String>(
                icon: Icons.notifications_rounded,
                iconColor: W.red,
                title: 'Notifications',
                sub: switch (s.pcNotifs) {
                  'off' => 'None come to this phone',
                  'list' => 'Quietly, in the Notifications widget',
                  _ => 'Drop in at the top, and in the Notifications widget',
                },
                value: s.pcNotifs,
                options: const {'popup': 'Pop up', 'list': 'Widget only', 'off': 'Off'},
                onChanged: (v) => s.setPcNotifs(show: v),
              ),
              if (s.pcNotifs != 'off')
                WRow(
                  key: const ValueKey('notif-songs'),
                  icon: Icons.music_note_rounded,
                  iconColor: W.purple,
                  title: 'Song changes',
                  sub: 'Music apps saying what plays now',
                  trailing: wSwitch(s.pcNotifSongs, (v) => s.setPcNotifs(songs: v)),
                ),
            ],
          ),
          if (s.pcNotifs != 'off' && s.pcNotifApps.isNotEmpty)
            WGroup(
              title: 'Apps',
              footer: 'Apps appear here once they’ve sent one.',
              children: [
                for (final a in s.pcNotifApps) WRow(key: ValueKey('notif-app-$a'), title: a, trailing: wSwitch(!s.pcNotifMuted.contains(a), (v) => s.setPcNotifApp(a, v))),
              ],
            ),
      ],
      'continuity' => [ListenableBuilder(listenable: s.phoneSync, builder: (context, _) => _continuity(s.phoneSync))],
      'permissions' => [
          WGroup(
            title: 'Android permissions',
            footer: 'The camera and the microphone are asked for when you first use them.',
            children: [
              for (final p in setupPerms)
                WRow(
                  key: ValueKey('perm-row-${p.id}'),
                  icon: p.icon,
                  iconColor: p.color,
                  title: p.title,
                  sub: p.why,
                  value: s.perms.value[p.id] == true ? 'Allowed' : null,
                  trailing: s.perms.value[p.id] == true
                      ? null
                      : FilledButton(
                          onPressed: () => s.askPerm(p.id),
                          style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, visualDensity: VisualDensity.compact),
                          child: const Text('Allow'),
                        ),
                ),
            ],
          ),
          WGroup(
            footer: oemBackgroundNote,
            children: [
              WRow(icon: Icons.app_settings_alt_rounded, iconColor: W.green, title: 'Mira’s app settings', sub: 'Background activity, battery', chevron: true, onTap: s.openAppDetails),
              WRow(
                key: const ValueKey('setup-again'),
                icon: Icons.checklist_rounded,
                iconColor: W.blue,
                title: 'Show the setup again',
                chevron: true,
                onTap: () {
                  Navigator.of(context).pop();
                  s.setupShowing.value = true;
                },
              ),
            ],
          ),
      ],
      _ => [
          WGroup(
            title: 'About',
            footer: 'Frame meter: frames per second, time per frame and slow frames, at the top right.',
            children: [
              WRow(icon: Icons.info_outline_rounded, iconColor: W.raised, title: 'Mira', value: s.appVersion),
              WRow(
                icon: Icons.speed_rounded,
                iconColor: W.raised,
                title: 'Frame meter',
                trailing: ValueListenableBuilder<bool>(valueListenable: fpsMeter, builder: (context, on, _) => wSwitch(on, s.setFpsMeter)),
              ),
              WRow(
                icon: Icons.border_outer_rounded,
                iconColor: W.raised,
                title: 'Layout borders',
                sub: 'Outlines every box, coloured by kind',
                trailing: ValueListenableBuilder<bool>(valueListenable: layoutBorders, builder: (context, on, _) => wSwitch(on, s.setLayoutBorders)),
              ),
            ],
          ),
      ],
    };
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final s = widget.state;
      final title = _cats.firstWhere((c) => c.$1 == cat).$2;
      return Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Categories.
          SizedBox(
            width: 250,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(14, 18, 10, 14),
              child: ListView(
                padding: EdgeInsets.zero,
                children: [
                  Padding(
                    padding: const EdgeInsets.fromLTRB(10, 0, 0, 14),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text('Settings', style: W.title(24, weight: FontWeight.w700)),
                        Text('Mira ${s.appVersion}${s.appUpdate != null ? ' · update ready' : ''}', style: W.body(13, color: s.appUpdate != null ? W.green : W.ink3)),
                      ],
                    ),
                  ),
                  for (final c in _cats)
                    GestureDetector(
                      onTap: () {
                        Fb.tick();
                        setState(() => cat = c.$1);
                      },
                      child: AnimatedContainer(
                        duration: W.quick,
                        margin: const EdgeInsets.only(bottom: 4),
                        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 9),
                        decoration: ShapeDecoration(
                          color: c.$1 == cat ? W.raised : Colors.transparent,
                          shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14)),
                        ),
                        child: Row(
                          children: [
                            Container(
                              width: 30,
                              height: 30,
                              decoration: ShapeDecoration(color: c.$4, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(9))),
                              child: Icon(c.$3, size: 18, color: Colors.white),
                            ),
                            const SizedBox(width: 12),
                            Expanded(child: Text(c.$2, style: W.body(15, color: W.ink, weight: c.$1 == cat ? FontWeight.w600 : FontWeight.w500))),
                          ],
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
          Container(width: 1, color: W.hairline),
          // Options.
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(22, 18, 14, 4),
                  child: Row(
                    children: [
                      Expanded(child: Text(title, style: W.title(20, weight: FontWeight.w700))),
                      _RoundButton(icon: Icons.close_rounded, onTap: () => Navigator.of(context).pop()),
                    ],
                  ),
                ),
                Expanded(
                  child: ListView(
                    key: ValueKey(cat),
                    padding: const EdgeInsets.fromLTRB(16, 6, 16, 24),
                    children: _groups(context, s),
                  ),
                ),
              ],
            ),
          ),
        ],
      );
    },
  );
}


/// A 0..1 strength slider (off → max) that plays the feedback as you drag.
class _FeedbackSlider extends StatelessWidget {
  const _FeedbackSlider({required this.icon, required this.color, required this.title, required this.value, required this.onChanged});
  final IconData icon;
  final Color color;
  final String title;
  final double value;
  final ValueChanged<double> onChanged;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      WRow(icon: icon, iconColor: color, title: title, value: value <= 0 ? 'Off' : (value >= 1 ? 'Max' : '${(value * 100).round()} %')),
      Padding(
        padding: const EdgeInsets.fromLTRB(48, 0, 6, 8),
        child: SliderTheme(
          data: SliderTheme.of(context).copyWith(activeTrackColor: Colors.white, thumbColor: Colors.white, inactiveTrackColor: W.control, overlayShape: SliderComponentShape.noOverlay),
          child: Slider(
            value: value,
            divisions: 20,
            onChanged: (v) {
              onChanged(v);
              Fb.preview(v); // feel it at the new strength as you drag
            },
            onChangeEnd: (_) => Fb.slideEnd(),
          ),
        ),
      ),
    ],
  );
}
