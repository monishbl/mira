// Audio widgets fed by the PC: the soundboard, emergency mute, the sleep
// timer, ducking, and app audio routing. All are list feeds (`Feed` tiles
// with feed "soundboard", "sound:panic", "sound:sleep", "sound:duck",
// "audio:routes"), so they need no wire changes: taps go back as feed taps.
//
// Soundboard pads carry their details as `key=value;…` in an item's
// `trailing` (see sound.rs `soundboard_feed`): color, icon, ms (length),
// loop=1, last=1, mic=1.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'morph.dart' show showSheet;
import 'tiles.dart' show Module, iconFor;
import 'wsheets.dart' show showBigCard, showCard, WSheet;
import 'wtiles.dart' as wt show Ticker;
import 'zoom_morph.dart' show laidFor;

/// `a=1;b=x` → {a: 1, b: x}.
Map<String, String> feedMeta(String? s) => {
  for (final kv in (s ?? '').split(';'))
    if (kv.contains('=')) kv.substring(0, kv.indexOf('=')): kv.substring(kv.indexOf('=') + 1),
};

/// A clip's pad colour (the admin panel's swatches).
Color? padColor(String? name) => switch (name) {
  'red' => W.red,
  'orange' => W.orange,
  'yellow' => W.yellow,
  'green' => W.green,
  'teal' => W.teal,
  'blue' => W.blue,
  'indigo' => W.indigo,
  'purple' => W.purple,
  'pink' => const Color(0xFFFF375F),
  'gray' => const Color(0xFF8E8E93),
  _ => null,
};

/// One soundboard pad, from its feed item.
class Pad {
  Pad(this.item)
    : meta = feedMeta(item['trailing'] as String?),
      id = ((item['tap'] as String?) ?? '').replaceFirst('play:', '');
  final Map item;
  final Map<String, String> meta;
  final String id;

  String get name => item['title'] as String? ?? '';
  String get hotkey => item['sub'] as String? ?? '';
  bool get playing => item['accent'] == 'green';
  bool get looping => meta['loop'] == '1';
  bool get last => meta['last'] == '1';
  bool get mic => meta['mic'] == '1';
  Color? get color => padColor(meta['color']);
  String get icon => meta['icon'] ?? '';
  int? get ms => int.tryParse(meta['ms'] ?? '');
}

/// When each clip started playing, as this phone saw it (the progress
/// rings; the PC's clock may be off by more than a short clip lasts).
abstract final class PadClock {
  static final since = <String, DateTime>{};
  static DateTime Function() now = DateTime.now;

  /// Notes starts and ends from the pads' playing state.
  static void sync(List<Pad> pads) {
    final on = {for (final p in pads) if (p.playing) p.id};
    since.removeWhere((id, _) => !on.contains(id));
    for (final id in on) {
      since.putIfAbsent(id, now);
    }
  }

  /// 0..1 through the clip (wrapping when it loops), null if unknown.
  static double? progress(Pad p) {
    final t = since[p.id], ms = p.ms;
    if (!p.playing || t == null || ms == null || ms <= 0) return null;
    final el = now().difference(t).inMilliseconds;
    return p.looping ? (el % ms) / ms : (el / ms).clamp(0.0, 1.0);
  }
}

List<Pad> _pads(DeckState s) {
  final items = ((s.feeds['soundboard']?['items'] as List?) ?? const []).cast<Map>();
  final pads = [for (final i in items) Pad(i)];
  PadClock.sync(pads);
  return pads;
}

void _tapSound(DeckState s, String tap) => s.feedTap('soundboard', tap);

/// Tap: play (or stop, while it plays). Hold: loop it (or stop it).
void _padTap(DeckState s, Pad p) {
  Fb.click();
  _tapSound(s, 'play:${p.id}');
}

void _padHold(DeckState s, Pad p) {
  Fb.bump();
  _tapSound(s, p.playing ? 'play:${p.id}' : 'loop:${p.id}');
}

// ---- the soundboard widget ---------------------------------------------------

/// The soundboard at any size: one "again" pad at 1×1, a pad grid with a
/// header (Mic badge, stop) above that, and a "more" pad opening the
/// full list (with search) when the clips don't fit.
class SoundboardTile extends StatelessWidget {
  const SoundboardTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    final f = state.feeds['soundboard'];
    final pads = _pads(state);
    final lk = laidFor(context, c);
    final tiny = lk.width < 150 && lk.height < 150;
    if (tiny) return _OnePad(state: state, pads: pads, waiting: f == null);
    final narrow = lk.width < 300;
    final playing = pads.any((p) => p.playing);
    final mic = pads.any((p) => p.mic);
    return Module(
      circle: false,
      padding: narrow ? 10 : 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: pads.isEmpty ? null : () => showSoundboard(context, state),
            child: Row(children: [
              Expanded(
                child: WHeader(
                  icon: Icons.graphic_eq_rounded,
                  iconColor: playing ? W.green : W.ink2,
                  // Small: the icon says it; the room goes to the pads.
                  title: narrow ? '' : (tile.label.isNotEmpty ? tile.label : 'Soundboard'),
                  trailing: narrow ? null : (f?['status'] == 'Muted' ? 'Muted' : null),
                ),
              ),
              if (mic) const MicBadge(),
              _StopButton(active: playing, onTap: () => _tapSound(state, 'stop')),
            ]),
          ),
          SizedBox(height: narrow ? 6 : 8),
          Expanded(
            child: f == null
                ? const _Empty(icon: Icons.graphic_eq_rounded, title: 'Waiting for the PC…')
                : pads.isEmpty
                ? _Empty(icon: Icons.library_music_rounded, title: 'No clips yet', sub: narrow ? 'Add on the PC' : 'Add sounds under Audio in Mira on the PC')
                : _PadGrid(state: state, pads: pads, onMore: () => showSoundboard(context, state)),
          ),
        ],
      ),
    );
  });
}

/// "Mic": clips also go into Mira Mic (the call hears them).
class MicBadge extends StatelessWidget {
  const MicBadge({super.key, this.big = false});
  final bool big;
  @override
  Widget build(BuildContext context) => Semantics(
    label: 'Clips also play into Mira Mic',
    child: Container(
      margin: const EdgeInsets.only(left: 6),
      padding: EdgeInsets.symmetric(horizontal: big ? 8 : 6, vertical: big ? 3 : 2),
      decoration: BoxDecoration(color: W.orange.withValues(alpha: 0.18), borderRadius: BorderRadius.circular(99)),
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        Icon(Icons.mic_rounded, size: big ? 14 : 11, color: W.orange),
        const SizedBox(width: 3),
        Text('Mic', style: W.title(big ? 12 : 10, color: W.orange)),
      ]),
    ),
  );
}

