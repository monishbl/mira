// Glance: the music cover-flow (current track in front, earlier tracks to
// the left, the queue to the right), a frosted player capsule, and below it
// everything that wants your attention. The same cover-flow runs as a
// screensaver; a tap wakes the music controls.

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'tiles.dart';

/// One card in the cover-flow.
class Cover {
  Cover({required this.title, required this.artist, this.image, this.tap, this.current = false});
  final String title, artist;
  final ImageProvider? image;

  /// Queue jump ("<source>:<index>") for played/upcoming tracks.
  final String? tap;
  final bool current;

  /// Identity across queue updates (so the strip doesn't jump). Titles
  /// only: players and queues format artist lists differently.
  String get key => title.trim().toLowerCase();
}

String _artistOf(Map q) => (q['sub'] as String? ?? '').replaceFirst('Now playing · ', '');

/// Played · playing · up next, oldest first, and the index of the playing
/// track. Uses the player's own queue when there is one; otherwise the
/// tracks this phone has seen.
(List<Cover>, int) coversOf(DeckState s) {
  final queue = ((s.feeds['queue']?['items'] as List?) ?? const []).cast<Map>();
  final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
  final nowBytes = np?.artKey == null ? null : s.art[np!.artKey];
  ImageProvider? img(Map q) => q['image'] == null ? null : NetworkImage(q['image'] as String);
  Cover current(Map? q) => Cover(
    title: np?.title ?? q?['title'] ?? '',
    artist: np?.artist ?? (q == null ? '' : _artistOf(q)),
    // Same picture the card had in the queue (no swap flash when it starts).
    image: (q == null ? null : img(q)) ?? (nowBytes != null ? MemoryImage(nowBytes) : null),
    current: true,
  );
  if (queue.isNotEmpty && queue.any((q) => q['accent'] == 'green')) {
    // The player reports a new track before the queue catches up: if the
    // playing title is already in the list, treat that as current now.
    var cur = queue.indexWhere((q) => q['accent'] == 'green');
    if (np != null && queue[cur]['title'] != np.title) {
      final i = queue.indexWhere((q) => q['title'] == np.title);
      if (i >= 0) cur = i;
    }
    final past = queue.sublist(0, cur);
    final shownPast = past.length > 8 ? past.sublist(past.length - 8) : past;
    final next = queue.sublist(cur + 1).take(12);
    final out = <Cover>[
      for (final q in shownPast) Cover(title: q['title'] ?? '', artist: _artistOf(q), image: img(q), tap: q['tap']),
      current(queue[cur]),
      for (final q in next) Cover(title: q['title'] ?? '', artist: _artistOf(q), image: img(q), tap: q['tap']),
    ];
    return (out, shownPast.length);
  }
  final out = <Cover>[
    for (final h in s.history.length > 8 ? s.history.sublist(s.history.length - 8) : s.history)
      Cover(
        title: h.title,
        artist: h.artist,
        image: h.artKey != null && s.art[h.artKey] != null ? MemoryImage(s.art[h.artKey]!) : null,
      ),
  ];
  final at = out.length;
  out.add(np != null ? current(null) : Cover(title: 'Not playing', artist: 'Play something on your PC', current: true));
  return (out, at);
}

class CoverFlowStage extends StatefulWidget {
  const CoverFlowStage({super.key, required this.state, this.onCenterTap, this.onInteract, this.framed = true, this.debugCovers});
  final DeckState state;

  /// Fixed covers (previews/tests).
  final (List<Cover>, int)? debugCovers;

  /// Tap on the front card when it's the playing track (default: play/pause).
  final VoidCallback? onCenterTap;

  /// Any touch (for the screensaver's wake).
  final VoidCallback? onInteract;

  /// Draw the rounded black frame from the reference.
  final bool framed;

  @override
  State<CoverFlowStage> createState() => _CoverFlowStageState();
}

