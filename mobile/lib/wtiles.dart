// Widget-style tiles: the Apple-like faces of now playing, clock, weather
// and Control Center controls. Each adapts to its size class:
//   S = about 2×2 cells, M = wide (4×2), L = big (4×4).

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'expand.dart' show Look, MorphView;
import 'fullscreen.dart' show skyFor;
import 'theme.dart';
import 'tiles.dart' show EagerPan, tapSlopOf;
import 'feedback.dart';
import 'phone_media.dart' show micInputIcon;
import 'zoom_morph.dart' show SharedSlot, laidFor;

enum Size3 { s, m, l }

/// The size class of a widget laid out at [c].
Size3 sizeOf(BoxConstraints c) {
  final w = c.maxWidth, h = c.maxHeight;
  if (w > h * 1.45) return Size3.m;
  if (math.min(w, h) > 260) return Size3.l;
  return Size3.s;
}

/// Rebuilds [builder] at every minute boundary (or second, if [seconds]).
class Ticker extends StatefulWidget {
  const Ticker({super.key, required this.builder, this.seconds = false});
  final Widget Function(BuildContext, DateTime) builder;
  final bool seconds;
  @override
  State<Ticker> createState() => _TickerState();
}

class _TickerState extends State<Ticker> {
  Timer? _t;
  late DateTime _now = clockNow();

  @override
  void initState() {
    super.initState();
    _schedule();
  }

  void _schedule() {
    final n = clockNow();
    final wait = widget.seconds ? Duration(milliseconds: 1000 - n.millisecond) : Duration(seconds: 60 - n.second, milliseconds: -n.millisecond);
    _t = Timer(wait < const Duration(milliseconds: 20) ? const Duration(milliseconds: 20) : wait, () {
      if (!mounted) return;
      // Hidden (covered Home, closed menu): keep the time, skip the redraw;
      // showing again rebuilds with it.
      shownAt(context) ? setState(() => _now = clockNow()) : _now = clockNow();
      _schedule();
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.builder(context, _now);
}


// ---- clock ----------------------------------------------------------------------------------

class WClock extends StatelessWidget {
  const WClock({super.key, required this.state});
  final DeckState state;

  /// The clock widget is the first frame of its own opening morph
  /// (digital when medium/large, analog when small).
  @override
  Widget build(BuildContext context) =>
      LayoutBuilder(builder: (context, c) => MorphView.rest(kind: 'clock', state: state, look: Look.widget, size: c.biggest));
}

// ---- weather ------------------------------------------------------------------------------

class WWeather extends StatelessWidget {
  const WWeather({super.key, required this.state});
  final DeckState state;

  /// The weather widget is the first frame of its own opening morph.
  @override
  Widget build(BuildContext context) =>
      LayoutBuilder(builder: (context, c) => MorphView.rest(kind: 'weather', state: state, look: Look.widget, size: c.biggest));
}

// ---- now playing ---------------------------------------------------------------------------

/// A player id as a short app name: Windows gives app ids like
/// "SpotifyAB.SpotifyMusic_zpd…!Spotify" or "C:\\…\\chrome.exe".
String playerKey(String id) {
  // Windows store app: after the "!" ("…!Spotify", "…!Microsoft.ZuneMusic").
  if (id.contains('!')) return id.split('!').last.split('.').last;
  // Windows desktop app: the exe's name.
  var k = id.split(RegExp(r'[\\/]')).last;
  if (k.toLowerCase().endsWith('.exe')) return k.substring(0, k.length - 4);
  // Linux MPRIS: "firefox.instance_1_74" → "firefox".
  return k.split('.').first;
}


String playerName(String raw) => switch (playerKey(raw).toLowerCase()) {
  'cider' => 'Apple Music',
  'spotify' => 'Spotify',
  'firefox' => 'Firefox',
  'chromium' || 'chrome' => 'Chrome',
  'zen' => 'Zen',
  'brave' => 'Brave',
  'vlc' => 'VLC',
  'mpv' => 'mpv',
  _ => raw.isEmpty ? 'Player' : playerKey(raw)[0].toUpperCase() + playerKey(raw).substring(1),
};

String _t(int ms) {
  final s = ms ~/ 1000;
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

class WMusic extends StatefulWidget {
  const WMusic({super.key, required this.state, this.onSound, this.onQueue, this.artless = false, this.controls = true});
  final DeckState state;
  final VoidCallback? onSound, onQueue;

  /// Everything but the album art (the opening morph moves the art itself).
  final bool artless;

  /// Transport and progress (the opening morph moves those itself too).
  final bool controls;
  @override
  State<WMusic> createState() => _WMusicState();
}

class _WMusicState extends State<WMusic> {
  Color? _tint;
  String? _tintKey;

  DeckState get s => widget.state;

  void _sampleArt() {
    final key = s.nowPlaying?.artKey;
    if (key == _tintKey) return;
    _tintKey = key;
    final bytes = key == null ? null : s.art[key];
    if (bytes == null) {
      _tint = null;
      return;
    }
    artColor(key!, bytes).then((c) {
      if (mounted && _tintKey == key) setState(() => _tint = c);
    });
  }

  Widget _btn(IconData icon, VoidCallback onTap, double d, {double iconScale = 0.5, bool solid = false}) => _Press(
    label: musicButtonName(icon),
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: SizedBox.square(
      dimension: d,
      child: solid
          ? DecoratedBox(
              decoration: const BoxDecoration(color: Colors.white, shape: BoxShape.circle),
              child: Icon(icon, color: Colors.black, size: d * iconScale),
            )
          : Glass(
              shape: const CircleBorder(),
              child: Icon(icon, color: Colors.white, size: d * iconScale),
            ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    _sampleArt();
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    final img = bytes == null ? null : artImage(bytes);
    // Artless: leave the art's place empty (only when there is art to move).
    final bare = widget.artless && img != null;
    final playing = np?.playing ?? false;
    return LayoutBuilder(
      builder: (context, c) {
        final size = sizeOf(c);
        final pad = math.min(c.maxWidth, c.maxHeight) * (size == Size3.l ? 0.055 : 0.09);
        Widget transport(double d) => Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            _btn(Icons.skip_previous_rounded, () => s.media('Previous'), d * 0.82),
            SizedBox(width: d * 0.28),
            _btn(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), d, iconScale: 0.52, solid: true),
            SizedBox(width: d * 0.28),
            _btn(Icons.skip_next_rounded, () => s.media('Next'), d * 0.82),
          ],
        );
        final title = np?.title ?? 'Not playing';
        final artist = np == null ? 'Play something on your PC' : np.artist;
        switch (size) {
          case Size3.l:
            return Surface(
              image: bare ? null : img,
              bare: bare,
              rich: true,
              glow: img == null ? (_tint ?? W.indigo) : null,
              glowAt: const Alignment(-0.6, -1.2),
              glowSize: 1.4,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  if (img == null) Center(child: Icon(Icons.music_note_rounded, color: W.ink4, size: c.maxHeight * 0.2)),
                  // Legibility: shade at the top, deeper at the bottom.
                  const IgnorePointer(
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        gradient: LinearGradient(
                          begin: Alignment.topCenter,
                          end: Alignment.bottomCenter,
                          stops: [0, 0.28, 0.55, 1],
                          colors: [Color(0x66000000), Color(0x00000000), Color(0x1A000000), Color(0xD9000000)],
                        ),
                      ),
                    ),
                  ),
                  Padding(
                    padding: EdgeInsets.all(pad),
                    child: Column(
                      children: [
                        Row(
                          children: [
                            Flexible(
                              child: Glass(
                                child: Padding(
                                  padding: const EdgeInsets.fromLTRB(5, 5, 16, 5),
                                  child: Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      ClipOval(
                                        child: SizedBox.square(
                                          dimension: 34,
                                          child: img == null ? const ColoredBox(color: W.raised) : Image(image: img, fit: BoxFit.cover, gaplessPlayback: true),
                                        ),
                                      ),
                                      const SizedBox(width: 10),
                                      Flexible(
                                        child: Column(
                                          mainAxisSize: MainAxisSize.min,
                                          crossAxisAlignment: CrossAxisAlignment.start,
                                          children: [
                                            Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                                            Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: Colors.white70)),
                                          ],
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                              ),
                            ),
                            if (widget.onSound != null) ...[const SizedBox(width: 8), _btn(Icons.speaker_group_rounded, widget.onSound!, 44, iconScale: 0.44)],
                            if (widget.onQueue != null) ...[const SizedBox(width: 8), _btn(Icons.queue_music_rounded, widget.onQueue!, 44, iconScale: 0.46)],
                          ],
                        ),
                        const Spacer(),
                        if (widget.controls) ...[
                          if (np != null) ...[_Progress(state: s), SizedBox(height: pad * 0.9)],
                          transport(math.min(58, c.maxHeight * 0.16)),
                        ],
                      ],
                    ),
                  ),
                ],
              ),
            );
          case Size3.m:
            return Surface(
              rich: true,
              glow: _tint ?? W.indigo,
              glowAt: const Alignment(-1.2, 0),
              glowSize: 1.5,
              padding: EdgeInsets.all(pad),
              child: Row(
                children: [
                  AspectRatio(
                    aspectRatio: 1,
                    child: bare
                        ? const SizedBox.shrink()
                        : ClipRSuperellipse(
                      borderRadius: BorderRadius.circular(16),
                      child: img == null
                          ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4))
                          : Image(image: img, fit: BoxFit.cover, gaplessPlayback: true),
                    ),
                  ),
                  SizedBox(width: pad * 1.1),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        if (np != null) Text(playerName(np.player).toUpperCase(), style: W.eyebrow(10.5)),
                        const SizedBox(height: 4),
                        Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(16)),
                        Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(13)),
                        const Spacer(),
                        if (widget.controls) ...[
                          if (np != null) _Progress(state: s, times: false),
                          const SizedBox(height: 8),
                          transport(math.min(44, c.maxHeight * 0.24)),
                        ],
                      ],
                    ),
                  ),
                ],
              ),
            );
          case Size3.s:
            return Surface(
              image: bare ? null : img,
              bare: bare,
              rich: true,
              glow: img == null ? (_tint ?? W.indigo) : null,
              shade: img == null ? 0 : 0.25,
              padding: EdgeInsets.all(pad),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Align(alignment: Alignment.topRight, child: widget.controls ? _btn(playing ? Icons.pause_rounded : Icons.play_arrow_rounded, () => s.media('PlayPause'), 36, solid: true) : const SizedBox.square(dimension: 36)),
                  const Spacer(),
                  Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(13.5)),
                  Text(artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: Colors.white70)),
                ],
              ),
            );
        }
      },
    );
  }
}