class _StopButton extends StatelessWidget {
  const _StopButton({required this.active, required this.onTap});
  final bool active;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    label: 'Stop all sounds',
    button: true,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () {
        Fb.click();
        onTap();
      },
      child: Padding(
        padding: const EdgeInsets.only(left: 8),
        child: AnimatedSwitcher(
          duration: W.quick,
          child: Icon(Icons.stop_circle_rounded, key: ValueKey(active), size: 22, color: active ? W.red : W.ink4),
        ),
      ),
    ),
  );
}

class _Empty extends StatelessWidget {
  const _Empty({required this.icon, required this.title, this.sub});
  final IconData icon;
  final String title;
  final String? sub;
  @override
  Widget build(BuildContext context) => Center(
    child: FittedBox(
      fit: BoxFit.scaleDown,
      child: Column(mainAxisSize: MainAxisSize.min, children: [
        Icon(icon, color: W.ink4, size: 28),
        const SizedBox(height: 6),
        Text(title, textAlign: TextAlign.center, style: W.title(14, color: W.ink2)),
        if (sub != null) ...[
          const SizedBox(height: 2),
          Text(sub!, textAlign: TextAlign.center, style: W.body(12, color: W.ink3)),
        ],
      ]),
    ),
  );
}

/// As many pads as fit (at least ~84×64 each); when they don't all fit, the
/// last cell becomes "+N", which opens the full list.
class _PadGrid extends StatelessWidget {
  const _PadGrid({required this.state, required this.pads, required this.onMore});
  final DeckState state;
  final List<Pad> pads;
  final VoidCallback onMore;

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    const gap = 6.0;
    final (cols, rows) = padGrid(pads.length, c.biggest, gap: gap);
    final fit = cols * rows;
    final over = pads.length > fit;
    final shown = over ? pads.sublist(0, fit - 1) : pads;
    final w = (c.maxWidth - gap * (cols - 1)) / cols;
    final h = (c.maxHeight - gap * (rows - 1)) / rows;
    return Wrap(
      spacing: gap,
      runSpacing: gap,
      children: [
        for (final p in shown)
          SizedBox(width: w, height: h, child: PadButton(pad: p, onTap: () => _padTap(state, p), onHold: () => _padHold(state, p))),
        if (over) SizedBox(width: w, height: h, child: _MorePad(count: pads.length - shown.length, onTap: onMore)),
      ],
    );
  });
}

/// Columns × rows for [n] pads in [area]: as many as fit at ≥ 84×64 each;
/// with fewer clips, the arrangement that gives the biggest, squarest pads.
(int, int) padGrid(int n, Size area, {double gap = 6}) {
  final maxCols = ((area.width + gap) / (84 + gap)).floor().clamp(1, 6);
  final maxRows = ((area.height + gap) / (64 + gap)).floor().clamp(1, 6);
  if (n >= maxCols * maxRows) return (maxCols, maxRows);
  var best = (maxCols, maxRows);
  var bestScore = -1.0;
  for (var cols = 1; cols <= maxCols; cols++) {
    final rows = (n / cols).ceil();
    if (rows > maxRows) continue;
    final w = (area.width - gap * (cols - 1)) / cols;
    final h = (area.height - gap * (rows - 1)) / rows;
    // Pads read best a little wider than tall; empty cells cost a bit.
    final score = math.min(w, h * 1.3) - (cols * rows - n) * 6;
    if (score > bestScore) {
      bestScore = score;
      best = (cols, rows);
    }
  }
  return best;
}

class _MorePad extends StatelessWidget {
  const _MorePad({required this.count, required this.onTap});
  final int count;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => _Pressable(
    onTap: () {
      Fb.click();
      onTap();
    },
    child: DecoratedBox(
      decoration: ShapeDecoration(color: W.row, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(16))),
      child: Center(
        child: Column(mainAxisSize: MainAxisSize.min, children: [
          Text('+$count', style: W.display(22, weight: FontWeight.w500)),
          Text('more', style: W.body(11, color: W.ink3)),
        ]),
      ),
    ),
  );
}

/// Shrinks under the finger, springs back.
class _Pressable extends StatefulWidget {
  const _Pressable({required this.child, this.onTap, this.onLongPress});
  final Widget child;
  final VoidCallback? onTap, onLongPress;
  @override
  State<_Pressable> createState() => _PressableState();
}

class _PressableState extends State<_Pressable> {
  bool _down = false;
  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTapDown: (_) => setState(() => _down = true),
    onTapUp: (_) => setState(() => _down = false),
    onTapCancel: () => setState(() => _down = false),
    onTap: widget.onTap,
    onLongPress: widget.onLongPress == null
        ? null
        : () {
            setState(() => _down = false);
            widget.onLongPress!();
          },
    child: AnimatedScale(
      scale: _down ? 0.93 : 1,
      duration: _down ? W.quick : W.medium,
      curve: _down ? Curves.easeOut : W.spring,
      child: widget.child,
    ),
  );
}

/// The pad's glyph: its emoji, one of the app's icons by name, or a play
/// triangle.
Widget padGlyph(Pad p, double size, {Color color = W.ink}) {
  final i = p.icon;
  if (i.isEmpty) return Icon(p.playing ? Icons.stop_rounded : Icons.play_arrow_rounded, size: size, color: color);
  final named = iconFor(i);
  if (named != Icons.circle_outlined) return Icon(named, size: size, color: color);
  return Text(i, style: TextStyle(fontSize: size * 0.86, height: 1.1));
}