class _CoverFlowStageState extends State<CoverFlowStage> with SingleTickerProviderStateMixin {
  /// Fractional index of the card in front; driven by drag and springs.
  late final AnimationController _pos = AnimationController.unbounded(vsync: this);
  List<String> _keys = const [];
  int _current = -1;
  String? _pending; // a track we asked to play, until it starts
  double _step = 1;

  static const _spring = SpringDescription(mass: 1, stiffness: 170, damping: 24);

  @override
  void initState() {
    super.initState();
    _pos.addListener(() {
      if (!_quiet && mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _pos.dispose();
    super.dispose();
  }

  double? _target; // where the current glide ends
  bool _quiet = false; // moving the strip inside build: don't setState

  /// Glide to [target] carrying the current velocity (cards per second).
  void _springTo(double target, [double velocity = 0]) {
    _target = target;
    _pos.animateWith(SpringSimulation(_spring, _pos.value, target, velocity)).whenCompleteOrCancel(() {
      if (_pos.value == target) _target = null;
    });
  }

  void _jumpTo(double v) {
    _quiet = true;
    _pos.value = v; // also stops any glide
    _quiet = false;
  }

  /// Keep the same card in front when the list changes (no jumps), shift
  /// any glide in progress with it, then glide to the playing track if it
  /// moved.
  void _sync(List<Cover> covers, int current) {
    final keys = [for (final c in covers) c.key];
    if (_keys.isEmpty) {
      _keys = keys;
      _current = current;
      _jumpTo(current.toDouble());
      return;
    }
    if (!_listEq(keys, _keys)) {
      final front = _pos.value.round().clamp(0, _keys.length - 1);
      final moved = keys.indexOf(_keys[front]);
      final target = _target;
      if (moved < 0) {
        // The card in front is gone: show the playing track.
        _keys = keys;
        _current = current;
        _target = null;
        _jumpTo(current.toDouble());
        return;
      }
      final shift = (moved - front).toDouble();
      _keys = keys;
      if (shift != 0) {
        _jumpTo(_pos.value + shift);
        if (target != null) _springTo((target + shift).clamp(0, keys.length - 1.0));
      }
    }
    if (current != _current) {
      _current = current;
      _pending = null;
      if ((_pos.value - current).abs() > 0.01 || (_target != null && _target != current)) _springTo(current.toDouble());
    }
  }

  static bool _listEq(List<String> a, List<String> b) {
    if (a.length != b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i] != b[i]) return false;
    }
    return true;
  }

  @override
  Widget build(BuildContext context) {
    final (covers, current) = widget.debugCovers ?? coversOf(widget.state);
    _sync(covers, current);
    return LayoutBuilder(builder: (context, c) {
      // Panel 2.2:1 like the reference, centred; cover = 88% of its height.
      final panelH = math.min(c.maxHeight, c.maxWidth / 2.2);
      final panelW = math.min(c.maxWidth, panelH * 2.2);
      final side = panelH * 0.88;
      _step = side * 0.7 - side * 0.45 * math.cos(1.05); // front-to-neighbour spacing: drag is 1:1
      final pos = _pos.value;
      // Draw far cards first so the front one sits on top.
      final order = List.generate(covers.length, (i) => i)..sort((a, b) => (b - pos).abs().compareTo((a - pos).abs()));
      // Warm the neighbours' images so they don't pop in.
      for (var d = -3; d <= 3; d++) {
        final i = pos.round() + d;
        final im = (i >= 0 && i < covers.length) ? covers[i].image : null;
        if (im != null) precacheImage(im, context, onError: (_, _) {});
      }
      final stage = GestureDetector(
        behavior: HitTestBehavior.opaque,
        onHorizontalDragStart: (_) {
          _pos.stop();
          widget.onInteract?.call();
        },
        onHorizontalDragUpdate: (d) {
          // 1:1 with the finger; a little resistance past the ends.
          var next = _pos.value - d.delta.dx / _step;
          if (next < 0 || next > covers.length - 1) next = _pos.value - d.delta.dx / _step / 3;
          _pos.value = next;
        },
        onHorizontalDragEnd: (d) {
          final v = -(d.primaryVelocity ?? 0) / _step; // cards per second
          // Project where a free glide would stop, then snap there.
          final target = (_pos.value + v * 0.22).roundToDouble().clamp(0.0, covers.length - 1.0);
          _springTo(target, v);
        },
        // Fill the whole area: side cards and drags reach the edges.
        child: SizedBox(
          width: widget.framed ? panelW : c.maxWidth,
          height: widget.framed ? panelH : c.maxHeight,
          child: Stack(alignment: Alignment.center, clipBehavior: Clip.none, children: [
            for (final i in order) _card(covers[i], i, side, pos),
          ]),
        ),
      );
      if (!widget.framed) return stage;
      // The rounded black frame with a faint warm sheen at the top.
      return Center(
        child: Container(
        width: panelW,
        height: panelH,
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(panelH * 0.1),
          gradient: const RadialGradient(
            center: Alignment(0, -1.4),
            radius: 1.3,
            colors: [Color(0xFF2A1D14), Color(0xFF0A0807), Colors.black],
            stops: [0, 0.55, 1],
          ),
        ),
        clipBehavior: Clip.antiAlias,
        child: stage,
        ),
      );
    });
  }

