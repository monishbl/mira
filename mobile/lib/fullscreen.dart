// Fullscreen views opened from Home (long-press a card or the clock), and
// the screensaver. The card morphs into the view: its background grows to
// fill the screen and its key piece (art, temperature, time) flies to its
// new place (shared-element "hero" transitions); everything else fades.
// Leave with a tap on empty space, a swipe down (follows the finger) or a
// pinch, and it morphs back into the card.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:timezone/data/latest.dart' as tzdata;
import 'package:timezone/timezone.dart' as tz;

import 'deck_state.dart';
import 'expand.dart' show fitText, widgetDate, widgetDateStyle, widgetTimeStyle;
import 'glance.dart';
import 'theme.dart';
import 'main.dart' show DeckGrid, showControlGallery;
import 'tiles.dart';

/// Names of the fullscreen views.
const fullNames = {
  'clock': 'Clock',
  'music': 'Cover-flow',
  'weather': 'Weather',
  'calendar': 'Calendar',
  'ai': 'AI sessions',
  'notifs': 'Notifications',
  'grid': 'Core grid',
};

/// Pieces used to fly between views; the morph (expand.dart) moves them now.
Widget morph(String tag, Widget child, {BoxFit? fit, Alignment? align}) => child;
Widget textHero(String tag, Widget child) => child;

/// The card's panel on Home.
const _cardColor = Color(0x47000000);
Widget cardPanel(String kind, {bool full = false}) => DecoratedBox(
  decoration: BoxDecoration(color: full ? Colors.black : _cardColor, borderRadius: BorderRadius.circular(full ? 0 : 26)),
);

// ---- clock faces ----------------------------------------------------------------------

String hhmm(DateTime d) => '${d.hour.toString().padLeft(2, '0')}:${d.minute.toString().padLeft(2, '0')}';
String dateLine(DateTime d) {
  const days = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
  const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  return '${days[d.weekday - 1]}, ${d.day} ${months[d.month - 1]}';
}

/// Swipe between big digits, flip, analog and world clocks.
class ClockFaces extends StatefulWidget {
  const ClockFaces({super.key, required this.state, this.initialFace});
  final DeckState state;

  /// Start on this face (else the last one used).
  final int? initialFace;
  @override
  State<ClockFaces> createState() => _ClockFacesState();
}

class _ClockFacesState extends State<ClockFaces> {
  int get _lastFace => widget.state.clockFace;
  late final _pager = PageController(initialPage: widget.initialFace ?? _lastFace);
  late Timer _tick;
  DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => setState(() => _now = clockNow()));
  }

  @override
  void dispose() {
    _tick.cancel();
    _pager.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Stack(
    children: [
      PageView(
        controller: _pager,
        onPageChanged: (i) {
          widget.state.setClockFace(i);
          HapticFeedback.selectionClick();
          setState(() {});
        },
        children: [
          _digits(),
          Center(child: FlipClock(now: _now)),
          Center(
            child: AspectRatio(
              aspectRatio: 1,
              child: Padding(
                padding: const EdgeInsets.all(28),
                child: CustomPaint(painter: Dial(_now)),
              ),
            ),
          ),
          _World(state: widget.state, now: _now),
        ],
      ),
      Positioned(
        bottom: 14,
        left: 0,
        right: 0,
        child: IgnorePointer(
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              for (var i = 0; i < 4; i++)
                AnimatedContainer(
                  duration: const Duration(milliseconds: 200),
                  margin: const EdgeInsets.symmetric(horizontal: 3),
                  width: 6,
                  height: 6,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: (_pager.hasClients ? (_pager.page ?? 0).round() : _lastFace) == i ? Colors.white : Colors.white30,
                  ),
                ),
            ],
          ),
        ),
      ),
    ],
  );

  /// Widget style: exactly the clock widget's last morph frame.
  Widget _widgetDigits() => LayoutBuilder(
    builder: (context, c) => Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          SizedBox(width: c.maxWidth, height: 22, child: fitText(widgetDate(_now), widgetDateStyle.copyWith(fontSize: 12), align: Alignment.center)),
          SizedBox(width: c.maxWidth * 0.86, height: c.maxHeight * 0.62, child: fitText(hhmm(_now), widgetTimeStyle, align: Alignment.center)),
          Container(
            width: c.maxWidth * 0.4,
            height: 2,
            color: Colors.white12,
            alignment: Alignment.centerLeft,
            child: AnimatedFractionallySizedBox(
              duration: const Duration(milliseconds: 950),
              widthFactor: _now.second / 59,
              child: const ColoredBox(color: Colors.white70),
            ),
          ),
        ],
      ),
    ),
  );

  Widget _digits() => look.widget ? _widgetDigits() : LayoutBuilder(
    builder: (context, c) => Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          morph(
            'clock-date',
            Text(
              dateLine(_now),
              style: const TextStyle(color: kRed, fontSize: 18, fontWeight: FontWeight.w500),
            ),
            align: Alignment.center,
          ),
          SizedBox(
            height: c.maxHeight * 0.62,
            width: c.maxWidth * 0.86,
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
          // Seconds as a hairline.
          Container(
            width: c.maxWidth * 0.4,
            height: 2,
            color: Colors.white12,
            alignment: Alignment.centerLeft,
            child: AnimatedFractionallySizedBox(
              duration: const Duration(milliseconds: 950),
              widthFactor: _now.second / 59,
              child: const ColoredBox(color: Colors.white70),
            ),
          ),
        ],
      ),
    ),
  );
}