/// One clip: its colour, glyph (with a progress ring while it plays), its
/// name, and a loop mark while it loops.
class PadButton extends StatelessWidget {
  const PadButton({super.key, required this.pad, required this.onTap, required this.onHold, this.showHotkey = false});
  final Pad pad;
  final VoidCallback onTap, onHold;
  final bool showHotkey;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: '${pad.name}${pad.playing ? ', playing' : ''}${pad.looping ? ', looping' : ''}',
    hint: 'Hold to ${pad.playing ? 'stop' : 'loop'}',
    child: _Pressable(
      onTap: onTap,
      onLongPress: onHold,
      child: LayoutBuilder(builder: (context, c) {
        final tint = pad.color ?? W.ink;
        final on = pad.playing;
        // Short pads lay out in a row; taller ones stack.
        final row = c.maxHeight < 70 && c.maxWidth > c.maxHeight * 1.6;
        // Stacked: the name (one line on short pads, two on tall ones) and
        // the hotkey take what they need; the glyph gets the rest.
        final fs = c.maxHeight > 90 ? 14.0 : 12.5;
        final lines = c.maxHeight > 96 ? 2 : 1;
        final hk = showHotkey && pad.hotkey.isNotEmpty ? 13.0 : 0.0;
        final gap = c.maxHeight > 80 ? 5.0 : 2.0;
        final room = c.maxHeight - 12 - gap - fs * 1.25 * lines - hk;
        final ring = (row ? c.maxHeight * 0.62 : math.min(room, c.maxWidth * 0.5)).clamp(18.0, 64.0);
        final glyph = SizedBox.square(
          dimension: ring,
          child: Stack(alignment: Alignment.center, children: [
            if (on) Positioned.fill(child: _Ring(pad: pad, color: pad.color ?? W.green)),
            padGlyph(pad, ring * (on ? 0.5 : 0.6), color: on && pad.color == null ? W.green : W.ink),
          ]),
        );
        final title = Text(
          pad.name,
          maxLines: row ? 1 : lines,
          overflow: TextOverflow.ellipsis,
          textAlign: row ? TextAlign.start : TextAlign.center,
          style: W.title(fs),
        );
        return AnimatedContainer(
          duration: W.quick,
          curve: W.ease,
          decoration: ShapeDecoration(
            shape: RoundedSuperellipseBorder(
              borderRadius: BorderRadius.circular(math.min(18, c.maxHeight * 0.3)),
              side: BorderSide(color: on ? (pad.color ?? W.green) : Colors.transparent, width: 1.5),
            ),
            gradient: LinearGradient(
              begin: Alignment.topCenter,
              end: Alignment.bottomCenter,
              colors: pad.color == null
                  ? (on ? [W.green.withValues(alpha: 0.30), W.green.withValues(alpha: 0.18)] : const [Color(0x1CFFFFFF), Color(0x0FFFFFFF)])
                  : [tint.withValues(alpha: on ? 0.55 : 0.34), tint.withValues(alpha: on ? 0.40 : 0.20)],
            ),
          ),
          padding: EdgeInsets.symmetric(horizontal: row ? 8 : 6, vertical: 4),
          child: Stack(children: [
            Positioned.fill(
              child: row
                  ? Row(children: [glyph, const SizedBox(width: 8), Expanded(child: title)])
                  : Column(mainAxisAlignment: MainAxisAlignment.center, children: [
                      glyph,
                      SizedBox(height: gap),
                      Flexible(child: title),
                      if (showHotkey && pad.hotkey.isNotEmpty)
                        Text(pad.hotkey, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(9.5)),
                    ]),
            ),
            if (pad.looping)
              const Positioned(top: 3, right: 1, child: Icon(Icons.repeat_rounded, size: 14, color: W.ink)),
          ]),
        );
      }),
    ),
  );
}

/// The progress ring: animates only while its clip plays (and its length
/// is known; otherwise a slow spin says "playing").
class _Ring extends StatefulWidget {
  const _Ring({required this.pad, required this.color});
  final Pad pad;
  final Color color;
  @override
  State<_Ring> createState() => _RingState();
}

class _RingState extends State<_Ring> with SingleTickerProviderStateMixin {
  late final _ticker = createTicker((_) => setState(() {}));

  @override
  void initState() {
    super.initState();
    _ticker.start();
  }

  @override
  void dispose() {
    _ticker.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final v = PadClock.progress(widget.pad);
    final spin = v == null ? (DateTime.now().millisecondsSinceEpoch % 1200) / 1200 : 0.0;
    return CustomPaint(painter: _RingPainter(v, spin, widget.color));
  }
}

class _RingPainter extends CustomPainter {
  _RingPainter(this.value, this.spin, this.color);
  final double? value;
  final double spin;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final stroke = math.max(2.5, size.shortestSide * 0.08);
    // Always a circle, centred, whatever the box.
    final r = Rect.fromCircle(center: size.center(Offset.zero), radius: (size.shortestSide - stroke) / 2);
    final p = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = stroke
      ..strokeCap = StrokeCap.round;
    canvas.drawArc(r, 0, math.pi * 2, false, p..color = Colors.white.withValues(alpha: 0.16));
    p.color = color;
    if (value == null) {
      canvas.drawArc(r, -math.pi / 2 + spin * math.pi * 2, math.pi * 0.5, false, p);
    } else if (value! > 0.005) {
      canvas.drawArc(r, -math.pi / 2, math.pi * 2 * value!, false, p);
    }
  }

  @override
  bool shouldRepaint(_RingPainter o) => o.value != value || o.spin != spin || o.color != color;
}

/// The 1×1 soundboard: plays the clip played last again (hold: a random
/// one); while anything plays, stops it.
class _OnePad extends StatelessWidget {
  const _OnePad({required this.state, required this.pads, required this.waiting});
  final DeckState state;
  final List<Pad> pads;
  final bool waiting;

  @override
  Widget build(BuildContext context) {
    final playing = pads.where((p) => p.playing).toList();
    final last = pads.where((p) => p.last).firstOrNull ?? pads.firstOrNull;
    final shown = playing.firstOrNull ?? last;
    final mic = pads.any((p) => p.mic);
    final label = waiting
        ? 'Soundboard'
        : pads.isEmpty
        ? 'No clips'
        : playing.isNotEmpty
        ? 'Stop'
        : shown!.name;
    return Semantics(
      button: true,
      label: pads.isEmpty ? 'Soundboard: no clips yet, add them on the PC' : (playing.isNotEmpty ? 'Stop sounds' : 'Play ${shown!.name} again'),
      hint: pads.isEmpty ? null : 'Hold for a random clip',
      child: _Pressable(
        onTap: pads.isEmpty
            ? null
            : () {
                Fb.click();
                _tapSound(state, playing.isNotEmpty ? 'stop' : 'last');
              },
        onLongPress: pads.isEmpty
            ? null
            : () {
                Fb.bump();
                _tapSound(state, 'random');
              },
        child: LayoutBuilder(builder: (context, c) {
          final d = math.min(c.maxWidth, c.maxHeight);
          final color = shown?.color ?? (playing.isNotEmpty ? W.green : null);
          return Center(
            child: SizedBox.square(
              dimension: d,
              child: DecoratedBox(
                decoration: ShapeDecoration(
                  shape: const CircleBorder(),
                  gradient: color == null
                      ? const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)])
                      : LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [color.withValues(alpha: 0.55), color.withValues(alpha: 0.30)]),
                ),
                child: Stack(alignment: Alignment.center, children: [
                  if (playing.isNotEmpty) Positioned.fill(child: Padding(padding: EdgeInsets.all(d * 0.04), child: _Ring(pad: playing.first, color: playing.first.color == null ? W.green : W.ink))),
                  Column(mainAxisSize: MainAxisSize.min, children: [
                    if (pads.isEmpty)
                      Icon(Icons.library_music_rounded, size: d * 0.3, color: W.ink3)
                    else if (playing.isNotEmpty)
                      Icon(Icons.stop_rounded, size: d * 0.34, color: W.ink)
                    else
                      shown!.icon.isEmpty ? Icon(Icons.replay_rounded, size: d * 0.32, color: W.ink) : padGlyph(shown, d * 0.32),
                    SizedBox(height: d * 0.04),
                    SizedBox(
                      width: d * 0.72,
                      child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: W.title(math.max(10, d * 0.12))),
                    ),
                  ]),
                  if (mic) Positioned(top: d * 0.1, right: d * 0.14, child: Icon(Icons.mic_rounded, size: d * 0.14, color: W.orange)),
                ]),
              ),
            ),
          );
        }),
      ),
    );
  }
}