  Widget _card(Cover cv, int i, double side, double pos) {
    final d = i - pos;
    final ad = d.abs();
    if (ad > 5) return const SizedBox.shrink();
    final sign = d.isNegative ? -1.0 : 1.0;
    final t = ad.clamp(0.0, 1.0);
    // Measured from the reference: side covers face inward (outer edge
    // toward you), mostly hidden behind the front cover; each next one
    // shows a band ~a quarter of the cover wide.
    const angle = 1.05; // ~60°
    final sideScale = 0.88;
    final halfProjected = side * sideScale / 2 * math.cos(angle);
    final firstCenter = side * 0.7 - halfProjected; // outer edge 0.2·S past the front cover
    final x = ad <= 1 ? d * firstCenter : sign * (firstCenter + (ad - 1) * side * 0.24);
    final turn = sign * t * angle;
    final scale = 1 - (1 - sideScale) * t;
    final front = ad < 0.5;
    final m = Matrix4.identity()
      ..setEntry(3, 2, 0.00045)
      ..translateByDouble(x, 0, 0, 1)
      ..rotateY(turn)
      ..scaleByDouble(scale, scale, 1, 1);
    return Transform(
      alignment: Alignment.center,
      transform: m,
      child: GestureDetector(
        onTap: () {
          widget.onInteract?.call();
          if (!front) {
            _springTo(i.toDouble());
            return;
          }
          if (!cv.current && cv.tap != null) {
            HapticFeedback.lightImpact();
            setState(() => _pending = cv.key);
            widget.state.feedTap('queue', cv.tap!);
          } else if (widget.onCenterTap != null) {
            widget.onCenterTap!();
          } else {
            HapticFeedback.lightImpact();
            widget.state.media('PlayPause');
          }
        },
        child: _CoverCard(
          cover: cv,
          side: side,
          // Title cross-fades as cards pass the front.
          textOpacity: (1 - ad * 2.2).clamp(0.0, 1.0),
          // Side covers darken toward the ends and fade out at the bottom.
          shade: (t * 0.18 + math.max(0, ad - 1) * 0.14).clamp(0.0, 0.7),
          bottomFade: t,
          badge: front && !cv.current && cv.tap != null ? (_pending == cv.key ? _Badge.loading : _Badge.play) : _Badge.none,
        ),
      ),
    );
  }
}

enum _Badge { none, play, loading }

class _CoverCard extends StatelessWidget {
  const _CoverCard({required this.cover, required this.side, required this.textOpacity, required this.shade, this.bottomFade = 0, this.badge = _Badge.none});
  final Cover cover;
  final double side;
  final double textOpacity;
  final double shade;