/// Position and progress, advancing each second while playing (only this
/// repaints).
class _Progress extends StatefulWidget {
  const _Progress({required this.state, this.times = true});
  final DeckState state;
  final bool times;
  @override
  State<_Progress> createState() => _ProgressState();
}

class _ProgressState extends State<_Progress> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && shownAt(context) && (widget.state.nowPlaying?.playing ?? false)) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final np = widget.state.nowPlaying;
    final pos = np?.positionMs ?? 0, len = np?.lengthMs ?? 0;
    final f = len > 0 ? (pos / len).clamp(0.0, 1.0) : 0.0;
    final style = W.body(11.5, color: Colors.white70, weight: FontWeight.w500).copyWith(fontFeatures: const [FontFeature.tabularFigures()]);
    return RepaintBoundary(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.times) ...[
            Row(children: [Text(_t(pos), style: style), const Spacer(), Text('-${_t(math.max(0, len - pos))}', style: style)]),
            const SizedBox(height: 7),
          ],
          SizedBox(
            height: 4,
            child: LayoutBuilder(
              builder: (context, c) => Stack(
                children: [
                  Container(decoration: BoxDecoration(color: Colors.white24, borderRadius: BorderRadius.circular(2))),
                  AnimatedContainer(
                    duration: const Duration(milliseconds: 950),
                    width: c.maxWidth * f,
                    decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(2)),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

// ---- controls -------------------------------------------------------------------------------

/// What a music button does, for screen readers (null: not one).
String? musicButtonName(IconData icon) => switch (icon) {
  Icons.skip_previous_rounded => 'Previous track',
  Icons.skip_next_rounded => 'Next track',
  Icons.play_arrow_rounded => 'Play',
  Icons.pause_rounded => 'Pause',
  Icons.favorite_rounded => 'Unlike',
  Icons.favorite_border_rounded => 'Like',
  _ => null,
};

/// Scales down under the finger with a soft spring back.
class _Press extends StatefulWidget {
  const _Press({required this.child, this.onTap, this.label});
  final Widget child;
  final String? label;
  final VoidCallback? onTap;
  @override
  State<_Press> createState() => _PressState();
}

class _PressState extends State<_Press> {
  bool _down = false;
  @override
  Widget build(BuildContext context) => Semantics(
    label: widget.label,
    button: true,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: (_) => setState(() => _down = true),
      onTapUp: (_) => setState(() => _down = false),
      onTapCancel: () => setState(() => _down = false),
      onTap: widget.onTap,
      child: AnimatedScale(
        scale: _down ? 0.88 : 1,
        duration: _down ? W.quick : W.medium,
        curve: _down ? Curves.easeOut : W.spring,
        child: widget.child,
      ),
    ),
  );
}

/// A Control Center control: a circle (1×1) or a pill (wider), white when on.
/// [onColor] tints the icon when on (orange mic, red speaker…).
class WControl extends StatelessWidget {
  const WControl({super.key, required this.icon, required this.label, required this.on, required this.pressed, this.onColor = Colors.black, this.sub, this.round});
  final IconData icon;
  final String label;
  final String? sub;
  final bool on, pressed;
  final Color onColor;

  /// A circle (a 1×1 control); null = when the space is square.
  final bool? round;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final d = math.min(c.maxWidth, c.maxHeight);
      final round = this.round ?? (c.maxWidth - c.maxHeight).abs() < 4;
      final fg = on ? onColor : Colors.white;
      // A tall pill (e.g. 1x2 cells) is too narrow for icon + text side by
      // side: the label got squeezed to one letter. Stack them instead; the
      // 1.3 margin keeps near-square and wide shapes on the row layout.
      final tall = !round && c.maxHeight > c.maxWidth * 1.3;
      final labelColor = on ? Colors.black : W.ink;
      final subColor = on ? Colors.black54 : W.ink3;
      final body = AnimatedContainer(
        duration: W.medium,
        curve: W.ease,
        decoration: ShapeDecoration(
          shape: round ? const CircleBorder() : RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(d / 2)),
          gradient: on
              ? const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Colors.white, Color(0xFFE9E9EE)])
              : const LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)]),
          shadows: on ? [BoxShadow(color: Colors.white.withValues(alpha: 0.18), blurRadius: 18)] : const [],
        ),
        child: round
            ? Center(child: Icon(icon, color: fg, size: (d * 0.4).clamp(18, 40)))
            : tall
            ? Padding(
                padding: EdgeInsets.symmetric(horizontal: d * 0.12, vertical: d * 0.18),
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Icon(icon, color: fg, size: (d * 0.38).clamp(18, 34)),
                    SizedBox(height: d * 0.12),
                    // Two lines so "Push to talk"-style names wrap rather than vanish.
                    Text(label, maxLines: 2, textAlign: TextAlign.center, overflow: TextOverflow.ellipsis, style: W.title(14, color: labelColor)),
                    if (sub != null) Text(sub!, maxLines: 1, textAlign: TextAlign.center, overflow: TextOverflow.ellipsis, style: W.body(12, color: subColor)),
                  ],
                ),
              )
            : Padding(
                padding: EdgeInsets.symmetric(horizontal: d * 0.18),
                child: Row(
                  children: [
                    Icon(icon, color: fg, size: (d * 0.38).clamp(18, 34)),
                    SizedBox(width: d * 0.16),
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14, color: labelColor)),
                          if (sub != null) Text(sub!, maxLines: 1, style: W.body(12, color: subColor)),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
      );
      return AnimatedScale(
        scale: pressed ? 0.9 : 1,
        duration: pressed ? W.quick : W.medium,
        curve: pressed ? Curves.easeOut : W.spring,
        child: round ? Center(child: SizedBox.square(dimension: d, child: body)) : body,
      );
    },
  );
}