// ---- the full soundboard -----------------------------------------------------------

/// Every clip, big, with a search: from the widget's header or "+N".
void showSoundboard(BuildContext context, DeckState state) =>
    showBigCard<void>(context, builder: (_) => SoundboardFull(state: state));

class SoundboardFull extends StatefulWidget {
  const SoundboardFull({super.key, required this.state});
  final DeckState state;
  @override
  State<SoundboardFull> createState() => _SoundboardFullState();
}

class _SoundboardFullState extends State<SoundboardFull> {
  final _q = TextEditingController();

  @override
  void dispose() {
    _q.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final s = widget.state;
      final pads = _pads(s);
      final q = _q.text.trim().toLowerCase();
      final shown = q.isEmpty ? pads : pads.where((p) => p.name.toLowerCase().contains(q) || p.hotkey.toLowerCase().contains(q)).toList();
      final playing = pads.where((p) => p.playing).length;
      return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(22, 18, 14, 10),
          child: Row(children: [
            Text('Soundboard', style: W.title(24, weight: FontWeight.w700)),
            if (pads.any((p) => p.mic)) const MicBadge(big: true),
            const Spacer(),
            if (playing > 0)
              TextButton.icon(
                onPressed: () {
                  Fb.click();
                  _tapSound(s, 'stop');
                },
                icon: const Icon(Icons.stop_rounded, color: W.red),
                label: Text('Stop', style: W.title(15, color: W.red)),
              ),
            const SizedBox(width: 6),
            _CloseButton(onTap: () => Navigator.of(context).pop()),
          ]),
        ),
        if (pads.length > 6)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
            child: Container(
              height: 40,
              decoration: BoxDecoration(color: W.row, borderRadius: BorderRadius.circular(12)),
              child: Row(children: [
                const SizedBox(width: 12),
                const Icon(Icons.search_rounded, size: 20, color: W.ink3),
                const SizedBox(width: 8),
                Expanded(
                  child: TextField(
                    controller: _q,
                    onChanged: (_) => setState(() {}),
                    style: W.body(16, color: W.ink),
                    cursorColor: W.ink,
                    decoration: const InputDecoration(isCollapsed: true, border: InputBorder.none),
                  ),
                ),
                if (q.isNotEmpty)
                  IconButton(
                    icon: const Icon(Icons.cancel_rounded, size: 18, color: W.ink3),
                    onPressed: () => setState(_q.clear),
                  ),
              ]),
            ),
          ),
        Expanded(
          child: pads.isEmpty
              ? const _Empty(icon: Icons.library_music_rounded, title: 'No clips yet', sub: 'Add sounds under Audio in Mira on the PC')
              : shown.isEmpty
              ? _Empty(icon: Icons.search_off_rounded, title: 'Nothing called “${_q.text.trim()}”')
              : GridView.builder(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 20),
                  gridDelegate: const SliverGridDelegateWithMaxCrossAxisExtent(maxCrossAxisExtent: 150, mainAxisExtent: 112, mainAxisSpacing: 10, crossAxisSpacing: 10),
                  itemCount: shown.length,
                  itemBuilder: (context, i) => PadButton(pad: shown[i], showHotkey: true, onTap: () => _padTap(s, shown[i]), onHold: () => _padHold(s, shown[i])),
                ),
        ),
      ]);
    },
  );
}

class _CloseButton extends StatelessWidget {
  const _CloseButton({required this.onTap});
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: 'Close',
    child: GestureDetector(
      onTap: () {
        Fb.tick();
        onTap();
      },
      child: Container(
        width: 34,
        height: 34,
        decoration: const BoxDecoration(color: W.raised, shape: BoxShape.circle),
        child: const Icon(Icons.close_rounded, size: 19, color: W.ink2),
      ),
    ),
  );
}

// ---- emergency mute ------------------------------------------------------------------

/// Emergency mute: a red pebble. Off: dark with a red speaker; on: solid
/// red, saying what's muted. One tap mutes, the next puts it back.
class PanicTile extends StatefulWidget {
  const PanicTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;
  @override
  State<PanicTile> createState() => _PanicTileState();
}

class _PanicTileState extends State<PanicTile> {
  /// Shown until the PC answers (it's quick; this is for the finger).
  bool? _want;
  bool _down = false;
  Timer? _giveUp;