class FlipClock extends StatelessWidget {
  const FlipClock({required this.now});
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final s = hhmm(now).replaceAll(':', '');
    return LayoutBuilder(
      builder: (context, c) {
        final w = math.min(c.maxWidth * 0.18, c.maxHeight * 0.42);
        Widget flap(String d) => _Flap(digit: d, width: w);
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            flap(s[0]),
            SizedBox(width: w * 0.08),
            flap(s[1]),
            Padding(
              padding: EdgeInsets.symmetric(horizontal: w * 0.12),
              child: Text(
                ':',
                style: TextStyle(color: Colors.white38, fontSize: w * 0.6, fontWeight: FontWeight.w600),
              ),
            ),
            flap(s[2]),
            SizedBox(width: w * 0.08),
            flap(s[3]),
          ],
        );
      },
    );
  }
}

/// One split-flap digit: flips over when it changes.
class _Flap extends StatelessWidget {
  const _Flap({required this.digit, required this.width});
  final String digit;
  final double width;

  @override
  Widget build(BuildContext context) => SizedBox(
    width: width,
    height: width * 1.38,
    child: AnimatedSwitcher(
      duration: const Duration(milliseconds: 600),
      transitionBuilder: (child, a) => AnimatedBuilder(
        animation: a,
        child: child,
        builder: (context, child) {
          final incoming = child!.key == ValueKey(digit);
          final t = incoming ? a.value : 1 - a.value;
          final angle = incoming ? (1 - t) * math.pi / 2 : t * -math.pi / 2;
          return Opacity(
            opacity: incoming ? (t > 0.5 ? 1 : 0) : (t < 0.5 ? 1 : 0),
            child: Transform(
              alignment: Alignment.center,
              transform: Matrix4.identity()
                ..setEntry(3, 2, 0.002)
                ..rotateX(angle),
              child: child,
            ),
          );
        },
      ),
      child: Container(
        key: ValueKey(digit),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(width * 0.1),
          gradient: const LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: [0.5, 0.5],
            colors: [Color(0xFF1F1F23), Color(0xFF17171A)],
          ),
          boxShadow: const [BoxShadow(color: Colors.black54, blurRadius: 16, offset: Offset(0, 8))],
        ),
        alignment: Alignment.center,
        child: Stack(
          alignment: Alignment.center,
          children: [
            Text(
              digit,
              style: TextStyle(color: kText, fontSize: width * 0.95, fontWeight: FontWeight.w600, height: 1),
            ),
            Container(height: 2, color: Colors.black),
          ],
        ),
      ),
    ),
  );
}

class Dial extends CustomPainter {
  Dial(this.now, {this.fade = 1});
  final DateTime now;