// ---- system stats ---------------------------------------------------------------------------

String _bytes(num n) {
  const u = ['B', 'KB', 'MB', 'GB'];
  var v = n.toDouble();
  var i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return '${v.toStringAsFixed(v < 10 && i > 0 ? 1 : 0)} ${u[i]}';
}

/// Colour for a temperature: cool blue → green → orange → red.
Color tempColor(double c) {
  const stops = [(35.0, Color(0xFF5AC8FA)), (55.0, W.green), (75.0, W.orange), (90.0, W.red)];
  if (c <= stops.first.$1) return stops.first.$2;
  for (var i = 1; i < stops.length; i++) {
    if (c <= stops[i].$1) {
      final (a, ca) = stops[i - 1];
      final (b, cb) = stops[i];
      return Color.lerp(ca, cb, (c - a) / (b - a))!;
    }
  }
  return stops.last.$2;
}

/// One stat's figures, whatever it measures.
class _Stat {
  _Stat({required this.label, this.value, this.unit = '', this.sub, this.frac, this.hist = const [], this.max = 100, this.color = W.green, this.rows = const [], this.bars = const []});
  final String label;
  final String? value; // null: not available on this PC
  final String unit;
  final String? sub;
  final double? frac; // 0..1 for the gauge
  final List<double> hist;
  final double max;
  final Color color;
  final List<(String, String, double, Color)> rows; // name, value, 0..1, colour
  final List<double> bars; // per-core loads 0..100
}

/// The style a stat shows in when you haven't picked one.
String defaultStatStyle(String metric) => switch (metric) {
  'cpu_temp' || 'fans' => 'gauge',
  'battery' || 'gpu' => 'number',
  _ => 'graph',
};

/// The ways a weather or music widget can look (view id, name, icon).
const weatherLooks = [
  ('weather', 'Now', Icons.wb_cloudy_rounded),
  ('sky', 'Sky', Icons.landscape_rounded),
  ('sun', 'Sunrise & sunset', Icons.wb_twilight_rounded),
  ('hourly', 'Hourly', Icons.schedule_rounded),
  ('week', 'Week', Icons.calendar_view_week_rounded),
  ('text', 'In words', Icons.notes_rounded),
];
const musicLooks = [
  ('player', 'Player', Icons.music_note_rounded),
  ('vinyl', 'Vinyl', Icons.album_rounded),
  ('visualizer', 'Visualizer', Icons.graphic_eq_rounded),
  ('lyrics', 'Lyrics', Icons.lyrics_rounded),
  ('upnext', 'Up next', Icons.queue_music_rounded),
];

/// A tile's look and the looks it can switch between (null: it has none).
(String, List<(String, String, IconData)>)? looksOf(String kind, String? metric) => switch (kind) {
  'Weather' => ('weather', weatherLooks),
  'WeatherView' => (metric ?? 'sky', weatherLooks),
  'NowPlaying' => ('player', musicLooks),
  'MusicView' => (metric ?? 'vinyl', musicLooks),
  _ => null,
};

/// Stat styles that make sense for [metric].
const statStyles = {'gauge': 'Gauge', 'graph': 'Graph', 'number': 'Number'};

/// CPU, memory, network, temperatures, GPU, fans, battery, cores: as a
/// gauge (dial with ticks), a graph (number + sparkline) or a big number.
class WStat extends StatelessWidget {
  const WStat({super.key, required this.metric, required this.label, required this.state, this.tileId});
  final String metric, label;
  final DeckState state;
  final String? tileId;

