// Home: the one built-in first screen (not a tile grid). Left: cards you
// choose, one per swipe, over a colour wash that follows the card. Right:
// the date, a big thin clock and one quiet line; touch and the controls
// rise in, fading after 4 s. Long-press a card or the clock to morph it
// fullscreen (fullscreen.dart). When idle, the screensaver is one of those
// views on top of Home, so waking it lands exactly where you were.

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'fullscreen.dart';
import 'tiles.dart';

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.state});
  final DeckState state;

  @override
  State<HomeScreen> createState() => HomeScreenState();
}

class HomeScreenState extends State<HomeScreen> {
  final _cards = PageController();
  int _cur = 0;
  bool _ctl = false;
  Timer? _hideCtl, _tick, _quietTimer;
  int _quiet = 0;
  DateTime _now = clockNow();

  DeckState get s => widget.state;

  @override
  void initState() {
    super.initState();
    _cards.addListener(() {
      final i = (_cards.page ?? 0).round();
      if (i != _cur) setState(() => _cur = i);
    });
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      final n = clockNow();
      if (n.minute != _now.minute && mounted) setState(() => _now = n);
    });
    _quietTimer = Timer.periodic(const Duration(seconds: 4), (_) {
      if (mounted) setState(() => _quiet++);
    });
  }

  @override
  void dispose() {
    _cards.dispose();
    _hideCtl?.cancel();
    _tick?.cancel();
    _quietTimer?.cancel();
    super.dispose();
  }

  /// Idle: the pinned view, else the cover-flow while music plays, else the clock.
  void startSaver() {
    if (!mounted || saverOn) return;
    final kind = saverKind(s);
    // Bring that card into view first so the saver grows out of it.
    final i = s.homeCards.indexOf(kind);
    if (i >= 0 && _cards.hasClients && i != _cur) _cards.jumpToPage(i);
    openFull(context, s, kind, saver: true);
  }

  /// A finger is on the controls (dragging the volume…): keep them up.
  void _holdRight() {
    _hideCtl?.cancel();
    if (!_ctl) setState(() => _ctl = true);
  }

  void _touchRight() {
    setState(() => _ctl = true);
    _hideCtl?.cancel();
    _hideCtl = Timer(const Duration(seconds: 4), () {
      if (mounted) setState(() => _ctl = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final cards = s.homeCards;
    final cur = cards.isEmpty ? null : cards[_cur.clamp(0, cards.length - 1)];
    return Padding(
      padding: const EdgeInsets.only(top: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            child: ClipRRect(
              borderRadius: BorderRadius.circular(26),
              child: Stack(
                fit: StackFit.expand,
                children: [
                  // The wash follows the card in view.
                  AnimatedSwitcher(
                    duration: const Duration(milliseconds: 800),
                    layoutBuilder: (c, prev) => Stack(fit: StackFit.expand, children: [...prev, ?c]),
                    child: _Wash(key: ValueKey(_washKey(cur)), kind: cur, state: s),
                  ),
                  const DecoratedBox(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x00000000), Color(0x66000000)]),
                    ),
                  ),
                  if (cards.isEmpty)
                    const Center(
                      child: Text('No cards: Menu → Edit Home', style: TextStyle(color: kMuted)),
                    )
                  else
                    PageView.builder(
                      controller: _cards,
                      scrollDirection: Axis.vertical,
                      itemCount: cards.length,
                      onPageChanged: (_) => HapticFeedback.selectionClick(),
                      itemBuilder: (context, i) => LayoutBuilder(
                        builder: (context, c) => AnimatedBuilder(
                          animation: _cards,
                          builder: (context, child) {
                            // Depth: the leaving card sinks back and dims; the
                            // next one's content trails a little (parallax).
                            final p = _cards.hasClients && _cards.position.haveDimensions ? _cards.page! : _cur.toDouble();
                            final d = p - i;
                            final leave = d.clamp(0.0, 1.0), enter = (-d).clamp(0.0, 1.0);
                            return Opacity(
                              opacity: 1 - leave * 0.7,
                              child: Transform.scale(
                                scale: 1 - leave * 0.1,
                                child: Transform.translate(offset: Offset(0, enter * c.maxHeight * 0.14 - leave * c.maxHeight * 0.04), child: child),
                              ),
                            );
                          },
                          child: _HomeCard(kind: cards[i], state: s),
                        ),
                      ),
                    ),
                  // Which card.
                  Positioned(
                    right: 8,
                    top: 0,
                    bottom: 0,
                    child: IgnorePointer(
                      child: Center(
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            for (var i = 0; i < cards.length; i++)
                              AnimatedContainer(
                                duration: const Duration(milliseconds: 250),
                                margin: const EdgeInsets.symmetric(vertical: 2.5),
                                width: 4,
                                height: i == _cur ? 18 : 6,
                                decoration: BoxDecoration(color: i == _cur ? Colors.white : Colors.white30, borderRadius: BorderRadius.circular(3)),
                              ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(width: 18),
          Expanded(child: _right()),
        ],
      ),
    );
  }

  String _washKey(String? k) => switch (k) {
    'music' => 'music:${s.nowPlaying?.artKey}',
    'weather' => 'weather:${skyFor(s.weather).first.toARGB32()}',
    _ => '$k',
  };

  // ---- right half ---------------------------------------------------------------------------

  List<String> _quietLines() {
    final out = <String>[];
    final cal = ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>();
    if (cal.isNotEmpty) out.add('${cal.first['title']} · ${cal.first['trailing'] ?? cal.first['sub'] ?? ''}');
    final w = s.weather;
    if (w != null) {
      final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
      out.add('${(w['temp'] as num).round()}$unit · ${wmo((w['code'] as num).toInt(), w['is_day'] == true).$2}');
    }
    for (final a in ((s.ai?['sessions'] as List?) ?? const []).cast<Map>()) {
      if (a['status'] == 'waiting') {
        out.add('Claude needs you · ${a['title']}');
        break;
      }
    }
    if (s.notifications.isNotEmpty) out.add('${s.notifications.length} notification${s.notifications.length == 1 ? '' : 's'}');
    return out;
  }

  Widget _right() {
    final lines = _quietLines();
    final line = lines.isEmpty ? '' : lines[_quiet % lines.length];
    return Listener(
      // Up while a finger is anywhere on this half (taps, volume drags);
      // they fade 4 s after the last finger lifts.
      behavior: HitTestBehavior.opaque,
      onPointerDown: (_) => _holdRight(),
      onPointerUp: (_) => _touchRight(),
      onPointerCancel: (_) => _touchRight(),
      child: LayoutBuilder(
        builder: (context, c) {
          final timeH = math.min(c.maxHeight * 0.44, c.maxWidth * 0.36);
          return Stack(
            children: [
              // Clock: eases up and shrinks a touch when the controls come in.
              AnimatedAlign(
                duration: const Duration(milliseconds: 520),
                curve: Curves.easeOutCubic,
                alignment: _ctl ? const Alignment(-1, -1) : const Alignment(-1, -0.15),
                child: AnimatedScale(
                  duration: const Duration(milliseconds: 520),
                  curve: Curves.easeOutCubic,
                  alignment: Alignment.topLeft,
                  scale: _ctl ? 0.8 : 1,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        dateLine(_now),
                        style: const TextStyle(color: kRed, fontSize: 17, fontWeight: FontWeight.w600),
                      ),
                      GestureDetector(
                        onLongPress: () => openFull(context, s, 'clock'),
                        child: SizedBox(
                          height: timeH,
                          child: textHero(
                            'clock-time',
                            FittedBox(
                              child: Text(
                                hhmm(_now),
                                style: const TextStyle(
                                  color: kText,
                                  fontSize: 200,
                                  fontWeight: FontWeight.w200,
                                  height: 1,
                                  letterSpacing: -6,
                                  fontFeatures: [FontFeature.tabularFigures()],
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                      const SizedBox(height: 4),
                      SizedBox(
                        height: 22,
                        width: c.maxWidth,
                        child: AnimatedSwitcher(
                          duration: const Duration(milliseconds: 600),
                          transitionBuilder: (w, a) => FadeTransition(
                            opacity: a,
                            child: SlideTransition(
                              position: Tween(begin: const Offset(0, 0.4), end: Offset.zero).animate(a),
                              child: w,
                            ),
                          ),
                          layoutBuilder: (cur, prev) => Stack(alignment: Alignment.centerLeft, children: [...prev, ?cur]),
                          child: Text(
                            line,
                            key: ValueKey(line),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: const TextStyle(color: Colors.white54, fontSize: 15),
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              // Controls rise in on touch.
              Positioned(
                left: 0,
                right: 0,
                bottom: 0,
                child: IgnorePointer(
                  ignoring: !_ctl,
                  child: AnimatedSlide(
                    duration: const Duration(milliseconds: 480),
                    curve: Curves.easeOutCubic,
                    offset: _ctl ? Offset.zero : const Offset(0, 0.25),
                    child: AnimatedOpacity(
                      duration: const Duration(milliseconds: 360),
                      opacity: _ctl ? 1 : 0,
                      child: MetaData(metaData: kTileTag, behavior: HitTestBehavior.translucent, child: _Controls(state: s, onUse: _touchRight)),
                    ),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// Colour behind the left cards: the art for music, the sky for weather,
/// a calm tone for the rest.
class _Wash extends StatelessWidget {
  const _Wash({super.key, required this.kind, required this.state});
  final String? kind;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    if (kind == 'music') {
      final np = state.nowPlaying;
      final bytes = np?.artKey == null ? null : state.art[np!.artKey];
      if (bytes != null) {
        return Stack(
          fit: StackFit.expand,
          children: [
            Image(image: ResizeImage(MemoryImage(bytes), width: 8, height: 8), fit: BoxFit.cover, filterQuality: FilterQuality.high, gaplessPlayback: true),
            const ColoredBox(color: Color(0x73000000)),
          ],
        );
      }
    }
    final colors = switch (kind) {
      'weather' => skyFor(state.weather).map((c) => Color.lerp(c, Colors.black, 0.35)!).toList(),
      'ai' => const [Color(0xFF3A2A12), Color(0xFF24180A)],
      'calendar' => const [Color(0xFF1F2A3A), Color(0xFF151C27)],
      'notifs' => const [Color(0xFF1C2430), Color(0xFF141A22)],
      _ => const [Color(0xFF202024), Color(0xFF151517)],
    };
    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: colors),
      ),
    );
  }
}

/// One left card. Long-press opens its fullscreen view.
class _HomeCard extends StatelessWidget {
  const _HomeCard({required this.kind, required this.state});
  final String kind;
  final DeckState state;

  @override
  Widget build(BuildContext context) => Padding(
    // Cards fill the column; a hairline gap between them while scrolling.
    padding: const EdgeInsets.symmetric(vertical: 3),
    child: GestureDetector(
      onLongPress: () => openFull(context, state, kind),
      child: Stack(
        fit: StackFit.expand,
        children: [
          cardPanel(kind),
          if (kind == 'music') _MusicCard(state: state) else Padding(padding: const EdgeInsets.fromLTRB(20, 18, 26, 18), child: _content(context)),
        ],
      ),
    ),
  );

  static const _head = TextStyle(color: Colors.white60, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1.4);

  Widget _content(BuildContext context) {
    switch (kind) {
      case 'music':
        return _MusicCard(state: state);
      case 'weather':
        final w = state.weather;
        if (w == null)
          return const Center(
            child: Text('Set a city in the admin panel', style: TextStyle(color: kMuted)),
          );
        final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
        String t(num v) => '${v.round()}$unit';
        final (icon, desc) = wmo((w['code'] as num).toInt(), w['is_day'] == true);
        final hourly = (w['hourly'] as List).cast<List>().take(5).toList();
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('${w['place']}'.split(',').first.toUpperCase(), style: _head),
            Expanded(
              child: Row(
                children: [
                  Expanded(
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: textHero(
                        'wx-deg',
                        FittedBox(
                          child: Text(
                            t(w['temp'] as num),
                            style: const TextStyle(color: Colors.white, fontSize: 120, fontWeight: FontWeight.w200, height: 1),
                          ),
                        ),
                      ),
                    ),
                  ),
                  Icon(icon, color: Colors.white, size: 40),
                ],
              ),
            ),
            Text('$desc · H ${t(w['high'] as num)} L ${t(w['low'] as num)}', style: const TextStyle(color: Colors.white70)),
            const SizedBox(height: 10),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                for (final h in hourly)
                  Column(
                    children: [
                      Text('${(h[0] as num).toInt().toString().padLeft(2, '0')}:00', style: const TextStyle(color: Colors.white54, fontSize: 11)),
                      Text(
                        t(h[1] as num),
                        style: const TextStyle(color: Colors.white, fontWeight: FontWeight.w600),
                      ),
                    ],
                  ),
              ],
            ),
          ],
        );
      case 'grid':
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text('CORE', style: _head),
            const SizedBox(height: 10),
            Expanded(
              child: Center(
                child: AspectRatio(
                  aspectRatio: 1,
                  child: CoreGrid(state: state, edit: corePage(state) == null),
                ),
              ),
            ),
          ],
        );
      default:
        final rows = switch (kind) {
          'calendar' => [
            for (final e in ((state.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>().take(3))
              (e['title'] as String? ?? '', '${e['trailing'] ?? e['sub'] ?? ''}', e['accent'] == 'orange'),
          ],
          'ai' => [
            for (final a in ((state.ai?['sessions'] as List?) ?? const []).cast<Map>().take(3))
              (a['title'] as String? ?? '', a['status'] == 'waiting' ? 'Needs you' : (a['status'] == 'working' ? 'Working' : 'Idle'), a['status'] == 'waiting'),
          ],
          _ => [for (final n in state.notifications.take(3)) ('${n['app']} · ${n['title']}', '${n['body'] ?? ''}', false)],
        };
        final title = switch (kind) {
          'calendar' => 'TODAY',
          'ai' => 'AI SESSIONS',
          _ => 'NOTIFICATIONS',
        };
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(title, style: _head),
            const SizedBox(height: 10),
            if (rows.isEmpty)
              Expanded(
                child: Center(
                  child: Text(switch (kind) {
                    'calendar' => 'Nothing on today',
                    'ai' => 'No sessions',
                    _ => 'All caught up',
                  }, style: const TextStyle(color: kMuted)),
                ),
              )
            else
              for (final r in rows)
                Container(
                  margin: const EdgeInsets.only(bottom: 8),
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                  decoration: BoxDecoration(
                    color: Colors.white.withValues(alpha: 0.07),
                    borderRadius: BorderRadius.circular(14),
                    border: r.$3 ? Border.all(color: kOrange.withValues(alpha: 0.55)) : null,
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        r.$1,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(color: kText, fontWeight: FontWeight.w600),
                      ),
                      Text(
                        r.$2,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(color: r.$3 ? kOrange : Colors.white60, fontSize: 12.5),
                      ),
                    ],
                  ),
                ),
          ],
        );
    }
  }
}

/// Now playing, collapsed: the art fills the card; a frosted pill with the
/// song, round buttons for output / player / queue, and the transport at
/// the bottom.
class _MusicCard extends StatefulWidget {
  const _MusicCard({required this.state});
  final DeckState state;
  @override
  State<_MusicCard> createState() => _MusicCardState();
}

class _MusicCardState extends State<_MusicCard> {
  Timer? _tick;
  DeckState get s => widget.state;

  @override
  void initState() {
    super.initState();
    // Times advance between updates from the PC.
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && (s.nowPlaying?.playing ?? false)) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  static String _t(int ms) {
    final sec = ms ~/ 1000;
    return '${sec ~/ 60}:${(sec % 60).toString().padLeft(2, '0')}';
  }

  Widget _round(IconData icon, VoidCallback onTap, {double size = 42, double icon_ = 20, String? tip}) => Tooltip(
    message: tip ?? '',
    child: GestureDetector(
      onTap: () {
        HapticFeedback.selectionClick();
        onTap();
      },
      child: ClipOval(
        child: BackdropFilter(
          filter: ui.ImageFilter.blur(sigmaX: 14, sigmaY: 14),
          child: Container(
            width: size,
            height: size,
            color: Colors.black.withValues(alpha: 0.28),
            child: Icon(icon, color: Colors.white, size: icon_),
          ),
        ),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    final pos = np?.positionMs, len = np?.lengthMs;
    final art = bytes != null
        ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
        : const DecoratedBox(
            decoration: BoxDecoration(
              gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFF3A2F5B), Color(0xFF16141C)]),
            ),
            child: Center(child: Icon(Icons.music_note_rounded, color: Colors.white24, size: 64)),
          );
    return ClipRRect(
      borderRadius: BorderRadius.circular(26),
      child: Stack(
        fit: StackFit.expand,
        children: [
          Hero(tag: 'np-art', child: art),
          // Legibility: soft shade at the top and a deeper one at the bottom.
          const DecoratedBox(
            decoration: BoxDecoration(
              gradient: LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                stops: [0, 0.3, 0.55, 1],
                colors: [Color(0x59000000), Color(0x00000000), Color(0x14000000), Color(0xC7000000)],
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.all(14),
            child: Column(
              children: [
                Row(
                  children: [
                    // The song, in a frosted pill.
                    Flexible(
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(24),
                        child: BackdropFilter(
                          filter: ui.ImageFilter.blur(sigmaX: 16, sigmaY: 16),
                          child: Container(
                            padding: const EdgeInsets.fromLTRB(5, 5, 14, 5),
                            color: Colors.black.withValues(alpha: 0.28),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                ClipRRect(
                                  borderRadius: BorderRadius.circular(19),
                                  child: SizedBox.square(dimension: 36, child: art),
                                ),
                                const SizedBox(width: 9),
                                Flexible(
                                  child: Column(
                                    mainAxisSize: MainAxisSize.min,
                                    crossAxisAlignment: CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        np?.title ?? 'Not playing',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: const TextStyle(color: Colors.white, fontSize: 14, fontWeight: FontWeight.w700),
                                      ),
                                      Text(
                                        np?.artist ?? 'Play something on your PC',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: const TextStyle(color: Colors.white70, fontSize: 12),
                                      ),
                                    ],
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    _round(Icons.speaker_rounded, () => _outputs(context), tip: 'Output'),
                    const SizedBox(width: 8),
                    _round(Icons.swap_horiz_rounded, () => _players(context), tip: 'Player'),
                    const SizedBox(width: 8),
                    _round(Icons.queue_music_rounded, () => openFull(context, s, 'music'), tip: 'Queue'),
                  ],
                ),
                const Spacer(),
                if (pos != null && len != null && len > 0) ...[
                  Row(
                    children: [
                      Text(
                        _t(pos),
                        style: const TextStyle(color: Colors.white, fontSize: 12, fontWeight: FontWeight.w600, fontFeatures: [FontFeature.tabularFigures()]),
                      ),
                      const Spacer(),
                      Text(
                        '-${_t(math.max(0, len - pos))}',
                        style: const TextStyle(color: Colors.white, fontSize: 12, fontWeight: FontWeight.w600, fontFeatures: [FontFeature.tabularFigures()]),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  ClipRRect(
                    borderRadius: BorderRadius.circular(2),
                    child: LinearProgressIndicator(value: pos / len, minHeight: 3, color: Colors.white, backgroundColor: Colors.white30),
                  ),
                  const SizedBox(height: 12),
                ],
                Row(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    _round(Icons.skip_previous_rounded, () => s.media('Previous'), size: 48, icon_: 26),
                    const SizedBox(width: 18),
                    _round(np?.playing == true ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), size: 56, icon_: 32),
                    const SizedBox(width: 18),
                    _round(Icons.skip_next_rounded, () => s.media('Next'), size: 48, icon_: 26),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  /// Where the PC plays sound.
  void _outputs(BuildContext context) => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    showDragHandle: true,
    builder: (_) => ListenableBuilder(
      listenable: s,
      builder: (context, _) => ListView(
        shrinkWrap: true,
        padding: const EdgeInsets.fromLTRB(8, 0, 8, 20),
        children: [
          const Padding(
            padding: EdgeInsets.fromLTRB(16, 0, 16, 8),
            child: Text(
              'Play sound on',
              style: TextStyle(color: kText, fontSize: 18, fontWeight: FontWeight.w700),
            ),
          ),
          for (final o in s.audio.outputs)
            ListTile(
              leading: Icon(o.label.toLowerCase().contains('head') ? Icons.headphones_rounded : Icons.speaker_rounded, color: kText),
              title: Text(o.label, style: const TextStyle(color: kText)),
              trailing: o.isDefault ? const Icon(Icons.check_rounded, color: kGreen) : null,
              onTap: () {
                HapticFeedback.selectionClick();
                s.setDefaultAudio(o.id);
                Navigator.pop(context);
              },
            ),
          if (s.audio.outputs.isEmpty)
            const ListTile(
              title: Text('No outputs reported by the PC', style: TextStyle(color: kMuted)),
            ),
        ],
      ),
    ),
  );

  /// Which open player the deck controls.
  void _players(BuildContext context) {
    s.requestPlayers();
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      builder: (_) => ListenableBuilder(
        listenable: s,
        builder: (context, _) => ListView(
          shrinkWrap: true,
          padding: const EdgeInsets.fromLTRB(8, 0, 8, 20),
          children: [
            const Padding(
              padding: EdgeInsets.fromLTRB(16, 0, 16, 8),
              child: Text(
                'Control',
                style: TextStyle(color: kText, fontSize: 18, fontWeight: FontWeight.w700),
              ),
            ),
            for (final p in s.players)
              ListTile(
                leading: Icon(p['playing'] == true ? Icons.graphic_eq_rounded : Icons.music_note_rounded, color: p['playing'] == true ? kGreen : kMuted),
                title: Text(_playerName(p['id'] as String), style: const TextStyle(color: kText)),
                subtitle: Text(
                  [p['title'], p['artist']].where((x) => (x as String).isNotEmpty).join(' · '),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kMuted),
                ),
                trailing: p['id'] == s.currentPlayer ? const Icon(Icons.check_rounded, color: kGreen) : null,
                onTap: () {
                  HapticFeedback.selectionClick();
                  s.selectPlayer(p['id'] as String);
                  Navigator.pop(context);
                },
              ),
            if (s.players.isEmpty)
              const ListTile(
                title: Text('Looking for players…', style: TextStyle(color: kMuted)),
              ),
          ],
        ),
      ),
    );
  }

  static String _playerName(String id) => switch (id.toLowerCase()) {
    'cider' => 'Cider (Apple Music)',
    'spotify' => 'Spotify',
    'firefox' => 'Firefox',
    'chromium' || 'chrome' => 'Chrome',
    'zen' => 'Zen',
    'brave' => 'Brave',
    'vlc' => 'VLC',
    'mpv' => 'mpv',
    _ => id.isEmpty ? 'Player' : id[0].toUpperCase() + id.substring(1),
  };
}

// ---- controls ---------------------------------------------------------------------------------

/// Everything a Home control slot can be.
const homeControlNames = {
  'mic': 'Mic mute',
  'mute': 'Speaker mute',
  'ptt': 'Push to talk',
  'pcaudio': 'PC audio here',
  'play': 'Play / pause',
  'next': 'Next track',
  'display': 'Display off',
  'lock': 'Lock PC (hold)',
};

class _Controls extends StatelessWidget {
  const _Controls({required this.state, required this.onUse});
  final DeckState state;
  final VoidCallback onUse;

  AudioStream? get _out => state.audio.outputs.where((o) => o.isDefault).firstOrNull;
  AudioStream? get _in => state.audio.inputs.where((o) => o.isDefault).firstOrNull;

  (IconData, bool) _look(String id) => switch (id) {
    'mic' => ((_in?.mute ?? false) ? Icons.mic_off_rounded : Icons.mic_rounded, _in?.mute ?? false),
    'mute' => ((_out?.mute ?? false) ? Icons.volume_off_rounded : Icons.volume_up_rounded, _out?.mute ?? false),
    'ptt' => (Icons.record_voice_over_rounded, false),
    'pcaudio' => (Icons.speaker_phone_rounded, state.phoneMedia.pcAudio),
    'play' => ((state.nowPlaying?.playing ?? false) ? Icons.pause_rounded : Icons.play_arrow_rounded, state.nowPlaying?.playing ?? false),
    'next' => (Icons.skip_next_rounded, false),
    'display' => (state.displayOff ? Icons.desktop_access_disabled_rounded : Icons.desktop_windows_rounded, state.displayOff),
    'lock' => (Icons.lock_rounded, false),
    _ => (Icons.help_outline_rounded, false),
  };

  void _tap(String id) {
    onUse();
    HapticFeedback.lightImpact();
    switch (id) {
      case 'mic':
        state.setMute('in:default', !(_in?.mute ?? false));
      case 'mute':
        state.setMute('out:default', !(_out?.mute ?? false));
      case 'pcaudio':
        state.phoneMedia.togglePcAudio();
      case 'play':
        state.media('PlayPause');
      case 'next':
        state.media('Next');
      case 'display':
        state.system(state.displayOff ? 'DisplayOn' : 'DisplayOff');
    }
  }

  @override
  Widget build(BuildContext context) {
    final out = _out;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Row(
          children: [
            for (final id in state.homeControls.take(4)) ...[
              Expanded(
                child: AspectRatio(
                  aspectRatio: 1,
                  child: _Round(id: id, look: _look(id), onTap: () => _tap(id), state: state, onUse: onUse),
                ),
              ),
              if (id != state.homeControls.take(4).last) const SizedBox(width: 12),
            ],
          ],
        ),
        const SizedBox(height: 12),
        if (out != null) _VolumePill(state: state, value: out.volume, muted: out.mute),
      ],
    );
  }
}

class _Round extends StatefulWidget {
  const _Round({required this.id, required this.look, required this.onTap, required this.state, required this.onUse});
  final String id;
  final (IconData, bool) look;
  final VoidCallback onTap, onUse;
  final DeckState state;
  @override
  State<_Round> createState() => _RoundState();
}

class _RoundState extends State<_Round> {
  bool _down = false;

  @override
  Widget build(BuildContext context) {
    final (icon, on) = widget.look;
    final lit = on || _down;
    final ptt = widget.id == 'ptt', hold = widget.id == 'lock';
    return Listener(
      // Push to talk: mic open while held.
      onPointerDown: (_) {
        setState(() => _down = true);
        widget.onUse();
        if (ptt) {
          HapticFeedback.lightImpact();
          widget.state.setMute('in:default', false);
        }
      },
      onPointerUp: (_) {
        setState(() => _down = false);
        if (ptt) widget.state.setMute('in:default', true);
      },
      onPointerCancel: (_) {
        setState(() => _down = false);
        if (ptt) widget.state.setMute('in:default', true);
      },
      child: GestureDetector(
        onTap: ptt || hold ? null : widget.onTap,
        onLongPress: hold
            ? () {
                HapticFeedback.heavyImpact();
                widget.state.system('Lock');
              }
            : null,
        child: AnimatedScale(
          scale: _down ? 0.93 : 1,
          duration: const Duration(milliseconds: 120),
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 200),
            decoration: BoxDecoration(shape: BoxShape.circle, color: lit ? Colors.white : Colors.white.withValues(alpha: 0.10)),
            child: Icon(icon, color: lit ? (widget.id == 'mic' && on ? kOrange : Colors.black) : kText, size: 26),
          ),
        ),
      ),
    );
  }
}

// ---- Edit Home -------------------------------------------------------------------------------

/// Menu → Edit (on Home): order and switch the cards, pick the four controls.
void showEditHome(BuildContext context, DeckState state) => showModalBottomSheet(
  context: context,
  backgroundColor: kTile,
  isScrollControlled: true,
  showDragHandle: true,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final order = state.homeOrder;
      return SizedBox(
        height: MediaQuery.sizeOf(context).height * 0.86,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(20, 0, 20, 24),
          children: [
            const Text(
              'Edit Home',
              style: TextStyle(color: kText, fontSize: 20, fontWeight: FontWeight.w700),
            ),
            const SizedBox(height: 14),
            const Text(
              'CARDS · DRAG TO REORDER',
              style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1),
            ),
            ReorderableListView(
              shrinkWrap: true,
              physics: const NeverScrollableScrollPhysics(),
              buildDefaultDragHandles: false,
              onReorder: (a, b) {
                final next = [...order];
                final k = next.removeAt(a);
                next.insert(b > a ? b - 1 : b, k);
                state.setHomeCards(next, state.homeOff);
              },
              children: [
                for (var i = 0; i < order.length; i++)
                  ListTile(
                    key: ValueKey(order[i]),
                    contentPadding: EdgeInsets.zero,
                    leading: ReorderableDragStartListener(
                      index: i,
                      child: const Icon(Icons.drag_indicator_rounded, color: kMuted),
                    ),
                    title: Text(fullNames[order[i]] == 'Cover-flow' ? 'Now playing' : (fullNames[order[i]] ?? order[i]), style: const TextStyle(color: kText)),
                    trailing: Switch(
                      value: !state.homeOff.contains(order[i]),
                      onChanged: (v) => state.setHomeCards(order, v ? ({...state.homeOff}..remove(order[i])) : {...state.homeOff, order[i]}),
                    ),
                  ),
              ],
            ),
            const SizedBox(height: 16),
            const Text(
              'CONTROLS',
              style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1),
            ),
            const SizedBox(height: 8),
            Row(
              children: [
                for (var i = 0; i < 4; i++) ...[
                  Expanded(
                    child: DropdownButtonFormField<String>(
                      initialValue: state.homeControls.length > i ? state.homeControls[i] : null,
                      isExpanded: true,
                      dropdownColor: kTileHi,
                      items: [
                        for (final e in homeControlNames.entries)
                          DropdownMenuItem(
                            value: e.key,
                            child: Text(e.value, overflow: TextOverflow.ellipsis),
                          ),
                      ],
                      onChanged: (v) {
                        if (v == null) return;
                        final next = [...state.homeControls];
                        while (next.length < 4) {
                          next.add('mic');
                        }
                        next[i] = v;
                        state.setHomeControls(next);
                      },
                    ),
                  ),
                  if (i < 3) const SizedBox(width: 10),
                ],
              ],
            ),
            const SizedBox(height: 16),
            const Text(
              'Screensaver: the cover-flow while music plays; otherwise the view you have open dims; otherwise the clock.',
              style: TextStyle(color: kMuted),
            ),
          ],
        ),
      );
    },
  ),
);

/// Wide pill volume slider (drag anywhere along it).
class _VolumePill extends StatefulWidget {
  const _VolumePill({required this.state, required this.value, required this.muted});
  final DeckState state;
  final double value;
  final bool muted;

  @override
  State<_VolumePill> createState() => _VolumePillState();
}

class _VolumePillState extends State<_VolumePill> {
  double? _drag; // while dragging, ours wins over PC echoes

  void _set(double dx, double w) {
    final v = (dx / w).clamp(0.0, 1.0);
    setState(() => _drag = v);
    widget.state.setVolume('out:default', v);
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final v = _drag ?? widget.value.clamp(0.0, 1.0);
      return GestureDetector(
        onHorizontalDragStart: (d) => _set(d.localPosition.dx, c.maxWidth),
        onHorizontalDragUpdate: (d) => _set(d.localPosition.dx, c.maxWidth),
        onHorizontalDragEnd: (_) => setState(() => _drag = null),
        onTapUp: (d) {
          _set(d.localPosition.dx, c.maxWidth);
          setState(() => _drag = null);
        },
        child: Container(
          height: 52,
          width: double.infinity,
          decoration: BoxDecoration(color: kTile, borderRadius: BorderRadius.circular(26)),
          clipBehavior: Clip.antiAlias,
          child: Stack(
            children: [
              AnimatedContainer(
                duration: Duration(milliseconds: _drag == null ? 180 : 0),
                width: c.maxWidth * v,
                color: widget.muted ? Colors.white24 : Colors.white,
              ),
              Positioned.fill(
                child: Row(
                  children: [
                    const SizedBox(width: 16),
                    Icon(widget.muted ? Icons.volume_off_rounded : Icons.volume_up_rounded, color: v > 0.12 ? Colors.black : kText, size: 22),
                    const Spacer(),
                    Text(
                      '${(v * 100).round()}%',
                      style: TextStyle(color: v > 0.9 ? Colors.black : kMuted, fontWeight: FontWeight.w600, fontFeatures: const [FontFeature.tabularFigures()]),
                    ),
                    const SizedBox(width: 16),
                  ],
                ),
              ),
            ],
          ),
        ),
      );
    },
  );
}