  /// Dims through the paint colours (no offscreen layer).
  final double fade;

  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.shortestSide / 2;
    canvas.drawCircle(
      c,
      r,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..color = Colors.white24.withValues(alpha: Colors.white24.a * fade),
    );
    for (var i = 0; i < 12; i++) {
      final a = i * math.pi / 6;
      final o = Offset(math.sin(a), -math.cos(a));
      canvas.drawLine(
        c + o * r * 0.86,
        c + o * r * (i % 3 == 0 ? 0.74 : 0.8),
        Paint()
          ..strokeWidth = i % 3 == 0 ? 3 : 1.5
          ..strokeCap = StrokeCap.round
          ..color = Colors.white54.withValues(alpha: Colors.white54.a * fade),
      );
    }
    void hand(double turns, double len, double w, Color col) {
      final a = turns * 2 * math.pi;
      canvas.drawLine(
        c,
        c + Offset(math.sin(a), -math.cos(a)) * r * len,
        Paint()
          ..strokeWidth = w
          ..strokeCap = StrokeCap.round
          ..color = col.withValues(alpha: col.a * fade),
      );
    }

    hand((now.hour % 12 + now.minute / 60) / 12, 0.5, 6, kText);
    hand((now.minute + now.second / 60) / 60, 0.74, 4, kText);
    hand(now.second / 60, 0.82, 1.6, kRed);
    canvas.drawCircle(c, 5, Paint()..color = kRed.withValues(alpha: kRed.a * fade));
  }

  @override
  bool shouldRepaint(Dial old) => old.fade != fade || old.now.second != now.second;
}

bool _tzReady = false;
void ensureTz() {
  if (_tzReady) return;
  tzdata.initializeTimeZones();
  _tzReady = true;
}

String cityOf(String id) => id.split('/').last.replaceAll('_', ' ');

class _World extends StatelessWidget {
  const _World({required this.state, required this.now});
  final DeckState state;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    ensureTz();
    final here = ((state.weather?['place'] as String?) ?? 'Here').split(',').first;
    return Padding(
      padding: const EdgeInsets.fromLTRB(40, 40, 40, 30),
      child: Row(
        children: [
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(here, style: const TextStyle(color: kMuted, fontSize: 16)),
                FittedBox(
                  child: Text(
                    hhmm(now),
                    style: const TextStyle(color: kText, fontSize: 120, fontWeight: FontWeight.w200, height: 1),
                  ),
                ),
                Text(dateLine(now), style: const TextStyle(color: kRed, fontSize: 15)),
              ],
            ),
          ),
          const SizedBox(width: 30),
          Expanded(
            child: ListView(
              shrinkWrap: true,
              children: [
                for (final id in state.worldCities) _cityRow(context, id),
                const SizedBox(height: 8),
                OutlinedButton.icon(
                  onPressed: () => pickWorldCity(context, state),
                  icon: const Icon(Icons.add_rounded),
                  label: const Text('Add city'),
                  style: OutlinedButton.styleFrom(
                    foregroundColor: kText,
                    side: const BorderSide(color: Colors.white24),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _cityRow(BuildContext context, String id) {
    tz.Location loc;
    try {
      loc = tz.getLocation(id);
    } catch (_) {
      return const SizedBox.shrink();
    }
    final t = tz.TZDateTime.now(loc);
    final diff = (t.timeZoneOffset - now.timeZoneOffset).inMinutes / 60;
    final dayDiff = DateTime(t.year, t.month, t.day).difference(DateTime(now.year, now.month, now.day)).inDays;
    final sign = diff >= 0 ? '+' : '';
    final rel = '${dayDiff == 0 ? 'Today' : (dayDiff > 0 ? 'Tomorrow' : 'Yesterday')}, $sign${diff == diff.roundToDouble() ? diff.round() : diff}h';
    return Dismissible(
      key: ValueKey(id),
      direction: DismissDirection.endToStart,
      onDismissed: (_) => state.setWorldCities([...state.worldCities]..remove(id)),
      background: Container(
        alignment: Alignment.centerRight,
        padding: const EdgeInsets.only(right: 16),
        child: const Icon(Icons.delete_rounded, color: kRed),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    cityOf(id),
                    style: const TextStyle(color: kText, fontSize: 17, fontWeight: FontWeight.w600),
                  ),
                  Text(rel, style: const TextStyle(color: kMuted, fontSize: 12.5)),
                ],
              ),
            ),
            Text(
              hhmm(t),
              style: const TextStyle(color: kText, fontSize: 34, fontWeight: FontWeight.w300, fontFeatures: [FontFeature.tabularFigures()]),
            ),
          ],
        ),
      ),
    );
  }
}