  _Stat _read() {
    final st = state.stats, se = state.sensors;
    final temps = ((se?['temps'] as List?) ?? const []).cast<Map>();
    double? maxOf(String g) {
      final v = temps.where((t) => t['group'] == g).map((t) => (t['value'] as num).toDouble());
      return v.isEmpty ? null : v.reduce(math.max);
    }

    switch (metric) {
      case 'cpu':
        if (st == null) return _Stat(label: 'CPU');
        final pct = (st['cpu_pct'] as num).toDouble();
        final t = maxOf('cpu') ?? (st['cpu_temp_c'] as num?)?.toDouble();
        return _Stat(
          label: 'CPU',
          value: '${pct.round()}',
          unit: '%',
          sub: t == null ? null : '${t.round()}°',
          frac: pct / 100,
          hist: state.cpuHistory,
          color: pct > 80 ? W.red : (pct > 50 ? W.orange : W.green),
        );
      case 'mem':
        if (st == null) return _Stat(label: 'Memory');
        final used = st['mem_used'] as num, total = st['mem_total'] as num;
        final pct = used / math.max(1, total) * 100;
        return _Stat(label: 'Memory', value: '${pct.round()}', unit: '%', sub: '${_bytes(used)} of ${_bytes(total)}', frac: pct / 100, hist: state.memHistory, color: W.purple);
      case 'net':
        if (st == null) return _Stat(label: 'Network');
        final parts = _bytes((st['net_rx_bps'] as num) + (st['net_tx_bps'] as num)).split(' ');
        final hist = state.netHistory;
        final mx = hist.isEmpty ? 1.0 : hist.reduce(math.max).clamp(1.0, double.infinity);
        return _Stat(
          label: 'Network',
          value: parts.first,
          unit: ' ${parts.last}/s',
          sub: '↓ ${_bytes(st['net_rx_bps'] as num)}/s  ↑ ${_bytes(st['net_tx_bps'] as num)}/s',
          frac: hist.isEmpty ? 0 : hist.last / mx,
          hist: hist,
          max: mx,
          color: W.teal,
        );
      case 'cpu_temp':
        final t = maxOf('cpu') ?? maxOf('core');
        if (t == null) return _Stat(label: 'CPU temp');
        return _Stat(label: 'CPU temp', value: '${t.round()}', unit: '°', sub: state.stats == null ? null : 'Load ${(state.stats!['cpu_pct'] as num).round()}%', frac: ((t - 20) / 80).clamp(0.0, 1.0), hist: state.cpuTempHistory, color: tempColor(t));
      case 'gpu':
        final gpus = ((state.hardware?['gpus'] as List?) ?? const []).cast<Map>();
        final g = se?['gpu'] as Map? ?? (gpus.isEmpty ? null : gpus.first['info'] as Map?);
        if (g == null) return _Stat(label: 'GPU');
        // Several GPUs (a hybrid laptop, two cards): a row each; a sleeping
        // dGPU says so instead of being woken for figures.
        final gpuRows = gpus.length < 2
            ? const <(String, String, double, Color)>[]
            : [
                for (final x in gpus)
                  () {
                    final i = (x['info'] as Map?) ?? const {};
                    final l = (i['load_pct'] as num?)?.toDouble();
                    final t = (i['temp_c'] as num?)?.toDouble();
                    final m = (i['mhz'] as num?)?.toDouble();
                    final asleep = x['asleep'] == true;
                    final val = asleep ? 'Asleep' : (l != null ? '${l.round()}%' : (t != null ? '${t.round()}°' : (m != null ? '${m.round()} MHz' : '–')));
                    return ('${i['name'] ?? 'GPU'}', val, asleep ? 0.0 : ((l ?? 0) / 100).clamp(0.0, 1.0).toDouble(), asleep ? W.ink3 : (t != null ? tempColor(t) : W.indigo));
                  }(),
              ];
        final load = (g['load_pct'] as num?)?.toDouble(), temp = (g['temp_c'] as num?)?.toDouble(), mhz = (g['mhz'] as num?)?.toDouble();
        final vram = g['vram_total'] == null ? null : '${_bytes(g['vram_used'] ?? 0)} of ${_bytes(g['vram_total'])}';
        final subs = [if (load != null && temp != null) '${temp.round()}°', ?vram, if (g['power_w'] != null) '${(g['power_w'] as num).round()} W', if (load == null && mhz != null && temp != null) '${mhz.round()} MHz'];
        final (v, u, f) = load != null
            ? ('${load.round()}', '%', load / 100)
            : temp != null
            ? ('${temp.round()}', '°', ((temp - 20) / 80).clamp(0.0, 1.0))
            : ('${mhz?.round() ?? '–'}', ' MHz', ((mhz ?? 0) / 1600).clamp(0.0, 1.0));
        return _Stat(
          label: '${g['name'] ?? 'GPU'}',
          value: v,
          unit: u,
          sub: subs.isEmpty ? null : subs.join('  ·  '),
          frac: f,
          hist: state.gpuHistory,
          max: load != null ? 100 : (temp != null ? 100 : math.max(1600, state.gpuHistory.fold(0.0, math.max))),
          color: temp != null ? tempColor(temp) : W.indigo,
          rows: gpuRows,
        );
      case 'fans':
        final fans = ((se?['fans'] as List?) ?? const []).cast<Map>();
        if (fans.isEmpty) return _Stat(label: 'Fans');
        final top = fans.map((f) => (f['value'] as num).toDouble()).reduce(math.max);
        return _Stat(
          label: fans.length == 1 ? '${fans.first['label']}' : 'Fans',
          value: '${top.round()}',
          unit: ' rpm',
          frac: (top / 6000).clamp(0.0, 1.0),
          color: W.teal,
          rows: [for (final f in fans) ('${f['label']}', '${(f['value'] as num).round()} rpm', ((f['value'] as num) / 6000).clamp(0.0, 1.0).toDouble(), W.teal)],
        );
      case 'battery':
        final power = ((state.hardware?['power'] as List?) ?? const []).cast<Map>();
        final ups = power.where((p) => p['kind'] == 'ups').toList();
        // A desktop on a UPS: the UPS is the battery.
        final b = se?['battery'] as Map? ?? (ups.isEmpty ? null : {'pct': ups.first['pct'], 'charging': ups.first['plugged'], 'power_w': ups.first['power_w']});
        if (b == null) return _Stat(label: 'Battery');
        // Two batteries, or a battery and a UPS: a row each.
        final powerRows = power.length < 2
            ? const <(String, String, double, Color)>[]
            : [
                for (final p in power)
                  (
                    '${p['name']}',
                    '${(p['pct'] as num).round()}%',
                    ((p['pct'] as num) / 100).clamp(0.0, 1.0).toDouble(),
                    p['charging'] == true ? W.green : ((p['pct'] as num) < 20 ? W.red : W.green),
                  ),
              ];
        final pct = (b['pct'] as num).toDouble();
        final charging = b['charging'] == true;
        final w = (b['power_w'] as num?)?.toDouble();
        return _Stat(
          label: charging ? 'Battery · charging' : 'Battery',
          value: '${pct.round()}',
          unit: '%',
          sub: w == null ? null : '${w.toStringAsFixed(1)} W',
          frac: pct / 100,
          color: charging ? W.green : (pct < 20 ? W.red : (pct < 40 ? W.orange : W.green)),
          rows: powerRows,
        );
      case 'cores':
        if (st == null) return _Stat(label: 'CPU cores');
        final cores = ((st['per_core_pct'] as List?) ?? const []).map((v) => (v as num).toDouble()).toList();
        final avg = cores.isEmpty ? 0.0 : cores.reduce((a, b) => a + b) / cores.length;
        final mhz = (se?['cpu_mhz'] as num?)?.toDouble();
        return _Stat(
          label: 'CPU cores',
          value: '${avg.round()}',
          unit: '%',
          sub: [ '${cores.length} threads', if (mhz != null) '${(mhz / 1000).toStringAsFixed(1)} GHz'].join('  ·  '),
          frac: avg / 100,
          hist: state.cpuHistory,
          color: avg > 80 ? W.red : (avg > 50 ? W.orange : W.green),
          bars: cores,
        );
      case 'temps':
        if (temps.isEmpty) return _Stat(label: 'Temperatures');
        final hot = temps.map((t) => (t['value'] as num).toDouble()).reduce(math.max);
        final shown = [...temps]..sort((a, b) => _rank(a['group']).compareTo(_rank(b['group'])));
        return _Stat(
          label: 'Temperatures',
          value: '${hot.round()}',
          unit: '°',
          frac: ((hot - 20) / 80).clamp(0.0, 1.0),
          color: tempColor(hot),
          rows: [
            for (final t in shown.where((t) => t['group'] != 'core'))
              ('${t['label']}', '${(t['value'] as num).round()}°', (((t['value'] as num) - 20) / 80).clamp(0.0, 1.0).toDouble(), tempColor((t['value'] as num).toDouble())),
          ],
        );
    }
    return _Stat(label: label.isEmpty ? metric : label);
  }