  /// 0 = front cover, 1 = side cover (bottom fades to black).
  final double bottomFade;
  final _Badge badge;

  @override
  Widget build(BuildContext context) {
    final r = side * 0.055;
    final placeholder = DecoratedBox(
      decoration: const BoxDecoration(
        gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFF2A2633), Color(0xFF141416)]),
      ),
      child: Center(child: Icon(Icons.music_note_rounded, color: Colors.white24, size: side * 0.28)),
    );
    return SizedBox.square(
      dimension: side,
      child: ClipRRect(
        borderRadius: BorderRadius.circular(r),
        child: Stack(fit: StackFit.expand, children: [
          placeholder,
          if (cover.image != null)
            Image(
              image: cover.image!,
              fit: BoxFit.cover,
              gaplessPlayback: true,
              errorBuilder: (_, _, _) => const SizedBox.shrink(),
              // Covers fade in instead of popping.
              frameBuilder: (context, child, frame, sync) => sync
                  ? child
                  : AnimatedOpacity(opacity: frame == null ? 0 : 1, duration: const Duration(milliseconds: 280), curve: Curves.easeOut, child: child),
            ),
          if (shade > 0) ColoredBox(color: Colors.black.withValues(alpha: shade)),
          if (bottomFade > 0)
            DecoratedBox(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topCenter,
                  end: Alignment.bottomCenter,
                  stops: const [0.45, 1],
                  colors: [Colors.transparent, Colors.black.withValues(alpha: 0.92 * bottomFade)],
                ),
              ),
            ),
          if (textOpacity > 0)
            Opacity(
              opacity: textOpacity,
              child: Align(
                alignment: Alignment.bottomCenter,
                // Straight on the art, like the reference.
                child: Padding(
                  padding: EdgeInsets.fromLTRB(side * 0.08, 0, side * 0.08, side * 0.075),
                  child: Column(mainAxisSize: MainAxisSize.min, children: [
                    Text(cover.title.isEmpty ? 'Unknown' : cover.title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        textAlign: TextAlign.center,
                        style: TextStyle(color: Colors.white, fontSize: (side * 0.06).clamp(13, 26), fontWeight: FontWeight.w400, letterSpacing: -0.3,
                            shadows: const [Shadow(color: Color(0xB3000000), blurRadius: 14), Shadow(color: Color(0x66000000), blurRadius: 3)])),
                    Text(cover.artist,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        textAlign: TextAlign.center,
                        style: TextStyle(color: Colors.white.withValues(alpha: 0.55), fontSize: (side * 0.042).clamp(11, 17),
                            shadows: const [Shadow(color: Color(0xB3000000), blurRadius: 14), Shadow(color: Color(0x66000000), blurRadius: 3)])),
                  ]),
                ),
              ),
            ),
          Center(
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 220),
                switchInCurve: Curves.easeOut,
                switchOutCurve: Curves.easeIn,
                transitionBuilder: (child, a) => FadeTransition(opacity: a, child: ScaleTransition(scale: Tween(begin: 0.85, end: 1.0).animate(a), child: child)),
                child: badge == _Badge.none ? const SizedBox.shrink(key: ValueKey('none')) : Container(
                  key: ValueKey(badge),
                  width: side * 0.22,
                  height: side * 0.22,
                  decoration: BoxDecoration(
                    color: Colors.white.withValues(alpha: 0.88),
                    shape: BoxShape.circle,
                    boxShadow: const [BoxShadow(color: Colors.black38, blurRadius: 18)],
                  ),
                  child: badge == _Badge.loading
                      ? Padding(padding: EdgeInsets.all(side * 0.06), child: const CircularProgressIndicator(strokeWidth: 2.4, color: Colors.black))
                      : Icon(Icons.play_arrow_rounded, color: Colors.black, size: side * 0.14),
                ),
              ),
            ),
        ]),
      ),
    );
  }
}