/// Search every time zone city; tap to add it to the world clocks.
Future<void> pickWorldCity(BuildContext context, DeckState state) {
  ensureTz();
  final all = tz.timeZoneDatabase.locations.keys.where((k) => k.contains('/') && !k.startsWith('Etc/')).toList()
    ..sort((a, b) => cityOf(a).compareTo(cityOf(b)));
  var q = '';
  return showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (context) => StatefulBuilder(
      builder: (context, set) {
        final hits = q.isEmpty ? all : all.where((k) => k.toLowerCase().contains(q.toLowerCase())).toList();
        return SizedBox(
          height: MediaQuery.sizeOf(context).height * 0.8,
          child: Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
                child: TextField(
                  autofocus: true,
                  onChanged: (v) => set(() => q = v),
                  style: const TextStyle(color: kText),
                  decoration: const InputDecoration(hintText: 'Search a city', prefixIcon: Icon(Icons.search_rounded)),
                ),
              ),
              Expanded(
                child: ListView.builder(
                  itemCount: hits.length,
                  itemBuilder: (context, i) => ListTile(
                    title: Text(cityOf(hits[i]), style: const TextStyle(color: kText)),
                    subtitle: Text(hits[i], style: const TextStyle(color: kMuted)),
                    onTap: () {
                      if (!state.worldCities.contains(hits[i])) state.setWorldCities([...state.worldCities, hits[i]]);
                      Navigator.pop(context);
                    },
                  ),
                ),
              ),
            ],
          ),
        );
      },
    ),
  );
}

// ---- music --------------------------------------------------------------------------

/// Where the cover-flow sits in the music view: edge to edge, top to
/// bottom (the bar floats over it). The opening morph uses the same.
const musicStageInsets = EdgeInsets.fromLTRB(12, 0, 12, 0);

class MusicFull extends StatefulWidget {
  const MusicFull({required this.state, required this.saver});
  final DeckState state;
  final bool saver;
  @override
  State<MusicFull> createState() => _MusicFullState();
}