  static int _rank(Object? g) => const ['cpu', 'gpu', 'disk', 'board', 'other'].indexOf('$g').abs();

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([state.statsTick, state]),
    builder: (context, _) {
      final m = _read();
      final style = state.tileStyle(tileId ?? '', defaultStatStyle(metric));
      return LayoutBuilder(
        builder: (context, c) {
          // Its steps by the locked size while a card grows (see LayoutLock).
          final lk = laidFor(context, c);
          final short = lk.height < 110;
          final pad = math.min(c.maxWidth, c.maxHeight) * (short ? 0.2 : 0.11);
          if (m.value == null) {
            return Surface(
              padding: EdgeInsets.all(pad),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(m.label.toUpperCase(), style: W.eyebrow(11)),
                  const Spacer(),
                  Text(state.stats == null && state.sensors == null ? 'Waiting for the PC…' : 'Not available on ${state.host ?? 'this PC'}', style: W.body(12.5, color: W.ink3)),
                ],
              ),
            );
          }
          final span = TextSpan(
            children: [
              TextSpan(text: m.value, style: W.display(short ? 34 : (c.maxHeight * 0.3).clamp(36, 72))),
              TextSpan(text: m.unit, style: W.display(short ? 16 : 22, color: W.ink3, weight: FontWeight.w400)),
            ],
          );
          // (One number while a card hands over between a short layout and
          // a tall one, where it sits elsewhere: see SharedSlot.)
          final number = FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: SharedSlot(tag: 'number', span: span, child: Text.rich(span)),
          );
          if (short) {
            // Short tiles: the history runs faintly behind the number.
            return Surface(
              glow: m.color,
              glowAt: const Alignment(-1.3, 0),
              glowStrength: 0.45,
              child: Stack(
                children: [
                  if (m.hist.length > 1 && style == 'graph')
                    Positioned.fill(top: c.maxHeight * 0.35, child: Opacity(opacity: 0.55, child: CustomPaint(painter: _Spark(m.hist, m.max, m.color)))),
                  Padding(
                    padding: EdgeInsets.symmetric(horizontal: pad, vertical: 8),
                    child: Row(
                      children: [
                        Expanded(child: Text(m.label.split(' · ').first.toUpperCase(), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(10.5))),
                        const SizedBox(width: 8),
                        Flexible(child: number),
                      ],
                    ),
                  ),
                ],
              ),
            );
          }
          final head = Row(
            children: [
              Expanded(child: Text(m.label.toUpperCase(), maxLines: 1, overflow: TextOverflow.ellipsis, style: W.eyebrow(11))),
              // (Opening as a card, the open layout brings it in.)
              if (m.sub != null && style != 'number' && lk.width > 230)
                Text(m.sub!, style: W.body(11.5, color: W.ink3)),
            ],
          );
          switch (style) {
            case 'gauge':
              return Surface(
                glow: m.color,
                glowAt: const Alignment(0, 1.5),
                glowSize: 1.1,
                glowStrength: 0.7,
                padding: EdgeInsets.all(pad),
                child: Column(
                  children: [
                    head,
                    Expanded(
                      child: Stack(
                        alignment: Alignment.center,
                        children: [
                          Positioned.fill(child: CustomPaint(painter: _Gauge(m.frac ?? 0, m.color))),
                          // Inside the ring, a little below centre (the dial's centre is low).
                          Align(
                            alignment: const Alignment(0, 0.22),
                            child: FractionallySizedBox(widthFactor: 0.46, heightFactor: 0.3, child: Center(child: number)),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              );
            case 'number':
              return Surface(
                glow: m.color,
                glowAt: const Alignment(-1, 1.4),
                glowSize: 1.2,
                glowStrength: 0.8,
                padding: EdgeInsets.all(pad),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(m.label.toUpperCase(), style: W.eyebrow(11)),
                    const Spacer(),
                    SizedBox(height: c.maxHeight * 0.42, width: double.infinity, child: FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.bottomLeft, child: number)),
                    if (m.sub != null) Text(m.sub!, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12.5, color: W.ink2)),
                  ],
                ),
              );
          }
          // Graph: rows (temps, fans), per-core bars, or a sparkline.
          final wide = lk.width > lk.height * 1.45;
          Widget body;
          if (m.rows.isNotEmpty && (wide || lk.height > 220)) {
            final cols = wide && m.rows.length > 4 ? 2 : 1;
            final perCol = (m.rows.length / cols).ceil();
            body = Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                for (var k = 0; k < cols; k++) ...[
                  if (k > 0) SizedBox(width: pad),
                  Expanded(
                    child: Column(
                      children: [
                        for (final r in m.rows.skip(k * perCol).take(perCol)) _MeterRow(r.$1, r.$2, r.$3, r.$4),
                      ],
                    ),
                  ),
                ],
              ],
            );
          } else if (m.bars.isNotEmpty) {
            body = Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(child: CustomPaint(painter: _Bars(m.bars), child: const SizedBox.expand())),
                const SizedBox(height: 6),
                number,
              ],
            );
          } else {
            return Surface(
              glow: m.color,
              glowAt: const Alignment(0, 1.6),
              glowSize: 1.2,
              glowStrength: 0.55,
              child: Stack(
                children: [
                  if (m.hist.length > 1)
                    Positioned.fill(top: c.maxHeight * 0.2, bottom: c.maxHeight * 0.42, child: CustomPaint(painter: _Spark(m.hist, m.max, m.color))),
                  Padding(
                    padding: EdgeInsets.all(pad),
                    child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [head, const Spacer(), number]),
                  ),
                ],
              ),
            );
          }
          return Surface(
            glow: m.color,
            glowAt: const Alignment(0, 1.6),
            glowSize: 1.2,
            glowStrength: 0.45,
            padding: EdgeInsets.all(pad),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [head, SizedBox(height: pad * 0.6), Expanded(child: ClipRect(child: body))],
            ),
          );
        },
      );
    },
  );
}

/// A labelled meter: name, value, and a thin bar.
class _MeterRow extends StatelessWidget {
  const _MeterRow(this.name, this.value, this.frac, this.color);
  final String name, value;
  final double frac;
  final Color color;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 7),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12.5, color: W.ink2))),
            Text(value, style: W.body(12.5, color: W.ink, weight: FontWeight.w600).copyWith(fontFeatures: const [FontFeature.tabularFigures()])),
          ],
        ),
        const SizedBox(height: 3),
        ClipRRect(
          borderRadius: BorderRadius.circular(2),
          child: SizedBox(
            height: 3,
            child: Stack(
              children: [
                const Positioned.fill(child: ColoredBox(color: W.row)),
                FractionallySizedBox(widthFactor: frac.clamp(0.0, 1.0), child: ColoredBox(color: color)),
              ],
            ),
          ),
        ),
      ],
    ),
  );
}

/// The dial: a 260° arc of ticks, lit up to the value, with a needle.
class _Gauge extends CustomPainter {
  _Gauge(this.frac, this.color);
  final double frac;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width / 2, size.height * 0.56);
    final r = math.min(size.width / 2, size.height * 0.56) * 0.98;
    const start = math.pi * 0.78, sweep = math.pi * 1.44;
    const n = 48;
    final lit = (frac.clamp(0.0, 1.0) * n).round();
    for (var i = 0; i <= n; i++) {
      final a = start + sweep * i / n;
      final dir = Offset(math.cos(a), math.sin(a));
      final major = i % 6 == 0;
      final on = i <= lit && frac > 0;
      canvas.drawLine(
        c + dir * r * (major ? 0.8 : 0.85),
        c + dir * r,
        Paint()
          ..strokeWidth = major ? 2.2 : 1.4
          ..strokeCap = StrokeCap.round
          ..color = on ? Color.lerp(color.withValues(alpha: 0.55), color, i / n)! : Colors.white.withValues(alpha: 0.16),
      );
    }
    // Needle.
    final a = start + sweep * frac.clamp(0.0, 1.0);
    final dir = Offset(math.cos(a), math.sin(a));
    canvas.drawLine(
      c + dir * r * 0.62,
      c + dir * r * 1.02,
      Paint()
        ..strokeWidth = 2
        ..strokeCap = StrokeCap.round
        ..color = Colors.white,
    );
    canvas.drawCircle(c + dir * r * 1.02, 2.6, Paint()..color = Colors.white);
  }

  @override
  bool shouldRepaint(_Gauge old) => old.frac != frac || old.color != color;
}

/// Per-core load as a row of slim bars.
class _Bars extends CustomPainter {
  _Bars(this.loads);
  final List<double> loads;

  @override
  void paint(Canvas canvas, Size size) {
    if (loads.isEmpty) return;
    final gap = 3.0;
    final w = (size.width - gap * (loads.length - 1)) / loads.length;
    for (var i = 0; i < loads.length; i++) {
      final x = i * (w + gap);
      final rr = RRect.fromRectAndRadius(Rect.fromLTWH(x, 0, w, size.height), Radius.circular(w / 2));
      canvas.drawRRect(rr, Paint()..color = W.row);
      final h = size.height * (loads[i] / 100).clamp(0.03, 1.0);
      final v = loads[i];
      canvas.drawRRect(
        RRect.fromRectAndRadius(Rect.fromLTWH(x, size.height - h, w, h), Radius.circular(w / 2)),
        Paint()..color = v > 80 ? W.red : (v > 50 ? W.orange : W.green),
      );
    }
  }

  @override
  bool shouldRepaint(_Bars old) => true;
}

