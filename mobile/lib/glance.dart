// Glance: the music cover-flow (current track in front, earlier tracks to
// the left, the queue to the right), a frosted player capsule, and below it
// everything that wants your attention. The same cover-flow runs as a
// screensaver; a tap wakes the music controls.

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'tiles.dart';

/// One card in the cover-flow.
class Cover {
  Cover({required this.title, required this.artist, this.image, this.tap, this.current = false});
  final String title, artist;
  final ImageProvider? image;

  /// Queue jump ("<source>:<index>") for upcoming tracks.
  final String? tap;
  final bool current;
}

/// History · now playing · queue, oldest first. Returns the list and the
/// index of the current track.
(List<Cover>, int) coversOf(DeckState s) {
  final queue = ((s.feeds['queue']?['items'] as List?) ?? const []).cast<Map>();
  final np0 = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
  final nowBytes = np0?.artKey == null ? null : s.art[np0!.artKey];
  ImageProvider? img(Map q) => q['image'] == null ? null : NetworkImage(q['image'] as String);
  if (queue.any((q) => q['accent'] == 'green')) {
    // The player's own queue: played (left) · playing · up next (right).
    final past = queue.where((q) => q['accent'] == 'past').toList();
    final cur = queue.firstWhere((q) => q['accent'] == 'green');
    final next = queue.where((q) => q['accent'] != 'past' && q['accent'] != 'green').toList();
    final shownPast = past.length > 8 ? past.sublist(past.length - 8) : past;
    final out = <Cover>[
      for (final q in shownPast) Cover(title: q['title'] ?? '', artist: q['sub'] ?? '', image: img(q), tap: q['tap']),
      Cover(
        title: np0?.title ?? cur['title'] ?? '',
        artist: np0?.artist ?? (cur['sub'] as String? ?? '').replaceFirst('Now playing · ', ''),
        image: nowBytes != null ? MemoryImage(nowBytes) : img(cur),
        current: true,
      ),
      for (final q in next.take(12)) Cover(title: q['title'] ?? '', artist: q['sub'] ?? '', image: img(q), tap: q['tap']),
    ];
    return (out, shownPast.length);
  }
  final out = <Cover>[];
  for (final h in s.history) {
    final bytes = h.artKey == null ? null : s.art[h.artKey];
    out.add(Cover(title: h.title, artist: h.artist, image: bytes == null ? null : MemoryImage(bytes)));
  }
  // A player without track info counts as nothing playing.
  final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
  final current = out.length;
  if (np != null) {
    final bytes = np.artKey == null ? null : s.art[np.artKey];
    out.add(Cover(title: np.title, artist: np.artist, image: bytes == null ? null : MemoryImage(bytes), current: true));
  } else {
    // Keep the stage's shape when nothing plays.
    out.add(Cover(title: 'Not playing', artist: 'Play something on your PC', current: true));
  }
  for (final q in queue) {
    if ((q['accent'] as String?) == 'green') continue; // that's the current track
    final url = q['image'] as String?;
    out.add(Cover(
      title: q['title'] as String? ?? '',
      artist: q['sub'] as String? ?? '',
      image: url == null ? null : NetworkImage(url),
      tap: q['tap'] as String?,
    ));
  }
  return (out, current);
}

class CoverFlowStage extends StatefulWidget {
  const CoverFlowStage({super.key, required this.state, this.onCenterTap, this.onInteract});
  final DeckState state;

  /// Tap on the front card (default: play/pause).
  final VoidCallback? onCenterTap;

  /// Any touch (for the screensaver's wake).
  final VoidCallback? onInteract;

  @override
  State<CoverFlowStage> createState() => _CoverFlowStageState();
}

class _CoverFlowStageState extends State<CoverFlowStage> with SingleTickerProviderStateMixin {
  double _pos = 0; // fractional index in front
  late final AnimationController _anim = AnimationController(vsync: this, duration: const Duration(milliseconds: 380));
  Animation<double>? _tween;
  int _currentSeen = -1;
  double _step = 1;

  @override
  void initState() {
    super.initState();
    _anim.addListener(() => setState(() => _pos = _tween!.value));
  }

  @override
  void dispose() {
    _anim.dispose();
    super.dispose();
  }

  void _animateTo(double target) {
    _tween = Tween(begin: _pos, end: target).animate(CurvedAnimation(parent: _anim, curve: Curves.easeOutCubic));
    _anim.forward(from: 0);
  }