  @override
  void dispose() {
    _giveUp?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final f = widget.state.feeds['sound:panic'];
    final pc = f?['status'] == 'on';
    if (_want == pc) _want = null;
    final on = _want ?? pc;
    final what = [for (final i in ((f?['items'] as List?) ?? const []).cast<Map>()) i['title'] as String? ?? ''];
    return Semantics(
      button: true,
      toggled: on,
      label: on ? 'Everything muted${what.isEmpty ? '' : ': ${what.join(', ')}'}. Tap to undo' : 'Mute everything',
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTapDown: (_) => setState(() => _down = true),
        onTapCancel: () => setState(() => _down = false),
        onTapUp: (_) => setState(() => _down = false),
        onTap: () {
          on ? Fb.click() : Fb.bump();
          setState(() => _want = !on);
          widget.state.feedTap('sound:panic', 'panic');
          // Never stuck optimistic if the PC doesn't answer.
          _giveUp?.cancel();
          _giveUp = Timer(const Duration(seconds: 3), () {
            if (mounted && _want != null) setState(() => _want = null);
          });
        },
        child: LayoutBuilder(builder: (context, c) {
          final d = math.min(c.maxWidth, c.maxHeight);
          final round = (c.maxWidth - c.maxHeight).abs() < 4 && d < 150;
          final big = c.maxHeight > 150;
          final fg = on ? Colors.white : W.red;
          final icon = Icon(on ? Icons.volume_off_rounded : Icons.volume_off_outlined, color: fg, size: (d * (round ? 0.36 : 0.3)).clamp(20, 48));
          final title = on ? (big ? 'Muted' : 'Everything muted') : 'Mute all';
          final sub = on ? (what.isEmpty ? 'Tap to undo' : '${what.join(', ')} · tap to undo') : (big ? 'Speakers, mics, Discord' : null);
          final body = AnimatedContainer(
            duration: W.medium,
            curve: W.ease,
            decoration: ShapeDecoration(
              shape: round
                  ? CircleBorder(side: BorderSide(color: on ? Colors.transparent : W.red.withValues(alpha: 0.55), width: 1.5))
                  : RoundedSuperellipseBorder(
                      borderRadius: BorderRadius.circular(big ? W.radius(c.biggest) : d / 2),
                      side: BorderSide(color: on ? Colors.transparent : W.red.withValues(alpha: 0.45), width: 1.5),
                    ),
              gradient: on
                  ? const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFFFF5A50), Color(0xFFE0352B)])
                  : const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2E1E1E), Color(0xFF1F1617)]),
              shadows: on ? [BoxShadow(color: W.red.withValues(alpha: 0.45), blurRadius: 22)] : const [],
            ),
            padding: EdgeInsets.all(round ? 0 : (big ? 16 : d * 0.16)),
            child: round
                ? Center(
                    child: Column(mainAxisSize: MainAxisSize.min, children: [
                      icon,
                      if (on) Text('MUTED', style: W.eyebrow(math.max(8, d * 0.1), color: Colors.white)),
                    ]),
                  )
                : big
                ? Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    icon,
                    const Spacer(),
                    Text(title, style: W.title(22, color: on ? Colors.white : W.ink, weight: FontWeight.w700)),
                    if (sub != null) Text(sub, maxLines: 3, overflow: TextOverflow.ellipsis, style: W.body(13, color: on ? Colors.white : W.ink3)),
                  ])
                : Row(children: [
                    icon,
                    SizedBox(width: d * 0.14),
                    Expanded(
                      child: Column(mainAxisAlignment: MainAxisAlignment.center, crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14, color: on ? Colors.white : W.ink)),
                        if (sub != null) Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: on ? Colors.white.withValues(alpha: 0.85) : W.ink3)),
                      ]),
                    ),
                  ]),
          );
          return AnimatedScale(
            scale: _down ? 0.92 : 1,
            duration: _down ? W.quick : W.medium,
            curve: _down ? Curves.easeOut : W.spring,
            child: round ? Center(child: SizedBox.square(dimension: d, child: body)) : body,
          );
        }),
      ),
    );
  }
}

// ---- sleep timer -------------------------------------------------------------------------

/// The running timer, from the feed: until (unix secs), total secs, suspend.
({int until, int secs, bool suspend})? sleepOf(DeckState s) {
  final items = ((s.feeds['sound:sleep']?['items'] as List?) ?? const []).cast<Map>();
  if (items.isEmpty) return null;
  final m = feedMeta(items.first['trailing'] as String?);
  final until = int.tryParse(m['until'] ?? '');
  if (until == null) return null;
  return (until: until, secs: int.tryParse(m['secs'] ?? '') ?? 0, suspend: m['suspend'] == '1');
}

/// "23 min", "4:05", "45 s".
String sleepLeftText(int secs) => secs >= 600
    ? '${(secs / 60).ceil()} min'
    : secs >= 60
    ? '${secs ~/ 60}:${(secs % 60).toString().padLeft(2, '0')}'
    : '$secs s';

void _sleep(DeckState s, int minutes, {bool suspend = false}) {
  Fb.click();
  s.feedTap('sound:sleep', 'sleep:$minutes${suspend ? ':suspend' : ''}');
}

void _sleepCancel(DeckState s) {
  Fb.click();
  s.feedTap('sound:sleep', 'sleep:cancel');
}

const _presets = [15, 30, 60];

/// The sleep timer: presets (15 / 30 / 60 / other) while off; a ring of
/// the time left and a cancel button while on.
class SleepTile extends StatelessWidget {
  const SleepTile({super.key, required this.tile, required this.state, this.now});
  final TileDef tile;
  final DeckState state;

  /// The clock (tests).
  final DateTime Function()? now;

  @override
  Widget build(BuildContext context) => wt.Ticker(
    seconds: true,
    builder: (context, _) => LayoutBuilder(builder: (context, c) {
      final t = sleepOf(state);
      final nowS = (now ?? DateTime.now)().millisecondsSinceEpoch ~/ 1000;
      final left = t == null ? null : math.max(0, t.until - nowS);
      final frac = t == null || t.secs <= 0 ? 0.0 : (left! / t.secs).clamp(0.0, 1.0);
      final d = math.min(c.maxWidth, c.maxHeight);
      final round = (c.maxWidth - c.maxHeight).abs() < 4 && d < 150;
      final big = c.maxHeight > 150;
      if (round) {
        return _SleepRound(d: d, left: left, frac: frac, onTap: () => showSleepSheet(context, state));
      }
      if (!big) {
        // A pill: moon + text, tap for the presets (or to cancel).
        return _Pressable(
          onTap: () {
            Fb.click();
            showSleepSheet(context, state);
          },
          child: Module(
            circle: false,
            padding: 12,
            child: Row(children: [
              SizedBox.square(
                dimension: math.min(44, d - 24),
                child: Stack(alignment: Alignment.center, children: [
                  if (left != null) Positioned.fill(child: CustomPaint(painter: _RingPainter(frac, 0, W.indigo))),
                  Icon(Icons.bedtime_rounded, size: 20, color: left != null ? W.indigo : W.ink2),
                ]),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(mainAxisAlignment: MainAxisAlignment.center, crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Text(left == null ? 'Sleep timer' : sleepLeftText(left), maxLines: 1, style: W.title(left == null ? 14 : 18)),
                  Text(left == null ? 'Off' : (t!.suspend ? 'then the PC sleeps' : 'music fades out'), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
                ]),
              ),
            ]),
          ),
        );
      }
      return Module(
        circle: false,
        padding: 14,
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          WHeader(icon: Icons.bedtime_rounded, iconColor: left != null ? W.indigo : W.ink2, title: tile.label.isNotEmpty ? tile.label : 'Sleep timer'),
          const SizedBox(height: 10),
          Expanded(
            child: left == null
                ? _Presets(state: state)
                : Row(children: [
                    Expanded(
                      child: AspectRatio(
                        aspectRatio: 1,
                        child: Stack(alignment: Alignment.center, children: [
                          Positioned.fill(child: CustomPaint(painter: _RingPainter(frac, 0, W.indigo))),
                          Column(mainAxisSize: MainAxisSize.min, children: [
                            Text(left >= 600 ? '${(left / 60).ceil()}' : sleepLeftText(left), style: W.display(left >= 600 ? 34 : 24)),
                            if (left >= 600) Text('min', style: W.body(12, color: W.ink3)),
                          ]),
                        ]),
                      ),
                    ),
                    if (laidFor(context, c).width > 260) ...[
                      const SizedBox(width: 12),
                      Expanded(
                        child: Column(mainAxisAlignment: MainAxisAlignment.center, crossAxisAlignment: CrossAxisAlignment.start, children: [
                          Text(t!.suspend ? 'Then the PC sleeps' : 'Music fades out', style: W.body(13, color: W.ink2)),
                          const SizedBox(height: 10),
                          _CancelChip(onTap: () => _sleepCancel(state)),
                        ]),
                      ),
                    ],
                  ]),
          ),
          if (left != null && laidFor(context, c).width <= 260) ...[
            const SizedBox(height: 8),
            Center(child: _CancelChip(onTap: () => _sleepCancel(state))),
          ],
        ]),
      );
    }),
  );
}

