import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';

const kBg = Color(0xFF0B0C10);
const kTile = Color(0xFF16181E);
const kTileHi = Color(0xFF1E2129);
const kLine = Color(0xFF262A33);
const kText = Color(0xFFE9EBEF);
const kMuted = Color(0xFF8B93A3);
const kAccent = Color(0xFF8B8BF5);
const kAccent2 = Color(0xFFC084FC);
const kRadius = 20.0;

/// Time source for clocks; tests pin it for stable screenshots.
DateTime Function() clockNow = DateTime.now;

const kGradient = LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [kAccent, kAccent2]);

IconData iconFor(String? name) => switch (name) {
  'skip_previous' => Icons.skip_previous_rounded,
  'skip_next' => Icons.skip_next_rounded,
  'play_pause' => Icons.play_arrow_rounded,
  'mic' => Icons.mic_rounded,
  'mic_off' => Icons.mic_off_rounded,
  'volume_off' => Icons.volume_off_rounded,
  'volume_up' => Icons.volume_up_rounded,
  'screenshot' => Icons.screenshot_monitor_rounded,
  'public' => Icons.public_rounded,
  'edit' => Icons.edit_rounded,
  'do_not_disturb' => Icons.do_not_disturb_on_rounded,
  'terminal' => Icons.terminal_rounded,
  'code' => Icons.code_rounded,
  'lock' => Icons.lock_rounded,
  'power' => Icons.power_settings_new_rounded,
  'folder' => Icons.folder_rounded,
  'music' => Icons.music_note_rounded,
  'videocam' => Icons.videocam_rounded,
  'home' => Icons.home_rounded,
  'light' => Icons.lightbulb_rounded,
  'keyboard' => Icons.keyboard_rounded,
  _ => Icons.circle_outlined,
};

Widget buildTile(TileDef t, DeckState s) => switch (t.kind) {
  'Button' => PressTile(tile: t, state: s),
  'Toggle' => PressTile(tile: t, state: s, toggle: true),
  'Slider' => SliderTile(tile: t, state: s),
  'NowPlaying' => NowPlayingTile(state: s),
  'Mixer' => MixerTile(state: s),
  'Stat' => StatTile(tile: t, state: s),
  'Clock' => const ClockTile(),
  _ => _Frame(
    child: Center(
      child: Text(t.kind, style: const TextStyle(color: kMuted)),
    ),
  ),
};

class _Frame extends StatelessWidget {
  const _Frame({required this.child, this.active = false, this.pressed = false, this.padding = 14});
  final Widget child;
  final bool active, pressed;
  final double padding;

  @override
  Widget build(BuildContext context) => AnimatedScale(
    scale: pressed ? 0.95 : 1,
    duration: const Duration(milliseconds: 90),
    child: AnimatedContainer(
      duration: const Duration(milliseconds: 160),
      padding: EdgeInsets.all(padding),
      decoration: BoxDecoration(
        color: active ? null : (pressed ? kTileHi : kTile),
        gradient: active ? kGradient : null,
        borderRadius: BorderRadius.circular(kRadius),
        border: Border.all(color: active ? Colors.transparent : kLine),
      ),
      child: child,
    ),
  );
}

// ---- buttons & toggles --------------------------------------------------------

class PressTile extends StatefulWidget {
  const PressTile({super.key, required this.tile, required this.state, this.toggle = false});
  final TileDef tile;
  final DeckState state;
  final bool toggle;
  @override
  State<PressTile> createState() => _PressTileState();
}

class _PressTileState extends State<PressTile> {
  bool _down = false;

  void _set(bool down) {
    if (_down == down) return;
    setState(() => _down = down);
    if (down) {
      HapticFeedback.lightImpact();
      widget.state.press(widget.tile.id);
    } else {
      widget.state.release(widget.tile.id);
    }
  }

  @override
  Widget build(BuildContext context) {
    final on = widget.toggle && widget.state.tileStates[widget.tile.id] == true;
    final label = widget.tile.label.isEmpty ? widget.tile.id : widget.tile.label;
    return Listener(
      onPointerDown: (_) => _set(true),
      onPointerUp: (_) => _set(false),
      onPointerCancel: (_) => _set(false),
      child: _Frame(
        active: on,
        pressed: _down,
        child: LayoutBuilder(
          builder: (context, c) {
            final big = math.min(c.maxWidth, c.maxHeight);
            return Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Icon(iconFor(widget.tile.icon), size: (big * 0.36).clamp(20, 56), color: on ? Colors.white : kText),
                if (c.maxHeight > 70) ...[
                  const SizedBox(height: 6),
                  Text(
                    label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: on ? Colors.white : kMuted,
                      fontSize: (big * 0.085).clamp(12.0, 17.0),
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ],
              ],
            );
          },
        ),
      ),
    );
  }
}