  @override
  Widget build(BuildContext context) {
    final (covers, current) = coversOf(widget.state);
    // Follow the playing track when it changes.
    if (current != _currentSeen) {
      _currentSeen = current;
      if (_anim.isAnimating || _pos == 0 && current != 0) {
        _pos = current.toDouble();
      } else {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _animateTo(current.toDouble());
        });
      }
    }
    if (covers.isEmpty) {
      return const Center(child: Text('Play something on your PC', style: TextStyle(color: kMuted, fontSize: 16)));
    }
    return LayoutBuilder(builder: (context, c) {
      final side = math.min(c.maxHeight * 0.86, c.maxWidth * 0.36);
      _step = side * 0.62;
      final order = List.generate(covers.length, (i) => i)..sort((a, b) => (b - _pos).abs().compareTo((a - _pos).abs()));
      // Standard slop: a tap stays a tap and vertical swipes still scroll.
      return GestureDetector(
        behavior: HitTestBehavior.opaque,
        onHorizontalDragStart: (_) {
          _anim.stop();
          widget.onInteract?.call();
        },
        onHorizontalDragUpdate: (d) => setState(() => _pos = (_pos - d.delta.dx / _step).clamp(-0.4, covers.length - 0.6)),
        onHorizontalDragEnd: (d) {
          final fling = -(d.primaryVelocity ?? 0) / _step / 6;
          _animateTo((_pos + fling).roundToDouble().clamp(0, covers.length - 1.0));
        },
        child: Stack(alignment: Alignment.center, children: [
          for (final i in order) _card(covers[i], i, side, c.maxWidth),
        ]),
      );
    });
  }

  Widget _card(Cover cv, int i, double side, double width) {
    final d = i - _pos;
    final ad = d.abs();
    if (ad > 4.5) return const SizedBox.shrink();
    final sign = d.sign;
    // Neighbours swing back like the reference: big turn, small step.
    final x = ad <= 1 ? d * side * 0.62 : sign * (side * 0.62 + (ad - 1) * side * 0.2);
    final turn = -d.clamp(-1.0, 1.0) * 0.98;
    final scale = ad <= 1 ? 1 - 0.16 * ad : 0.84 - 0.03 * (ad - 1);
    final front = ad < 0.5;
    final m = Matrix4.identity()
      ..setEntry(3, 2, 0.0016)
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
            _animateTo(i.toDouble());
            return;
          }
          if (cv.tap != null) {
            HapticFeedback.lightImpact();
            widget.state.feedTap('queue', cv.tap!);
          } else if (widget.onCenterTap != null) {
            widget.onCenterTap!();
          } else {
            HapticFeedback.lightImpact();
            widget.state.media('PlayPause');
          }
        },
        child: Opacity(
          opacity: (1.15 - ad * 0.18).clamp(0.0, 1.0),
          child: _CoverCard(cover: cv, side: side, showText: ad < 0.6, dim: (ad * 0.35).clamp(0.0, 0.6), playBadge: front && !cv.current && cv.tap != null),
        ),
      ),
    );
  }
}

class _CoverCard extends StatelessWidget {
  const _CoverCard({required this.cover, required this.side, required this.showText, required this.dim, this.playBadge = false});
  final Cover cover;
  final double side;
  final bool showText;
  final double dim;

  /// "Tap to play" on a queued/played track brought to the front.
  final bool playBadge;

  @override
  Widget build(BuildContext context) {
    final r = side * 0.06;
    final placeholder = DecoratedBox(
      decoration: const BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [Color(0xFF3A2F6B), Color(0xFF1C1C1E)],
        ),
      ),
      child: Center(child: Icon(Icons.music_note_rounded, color: Colors.white24, size: side * 0.3)),
    );
    return Container(
      width: side,
      height: side,
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(r),
        boxShadow: const [BoxShadow(color: Colors.black87, blurRadius: 30, offset: Offset(0, 14))],
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(r),
        child: Stack(fit: StackFit.expand, children: [
          cover.image == null
              ? placeholder
              : Image(image: cover.image!, fit: BoxFit.cover, gaplessPlayback: true, errorBuilder: (_, _, _) => placeholder),
          if (dim > 0) ColoredBox(color: Colors.black.withValues(alpha: dim)),
          if (playBadge)
            Center(
              child: Container(
                width: side * 0.26,
                height: side * 0.26,
                decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.9), shape: BoxShape.circle,
                    boxShadow: const [BoxShadow(color: Colors.black45, blurRadius: 16)]),
                child: Icon(Icons.play_arrow_rounded, color: Colors.black, size: side * 0.16),
              ),
            ),
          if (showText)
            Align(
              alignment: Alignment.bottomCenter,
              child: Container(
                width: double.infinity,
                padding: EdgeInsets.fromLTRB(side * 0.06, side * 0.18, side * 0.06, side * 0.06),
                decoration: const BoxDecoration(
                  gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Colors.transparent, Colors.black54]),
                ),
                child: Column(mainAxisSize: MainAxisSize.min, children: [
                  Text(cover.title.isEmpty ? 'Unknown' : cover.title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                      style: TextStyle(color: Colors.white, fontSize: (side * 0.075).clamp(13, 26), fontWeight: FontWeight.w500, shadows: const [Shadow(blurRadius: 8)])),
                  Text(cover.artist,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                      style: TextStyle(color: Colors.white70, fontSize: (side * 0.05).clamp(11, 17), shadows: const [Shadow(blurRadius: 8)])),
                ]),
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