class _Spark extends CustomPainter {
  _Spark(this.values, this.max, this.color);
  final List<double> values;
  final double max;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    // A smooth curve (midpoint quadratic), not a zig-zag.
    Offset at(int i) => Offset(size.width * i / (values.length - 1), size.height * (1 - (values[i] / max).clamp(0.0, 1.0) * 0.8));
    final path = Path()..moveTo(at(0).dx, at(0).dy);
    for (var i = 1; i < values.length; i++) {
      final a = at(i - 1), b = at(i);
      final m = (a + b) / 2;
      path.quadraticBezierTo(a.dx, a.dy, m.dx, m.dy);
      if (i == values.length - 1) path.lineTo(b.dx, b.dy);
    }
    final fill = Path.from(path)
      ..lineTo(size.width, size.height)
      ..lineTo(0, size.height)
      ..close();
    canvas.drawPath(
      fill,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [color.withValues(alpha: 0.32), color.withValues(alpha: 0)],
        ).createShader(Offset.zero & size),
    );
    canvas.drawPath(
      path,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..strokeCap = StrokeCap.round,
    );
    final end = at(values.length - 1);
    canvas.drawCircle(end, 3.5, Paint()..color = color);
    canvas.drawCircle(end, 7, Paint()..color = color.withValues(alpha: 0.25));
  }

  @override
  bool shouldRepaint(covariant _Spark old) => true;
}

// ---- canvas -----------------------------------------------------------------------------------

/// The "Dynamic wallpaper" canvas: very dark, softly lit by the album art's
/// colour while music plays, else by the sky. Colour changes cross-fade.
class Wallpaper extends StatefulWidget {
  const Wallpaper({super.key, required this.state});
  final DeckState state;
  @override
  State<Wallpaper> createState() => _WallpaperState();
}