/// The frosted capsule from the reference: transport · now playing · audio.
class PlayerCapsule extends StatelessWidget {
  const PlayerCapsule({super.key, required this.state, this.onInteract});
  final DeckState state;
  final VoidCallback? onInteract;

  Widget _icon(IconData i, VoidCallback onTap, {double size = 26, bool on = false}) => IconButton(
    onPressed: () {
      HapticFeedback.selectionClick();
      onInteract?.call();
      onTap();
    },
    iconSize: size,
    color: on ? const Color(0xFF64D2FF) : Colors.white,
    icon: Icon(i),
  );

  @override
  Widget build(BuildContext context) {
    final np = (state.nowPlaying?.title.isNotEmpty ?? false) ? state.nowPlaying : null;
    final bytes = np?.artKey == null ? null : state.art[np!.artKey];
    final pos = np?.positionMs, len = np?.lengthMs;
    final outMuted = state.audio.outputs.where((o) => o.isDefault).firstOrNull?.mute ?? false;
    return ClipRRect(
      borderRadius: BorderRadius.circular(40),
      child: BackdropFilter(
        filter: ui.ImageFilter.blur(sigmaX: 24, sigmaY: 24),
        child: Container(
          height: 64,
          padding: const EdgeInsets.symmetric(horizontal: 10),
          decoration: BoxDecoration(
            color: Colors.white.withValues(alpha: 0.10),
            borderRadius: BorderRadius.circular(40),
            border: Border.all(color: Colors.white.withValues(alpha: 0.18)),
          ),
          child: Row(children: [
            _icon(Icons.fast_rewind_rounded, () => state.media('Previous')),
            _icon(np?.playing == true ? Icons.pause_rounded : Icons.play_arrow_rounded, () => state.media('PlayPause'), size: 30),
            _icon(Icons.fast_forward_rounded, () => state.media('Next')),
            const SizedBox(width: 6),
            // Now-playing chip.
            Expanded(
              child: Container(
                height: 46,
                decoration: BoxDecoration(color: const Color(0xFF0E1422).withValues(alpha: 0.85), borderRadius: BorderRadius.circular(12)),
                clipBehavior: Clip.antiAlias,
                child: Stack(children: [
                  Row(children: [
                    Padding(
                      padding: const EdgeInsets.all(5),
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(7),
                        child: SizedBox.square(
                          dimension: 36,
                          child: bytes != null
                              ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
                              : const ColoredBox(color: Color(0xFF3A2F6B), child: Icon(Icons.music_note_rounded, size: 18, color: Colors.white38)),
                        ),
                      ),
                    ),
                    const SizedBox(width: 4),
                    Expanded(
                      child: Column(mainAxisAlignment: MainAxisAlignment.center, crossAxisAlignment: CrossAxisAlignment.start, children: [
                        Text(np?.title ?? 'Not playing', maxLines: 1, overflow: TextOverflow.ellipsis,
                            style: const TextStyle(color: Colors.white, fontSize: 13, fontWeight: FontWeight.w600)),
                        Text(np?.artist ?? '', maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: Colors.white60, fontSize: 11.5)),
                      ]),
                    ),
                    if (np?.playing == true) const Icon(Icons.graphic_eq_rounded, color: Colors.white70, size: 18),
                    const SizedBox(width: 10),
                  ]),
                  // Thin progress along the bottom of the chip.
                  if (pos != null && len != null && len > 0)
                    Positioned(
                      left: 0,
                      right: 0,
                      bottom: 0,
                      child: LinearProgressIndicator(value: pos / len, minHeight: 2.5, color: Colors.white, backgroundColor: Colors.white12),
                    ),
                ]),
              ),
            ),
            const SizedBox(width: 6),
            _icon(Icons.speaker_phone_rounded, state.phoneMedia.togglePcAudio, size: 22, on: state.phoneMedia.pcAudio),
            _icon(Icons.tune_rounded, () => _mixer(context), size: 22),
            _icon(outMuted ? Icons.volume_off_rounded : Icons.volume_up_rounded, () => state.setMute('out:default', !outMuted), size: 22),
          ]),
        ),
      ),
    );
  }

  void _mixer(BuildContext context) => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    showDragHandle: true,
    builder: (_) => ListenableBuilder(
      listenable: state,
      builder: (context, _) => Padding(
        padding: const EdgeInsets.fromLTRB(16, 0, 16, 20),
        child: SizedBox(height: 300, child: MixerTile(state: state)),
      ),
    ),
  );
}

