// Home: the one built-in first screen. Four layouts of the same blocks
// (clock, music, weather, lists, core grid, controls, chips), picked in
// Menu → Edit Home or Settings:
//   A · two matching cards      B · widget grid
//   C · hub: clock header + shelf   D · pebbles (circles and pills)
// Long-press (or tap, on pebbles and chips) opens a block fullscreen: the
// block grows into the window and its pieces fly to their places
// (fullscreen.dart). When idle the screensaver is one of those views on
// top of Home, so waking lands exactly where you were.

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'fullscreen.dart';
import 'tiles.dart';

const homeLayouts = {'a': 'Two cards', 'b': 'Widget grid', 'd': 'Pebbles'};

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.state});
  final DeckState state;

  @override
  State<HomeScreen> createState() => HomeScreenState();
}

class HomeScreenState extends State<HomeScreen> {
  final _anchors = <String, GlobalKey>{};
  DeckState get s => widget.state;

  /// Where each block is on screen (the screensaver grows out of it).
  GlobalKey anchor(String kind) => _anchors.putIfAbsent('${s.homeLayout}:$kind', GlobalKey.new);

  /// Idle: the cover-flow while music plays, else the clock.
  void startSaver() {
    if (!mounted || saverOn) return;
    final kind = saverKind(s);
    final ctx = _anchors['${s.homeLayout}:$kind']?.currentContext;
    openFull(context, s, kind, saver: true, from: ctx == null ? null : rectOf(ctx));
  }

  @override
  Widget build(BuildContext context) => AnimatedSwitcher(
    duration: const Duration(milliseconds: 450),
    switchInCurve: Curves.easeOutCubic,
    transitionBuilder: (c, a) => FadeTransition(
      opacity: a,
      child: ScaleTransition(scale: Tween(begin: 0.97, end: 1.0).animate(a), child: c),
    ),
    child: KeyedSubtree(
      key: ValueKey(s.homeLayout),
      child: Padding(
        padding: const EdgeInsets.only(top: 6, bottom: 2),
        child: switch (s.homeLayout) {
          'b' => _gridLayout(),
          'd' => _pebbles(),
          _ => _twoCards(),
        },
      ),
    ),
  );

  // ---- A · two matching cards ---------------------------------------------------------------