class _MusicFullState extends State<MusicFull> {
  bool _bar = false;
  Timer? _hide, _tick;
  DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 5), (_) {
      final n = clockNow();
      if (n.minute != _now.minute && mounted) setState(() => _now = n);
    });
  }

  void _touch() {
    if (widget.saver) return;
    setState(() => _bar = true);
    _hide?.cancel();
    _hide = Timer(const Duration(seconds: 4), () {
      if (mounted) setState(() => _bar = false);
    });
  }

  @override
  void dispose() {
    _hide?.cancel();
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Listener(
    behavior: HitTestBehavior.translucent,
    onPointerDown: (_) => _touch(),
    child: Stack(
      children: [
        Positioned.fill(
          child: Padding(
            padding: musicStageInsets,
            child: CoverFlowStage(state: widget.state, heroFront: true),
          ),
        ),
        // Legibility for the bar: a soft shade rises from the bottom with it.
        Positioned(
          left: 0,
          right: 0,
          bottom: 0,
          height: 140,
          child: IgnorePointer(
            child: AnimatedOpacity(
              opacity: _bar ? 1 : 0,
              duration: const Duration(milliseconds: 300),
              child: const DecoratedBox(
                decoration: BoxDecoration(gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0x00000000), Color(0xB3000000)])),
              ),
            ),
          ),
        ),
        // A tiny clock at the bottom; the bar takes its place on touch.
        Positioned(
          left: 0,
          right: 0,
          bottom: 14,
          child: IgnorePointer(
            child: AnimatedOpacity(
              opacity: _bar ? 0 : 1,
              duration: const Duration(milliseconds: 300),
              child: Text(
                hhmm(_now),
                textAlign: TextAlign.center,
                style: const TextStyle(
                  color: Colors.white70,
                  fontSize: 17,
                  fontWeight: FontWeight.w300,
                  letterSpacing: 1,
                  fontFeatures: [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ),
        ),
        // The bar rises in on touch and fades after 4 s.
        AnimatedPositioned(
          duration: const Duration(milliseconds: 420),
          curve: Curves.easeOutCubic,
          left: 24,
          right: 24,
          bottom: _bar ? 14 : -90,
          child: AnimatedOpacity(
            opacity: _bar ? 1 : 0,
            duration: const Duration(milliseconds: 300),
            child: PlayerCapsule(state: widget.state, onInteract: _touch),
          ),
        ),
      ],
    ),
  );
}

// ---- weather -------------------------------------------------------------------------

/// Sky for the hour: day blue, warm around sunset, navy at night.
List<Color> skyFor(Map<String, dynamic>? w) {
  final h = clockNow().hour;
  final day = w?['is_day'] == true;
  if (h >= 17 && h <= 19) return const [Color(0xFFFF8A4C), Color(0xFF9B4A8C), Color(0xFF1D1840)];
  if (h >= 5 && h <= 7) return const [Color(0xFFF6B78C), Color(0xFF7A8FC4), Color(0xFF243156)];
  if (day) return const [Color(0xFF3B82D6), Color(0xFF6FAEE8), Color(0xFF1E4F86)];
  return const [Color(0xFF0B1026), Color(0xFF1B2A4A), Color(0xFF060914)];
}

// ---- lists: calendar, AI, notifications (two panes) -----------------------------------------

class RowItem {
  const RowItem(this.title, this.sub, this.detail, {this.hot = false, this.id});
  final String title, sub, detail;
  final bool hot;
  final String? id;
}

List<RowItem> rowsFor(DeckState s, String kind) {
  switch (kind) {
    case 'calendar':
      return [
        for (final e in ((s.feeds['calendar']?['items'] as List?) ?? const []).cast<Map>())
          RowItem(e['title'] ?? '', '${e['sub'] ?? ''}', '${e['trailing'] ?? ''}', hot: e['accent'] == 'orange'),
      ];
    case 'ai':
      return [
        for (final a in ((s.ai?['sessions'] as List?) ?? const []).cast<Map>())
          RowItem(
            a['title'] ?? '',
            switch (a['status']) {
              'waiting' => 'Needs you',
              'working' => 'Working',
              'your-turn' => 'Your turn',
              _ => 'Idle',
            },
            [
              '${a['project']} · ${a['branch']} · ${a['model']}',
              if ((a['detail'] as String? ?? '').isNotEmpty) a['detail'],
              if ((a['last_prompt'] as String? ?? '').isNotEmpty) '“${a['last_prompt']}”',
              if ((a['agents_running'] as num? ?? 0) > 0) '${a['agents_running']} agents running',
            ].join('\n\n'),
            hot: a['status'] == 'waiting',
            id: a['id'] as String?,
          ),
      ];
    default:
      return [for (final n in s.notifications) RowItem('${n['app']} · ${n['title']}', n['body'] ?? '', n['body'] ?? '')];
  }
}

// ---- core grid -------------------------------------------------------------------------

/// The screen that holds the Home core grid (named "Core"), if any.
PageDef? corePage(DeckState s) => s.layout?.pages.where((p) => p.name.toLowerCase() == 'core').firstOrNull;

/// Add a control at a grid cell, creating the Core screen first if needed.
Future<void> addCoreControl(BuildContext context, DeckState s, (int, int) at) async {
  var page = corePage(s);
  if (page == null) {
    s.addPage('Core');
    for (var i = 0; i < 20 && page == null; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 100));
      page = corePage(s);
    }
    if (page == null || !context.mounted) return;
  }
  if (context.mounted) showControlGallery(context, s, page.id, at: at);
}

/// 4×4 of the Core screen's controls; [edit] shows − and + to change them.
class CoreGrid extends StatelessWidget {
  const CoreGrid({super.key, required this.state, this.edit = false});
  final DeckState state;
  final bool edit;