/// Music hero: cover-flow + capsule.
class MusicHero extends StatelessWidget {
  const MusicHero({super.key, required this.state, this.onInteract, this.showCapsule = true});
  final DeckState state;
  final VoidCallback? onInteract;
  final bool showCapsule;

  @override
  Widget build(BuildContext context) => Column(children: [
    Expanded(child: CoverFlowStage(state: state, onInteract: onInteract)),
    if (showCapsule) ...[const SizedBox(height: 12), PlayerCapsule(state: state, onInteract: onInteract)],
  ]);
}

// ---- Glance page --------------------------------------------------------------------

class GlanceTile extends StatelessWidget {
  const GlanceTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    final h = c.maxHeight;
    final alerts = _alerts(state);
    Widget section(String title, Widget child, {double? height}) => Padding(
      padding: const EdgeInsets.only(top: 18),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Padding(
          padding: const EdgeInsets.only(left: 6, bottom: 8),
          child: Text(title.toUpperCase(), style: const TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1)),
        ),
        // Not the primary scroll view: nested lists stay still, the page scrolls.
        height == null ? child : SizedBox(height: height, child: child),
      ]),
    );
    final feeds = state.feeds;
    return ScrollConfiguration(
      behavior: const ScrollBehavior().copyWith(scrollbars: false),
      // Embedded tiles don't scroll by themselves: every vertical swipe scrolls this page.
      child: ListView(padding: EdgeInsets.zero, physics: const BouncingScrollPhysics(parent: AlwaysScrollableScrollPhysics()), children: [
        // First screen: the music, like the reference.
        SizedBox(height: h - 30, child: MusicHero(state: state)),
        if (alerts.isNotEmpty) section('Needs you', Column(children: [for (final a in alerts) a])),
        if (state.notifications.isNotEmpty)
          section('Notifications', NotificationsTile(state: state, embedded: true),
              height: 40 + 62.0 * math.min(6, state.notifications.length)),
        section('Today', Row(children: [
          Expanded(child: SizedBox(height: 190, child: WeatherTile(state: state))),
          if (feeds.containsKey('calendar')) ...[
            const SizedBox(width: 12),
            Expanded(child: SizedBox(height: 190, child: FeedTile(tile: TileDef('g-cal', 0, 0, 4, 2, 'Calendar', null, 'Feed', 'calendar'), state: state, embedded: true))),
          ],
        ])),
        if ((state.ai?['sessions'] as List?)?.isNotEmpty ?? false)
          section('AI sessions', AiSessionsTile(state: state, embedded: true),
              height: 70 + 132.0 * (((state.ai?['sessions'] as List).length + 1) ~/ 2).clamp(1, 4)),
        if (feeds.containsKey('github'))
          section('GitHub', FeedTile(tile: TileDef('g-gh', 0, 0, 4, 2, 'GitHub', null, 'Feed', 'github'), state: state, embedded: true), height: 220),
        const SizedBox(height: 24),
      ]),
    );
  });

  /// Things that want you now: AI sessions waiting, limits running out,
  /// reviews, an event about to start.
  static List<Widget> _alerts(DeckState s) {
    final out = <Widget>[];
    Widget row(IconData icon, Color color, String title, String sub) => Container(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(color: kTile, borderRadius: BorderRadius.circular(18), border: Border.all(color: color.withValues(alpha: 0.5))),
      child: Row(children: [
        Icon(icon, color: color),
        const SizedBox(width: 12),
        Expanded(
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kText, fontWeight: FontWeight.w600)),
            if (sub.isNotEmpty) Text(sub, maxLines: 2, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted, fontSize: 12.5)),
          ]),
        ),
      ]),
    );
    for (final a in ((s.ai?['sessions'] as List?) ?? const []).cast<Map>()) {
      if (a['status'] == 'waiting') {
        out.add(row(Icons.auto_awesome_rounded, kOrange, '${a['title']} needs you', a['detail'] as String? ?? ''));
      }
    }
    for (final q in (((s.ai?['usage'] as Map?)?['quota'] as List?) ?? const []).cast<Map>()) {
      final pct = (q['used_pct'] as num).toDouble();
      if (pct >= 80) out.add(row(Icons.data_usage_rounded, pct >= 95 ? kRed : kOrange, '${q['label']} limit at ${pct.round()}%', q['profile'] as String? ?? ''));
    }
    for (final it in ((s.feeds['github']?['items'] as List?) ?? const []).cast<Map>()) {
      if (it['accent'] == 'orange') out.add(row(Icons.merge_type_rounded, kOrange, it['title'] ?? '', it['sub'] ?? ''));
      if (it['accent'] == 'red') out.add(row(Icons.error_outline_rounded, kRed, 'Checks failed: ${it['title']}', it['sub'] ?? ''));
    }
    for (final it in ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>()) {
      if (it['accent'] == 'orange') out.add(row(Icons.event_rounded, kOrange, '${it['title']} ${it['trailing']}', it['sub'] ?? ''));
    }
    return out;
  }
}