class _SleepRound extends StatelessWidget {
  const _SleepRound({required this.d, required this.left, required this.frac, required this.onTap});
  final double d;
  final int? left;
  final double frac;
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: left == null ? 'Sleep timer' : 'Sleep timer: ${sleepLeftText(left!)} left',
    child: _Pressable(
      onTap: () {
        Fb.click();
        onTap();
      },
      child: Center(
        child: SizedBox.square(
          dimension: d,
          child: DecoratedBox(
            decoration: const ShapeDecoration(
              shape: CircleBorder(),
              gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)]),
            ),
            child: Stack(alignment: Alignment.center, children: [
              if (left != null) Positioned.fill(child: Padding(padding: EdgeInsets.all(d * 0.05), child: CustomPaint(painter: _RingPainter(frac, 0, W.indigo)))),
              left == null
                  ? Icon(Icons.bedtime_rounded, size: d * 0.38, color: W.ink)
                  : Column(mainAxisSize: MainAxisSize.min, children: [
                      Text(left! >= 600 ? '${(left! / 60).ceil()}' : sleepLeftText(left!), style: W.display(d * (left! >= 600 ? 0.3 : 0.2))),
                      if (left! >= 600) Text('min', style: W.body(d * 0.12, color: W.ink3)),
                    ]),
            ]),
          ),
        ),
      ),
    ),
  );
}

class _CancelChip extends StatelessWidget {
  const _CancelChip({required this.onTap});
  final VoidCallback onTap;
  @override
  Widget build(BuildContext context) => _Pressable(
    onTap: onTap,
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
      decoration: BoxDecoration(color: W.raised, borderRadius: BorderRadius.circular(99)),
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        const Icon(Icons.close_rounded, size: 16, color: W.ink),
        const SizedBox(width: 4),
        Text('Cancel', style: W.title(14)),
      ]),
    ),
  );
}

/// 15 / 30 / 60 / other, as a 2×2 grid of chips.
class _Presets extends StatelessWidget {
  const _Presets({required this.state});
  final DeckState state;
  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    const gap = 8.0;
    final wide = laidFor(context, c).width > 260;
    final cols = wide ? 4 : 2;
    final w = (c.maxWidth - gap * (cols - 1)) / cols;
    final h = math.min(wide ? c.maxHeight : (c.maxHeight - gap) / 2, 64.0);
    Widget chip(String big, String small, VoidCallback onTap, {bool more = false}) => SizedBox(
      width: w,
      height: h,
      child: _Pressable(
        onTap: onTap,
        child: DecoratedBox(
          decoration: ShapeDecoration(color: W.row, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14))),
          child: Center(
            child: more
                ? const Icon(Icons.more_horiz_rounded, color: W.ink, size: 26)
                : Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 4),
                    child: FittedBox(
                      fit: BoxFit.scaleDown,
                      child: Row(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
                        Text(big, style: W.display(24, weight: FontWeight.w500)),
                        const SizedBox(width: 2),
                        Text(small, style: W.body(12, color: W.ink3)),
                      ]),
                    ),
                  ),
          ),
        ),
      ),
    );
    return Wrap(spacing: gap, runSpacing: gap, children: [
      for (final m in _presets) chip(m == 60 ? '1' : '$m', m == 60 ? 'h' : 'min', () => _sleep(state, m)),
      chip('', '', () {
        Fb.click();
        showSleepSheet(context, state);
      }, more: true),
    ]);
  });
}

/// Presets plus any time (and "then sleep"), or the running timer and
/// cancel.
void showSleepSheet(BuildContext context, DeckState state) => showCard<void>(
  context,
  maxWidth: 420,
  builder: (ctx) => _SleepSheet(state: state),
);

class _SleepSheet extends StatefulWidget {
  const _SleepSheet({required this.state});
  final DeckState state;
  @override
  State<_SleepSheet> createState() => _SleepSheetState();
}

class _SleepSheetState extends State<_SleepSheet> {
  double _min = 45;
  bool _suspend = false;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.state,
    builder: (context, _) {
      final t = sleepOf(widget.state);
      final left = t == null ? null : math.max(0, t.until - DateTime.now().millisecondsSinceEpoch ~/ 1000);
      void go(int m) {
        _sleep(widget.state, m, suspend: _suspend);
        Navigator.of(context).pop();
      }

      return WSheet(
        title: 'Sleep timer',
        subtitle: left == null ? 'Fades the music out, then pauses it' : '${sleepLeftText(left)} left${t!.suspend ? ' · then the PC sleeps' : ''}',
        children: [
          if (left != null)
            Padding(
              padding: const EdgeInsets.only(bottom: 14),
              child: FilledButton.icon(
                style: FilledButton.styleFrom(backgroundColor: W.raised, foregroundColor: W.ink, minimumSize: const Size.fromHeight(48)),
                onPressed: () {
                  _sleepCancel(widget.state);
                  Navigator.of(context).pop();
                },
                icon: const Icon(Icons.close_rounded),
                label: Text('Cancel the timer', style: W.title(15)),
              ),
            ),
          Row(children: [
            for (final m in _presets) ...[
              Expanded(
                child: _Pressable(
                  onTap: () => go(m),
                  child: Container(
                    height: 58,
                    decoration: ShapeDecoration(color: W.row, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14))),
                    alignment: Alignment.center,
                    child: Text(m == 60 ? '1 h' : '$m min', style: W.title(17)),
                  ),
                ),
              ),
              if (m != _presets.last) const SizedBox(width: 8),
            ],
          ]),
          const SizedBox(height: 18),
          Row(children: [
            Text('${_min.round()} min', style: W.title(17)),
            const Spacer(),
            TextButton(onPressed: () => go(_min.round()), child: Text('Start', style: W.title(16, color: W.indigo))),
          ]),
          SliderTheme(
            data: SliderTheme.of(context).copyWith(activeTrackColor: W.indigo, thumbColor: Colors.white, inactiveTrackColor: W.control, overlayShape: SliderComponentShape.noOverlay),
            child: Slider(
              value: _min,
              min: 5,
              max: 180,
              divisions: 35,
              onChanged: (v) {
                Fb.slide((v - 5) / 175);
                setState(() => _min = v);
              },
              onChangeEnd: (_) => Fb.slideEnd(),
            ),
          ),
          const SizedBox(height: 8),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            value: _suspend,
            activeTrackColor: W.indigo,
            onChanged: (v) {
              Fb.tick();
              setState(() => _suspend = v);
            },
            title: Text('Then put the PC to sleep', style: W.title(15, weight: FontWeight.w500)),
          ),
        ],
      );
    },
  );
}