  Widget _twoCards() => Row(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Expanded(
        child: CardStack(state: s, kinds: s.homeCards, home: this),
      ),
      const SizedBox(width: 14),
      Expanded(
        child: _CalmClock(state: s, home: this),
      ),
    ],
  );

  // ---- B · widget grid -------------------------------------------------------------------------

  Widget _gridLayout() => Row(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Expanded(
        flex: 34,
        child: CardStack(state: s, kinds: s.homeCards, home: this),
      ),
      const SizedBox(width: 12),
      Expanded(
        flex: 66,
        child: Column(
          children: [
            Expanded(
              flex: 56,
              child: _Panel(
                padding: const EdgeInsets.fromLTRB(20, 14, 16, 14),
                child: Row(
                  children: [
                    Expanded(
                      flex: 11,
                      child: ClockText(state: s, home: this),
                    ),
                    const SizedBox(width: 14),
                    Expanded(flex: 9, child: _Glance(state: s)),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 12),
            Expanded(
              flex: 44,
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Expanded(
                    child: Openable(
                      kind: 'weather',
                      state: s,
                      anchor: s.homeCards.contains('weather') ? null : anchor('weather'),
                      child: _Panel(
                        gradient: _skyGradient(s),
                        padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
                        child: CardBody(kind: 'weather', state: s, compact: true),
                      ),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: _Panel(
                      padding: const EdgeInsets.all(12),
                      child: ControlsBlock(state: s),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    ],
  );

  // ---- D · pebbles -------------------------------------------------------------------------------

  Widget _pebbles() => LayoutBuilder(
    builder: (context, c) {
      const g = 14.0;
      final h = c.maxHeight - 30; // under the small date line
      final d = math.min((h - g) / 2, (c.maxWidth - 6 * g) / 5.4);
      final w1 = c.maxWidth - 3 * d - 3 * g; // wide pill, top row
      final w2 = c.maxWidth - 4 * d - 4 * g; // glowing pill, bottom row
      final np = s.nowPlaying;
      return Column(
        children: [
          SizedBox(
            height: 30,
            child: Row(
              children: [
                _SmallClock(state: s),
                const Spacer(),
                if (np != null && np.title.isNotEmpty)
                  Text(np.playing ? 'Playing · ${_playerName(np.player)}' : 'Paused', style: const TextStyle(color: Colors.white38, fontSize: 13)),
              ],
            ),
          ),
          Expanded(
            child: Center(
              child: SizedBox(
                height: 2 * d + g,
                child: Row(
                  children: [
                    Column(
                      children: [
                        _Pebble(
                          size: d,
                          child: Openable(
                            kind: 'clock',
                            state: s,
                            anchor: anchor('clock'),
                            tapOpens: true,
                            child: _AnalogCircle(size: d),
                          ),
                        ),
                        const SizedBox(height: g),
                        _Pebble(
                          size: d,
                          child: Openable(
                            kind: 'grid',
                            state: s,
                            anchor: anchor('grid'),
                            tapOpens: true,
                            child: const Center(child: Icon(Icons.grid_view_rounded, color: Colors.white54, size: 48)),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(width: g),
                    SizedBox(
                      width: d,
                      height: 2 * d + g,
                      child: Openable(
                        kind: 'music',
                        state: s,
                        anchor: anchor('music'),
                        tapOpens: true,
                        child: _MusicPill(state: s),
                      ),
                    ),
                    const SizedBox(width: g),
                    Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        SizedBox(
                          width: w1 + g + d,
                          height: d,
                          child: Row(
                            children: [
                              SizedBox(
                                width: w1,
                                child: _WidePill(state: s),
                              ),
                              const SizedBox(width: g),
                              _Pebble(
                                size: d,
                                gradient: const LinearGradient(
                                  begin: Alignment.topLeft,
                                  end: Alignment.bottomRight,
                                  colors: [Color(0xFFE3B47C), Color(0xFF8C5A2E)],
                                ),
                                child: Openable(
                                  kind: 'weather',
                                  state: s,
                                  anchor: anchor('weather'),
                                  tapOpens: true,
                                  child: _WeatherCircle(state: s),
                                ),
                              ),
                            ],
                          ),
                        ),
                        const SizedBox(height: g),
                        Row(
                          children: [
                            for (final id in s.homeControls.take(2)) ...[
                              SizedBox.square(
                                dimension: d,
                                child: RoundControl(state: s, id: id, iconSize: d * 0.26),
                              ),
                              const SizedBox(width: g),
                            ],
                            _GlowPill(width: w2, height: d, state: s),
                          ],
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          ),
        ],
      );
    },
  );
}

/// A's right card: date, big clock and one rotating line at rest; a
/// touch brings the controls up (they stay while a finger is down and
/// fade 4 s after the last one lifts).
class _CalmClock extends StatefulWidget {
  const _CalmClock({required this.state, required this.home});
  final DeckState state;
  final HomeScreenState home;
  @override
  State<_CalmClock> createState() => _CalmClockState();
}

class _CalmClockState extends State<_CalmClock> {
  bool _ctl = false;
  Timer? _hide;

  void _hold() {
    _hide?.cancel();
    if (!_ctl) setState(() => _ctl = true);
  }

  void _release() {
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 4), () {
      if (mounted) setState(() => _ctl = false);
    });
  }

  @override
  void dispose() {
    _hide?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Listener(
    behavior: HitTestBehavior.opaque,
    onPointerDown: (_) => _hold(),
    onPointerUp: (_) => _release(),
    onPointerCancel: (_) => _release(),
    child: _Panel(
      padding: const EdgeInsets.fromLTRB(22, 18, 18, 16),
      child: LayoutBuilder(
        builder: (context, c) {
          const ctlH = 118.0;
          return Stack(
            children: [
              AnimatedPositioned(
                duration: const Duration(milliseconds: 300),
                curve: kSpring,
                left: 0,
                right: 0,
                top: 0,
                bottom: _ctl ? ctlH + 10 : 0,
                child: ClockText(state: widget.state, home: widget.home),
              ),
              Positioned(
                left: 0,
                right: 0,
                bottom: 0,
                height: ctlH,
                child: IgnorePointer(
                  ignoring: !_ctl,
                  child: AnimatedSlide(
                    duration: const Duration(milliseconds: 300),
                    curve: kSpring,
                    offset: _ctl ? Offset.zero : const Offset(0, 0.2),
                    child: AnimatedOpacity(
                      duration: const Duration(milliseconds: 200),
                      opacity: _ctl ? 1 : 0,
                      child: ControlsBlock(state: widget.state),
                    ),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    ),
  );
}

// ---- shared blocks ---------------------------------------------------------------------------

LinearGradient _skyGradient(DeckState s) {
  final c = skyFor(s.weather);
  return LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [for (final x in c.take(2)) Color.lerp(x, Colors.black, 0.25)!]);
}

/// A rounded panel (the shape every block shares).
class _Panel extends StatelessWidget {
  const _Panel({required this.child, this.padding = EdgeInsets.zero, this.gradient});
  final Widget child;
  final EdgeInsets padding;
  final Gradient? gradient;

  @override
  Widget build(BuildContext context) => Container(
    padding: padding,
    decoration: BoxDecoration(color: gradient == null ? const Color(0xFF141416) : null, gradient: gradient, borderRadius: BorderRadius.circular(26)),
    child: child,
  );
}

/// Long-press (or tap) opens [kind] fullscreen, growing out of this block.
class Openable extends StatelessWidget {
  const Openable({super.key, required this.kind, required this.state, required this.child, this.anchor, this.tapOpens = false});
  final String kind;
  final DeckState state;
  final Widget child;
  final GlobalKey? anchor;
  final bool tapOpens;

  @override
  Widget build(BuildContext context) => KeyedSubtree(
    key: anchor,
    child: Builder(
      builder: (context) {
        void open() => openFull(context, state, kind, from: rectOf(context), preview: child);
        return GestureDetector(onTap: tapOpens ? open : null, onLongPress: open, child: child);
      },
    ),
  );
}

/// Date + big thin time (+ the quiet line); both fly into the clock view.
class ClockText extends StatefulWidget {
  const ClockText({super.key, required this.state, this.home, this.line = true});
  final DeckState state;
  final HomeScreenState? home;
  final bool line;
  @override
  State<ClockText> createState() => _ClockTextState();
}

class _ClockTextState extends State<ClockText> {
  Timer? _tick, _rotate;
  DateTime _now = clockNow();
  int _q = 0;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      final n = clockNow();
      if (n.minute != _now.minute && mounted) setState(() => _now = n);
    });
    _rotate = Timer.periodic(const Duration(seconds: 4), (_) {
      if (mounted) setState(() => _q++);
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    _rotate?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final lines = quietLines(widget.state);
    final line = lines.isEmpty ? '' : lines[_q % lines.length];
    return Openable(
      kind: 'clock',
      state: widget.state,
      anchor: widget.home?.anchor('clock'),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          morph(
            'clock-date',
            Text(
              dateLine(_now),
              style: const TextStyle(color: kRed, fontSize: 17, fontWeight: FontWeight.w600),
            ),
          ),
          Flexible(
            child: morph(
              'clock-time',
              FittedBox(
                fit: BoxFit.scaleDown,
                alignment: Alignment.centerLeft,
                child: Text(
                  hhmm(_now),
                  style: const TextStyle(
                    color: kText,
                    fontSize: 150,
                    fontWeight: FontWeight.w200,
                    height: 1,
                    letterSpacing: -5,
                    fontFeatures: [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ),
          ),
          if (widget.line && line.isNotEmpty)
            SizedBox(
              height: 20,
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 600),
                transitionBuilder: (w, a) => FadeTransition(
                  opacity: a,
                  child: SlideTransition(
                    position: Tween(begin: const Offset(0, 0.4), end: Offset.zero).animate(a),
                    child: w,
                  ),
                ),
                child: Text(
                  line,
                  key: ValueKey(line),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: Colors.white54, fontSize: 14),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// One-line summaries for under the clock.
List<String> quietLines(DeckState s) {
  final out = <String>[];
  final cal = ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>();
  if (cal.isNotEmpty) out.add('${cal.first['title']} · ${cal.first['trailing'] ?? cal.first['sub'] ?? ''}');
  final w = s.weather;
  if (w != null) {
    final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
    out.add('${(w['temp'] as num).round()}$unit · ${wmo((w['code'] as num).toInt(), w['is_day'] == true).$2}');
  }
  return out;
}

/// Glanceable chips: weather, next event, "Claude needs you", unread.
class Chips extends StatelessWidget {
  const Chips({super.key, required this.state, this.align = WrapAlignment.start});
  final DeckState state;
  final WrapAlignment align;

  @override
  Widget build(BuildContext context) {
    final s = state;
    final chips = <(String, String, bool, IconData?)>[];
    final w = s.weather;
    if (w != null) {
      final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
      final (icon, desc) = wmo((w['code'] as num).toInt(), w['is_day'] == true);
      chips.add(('weather', '${(w['temp'] as num).round()}$unit $desc', false, icon));
    }
    final cal = ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>();
    if (cal.isNotEmpty) chips.add(('calendar', '${cal.first['title']} · ${cal.first['trailing'] ?? ''}', cal.first['accent'] == 'orange', Icons.event_rounded));
    final waiting = ((s.ai?['sessions'] as List?) ?? const []).cast<Map>().where((a) => a['status'] == 'waiting').toList();
    if (waiting.isNotEmpty) chips.add(('ai', 'Claude needs you', true, Icons.auto_awesome_rounded));
    if (s.notifications.isNotEmpty) chips.add(('notifs', '${s.notifications.length} notifications', false, Icons.notifications_rounded));
    return Wrap(
      spacing: 8,
      runSpacing: 8,
      alignment: align,
      children: [
        for (final c in chips)
          Openable(
            kind: c.$1,
            state: s,
            tapOpens: true,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
              decoration: BoxDecoration(
                color: c.$3 ? kOrange.withValues(alpha: 0.16) : Colors.white.withValues(alpha: 0.08),
                borderRadius: BorderRadius.circular(20),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (c.$4 != null) ...[Icon(c.$4, size: 15, color: c.$3 ? kOrange : Colors.white70), const SizedBox(width: 6)],
                  Text(c.$2, style: TextStyle(color: c.$3 ? kOrange : const Color(0xFFE8E8EE), fontSize: 13)),
                ],
              ),
            ),
          ),
      ],
    );
  }
}

/// B's clock card side: next event and anything that needs you.
class _Glance extends StatelessWidget {
  const _Glance({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final cal = ((state.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>();
    final waiting = ((state.ai?['sessions'] as List?) ?? const []).cast<Map>().where((a) => a['status'] == 'waiting').toList();
    Widget box(String kind, String title, String sub, {bool hot = false, Color? bar}) => Openable(
      kind: kind,
      state: state,
      tapOpens: true,
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.fromLTRB(12, 8, 10, 8),
        decoration: BoxDecoration(
          color: hot ? kOrange.withValues(alpha: 0.13) : Colors.white.withValues(alpha: 0.06),
          borderRadius: BorderRadius.circular(14),
          border: bar == null ? null : Border(left: BorderSide(color: bar, width: 3)),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              title,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: hot ? kOrange : kText, fontWeight: FontWeight.w600, fontSize: 13.5),
            ),
            Text(
              sub,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(color: kMuted, fontSize: 12),
            ),
          ],
        ),
      ),
    );
    final items = <Widget>[
      if (cal.isNotEmpty) box('calendar', cal.first['title'] ?? '', '${cal.first['trailing'] ?? cal.first['sub'] ?? ''}', bar: kGreen),
      if (waiting.isNotEmpty) box('ai', 'Claude needs you', waiting.first['title'] ?? '', hot: true),
      if (state.notifications.isNotEmpty)
        box('notifs', '${state.notifications.length} notifications', '${state.notifications.first['app']} · ${state.notifications.first['title']}'),
    ];
    if (items.isEmpty) return const SizedBox.shrink();
    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [for (final w in items.take(3)) Padding(padding: const EdgeInsets.symmetric(vertical: 4), child: w)],
    );
  }
}

/// Cards you swipe through one at a time (depth + parallax), over a wash
/// that follows the card.
class CardStack extends StatefulWidget {
  const CardStack({super.key, required this.state, required this.kinds, required this.home});
  final DeckState state;
  final List<String> kinds;
  final HomeScreenState home;
  @override
  State<CardStack> createState() => _CardStackState();
}

class _CardStackState extends State<CardStack> {
  final _cards = PageController();
  int _cur = 0;

  @override
  void initState() {
    super.initState();
    _cards.addListener(() {
      final i = (_cards.page ?? 0).round();
      if (i != _cur) setState(() => _cur = i);
    });
  }

  @override
  void dispose() {
    _cards.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final cards = widget.kinds;
    final s = widget.state;
    final cur = cards.isEmpty ? null : cards[_cur.clamp(0, cards.length - 1)];
    return ClipRRect(
      borderRadius: BorderRadius.circular(26),
      child: Stack(
        fit: StackFit.expand,
        children: [
          AnimatedSwitcher(
            duration: const Duration(milliseconds: 800),
            layoutBuilder: (c, prev) => Stack(fit: StackFit.expand, children: [...prev, ?c]),
            child: _Wash(key: ValueKey(cur == 'music' ? 'music:${s.nowPlaying?.artKey}' : '$cur'), kind: cur, state: s),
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
                  child: Padding(
                    padding: const EdgeInsets.symmetric(vertical: 3),
                    child: Openable(
                      kind: cards[i],
                      state: s,
                      anchor: widget.home.anchor(cards[i]),
                      child: cards[i] == 'music'
                          ? MusicCard(state: s)
                          : Stack(
                              fit: StackFit.expand,
                              children: [
                                cardPanel(cards[i]),
                                Padding(
                                  padding: const EdgeInsets.fromLTRB(20, 18, 26, 18),
                                  child: CardBody(kind: cards[i], state: s),
                                ),
                              ],
                            ),
                    ),
                  ),
                ),
              ),
            ),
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
    );
  }
}

/// Colour behind the stack: the art for music, the sky for weather, a calm
/// tone for the rest.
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

/// A card's content (not music: that's [MusicCard]). Pieces carry the same
/// tags as the fullscreen view, so they fly into place.
class CardBody extends StatelessWidget {
  const CardBody({super.key, required this.kind, required this.state, this.compact = false});
  final String kind;
  final DeckState state;
  final bool compact;

  static const _head = TextStyle(color: Colors.white60, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1.4);

  @override
  Widget build(BuildContext context) {
    switch (kind) {
      case 'weather':
        final w = state.weather;
        if (w == null)
          return const Center(
            child: Text('Set a city in the admin panel', style: TextStyle(color: kMuted)),
          );
        final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
        String t(num v) => '${v.round()}$unit';
        final (icon, desc) = wmo((w['code'] as num).toInt(), w['is_day'] == true);
        final hourly = (w['hourly'] as List).cast<List>().take(compact ? 0 : 5).toList();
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
                      child: morph(
                        'wx-deg',
                        FittedBox(
                          fit: BoxFit.scaleDown,
                          child: Text(
                            t(w['temp'] as num),
                            style: const TextStyle(color: Colors.white, fontSize: 110, fontWeight: FontWeight.w200, height: 1),
                          ),
                        ),
                      ),
                    ),
                  ),
                  morph(
                    'wx-icon',
                    Icon(icon, color: Colors.white, size: compact ? 30 : 40),
                    align: Alignment.center,
                  ),
                ],
              ),
            ),
            morph(
              'wx-desc',
              Text(compact ? desc : '$desc · H ${t(w['high'] as num)} L ${t(w['low'] as num)}', maxLines: 1, style: const TextStyle(color: Colors.white70)),
            ),
            if (hourly.isNotEmpty) ...[
              const SizedBox(height: 10),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  for (final (i, h) in hourly.indexed)
                    morph(
                      'wx-h$i',
                      Column(
                        children: [
                          Text('${(h[0] as num).toInt().toString().padLeft(2, '0')}:00', style: const TextStyle(color: Colors.white54, fontSize: 11)),
                          Text(
                            t(h[1] as num),
                            style: const TextStyle(color: Colors.white, fontWeight: FontWeight.w600),
                          ),
                        ],
                      ),
                      align: Alignment.center,
                    ),
                ],
              ),
            ],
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
                  child: morph(
                    'core-grid',
                    CoreGrid(state: state, edit: corePage(state) == null),
                    fit: BoxFit.fill,
                  ),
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
              (
                a['title'] as String? ?? '',
                switch (a['status']) {
                  'waiting' => 'Needs you',
                  'working' => 'Working',
                  'your-turn' => 'Your turn',
                  _ => 'Idle',
                },
                a['status'] == 'waiting',
              ),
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
              for (final (i, r) in rows.take(compact ? 2 : 3).indexed)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: morph(
                    '$kind-row-$i',
                    Container(
                      width: double.infinity,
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
                    fit: BoxFit.fill,
                  ),
                ),
          ],
        );
    }
  }
}

// ---- pebbles (layout D) ----------------------------------------------------------------------------

class _Pebble extends StatelessWidget {
  const _Pebble({required this.size, required this.child, this.gradient});
  final double size;
  final Widget child;
  final Gradient? gradient;

  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    decoration: BoxDecoration(shape: BoxShape.circle, color: gradient == null ? const Color(0xFF1E1E21) : null, gradient: gradient),
    clipBehavior: Clip.antiAlias,
    child: child,
  );
}

class _SmallClock extends StatefulWidget {
  const _SmallClock({required this.state});
  final DeckState state;
  @override
  State<_SmallClock> createState() => _SmallClockState();
}

class _SmallClockState extends State<_SmallClock> {
  Timer? _t;
  @override
  void initState() {
    super.initState();
    _t = Timer.periodic(const Duration(seconds: 10), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final n = clockNow();
    const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    return Text(
      '${months[n.month - 1]} ${n.day},  ${hhmm(n)}',
      style: const TextStyle(color: Colors.white60, fontSize: 14, fontFeatures: [FontFeature.tabularFigures()]),
    );
  }
}

/// Minimal analog clock in a circle (hour hand white, minute hand orange).
class _AnalogCircle extends StatefulWidget {
  const _AnalogCircle({required this.size});
  final double size;
  @override
  State<_AnalogCircle> createState() => _AnalogCircleState();
}

class _AnalogCircleState extends State<_AnalogCircle> {
  Timer? _t;
  @override
  void initState() {
    super.initState();
    _t = Timer.periodic(const Duration(seconds: 15), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => CustomPaint(size: Size.square(widget.size), painter: _Hands(clockNow()));
}

class _Hands extends CustomPainter {
  _Hands(this.now);
  final DateTime now;
  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.shortestSide / 2;
    void hand(double turns, double len, double w, Color col) {
      final a = turns * 2 * math.pi;
      canvas.drawLine(
        c,
        c + Offset(math.sin(a), -math.cos(a)) * r * len,
        Paint()
          ..strokeWidth = w
          ..strokeCap = StrokeCap.round
          ..color = col,
      );
    }

    hand((now.hour % 12 + now.minute / 60) / 12, 0.42, 3, Colors.white);
    hand(now.minute / 60, 0.5, 3, kOrange);
  }

  @override
  bool shouldRepaint(_Hands old) => old.now.minute != now.minute;
}

/// Tall pill: the playing art with the artist over it.
class _MusicPill extends StatelessWidget {
  const _MusicPill({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final np = (state.nowPlaying?.title.isNotEmpty ?? false) ? state.nowPlaying : null;
    final bytes = np?.artKey == null ? null : state.art[np!.artKey];
    return LayoutBuilder(
      builder: (context, c) => ClipRRect(
        borderRadius: BorderRadius.circular(c.maxWidth / 2),
        child: Stack(
          fit: StackFit.expand,
          children: [
            Hero(
              tag: 'np-art',
              curve: kSpring,
              reverseCurve: kSpring.flipped,
              child: bytes != null
                  ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
                  : const DecoratedBox(
                      decoration: BoxDecoration(
                        gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF8C5A44), Color(0xFF3A2A22)]),
                      ),
                    ),
            ),
            const DecoratedBox(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topCenter,
                  end: Alignment.bottomCenter,
                  stops: [0.45, 1],
                  colors: [Color(0x00000000), Color(0xA6000000)],
                ),
              ),
            ),
            Positioned(
              left: c.maxWidth * 0.14,
              right: c.maxWidth * 0.1,
              bottom: c.maxWidth * 0.32,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    np?.artist ?? 'Nothing playing',
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: Colors.white, fontSize: 22, fontWeight: FontWeight.w700, height: 1.15),
                  ),
                  if (np != null)
                    Text(
                      np.title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(color: Colors.white70, fontSize: 13),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Wide pill: whatever's most worth a glance (Claude waiting, up next,
/// the next event), on its own art or colour.
class _WidePill extends StatelessWidget {
  const _WidePill({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final s = state;
    final waiting = ((s.ai?['sessions'] as List?) ?? const []).cast<Map>().where((a) => a['status'] == 'waiting').toList();
    final queue = ((s.feeds['queue']?['items'] as List?) ?? const []).cast<Map>();
    final cur = queue.indexWhere((q) => q['accent'] == 'green');
    final next = cur >= 0 && cur + 1 < queue.length ? queue[cur + 1] : null;
    final cal = ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>();
    final (kind, eyebrow, title, sub, image, colors) = waiting.isNotEmpty
        ? (
            'ai',
            'CLAUDE NEEDS YOU',
            waiting.first['title'] as String? ?? '',
            waiting.first['detail'] as String? ?? '',
            null,
            const [Color(0xFF6B3B0E), Color(0xFF2A1606)],
          )
        : next != null
        ? (
            'music',
            'UP NEXT',
            next['title'] as String? ?? '',
            (next['sub'] as String? ?? ''),
            next['image'] as String?,
            const [Color(0xFF3A2F5B), Color(0xFF16141C)],
          )
        : cal.isNotEmpty
        ? (
            'calendar',
            'NEXT',
            cal.first['title'] as String? ?? '',
            '${cal.first['trailing'] ?? cal.first['sub'] ?? ''}',
            null,
            const [Color(0xFF1F3A4A), Color(0xFF11202A)],
          )
        : ('notifs', 'ALL CLEAR', 'Nothing needs you', '', null, const [Color(0xFF26262A), Color(0xFF18181B)]);
    return Openable(
      kind: kind,
      state: s,
      tapOpens: true,
      child: LayoutBuilder(
        builder: (context, c) => ClipRRect(
          borderRadius: BorderRadius.circular(c.maxHeight / 2),
          child: Stack(
            fit: StackFit.expand,
            children: [
              DecoratedBox(
                decoration: BoxDecoration(
                  gradient: LinearGradient(begin: Alignment.centerLeft, end: Alignment.centerRight, colors: colors),
                ),
              ),
              if (image != null)
                Positioned(
                  right: 0,
                  top: 0,
                  bottom: 0,
                  width: c.maxWidth * 0.55,
                  child: ShaderMask(
                    blendMode: BlendMode.dstIn,
                    shaderCallback: (r) => const LinearGradient(colors: [Colors.transparent, Colors.black], stops: [0, 0.45]).createShader(r),
                    child: Image.network(image, fit: BoxFit.cover, errorBuilder: (_, _, _) => const SizedBox.shrink()),
                  ),
                ),
              Padding(
                padding: EdgeInsets.fromLTRB(c.maxHeight * 0.32, 0, c.maxHeight * 0.3, 0),
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      eyebrow,
                      style: TextStyle(color: kind == 'ai' ? kOrange : Colors.white60, fontSize: 11.5, fontWeight: FontWeight.w700, letterSpacing: 1.3),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      title,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(color: Colors.white, fontSize: 22, fontWeight: FontWeight.w700, height: 1.15),
                    ),
                    if (sub.isNotEmpty)
                      Text(
                        sub,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(color: Colors.white70, fontSize: 13),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Weather circle: big temperature and the condition.
class _WeatherCircle extends StatelessWidget {
  const _WeatherCircle({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    if (w == null) return const Center(child: Icon(Icons.cloud_off_rounded, color: Colors.white54));
    final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
    final (_, desc) = wmo((w['code'] as num).toInt(), w['is_day'] == true);
    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        morph(
          'wx-deg',
          Text(
            '${(w['temp'] as num).round()}$unit',
            style: const TextStyle(color: Color(0xFF5A3A1C), fontSize: 46, fontWeight: FontWeight.w300, height: 1),
          ),
          align: Alignment.center,
        ),
        const SizedBox(height: 4),
        morph(
          'wx-desc',
          Text(desc.toUpperCase(), style: const TextStyle(color: Color(0xFF6E4A28), fontSize: 12, letterSpacing: 1.2)),
          align: Alignment.center,
        ),
      ],
    );
  }
}

/// Glowing pill: the volume, ringed like the reference's live tile.
class _GlowPill extends StatelessWidget {
  const _GlowPill({required this.width, required this.height, required this.state});
  final double width, height;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final out = state.audio.outputs.where((o) => o.isDefault).firstOrNull;
    return Container(
      width: width,
      height: height,
      padding: const EdgeInsets.all(5),
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(height / 2),
        border: Border.all(color: kOrange.withValues(alpha: 0.55), width: 1.5),
        boxShadow: [BoxShadow(color: kOrange.withValues(alpha: 0.18), blurRadius: 24, spreadRadius: 2)],
      ),
      child: out == null
          ? const SizedBox.shrink()
          : SliderTile(
              tile: TileDef('home-volume', 0, 0, 4, 1, 'Volume', 'volume_up', 'Slider', null),
              state: state,
              value: out.mute ? 0 : out.volume,
              pill: true,
              onSet: (v) => state.setVolume('out:default', v),
            ),
    );
  }
}

String _playerName(String id) => switch (id.toLowerCase()) {
  'cider' => 'Cider',
  'spotify' => 'Spotify',
  'firefox' => 'Firefox',
  'chromium' || 'chrome' => 'Chrome',
  'zen' => 'Zen',
  _ => id.isEmpty ? 'Player' : id[0].toUpperCase() + id.substring(1),
};

/// Now playing, collapsed: the art fills the card; a frosted pill with the
/// song, round buttons for output / player / queue, and the transport at
/// the bottom.
class MusicCard extends StatefulWidget {
  const MusicCard({required this.state});
  final DeckState state;
  @override
  State<MusicCard> createState() => _MusicCardState();
}

class _MusicCardState extends State<MusicCard> {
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
          Hero(tag: 'np-art', curve: kSpring, reverseCurve: kSpring.flipped, child: art),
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
                    _round(Icons.speaker_group_rounded, () => _sound(context), tip: 'Source and output'),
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

  /// One sheet for sound: which player the deck controls (source) and
  /// where the PC plays it (output).
  void _sound(BuildContext context) {
    s.requestPlayers();
    showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (_) => ListenableBuilder(
        listenable: s,
        builder: (context, _) => ConstrainedBox(
          constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.85),
          child: ListView(
            shrinkWrap: true,
            padding: const EdgeInsets.fromLTRB(8, 0, 8, 20),
            children: [
              const Padding(
                padding: EdgeInsets.fromLTRB(16, 0, 16, 4),
                child: Text(
                  'SOURCE',
                  style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1.2),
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
                  },
                ),
              if (s.players.isEmpty)
                const ListTile(
                  title: Text('Looking for players…', style: TextStyle(color: kMuted)),
                ),
              const Padding(
                padding: EdgeInsets.fromLTRB(16, 14, 16, 4),
                child: Text(
                  'OUTPUT',
                  style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1.2),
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
                  },
                ),
              if (s.audio.outputs.isEmpty)
                const ListTile(
                  title: Text('No outputs reported by the PC', style: TextStyle(color: kMuted)),
                ),
            ],
          ),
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

/// The four controls and the volume. The round buttons and the slider
/// are always the same height (like the Volume tile on your screens):
/// [row] puts them in one line; otherwise buttons above, slider below.
class ControlsBlock extends StatelessWidget {
  const ControlsBlock({super.key, required this.state, this.row = false, this.gap = 10, this.slider});
  final DeckState state;
  final bool row;
  final double gap;

  /// Slider width in a row (null = the rest of the row).
  final double? slider;

  @override
  Widget build(BuildContext context) => MetaData(
    metaData: kTileTag, // a long press here never opens the menu
    behavior: HitTestBehavior.translucent,
    child: LayoutBuilder(
      builder: (context, c) {
        final ids = state.homeControls.take(4).toList();
        final out = state.audio.outputs.where((o) => o.isDefault).firstOrNull;
        final volume = out == null
            ? const SizedBox.shrink()
            : SliderTile(
                tile: TileDef('home-volume', 0, 0, 4, 1, 'Volume', 'volume_up', 'Slider', null),
                state: state,
                value: out.mute ? 0 : out.volume,
                onSet: (v) => state.setVolume('out:default', v),
              );
        if (row) {
          final d = c.maxHeight;
          return Row(
            children: [
              for (final id in ids) ...[
                SizedBox.square(
                  dimension: d,
                  child: RoundControl(state: state, id: id),
                ),
                SizedBox(width: gap),
              ],
              if (slider != null)
                SizedBox(width: slider, height: d, child: volume)
              else
                Expanded(
                  child: SizedBox(height: d, child: volume),
                ),
            ],
          );
        }
        // Grid: one row of buttons, the slider the same height below.
        final d = math.min((c.maxWidth - gap * 3) / 4, (c.maxHeight - gap) / 2);
        return Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                for (final id in ids)
                  SizedBox.square(
                    dimension: d,
                    child: RoundControl(state: state, id: id),
                  ),
              ],
            ),
            SizedBox(height: gap),
            SizedBox(height: d, width: double.infinity, child: volume),
          ],
        );
      },
    ),
  );
}

/// One round control (mic, speaker, push-to-talk, PC audio, …).
class RoundControl extends StatefulWidget {
  const RoundControl({super.key, required this.state, required this.id, this.iconSize});
  final DeckState state;
  final String id;
  final double? iconSize;
  @override
  State<RoundControl> createState() => _RoundControlState();
}

class _RoundControlState extends State<RoundControl> {
  bool _down = false;
  DeckState get s => widget.state;
  AudioStream? get _out => s.audio.outputs.where((o) => o.isDefault).firstOrNull;
  AudioStream? get _in => s.audio.inputs.where((o) => o.isDefault).firstOrNull;

  (IconData, bool) get _look => switch (widget.id) {
    'mic' => ((_in?.mute ?? false) ? Icons.mic_off_rounded : Icons.mic_rounded, _in?.mute ?? false),
    'mute' => ((_out?.mute ?? false) ? Icons.volume_off_rounded : Icons.volume_up_rounded, _out?.mute ?? false),
    'ptt' => (Icons.record_voice_over_rounded, false),
    'pcaudio' => (Icons.speaker_phone_rounded, s.phoneMedia.pcAudio),
    'play' => ((s.nowPlaying?.playing ?? false) ? Icons.pause_rounded : Icons.play_arrow_rounded, s.nowPlaying?.playing ?? false),
    'next' => (Icons.skip_next_rounded, false),
    'display' => (s.displayOff ? Icons.desktop_access_disabled_rounded : Icons.desktop_windows_rounded, s.displayOff),
    'lock' => (Icons.lock_rounded, false),
    _ => (Icons.help_outline_rounded, false),
  };

  void _tap() {
    HapticFeedback.lightImpact();
    switch (widget.id) {
      case 'mic':
        s.setMute('in:default', !(_in?.mute ?? false));
      case 'mute':
        s.setMute('out:default', !(_out?.mute ?? false));
      case 'pcaudio':
        s.phoneMedia.togglePcAudio();
      case 'play':
        s.media('PlayPause');
      case 'next':
        s.media('Next');
      case 'display':
        s.system(s.displayOff ? 'DisplayOn' : 'DisplayOff');
    }
  }

  @override
  Widget build(BuildContext context) {
    final (icon, on) = _look;
    final lit = on || _down;
    final ptt = widget.id == 'ptt', hold = widget.id == 'lock';
    return LayoutBuilder(
      builder: (context, c) => Listener(
        // Push to talk: mic open while held.
        onPointerDown: (_) {
          setState(() => _down = true);
          if (ptt) {
            HapticFeedback.lightImpact();
            s.setMute('in:default', false);
          }
        },
        onPointerUp: (_) {
          setState(() => _down = false);
          if (ptt) s.setMute('in:default', true);
        },
        onPointerCancel: (_) {
          setState(() => _down = false);
          if (ptt) s.setMute('in:default', true);
        },
        child: GestureDetector(
          onTap: ptt || hold ? null : _tap,
          onLongPress: hold
              ? () {
                  HapticFeedback.heavyImpact();
                  s.system('Lock');
                }
              : null,
          child: AnimatedScale(
            scale: _down ? 0.93 : 1,
            duration: const Duration(milliseconds: 120),
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 200),
              decoration: BoxDecoration(shape: BoxShape.circle, color: lit ? Colors.white : const Color(0xFF1E1E21)),
              child: Icon(
                icon,
                color: lit ? (widget.id == 'mic' && on ? kOrange : Colors.black) : kText,
                size: widget.iconSize ?? (c.maxWidth * 0.36).clamp(18, 34),
              ),
            ),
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
              'LAYOUT',
              style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1),
            ),
            const SizedBox(height: 8),
            SegmentedButton<String>(
              showSelectedIcon: false,
              segments: [for (final e in homeLayouts.entries) ButtonSegment(value: e.key, label: Text('${e.key.toUpperCase()} · ${e.value}'))],
              selected: {state.homeLayout},
              onSelectionChanged: (v) => state.setHomeLayout(v.first),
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