// ---- screensaver -----------------------------------------------------------------------

/// Full-screen cover-flow. A tap brings up the music controls (they hide
/// again after a few seconds); swipe down or the chevron returns to the deck.
class Screensaver extends StatefulWidget {
  const Screensaver({super.key, required this.state, required this.onExit});
  final DeckState state;
  final VoidCallback onExit;
  @override
  State<Screensaver> createState() => _ScreensaverState();
}

class _ScreensaverState extends State<Screensaver> {
  bool _controls = false;
  Timer? _hide;

  void _wake() {
    setState(() => _controls = true);
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 6), () {
      if (mounted) setState(() => _controls = false);
    });
  }

  @override
  void dispose() {
    _hide?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Material(
    color: Colors.black,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: _wake,
      onVerticalDragEnd: (d) {
        if ((d.primaryVelocity ?? 0) > 300) widget.onExit();
      },
      child: SafeArea(
        child: ListenableBuilder(
          listenable: widget.state,
          builder: (context, _) => Stack(children: [
            // A faint warm glow behind the covers.
            const Positioned.fill(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  gradient: RadialGradient(center: Alignment(0, -0.9), radius: 1.2, colors: [Color(0x22FFB070), Colors.transparent]),
                ),
              ),
            ),
            Positioned.fill(
              child: AnimatedPadding(
                duration: const Duration(milliseconds: 300),
                curve: Curves.easeOutCubic,
                padding: EdgeInsets.fromLTRB(16, 16, 16, _controls ? 92 : 16),
                child: CoverFlowStage(state: widget.state, onInteract: _wake, onCenterTap: _controls ? null : _wake),
              ),
            ),
            // Wake: the controls slide up.
            AnimatedPositioned(
              duration: const Duration(milliseconds: 320),
              curve: Curves.easeOutCubic,
              left: 24,
              right: 24,
              bottom: _controls ? 16 : -90,
              child: PlayerCapsule(state: widget.state, onInteract: _wake),
            ),
            AnimatedOpacity(
              duration: const Duration(milliseconds: 250),
              opacity: _controls ? 1 : 0,
              child: Padding(
                padding: const EdgeInsets.all(8),
                child: IconButton(
                  tooltip: 'Back to deck',
                  onPressed: widget.onExit,
                  icon: const Icon(Icons.keyboard_arrow_down_rounded, color: Colors.white70, size: 30),
                ),
              ),
            ),
          ]),
        ),
      ),
    ),
  );
}