// ---- ducking --------------------------------------------------------------------------------

/// Ducking on/off: "Ducking now" (and the share) while other apps are
/// lowered.
class DuckTile extends StatelessWidget {
  const DuckTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['sound:duck'];
    final st = f?['status'] as String? ?? 'off';
    final item = ((f?['items'] as List?) ?? const []).cast<Map>().firstOrNull;
    final on = st != 'off';
    final now = st == 'ducking';
    final sub = !on ? 'Off' : (now ? 'Ducking now · ${item?['trailing'] ?? ''}' : 'During ${item?['sub'] ?? 'calls'}');
    return Semantics(
      button: true,
      toggled: on,
      label: 'Ducking: $sub',
      child: _Pressable(
        onTap: () {
          Fb.click();
          state.feedTap('sound:duck', 'duck');
        },
        child: LayoutBuilder(builder: (context, c) {
          final d = math.min(c.maxWidth, c.maxHeight);
          final round = (c.maxWidth - c.maxHeight).abs() < 4;
          final fg = on ? Colors.black : Colors.white;
          final icon = Icon(now ? Icons.trending_down_rounded : Icons.volume_down_rounded, color: now ? W.teal : fg, size: (d * 0.38).clamp(18, 34));
          final body = AnimatedContainer(
            duration: W.medium,
            curve: W.ease,
            decoration: ShapeDecoration(
              shape: round ? const CircleBorder() : RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(d / 2)),
              gradient: on
                  ? const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Colors.white, Color(0xFFE9E9EE)])
                  : const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)]),
              shadows: now ? [BoxShadow(color: W.teal.withValues(alpha: 0.5), blurRadius: 18)] : const [],
            ),
            child: round
                ? Center(child: icon)
                : Padding(
                    padding: EdgeInsets.symmetric(horizontal: d * 0.18),
                    child: Row(children: [
                      if (now)
                        Container(
                          width: d * 0.5,
                          height: d * 0.5,
                          decoration: const BoxDecoration(color: Color(0xFF0B2A33), shape: BoxShape.circle),
                          child: icon,
                        )
                      else
                        icon,
                      SizedBox(width: d * 0.14),
                      Expanded(
                        child: Column(mainAxisAlignment: MainAxisAlignment.center, crossAxisAlignment: CrossAxisAlignment.start, children: [
                          Text(tile.label.isNotEmpty ? tile.label : 'Ducking', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14, color: on ? Colors.black : W.ink)),
                          Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: on ? (now ? const Color(0xFF00708F) : Colors.black54) : W.ink3)),
                        ]),
                      ),
                    ]),
                  ),
          );
          return round ? Center(child: SizedBox.square(dimension: d, child: body)) : body;
        }),
      ),
    );
  }
}

// ---- app routing ---------------------------------------------------------------------------

/// A playing app's routing row, from its feed tap `stream:<index>:<sink>`.
class RouteStream {
  RouteStream(this.index, this.sink);
  final String index, sink;

  static RouteStream? parse(String? tap) {
    if (tap == null || !tap.startsWith('stream:')) return null;
    final rest = tap.substring(7);
    final i = rest.indexOf(':');
    if (i <= 0) return null;
    return RouteStream(rest.substring(0, i), rest.substring(i + 1));
  }

  /// The tap that moves it to output `sinkId` (`out:<name>`).
  String moveTo(String sinkId) => 'move:$index:${sinkId.startsWith('out:') ? sinkId.substring(4) : sinkId}';
}

/// Outputs an app can move to: the PC's real ones (not Mira's virtual sinks).
List<AudioStream> routeOutputs(Audio a) => [for (final o in a.outputs) if (!o.id.startsWith('out:mira_')) o];

/// The app's mixer row (volume, mute), by its name.
AudioStream? appStream(Audio a, String app) => a.apps.where((s) => s.id == 'app:$app').firstOrNull;

/// The app's icon from the PC (the icon theme), else its initial.
class AppIcon extends StatelessWidget {
  const AppIcon({super.key, required this.state, required this.item, required this.size});
  final DeckState state;
  final Map item;
  final double size;

  @override
  Widget build(BuildContext context) {
    final key = item['image'] as String?;
    final img = key == null ? null : state.cover(key);
    final name = (item['title'] as String? ?? '?').trim();
    return SizedBox.square(
      dimension: size,
      child: img != null
          ? Image(image: img, width: size, height: size, fit: BoxFit.contain, filterQuality: FilterQuality.medium, gaplessPlayback: true)
          : Container(
              decoration: BoxDecoration(color: W.raised, borderRadius: BorderRadius.circular(size * 0.26)),
              alignment: Alignment.center,
              child: Text(name.isEmpty ? '?' : name.characters.first.toUpperCase(), style: W.title(size * 0.45)),
            ),
    );
  }
}