  @override
  Widget build(BuildContext context) {
    final page = corePage(state);
    final layout = state.layout;
    if (!edit && page != null && page.tiles.isNotEmpty && layout != null) {
      final four = PageDef(page.id, page.name, [
        for (final t in page.tiles)
          if (t.x + t.w <= 4 && t.y + t.h <= 4) t,
      ]);
      return DeckGrid(layout: DeckLayout(layout.form, 4, 4, [four]), page: four, state: state, onDragging: (_) {}, onMoveTo: (_) {});
    }
    // Edit (or empty): every cell; tiles get −, empty cells get +.
    final taken = <(int, int), TileDef>{};
    for (final t in page?.tiles ?? const <TileDef>[]) {
      for (var x = t.x; x < t.x + t.w; x++) {
        for (var y = t.y; y < t.y + t.h; y++) {
          taken[(x, y)] = t;
        }
      }
    }
    return LayoutBuilder(
      builder: (context, c) {
        const gap = 8.0;
        final cw = (c.maxWidth - gap * 3) / 4, ch = (c.maxHeight - gap * 3) / 4;
        Rect cell(int x, int y, [int w = 1, int h = 1]) => Rect.fromLTWH(x * (cw + gap), y * (ch + gap), w * cw + (w - 1) * gap, h * ch + (h - 1) * gap);
        final drawn = <String>{};
        return Stack(
          children: [
            for (var y = 0; y < 4; y++)
              for (var x = 0; x < 4; x++)
                if (taken[(x, y)] == null)
                  Positioned.fromRect(
                    rect: cell(x, y),
                    child: GestureDetector(
                      onTap: () => addCoreControl(context, state, (x, y)),
                      child: Container(
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(color: Colors.white24),
                        ),
                        child: const Icon(Icons.add_rounded, color: Colors.white38),
                      ),
                    ),
                  )
                else if (drawn.add(taken[(x, y)]!.id) && taken[(x, y)]!.x + taken[(x, y)]!.w <= 4)
                  Positioned.fromRect(
                    rect: cell(taken[(x, y)]!.x, taken[(x, y)]!.y, taken[(x, y)]!.w, taken[(x, y)]!.h),
                    child: Stack(
                      clipBehavior: Clip.none,
                      children: [
                        Positioned.fill(
                          child: Container(
                            decoration: BoxDecoration(color: Colors.white.withValues(alpha: 0.08), borderRadius: BorderRadius.circular(14)),
                            alignment: Alignment.center,
                            padding: const EdgeInsets.all(6),
                            child: Text(
                              taken[(x, y)]!.label.isEmpty ? taken[(x, y)]!.kind : taken[(x, y)]!.label,
                              textAlign: TextAlign.center,
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: const TextStyle(color: kText, fontSize: 12),
                            ),
                          ),
                        ),
                        Positioned(
                          top: -6,
                          left: -6,
                          child: GestureDetector(
                            onTap: () {
                              HapticFeedback.selectionClick();
                              state.removeTile(page!.id, taken[(x, y)]!.id);
                            },
                            child: Container(
                              width: 24,
                              height: 24,
                              decoration: const BoxDecoration(color: kRed, shape: BoxShape.circle),
                              child: const Icon(Icons.remove_rounded, size: 18, color: Colors.white),
                            ),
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
}

class GridFull extends StatefulWidget {
  const GridFull({required this.state});
  final DeckState state;
  @override
  State<GridFull> createState() => _GridFullState();
}

class _GridFullState extends State<GridFull> {
  bool _edit = false;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(24, 56, 24, 20),
    child: Row(
      children: [
        const Spacer(),
        AspectRatio(
          aspectRatio: 1,
          child: morph(
            'core-grid',
            CoreGrid(state: widget.state, edit: _edit || corePage(widget.state) == null),
            fit: BoxFit.fill,
          ),
        ),
        Expanded(
          child: Align(
            alignment: Alignment.bottomRight,
            child: FilledButton(
              onPressed: () => setState(() => _edit = !_edit),
              style: FilledButton.styleFrom(backgroundColor: _edit ? Colors.white : kTile, foregroundColor: _edit ? Colors.black : kText),
              child: Text(_edit ? 'Done' : 'Edit'),
            ),
          ),
        ),
      ],
    ),
  );
}