// ---- slider -------------------------------------------------------------------

class SliderTile extends StatefulWidget {
  const SliderTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;
  @override
  State<SliderTile> createState() => _SliderTileState();
}

class _SliderTileState extends State<SliderTile> {
  double? _drag;
  DateTime _lastSent = DateTime(0);

  void _update(double frac) {
    final v = frac.clamp(0.0, 1.0);
    setState(() => _drag = v);
    final now = DateTime.now();
    if (now.difference(_lastSent).inMilliseconds > 40) {
      _lastSent = now;
      widget.state.slider(widget.tile.id, v);
    }
  }

  void _end() {
    if (_drag != null) widget.state.slider(widget.tile.id, _drag!);
    setState(() => _drag = null);
  }

  @override
  Widget build(BuildContext context) {
    final remote = widget.state.tileStates[widget.tile.id];
    final v = _drag ?? (remote is double ? remote : 0.0);
    return LayoutBuilder(
      builder: (context, c) {
        final vertical = c.maxHeight > c.maxWidth * 1.2;
        double frac(Offset p) => vertical ? 1 - p.dy / c.maxHeight : p.dx / c.maxWidth;
        final icon = Icon(v == 0 ? Icons.volume_off_rounded : Icons.volume_up_rounded, color: kText);
        final pct = Text(
          '${(v * 100).round()}%',
          style: const TextStyle(
            color: kText,
            fontWeight: FontWeight.w700,
            fontFeatures: [FontFeature.tabularFigures()],
          ),
        );
        return GestureDetector(
          behavior: HitTestBehavior.opaque,
          // Claim only the slider's own axis so page swipes still reach the pager.
          onVerticalDragStart: vertical ? (d) => _update(frac(d.localPosition)) : null,
          onVerticalDragUpdate: vertical ? (d) => _update(frac(d.localPosition)) : null,
          onVerticalDragEnd: vertical ? (_) => _end() : null,
          onHorizontalDragStart: vertical ? null : (d) => _update(frac(d.localPosition)),
          onHorizontalDragUpdate: vertical ? null : (d) => _update(frac(d.localPosition)),
          onHorizontalDragEnd: vertical ? null : (_) => _end(),
          onTapDown: (d) => _update(frac(d.localPosition)),
          onTapUp: (_) => _end(),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(kRadius),
            child: Stack(
              children: [
                Container(
                  decoration: BoxDecoration(
                    color: kTile,
                    border: Border.all(color: kLine),
                    borderRadius: BorderRadius.circular(kRadius),
                  ),
                ),
                Align(
                  alignment: vertical ? Alignment.bottomCenter : Alignment.centerLeft,
                  child: FractionallySizedBox(
                    widthFactor: vertical ? 1 : v.clamp(0.0, 1.0),
                    heightFactor: vertical ? v.clamp(0.0, 1.0) : 1,
                    child: Container(decoration: const BoxDecoration(gradient: kGradient)),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.all(16),
                  child: vertical
                      ? Column(
                          children: [
                            pct,
                            const Spacer(),
                            icon,
                            const SizedBox(height: 6),
                            Text(
                              widget.tile.label,
                              style: const TextStyle(color: kText, fontWeight: FontWeight.w600),
                            ),
                          ],
                        )
                      : Row(
                          children: [
                            icon,
                            const SizedBox(width: 10),
                            Text(
                              widget.tile.label,
                              style: const TextStyle(color: kText, fontWeight: FontWeight.w600),
                            ),
                            const Spacer(),
                            pct,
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
}

// ---- now playing ----------------------------------------------------------------

String _mmss(int? ms) {
  if (ms == null) return '–';
  final s = ms ~/ 1000;
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}

class NowPlayingTile extends StatefulWidget {
  const NowPlayingTile({super.key, required this.state});
  final DeckState state;
  @override
  State<NowPlayingTile> createState() => _NowPlayingTileState();
}

class _NowPlayingTileState extends State<NowPlayingTile> {
  Timer? _tick;
  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(milliseconds: 500), (_) {
      if (widget.state.nowPlaying?.playing == true) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  Widget _btn(IconData i, String cmd, {bool big = false}) => IconButton(
    onPressed: () {
      HapticFeedback.lightImpact();
      widget.state.media(cmd);
    },
    iconSize: big ? 40 : 30,
    color: kText,
    icon: Icon(i),
  );

  @override
  Widget build(BuildContext context) {
    final np = widget.state.nowPlaying;
    if (np == null) {
      return const _Frame(
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(Icons.music_off_rounded, color: kMuted, size: 36),
              SizedBox(height: 8),
              Text('Nothing playing', style: TextStyle(color: kMuted)),
            ],
          ),
        ),
      );
    }
    final art = np.artKey == null ? null : widget.state.art[np.artKey];
    final pos = np.positionMs, len = np.lengthMs;
    return _Frame(
      padding: 0,
      child: ClipRRect(
        borderRadius: BorderRadius.circular(kRadius),
        child: Stack(
          fit: StackFit.expand,
          children: [
            if (art != null) Image.memory(art, fit: BoxFit.cover, gaplessPlayback: true),
            Container(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topCenter,
                  end: Alignment.bottomCenter,
                  colors: [
                    Colors.black.withValues(alpha: art == null ? 0 : 0.15),
                    Colors.black.withValues(alpha: 0.85),
                  ],
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 12, 16, 6),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    np.player.toUpperCase(),
                    style: const TextStyle(
                      color: kMuted,
                      fontSize: 11,
                      letterSpacing: 1.2,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  Text(
                    np.title.isEmpty ? 'Unknown' : np.title,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: Colors.white, fontSize: 19, fontWeight: FontWeight.w700),
                  ),
                  Text(
                    np.artist,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: Color(0xFFCDD1DA)),
                  ),
                  const SizedBox(height: 10),
                  ClipRRect(
                    borderRadius: BorderRadius.circular(4),
                    child: LinearProgressIndicator(
                      value: (pos != null && len != null && len > 0) ? pos / len : null,
                      minHeight: 4,
                      color: kAccent,
                      backgroundColor: Colors.white24,
                    ),
                  ),
                  Row(
                    children: [
                      Text(_mmss(pos), style: const TextStyle(color: kMuted, fontSize: 11)),
                      const Spacer(),
                      _btn(Icons.skip_previous_rounded, 'Previous'),
                      _btn(
                        np.playing ? Icons.pause_circle_filled_rounded : Icons.play_circle_fill_rounded,
                        'PlayPause',
                        big: true,
                      ),
                      _btn(Icons.skip_next_rounded, 'Next'),
                      const Spacer(),
                      Text(_mmss(len), style: const TextStyle(color: kMuted, fontSize: 11)),
                    ],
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

// ---- mixer --------------------------------------------------------------------

class MixerTile extends StatelessWidget {
  const MixerTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final a = state.audio;
    final rows = [...a.outputs.where((s) => s.isDefault), ...a.inputs.where((s) => s.isDefault), ...a.apps];
    return _Frame(
      padding: 8,
      child: rows.isEmpty
          ? const Center(
              child: Text('No audio streams', style: TextStyle(color: kMuted)),
            )
          : ListView(
              children: [for (final s in rows) _MixerRow(stream: s, state: state)],
            ),
    );
  }
}

class _MixerRow extends StatefulWidget {
  const _MixerRow({required this.stream, required this.state});
  final AudioStream stream;
  final DeckState state;
  @override
  State<_MixerRow> createState() => _MixerRowState();
}

class _MixerRowState extends State<_MixerRow> {
  double? _drag;
  @override
  Widget build(BuildContext context) {
    final s = widget.stream;
    final icon = s.id.startsWith('in:')
        ? (s.mute ? Icons.mic_off_rounded : Icons.mic_rounded)
        : s.id.startsWith('out:')
        ? (s.mute ? Icons.volume_off_rounded : Icons.speaker_rounded)
        : (s.mute ? Icons.volume_off_rounded : Icons.apps_rounded);
    return Row(
      children: [
        IconButton(
          icon: Icon(icon, color: s.mute ? const Color(0xFFF87171) : kText),
          onPressed: () => widget.state.setMute(s.id, !s.mute),
        ),
        SizedBox(
          width: 120,
          child: Text(
            s.label,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(color: kText),
          ),
        ),
        Expanded(
          child: SliderTheme(
            data: SliderTheme.of(context)
                .copyWith(activeTrackColor: kAccent, thumbColor: Colors.white, inactiveTrackColor: kLine),
            child: Slider(
              value: (_drag ?? s.volume).clamp(0.0, 1.0),
              onChanged: (v) {
                setState(() => _drag = v);
                widget.state.setVolume(s.id, v);
              },
              onChangeEnd: (_) => setState(() => _drag = null),
            ),
          ),
        ),
        SizedBox(
          width: 40,
          child: Text(
            '${((_drag ?? s.volume) * 100).round()}',
            textAlign: TextAlign.right,
            style: const TextStyle(color: kMuted),
          ),
        ),
        const SizedBox(width: 8),
      ],
    );
  }
}

// ---- stats ----------------------------------------------------------------------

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

class StatTile extends StatelessWidget {
  const StatTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final st = state.stats;
    final metric = tile.metric ?? 'cpu';
    String value = '–', sub = '';
    List<double> hist = const [];
    double max = 100;
    if (st != null) {
      switch (metric) {
        case 'cpu':
          value = '${(st['cpu_pct'] as num).round()}%';
          final t = st['cpu_temp_c'];
          sub = t == null ? 'CPU' : 'CPU · ${(t as num).round()}°C';
          hist = state.cpuHistory;
        case 'mem':
          value = '${((st['mem_used'] as num) / (st['mem_total'] as num) * 100).round()}%';
          sub = 'RAM · ${_bytes(st['mem_used'])}';
        case 'net':
          value = '${_bytes((st['net_rx_bps'] as num) + (st['net_tx_bps'] as num))}/s';
          sub = 'Network';
          hist = state.netHistory;
          max = hist.isEmpty ? 1 : hist.reduce(math.max).clamp(1, double.infinity);
        default:
          sub = metric;
      }
    }
    return _Frame(
      child: Stack(
        children: [
          if (hist.length > 1) Positioned.fill(top: 30, bottom: 46, child: CustomPaint(painter: _Spark(hist, max))),
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                sub.isEmpty ? tile.label : sub,
                style: const TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w600),
              ),
              const Spacer(),
              FittedBox(
                child: Text(
                  value,
                  style: const TextStyle(
                    color: kText,
                    fontSize: 30,
                    fontWeight: FontWeight.w800,
                    fontFeatures: [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _Spark extends CustomPainter {
  _Spark(this.values, this.max);
  final List<double> values;
  final double max;
  @override
  void paint(Canvas canvas, Size size) {
    final path = Path();
    for (var i = 0; i < values.length; i++) {
      final x = size.width * i / (values.length - 1);
      final y = size.height * (1 - (values[i] / max).clamp(0.0, 1.0));
      i == 0 ? path.moveTo(x, y) : path.lineTo(x, y);
    }
    final fill = Path.from(path)
      ..lineTo(size.width, size.height)
      ..lineTo(0, size.height)
      ..close();
    canvas.drawPath(fill, Paint()..color = kAccent.withValues(alpha: 0.12));
    canvas.drawPath(
      path,
      Paint()
        ..color = kAccent.withValues(alpha: 0.7)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2,
    );
  }

  @override
  bool shouldRepaint(covariant _Spark old) => true;
}

// ---- clock ----------------------------------------------------------------------

class ClockTile extends StatefulWidget {
  const ClockTile({super.key});
  @override
  State<ClockTile> createState() => _ClockTileState();
}

class _ClockTileState extends State<ClockTile> {
  late Timer _t;
  @override
  void initState() {
    super.initState();
    _t = Timer.periodic(const Duration(seconds: 1), (_) => setState(() {}));
  }

  @override
  void dispose() {
    _t.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final n = clockNow();
    const days = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
    const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    return _Frame(
      child: Column(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          FittedBox(
            child: Text(
              '${n.hour.toString().padLeft(2, '0')}:${n.minute.toString().padLeft(2, '0')}',
              style: const TextStyle(
                color: kText,
                fontSize: 34,
                fontWeight: FontWeight.w800,
                fontFeatures: [FontFeature.tabularFigures()],
              ),
            ),
          ),
          Text(
            '${days[n.weekday - 1]} ${n.day} ${months[n.month - 1]}',
            style: const TextStyle(color: kMuted, fontSize: 12),
          ),
        ],
      ),
    );
  }
}