/// Apps playing audio and the output each plays on; a tap opens its
/// volume, mute and outputs.
class RoutesTile extends StatelessWidget {
  const RoutesTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final f = state.feeds['audio:routes'];
    final items = ((f?['items'] as List?) ?? const []).cast<Map>();
    return Module(
      circle: false,
      padding: 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          WHeader(icon: Icons.alt_route_rounded, title: tile.label.isNotEmpty ? tile.label : 'App audio', trailing: f?['status'] as String?),
          const SizedBox(height: 8),
          Expanded(
            child: f == null
                ? const _Empty(icon: Icons.alt_route_rounded, title: 'Waiting for the PC…')
                : items.isEmpty
                ? const _Empty(icon: Icons.music_off_rounded, title: 'Nothing is playing')
                : ListView.separated(
                    padding: EdgeInsets.zero,
                    itemCount: items.length,
                    separatorBuilder: (_, _) => const SizedBox(height: 6),
                    itemBuilder: (context, i) {
                      final it = items[i];
                      final r = RouteStream.parse(it['tap'] as String?);
                      final mixer = appStream(state.audio, it['title'] as String? ?? '');
                      return Material(
                        color: W.row,
                        shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14)),
                        clipBehavior: Clip.antiAlias,
                        child: InkWell(
                          onTap: r == null ? null : () => showAppAudio(context, state, it, r),
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                            child: Row(children: [
                              AppIcon(state: state, item: it, size: 28),
                              const SizedBox(width: 10),
                              Expanded(
                                child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                                  Text(it['title'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                                  Text(it['sub'] as String? ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
                                ]),
                              ),
                              if (mixer != null)
                                Text(mixer.mute ? 'Muted' : '${(mixer.volume * 100).round()}%', style: W.body(12, color: mixer.mute ? W.red : W.ink3)),
                              const Icon(Icons.chevron_right_rounded, color: W.ink3),
                            ]),
                          ),
                        ),
                      );
                    },
                  ),
          ),
        ],
      ),
    );
  }
}

/// One app: its volume and mute (the PC mixer), and the output it plays on.
void showAppAudio(BuildContext context, DeckState state, Map item, RouteStream r) {
  Fb.click();
  final app = item['title'] as String? ?? '';
  showSheet(
    context,
    scrollControlled: true,
    builder: (ctx) => ListenableBuilder(
      listenable: state,
      builder: (ctx, _) {
        final outs = routeOutputs(state.audio);
        final mixer = appStream(state.audio, app);
        // The current output: the feed's latest row for this stream.
        final now = ((state.feeds['audio:routes']?['items'] as List?) ?? const [])
                .cast<Map>()
                .map((i) => RouteStream.parse(i['tap'] as String?))
                .where((x) => x?.index == r.index)
                .firstOrNull
                ?.sink ??
            r.sink;
        return SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: SingleChildScrollView(
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
                Row(children: [
                  AppIcon(state: state, item: item, size: 36),
                  const SizedBox(width: 12),
                  Expanded(child: Text(app, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(20, weight: FontWeight.w700))),
                ]),
                if (mixer != null) ...[
                  const SizedBox(height: 14),
                  AppVolumeBar(state: state, stream: mixer),
                ],
                const SizedBox(height: 16),
                Text('PLAY ON', style: W.eyebrow(11, color: W.ink3)),
                const SizedBox(height: 4),
                for (final o in outs)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Icon(Icons.speaker_rounded, color: o.id == 'out:$now' ? W.green : W.ink2),
                    title: Text(o.label, style: W.title(15, weight: FontWeight.w500)),
                    trailing: o.id == 'out:$now' ? const Icon(Icons.check_rounded, color: W.green) : null,
                    onTap: () {
                      Fb.click();
                      state.feedTap('audio:routes', r.moveTo(o.id));
                      Navigator.of(ctx).pop();
                    },
                  ),
              ]),
            ),
          ),
        );
      },
    ),
  );
}

/// Mute button and a volume bar for one app (drag or tap along it).
class AppVolumeBar extends StatefulWidget {
  const AppVolumeBar({super.key, required this.state, required this.stream});
  final DeckState state;
  final AudioStream stream;
  @override
  State<AppVolumeBar> createState() => _AppVolumeBarState();
}

class _AppVolumeBarState extends State<AppVolumeBar> {
  double? _v;
  bool? _mute;
  DateTime _sent = DateTime(0);
  Timer? _settle;

  @override
  void dispose() {
    _settle?.cancel();
    super.dispose();
  }

  @override
  void didUpdateWidget(AppVolumeBar old) {
    super.didUpdateWidget(old);
    if (_mute == widget.stream.mute) _mute = null;
  }

  void _set(double v, {bool end = false}) {
    setState(() => _v = v);
    Fb.slide(v);
    final now = DateTime.now();
    if (end || now.difference(_sent).inMilliseconds > 40) {
      _sent = now;
      widget.state.setVolume(widget.stream.id, v);
    }
    if (end) {
      Fb.slideEnd();
      // Then follow the PC's value again.
      _settle?.cancel();
      _settle = Timer(const Duration(milliseconds: 1200), () => mounted ? setState(() => _v = null) : null);
    }
  }

  @override
  Widget build(BuildContext context) {
    final st = widget.stream;
    final mute = _mute ?? st.mute;
    final v = (_v ?? st.volume).clamp(0.0, 1.0);
    return Row(children: [
      Semantics(
        button: true,
        toggled: mute,
        label: mute ? 'Unmute ${st.label}' : 'Mute ${st.label}',
        child: GestureDetector(
          onTap: () {
            Fb.click();
            setState(() => _mute = !mute);
            widget.state.setMute(st.id, !mute);
          },
          child: Container(
            width: 44,
            height: 44,
            decoration: BoxDecoration(color: mute ? W.red : W.raised, shape: BoxShape.circle),
            child: Icon(mute ? Icons.volume_off_rounded : Icons.volume_up_rounded, color: W.ink, size: 22),
          ),
        ),
      ),
      const SizedBox(width: 12),
      Expanded(
        child: LayoutBuilder(
          builder: (context, c) => GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapUp: (d) => _set((d.localPosition.dx / c.maxWidth).clamp(0.0, 1.0), end: true),
            onHorizontalDragUpdate: (d) => _set(((_v ?? st.volume) + d.delta.dx / c.maxWidth).clamp(0.0, 1.0)),
            onHorizontalDragEnd: (_) => _set(_v ?? st.volume, end: true),
            child: Container(
              height: 44,
              decoration: ShapeDecoration(color: W.control, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14))),
              clipBehavior: Clip.antiAlias,
              child: Stack(children: [
                FractionallySizedBox(widthFactor: v, child: Container(color: mute ? W.ink4 : Colors.white)),
                Align(
                  alignment: Alignment.centerRight,
                  child: Padding(
                    padding: const EdgeInsets.only(right: 12),
                    child: Text('${(v * 100).round()}%', style: W.title(14, color: v > 0.86 ? Colors.black : W.ink2)),
                  ),
                ),
              ]),
            ),
          ),
        ),
      ),
    ]);
  }
}