class _WallpaperState extends State<Wallpaper> {
  Color? _art;
  String? _key;

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final np = s.nowPlaying;
    final key = (np?.playing ?? false) ? np?.artKey : null;
    if (key != _key) {
      _key = key;
      final bytes = key == null ? null : s.art[key];
      if (bytes == null) {
        _art = null;
      } else {
        artColor(key!, bytes).then((c) {
          if (mounted && _key == key) setState(() => _art = c);
        });
      }
    }
    final sky = skyFor(s.weather);
    final a = _art ?? sky[0], b = _art == null ? sky[1] : HSLColor.fromColor(_art!).withHue((HSLColor.fromColor(_art!).hue + 40) % 360).toColor();
    return TweenAnimationBuilder<Color?>(
      tween: ColorTween(end: a),
      duration: const Duration(milliseconds: 1600),
      curve: Curves.easeInOut,
      builder: (context, ca, _) => TweenAnimationBuilder<Color?>(
        tween: ColorTween(end: b),
        duration: const Duration(milliseconds: 1600),
        curve: Curves.easeInOut,
        builder: (context, cb, _) => DecoratedBox(
          decoration: const BoxDecoration(color: Colors.black),
          child: Stack(
            fit: StackFit.expand,
            children: [
              DecoratedBox(
                decoration: BoxDecoration(
                  gradient: RadialGradient(
                    center: const Alignment(-0.9, -1.1),
                    radius: 1.3,
                    colors: [(ca ?? a).withValues(alpha: 0.34), (ca ?? a).withValues(alpha: 0)],
                  ),
                ),
              ),
              DecoratedBox(
                decoration: BoxDecoration(
                  gradient: RadialGradient(
                    center: const Alignment(1, 1.2),
                    radius: 1.2,
                    colors: [(cb ?? b).withValues(alpha: 0.26), (cb ?? b).withValues(alpha: 0)],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

// ---- mic / speaker -----------------------------------------------------------------------------

/// The PC audio target a control drives (mic → the default input;
/// volume/speakers → the default output); null otherwise.
String? audioTarget(String? icon, [String label = '']) {
  // A tile with an icon is what its icon says: app toggles (an OBS source
  // "Show Mic/Aux", a scene "Desktop sound", Discord's own mute) carry
  // their own icons and must not turn into the PC mic by name.
  final i = icon ?? '';
  if (i.isNotEmpty) {
    if (i.startsWith('mic')) return 'in:default';
    if (i.startsWith('volume') || i.startsWith('speaker') || i.startsWith('headphones')) return 'out:default';
    return null;
  }
  // No icon (hand-made tiles): only the name says what it drives.
  final l = label.toLowerCase();
  if (l.contains('mic') || l.contains('input')) return 'in:default';
  if (l.contains('volume') || l.contains('speaker') || l.contains('headphones') || l.contains('output') || l.contains('sound')) return 'out:default';
  return null;
}

/// The Microphone / Speaker control. It adapts to its size:
///   • 1×1: a round button: tap = mute on/off, hold = push to talk (or
///     push to mute while live).
///   • wide: the button on the left, a volume rail you slide on the right.
///   • tall / large: a volume rail with the button at its foot.
/// Sliding only changes the volume. While you slide or hold, an audio
/// overlay opens beside it (devices, the app mixer, phone audio toggles)
/// and stays 3 s after you let go.
class WAudioControl extends StatefulWidget {
  const WAudioControl({super.key, required this.state, required this.target, required this.label, required this.round});
  final DeckState state;
  final String target; // in:default | out:default
  final String label;
  final bool round;
  @override
  State<WAudioControl> createState() => _WAudioControlState();
}

class _WAudioControlState extends State<WAudioControl> {
  DeckState get s => widget.state;
  bool get _input => widget.target.startsWith('in:');
  AudioStream? get _stream => (_input ? s.audio.inputs : s.audio.outputs).where((o) => o.isDefault).firstOrNull;

  bool _pressing = false, _holding = false, _sliding = false;
  double? _vol; // shown instead of the PC's value while sliding, and until the PC catches up
  DateTime _sent = DateTime(0), _released = DateTime(0);
  Timer? _holdT, _longT;
  double _moved = 0; // finger travel on the rail this touch
  Offset _btnAt = Offset.zero;
  bool? _wasMuted; // before a hold flipped it

  @override
  void initState() {
    super.initState();
    s.addListener(_settle);
  }

  @override
  void dispose() {
    s.removeListener(_settle);
    _holdT?.cancel();
    _longT?.cancel();
    if (_holding) _unhold(); // never leave it flipped
    AudioOverlay.release(this);
    super.dispose();
  }

  /// After a slide, keep showing our value until the PC reports it (no
  /// jumping back to the stale values still in flight), or 1.5 s.
  void _settle() {
    final v = _vol;
    if (v == null || _sliding) return;
    final pc = _stream?.volume;
    if ((pc != null && (pc - v).abs() < 0.015) || DateTime.now().difference(_released) > const Duration(milliseconds: 1500)) {
      if (mounted) setState(() => _vol = null);
    }
  }

  void _flip() {
    final st = _stream;
    if (st != null) s.setMute(widget.target, !st.mute);
  }

  /// The end of a hold: back to how it was before, whatever the PC has told
  /// us since (its word on the flip may still be on the way).
  void _unhold() {
    final was = _wasMuted;
    _wasMuted = null;
    if (was != null) s.setMute(widget.target, was, release: true);
  }

  void _overlay() => AudioOverlay.show(context, this, s, _input);

  // The button: tap toggles, hold pushes.
  void _btnDown(PointerDownEvent e) {
    _btnAt = e.position;
    _holdT?.cancel();
    setState(() => _pressing = true);
    Fb.click();
    _holdT = Timer(const Duration(milliseconds: 350), () {
      if (!mounted || !_pressing) return;
      _holding = true;
      Fb.bump();
      _wasMuted = _stream?.mute;
      _flip(); // push to talk / push to mute
      setState(() {});
    });
  }

  // A page swipe that began here is neither.
  void _btnMove(PointerMoveEvent e) {
    if (!_pressing || _holding || (e.position - _btnAt).distance <= tapSlopOf(context)) return;
    _holdT?.cancel();
    setState(() => _pressing = false);
  }

  void _btnUp(PointerEvent e) {
    if (!mounted) return; // [dispose] ended it
    _holdT?.cancel();
    if (_holding) {
      _unhold();
    } else if (e is PointerUpEvent && _pressing) {
      _flip(); // a tap: toggle
    }
    setState(() => _pressing = _holding = false);
  }

  // The rail: sliding sets the volume (relative, like Control Center).
  void _slide(double delta, double length) {
    // Relative to the PC's volume: until that's known, a slide would start
    // from 0 and silence the device.
    final start = _vol ?? _stream?.volume;
    if (start == null) return;
    final v = (start + delta / length).clamp(0.0, 1.0);
    _moved += delta.abs();
    if (_moved < 6) return; // still: maybe a long-press (the panel)
    if (!_sliding) {
      _sliding = true;
      _longT?.cancel();
      Fb.tick();
    }
    setState(() => _vol = v);
    Fb.slide(v);
    final now = DateTime.now();
    if (now.difference(_sent).inMilliseconds > 40) {
      _sent = now;
      s.setVolume(widget.target, v);
    }
  }

  void _slideEnd() {
    Fb.slideEnd();
    // Only a touch that slid sends (not a tap or hold the rail let go of).
    if (_sliding && _vol != null) s.setVolume(widget.target, _vol!);
    if (mounted) setState(() => _sliding = false);
    _released = DateTime.now();
    _longT?.cancel();
    Timer(const Duration(milliseconds: 1600), _settle);
  }

  // A long-press on the rail (held still) opens the panel: devices, mixer, phone audio.
  void _railDown(PointerDownEvent e) {
    _moved = 0;
    _longT?.cancel();
    _longT = Timer(const Duration(milliseconds: 450), () {
      if (!mounted || _sliding || _moved >= 6) return;
      Fb.click();
      _overlay();
    });
  }

  Widget _rail({required bool vertical, required Widget child}) => LayoutBuilder(
    builder: (context, c) => Listener(
      onPointerDown: _railDown,
      onPointerUp: (_) => _longT?.cancel(),
      onPointerCancel: (_) => _longT?.cancel(),
      child: RawGestureDetector(
      behavior: HitTestBehavior.opaque,
      gestures: {
        EagerPan: GestureRecognizerFactoryWithHandlers<EagerPan>(EagerPan.new, (r) {
          r
            ..onUpdate = ((d) => _slide(vertical ? -d.delta.dy : d.delta.dx, vertical ? c.maxHeight : c.maxWidth))
            ..onEnd = ((_) => _slideEnd())
            ..onCancel = _slideEnd;
        }),
      },
      child: child,
    ),
    ),
  );

  Widget _button(double d, bool muted) {
    final icon = _input ? (muted ? Icons.mic_off_rounded : Icons.mic_rounded) : (muted ? Icons.volume_off_rounded : Icons.volume_up_rounded);
    final on = muted || _holding;
    return Listener(
      onPointerDown: _btnDown,
      onPointerMove: _btnMove,
      onPointerUp: _btnUp,
      onPointerCancel: _btnUp,
      child: AnimatedScale(
        scale: _pressing ? 0.9 : 1,
        duration: _pressing ? W.quick : W.medium,
        curve: _pressing ? Curves.easeOut : W.spring,
        child: AnimatedContainer(
          duration: W.medium,
          curve: Curves.linear,
          width: d,
          height: d,
          decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: on ? Colors.white : const Color(0xFF2C2C30),
                  boxShadow: on ? [BoxShadow(color: Colors.white.withValues(alpha: 0.18), blurRadius: 16)] : const [],
                ),
          child: Icon(
            icon,
            size: d * 0.44,
            color: on ? (muted ? (_input ? W.orange : W.red) : Colors.black) : Colors.white,
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final st = _stream;
    final muted = st?.mute ?? false;
    final vol = (_vol ?? st?.volume ?? 0).clamp(0.0, 1.0);
    String level(double v) => '${(v.clamp(0.0, 1.0) * 100).round()}%';
    void step(double by) {
      if (st != null) s.setVolume(widget.target, (vol + by).clamp(0.0, 1.0));
    }

    return Semantics(
      label: widget.label,
      button: true,
      toggled: muted,
      hint: muted ? 'Muted' : null,
      onTap: () {
        Fb.click();
        _flip();
      },
      slider: !widget.round,
      value: widget.round ? null : level(vol),
      increasedValue: widget.round ? null : level(vol + 0.05),
      decreasedValue: widget.round ? null : level(vol - 0.05),
      onIncrease: widget.round ? null : () => step(0.05),
      onDecrease: widget.round ? null : () => step(-0.05),
      excludeSemantics: true,
      child: LayoutBuilder(
        builder: (context, c) {
          final w = c.maxWidth, h = c.maxHeight;
          if (widget.round) return Center(child: _button(math.min(w, h), muted));
          final vertical = h > w * 1.15;
          final fill = muted ? Colors.white.withValues(alpha: 0.32) : Colors.white;
          final pct = Text('${(vol * 100).round()}%', style: W.body(12, color: W.ink2, weight: FontWeight.w600).copyWith(fontFeatures: const [FontFeature.tabularFigures()]));
          if (vertical) {
            final d = w * 0.7;
            return ClipRSuperellipse(
              borderRadius: BorderRadius.circular(w / 2),
              child: Stack(
                children: [
                  Positioned.fill(
                    child: _rail(
                      vertical: true,
                      child: Stack(
                        children: [
                          const Positioned.fill(child: ColoredBox(color: W.control)),
                          Align(
                            alignment: Alignment.bottomCenter,
                            child: FractionallySizedBox(heightFactor: vol, widthFactor: 1, child: ColoredBox(color: fill)),
                          ),
                          Positioned(top: 10, left: 0, right: 0, child: Center(child: DefaultTextStyle.merge(style: TextStyle(color: vol > 0.92 ? Colors.black54 : W.ink2), child: pct))),
                        ],
                      ),
                    ),
                  ),
                  Positioned(
                    left: (w - d) / 2,
                    bottom: (w - d) / 2,
                    child: _button(d, muted),
                  ),
                ],
              ),
            );
          }
          // Wide: button | rail.
          final d = h * 0.78;
          return ClipRSuperellipse(
            borderRadius: BorderRadius.circular(h / 2),
            child: Stack(
              children: [
                const Positioned.fill(child: ColoredBox(color: W.control)),
                Positioned(
                  left: 0,
                  top: 0,
                  bottom: 0,
                  width: d + (h - d) / 2 + (w - d - (h - d)) * vol,
                  child: ColoredBox(color: fill.withValues(alpha: muted ? 0.2 : 0.9)),
                ),
                Positioned(left: h, right: 0, top: 0, bottom: 0, child: _rail(vertical: false, child: Align(alignment: const Alignment(0.85, 0), child: pct))),
                Positioned(left: (h - d) / 2, top: (h - d) / 2, child: _button(d, muted)),
              ],
            ),
          );
        },
      ),
    );
  }
}

/// The overlay beside an audio control: devices, the app mixer and the
/// phone-audio toggles. Opens while a control is used; fades 3 s after the
/// last touch (on the control or in the overlay).
abstract final class AudioOverlay {
  static OverlayEntry? _entry;
  static Object? _owner;
  static final _visible = ValueNotifier<bool>(false);

  /// Opens the panel beside [context]'s control. It stays until a tap
  /// outside it, the screensaver, a page change… ([dismiss]).
  static void show(BuildContext context, Object owner, DeckState s, bool input) {
    if (_entry != null && _owner == owner) return;
    _remove();
    _owner = owner;
    final box = context.findRenderObject() as RenderBox?;
    if (box == null) return;
    final at = box.localToGlobal(Offset.zero) & box.size;
    _entry = OverlayEntry(builder: (context) => _AudioPanel(at: at, state: s, input: input, visible: _visible, onTouch: () {}));
    Overlay.of(context).insert(_entry!);
    _visible.value = true;
  }

  static bool get open => _entry != null;

  /// Fades the panel out (anything else happening closes it).
  static void dismiss() {
    if (_entry == null || !_visible.value) return;
    _visible.value = false;
    final e = _entry;
    Timer(const Duration(milliseconds: 260), () {
      if (_entry == e && !_visible.value) _remove();
    });
  }

  static void release(Object owner) {
    if (_owner == owner) _remove();
  }

  static void _remove() {
    _entry?.remove();
    _entry = null;
    _owner = null;
    _visible.value = false;
  }
}

class _AudioPanel extends StatelessWidget {
  const _AudioPanel({required this.at, required this.state, required this.input, required this.visible, required this.onTouch});
  final Rect at;
  final DeckState state;
  final bool input;
  final ValueNotifier<bool> visible;
  final VoidCallback onTouch;

  @override
  Widget build(BuildContext context) {
    final screen = MediaQuery.sizeOf(context);
    const w = 300.0;
    final right = at.right + 12 + w <= screen.width - 8;
    final left = right ? at.right + 12 : math.max(8.0, at.left - 12 - w);
    return Stack(
      children: [
        // Outside the panel: any touch closes it (and does nothing else).
        Positioned.fill(
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapDown: (_) => AudioOverlay.dismiss(),
            onPanStart: (_) => AudioOverlay.dismiss(),
          ),
        ),
        Positioned(
      left: left,
      top: 12,
      bottom: 12,
      width: w,
      child: Align(
        alignment: Alignment((at.center.dy / screen.height) * 2 - 1, 0) * 0 + Alignment(0, ((at.center.dy / screen.height) * 2 - 1).clamp(-1.0, 1.0)),
        child: ValueListenableBuilder<bool>(
          valueListenable: visible,
          builder: (context, on, child) => AnimatedOpacity(
            opacity: on ? 1 : 0,
            duration: const Duration(milliseconds: 240),
            child: AnimatedScale(scale: on ? 1 : 0.96, duration: const Duration(milliseconds: 240), curve: W.ease, child: child),
          ),
          child: Listener(
            onPointerDown: (_) => onTouch(),
            onPointerMove: (_) => onTouch(),
            child: Material(
              type: MaterialType.transparency,
              child: Container(
                constraints: BoxConstraints(maxHeight: screen.height - 24),
                decoration: ShapeDecoration(
                  color: const Color(0xF2202023),
                  shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(24), side: const BorderSide(color: W.hairline)),
                  shadows: const [BoxShadow(color: Color(0x99000000), blurRadius: 30, offset: Offset(0, 10))],
                ),
                child: ListenableBuilder(
                  listenable: state,
                  builder: (context, _) {
                    final devices = input ? state.audio.inputs : state.audio.outputs;
                    final m = state.phoneMedia;
                    return ListView(
                      shrinkWrap: true,
                      padding: const EdgeInsets.symmetric(vertical: 10),
                      children: [
                        _head(input ? 'MICROPHONE' : 'PLAY ON'),
                        for (final d in devices)
                          _row(
                            icon: input ? Icons.mic_rounded : (d.label.toLowerCase().contains('head') ? Icons.headphones_rounded : Icons.speaker_rounded),
                            title: d.label,
                            trailing: d.isDefault ? const Icon(Icons.check_rounded, size: 18, color: W.blue) : null,
                            onTap: () => state.setDefaultAudio(d.id),
                          ),
                        if (!input && state.audio.apps.isNotEmpty) ...[
                          _head('APPS'),
                          for (final a in state.audio.apps) _AppVolume(state: state, stream: a),
                        ],
                        _head('PHONE'),
                        _row(
                          icon: Icons.speaker_phone_rounded,
                          title: 'PC audio on this phone',
                          trailing: Icon(m.pcAudio ? Icons.toggle_on_rounded : Icons.toggle_off_rounded, size: 30, color: m.pcAudio ? W.green : W.ink3),
                          onTap: m.togglePcAudio,
                        ),
                        _row(
                          icon: Icons.mic_external_on_rounded,
                          title: 'Phone as the PC\'s mic',
                          trailing: Icon(m.mic ? Icons.toggle_on_rounded : Icons.toggle_off_rounded, size: 30, color: m.mic ? W.green : W.ink3),
                          onTap: m.toggleMic,
                        ),
                        // Which phone input, when there's a choice.
                        if (m.micInputs.length > 1)
                          for (final i in m.micInputs)
                            _row(
                              icon: micInputIcon(i.kind),
                              title: '   ${i.label}',
                              trailing: i.id == m.micActive ? const Icon(Icons.check_rounded, size: 18, color: W.blue) : null,
                              onTap: () => m.setMicSource(i.id),
                            ),
                      ],
                    );
                  },
                ),
              ),
            ),
          ),
        ),
      ),
    ),
      ],
    );
  }

  Widget _head(String t) => Padding(padding: const EdgeInsets.fromLTRB(16, 8, 16, 4), child: Text(t, style: W.eyebrow(10.5)));

  Widget _row({required IconData icon, required String title, Widget? trailing, required VoidCallback onTap}) => InkWell(
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: SizedBox(
      height: 42,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16),
        child: Row(
          children: [
            Icon(icon, size: 18, color: W.ink2),
            const SizedBox(width: 10),
            Expanded(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(14, color: W.ink))),
            ?trailing,
          ],
        ),
      ),
    ),
  );
}

/// One app's volume in the overlay (holds its value until the PC agrees).
class _AppVolume extends StatefulWidget {
  const _AppVolume({required this.state, required this.stream});
  final DeckState state;
  final AudioStream stream;
  @override
  State<_AppVolume> createState() => _AppVolumeState();
}

class _AppVolumeState extends State<_AppVolume> {
  double? _v;
  DateTime _sent = DateTime(0), _released = DateTime(0);
  bool _drag = false;

  @override
  void didUpdateWidget(_AppVolume old) {
    super.didUpdateWidget(old);
    final v = _v;
    if (v != null && !_drag && ((widget.stream.volume - v).abs() < 0.015 || DateTime.now().difference(_released) > const Duration(milliseconds: 1500))) _v = null;
  }

  @override
  Widget build(BuildContext context) {
    final st = widget.stream;
    final v = (_v ?? st.volume).clamp(0.0, 1.0);
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 4, 16, 6),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(child: Text(st.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(13, color: W.ink2))),
              Text('${(v * 100).round()}', style: W.body(12, color: W.ink3)),
            ],
          ),
          const SizedBox(height: 4),
          LayoutBuilder(
            builder: (context, c) => GestureDetector(
              behavior: HitTestBehavior.opaque,
              onHorizontalDragStart: (_) => _drag = true,
              onHorizontalDragUpdate: (d) {
                final nv = ((_v ?? st.volume) + d.delta.dx / c.maxWidth).clamp(0.0, 1.0);
                setState(() => _v = nv);
                Fb.slide(nv);
                final now = DateTime.now();
                if (now.difference(_sent).inMilliseconds > 40) {
                  _sent = now;
                  widget.state.setVolume(st.id, nv);
                }
              },
              onHorizontalDragEnd: (_) {
                Fb.slideEnd();
                _drag = false;
                _released = DateTime.now();
                if (_v != null) widget.state.setVolume(st.id, _v!);
              },
              child: SizedBox(
                height: 18,
                child: Center(
                  child: Container(
                    height: 6,
                    decoration: BoxDecoration(color: W.control, borderRadius: BorderRadius.circular(3)),
                    alignment: Alignment.centerLeft,
                    child: FractionallySizedBox(widthFactor: v, child: Container(decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(3)))),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
