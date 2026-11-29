import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'ai_screen.dart';
import 'deck_state.dart';
import 'glance.dart';
import 'home.dart' show ControlsGroup;
import 'theme.dart';
import 'timers.dart';
import 'touchpad.dart';
import 'pebble.dart';
import 'wtiles.dart';
import 'wmusic_view.dart' show musicView;
import 'wweather.dart';

// StandBy / Control Center palette: true black (OLED), iOS dark grays,
// white for "on".
const kBg = Color(0xFF000000);
const kTile = Color(0xFF1C1C1E);
const kTileHi = Color(0xFF2C2C2E);
const kLine = Color(0x14FFFFFF);
const kText = Color(0xFFFFFFFF);
const kMuted = Color(0x99EBEBF5);
const kAccent = Color(0xFF9B8CFF);
const kAccent2 = Color(0xFFC084FC);
const kRed = Color(0xFFFF453A);
const kOrange = Color(0xFFFF9F0A);
const kGreen = Color(0xFF30D158);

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
  'touchpad' => Icons.touch_app_rounded,
  'copy' => Icons.content_copy_rounded,
  'paste' => Icons.content_paste_rounded,
  'undo' => Icons.undo_rounded,
  'bolt' => Icons.bolt_rounded,
  'headphones' => Icons.headphones_rounded,
  _ => Icons.circle_outlined,
};

/// Icon for a catalog/tile kind without an explicit icon.
IconData kindIcon(String kind, String? icon) => icon != null
    ? iconFor(icon)
    : switch (kind) {
        'NowPlaying' => Icons.music_note_rounded,
        'Clock' => Icons.schedule_rounded,
        'Stat' => Icons.monitor_heart_rounded,
        'Mixer' => Icons.tune_rounded,
        'Slider' => Icons.linear_scale_rounded,
        'Touchpad' => Icons.touch_app_rounded,
        'Plugin' => Icons.extension_rounded,
        'Weather' => Icons.wb_sunny_rounded,
        'Timer' => Icons.timer_rounded,
        'Notes' => Icons.checklist_rounded,
        'Notifications' => Icons.notifications_rounded,
        'AiSessions' => Icons.auto_awesome_rounded,
        'Glance' => Icons.view_day_rounded,
        'AiUsage' => Icons.data_usage_rounded,
        'Pomodoro' => Icons.self_improvement_rounded,
        'Stopwatch' => Icons.av_timer_rounded,
        'Feed' => Icons.view_list_rounded,
        _ => Icons.circle_outlined,
      };

/// Marks tiles in the hit path (a long press on a tile never opens the menu).
const kTileTag = 'mira-tile';

Widget buildTile(TileDef t, DeckState s) => MetaData(
  metaData: kTileTag,
  behavior: HitTestBehavior.translucent,
  child: look.pebble
      ? PebbleTile(shape: s.tileShape(t.id) ?? (look.pebbleShape == 'mix' ? mixShape(t.id) : null), tileId: t.id, child: _tileOf(t, s))
      : _tileOf(t, s),
);

Widget _tileOf(TileDef t, DeckState s) => look.widget && t.kind == 'Slider' && audioTarget(t.icon, t.label) != null
    ? WAudioControl(state: s, target: audioTarget(t.icon, t.label)!, label: t.label, round: false)
    : look.widget
    ? switch (t.kind) {
        'NowPlaying' => WMusic(state: s),
        'Clock' => WClock(state: s),
        'Weather' => WWeather(state: s),
        'Stat' => WStat(metric: t.metric ?? 'cpu', label: t.label, state: s, tileId: t.id),
        'WeatherView' => weatherView(t.metric ?? 'sky', s),
        'MusicView' => musicView(t.metric ?? 'vinyl', s),
        'Controls' => ControlsGroup(state: s),
        _ => _classic(t, s),
      }
    : _classic(t, s);

Widget _classic(TileDef t, DeckState s) => switch (t.kind) {
  'Button' => PressTile(tile: t, state: s),
  'Toggle' => PressTile(tile: t, state: s, toggle: true),
  'Touchpad' => PressTile(tile: t, state: s, opensTouchpad: true),
  'PhoneMic' || 'PhoneCamera' || 'PcAudioHere' => PressTile(tile: t, state: s, toggle: true),
  'Controls' => ControlsGroup(state: s),
  'Slider' => SliderTile(tile: t, state: s),
  'NowPlaying' => NowPlayingTile(state: s),
  'Mixer' => MixerTile(state: s),
  'Stat' => StatTile(tile: t, state: s),
  'Clock' => const ClockTile(),
  'Plugin' || 'Display' => CardTile(tile: t, state: s),
  'Weather' => WeatherTile(state: s),
  'Notes' => NotesTile(tile: t, state: s),
  'Notifications' => NotificationsTile(state: s),
  'AiSessions' => AiSessionsTile(state: s),
  'Glance' => GlanceTile(state: s),
  'AiUsage' => AiUsageTile(state: s),
  'Timer' => TimerTile(id: t.id, tools: s.time),
  'Pomodoro' => PomodoroTile(id: t.id, tools: s.time),
  'Stopwatch' => StopwatchTile(id: t.id, tools: s.time),
  'Feed' => FeedTile(tile: t, state: s),
  'WeatherView' => weatherView(t.metric ?? 'sky', s),
  'MusicView' => musicView(t.metric ?? 'vinyl', s),
  _ => Module(child: Center(child: Text(t.kind, style: const TextStyle(color: kMuted)))),
};

/// Corner radius that reads as iOS at any tile size.
double moduleRadius(Size s) => math.min(30, math.min(s.width, s.height) * 0.28);

/// The rounded dark module every control sits in. Square 1×1 controls
/// become circles, like Control Center.
class Module extends StatelessWidget {
  const Module({super.key, required this.child, this.on = false, this.pressed = false, this.padding = 14, this.circle});
  final Widget child;
  final bool on, pressed;
  final double padding;
  final bool? circle;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final size = Size(c.maxWidth, c.maxHeight);
      final round = circle ?? (size.width - size.height).abs() < 2;
      if (look.pebble) {
        // Android 16 quick settings: a dark pebble; on, it fills white and
        // morphs a little squarer. The springy press is the tile's.
        final inset = pebbleInset(resolveShape(PebbleScope.shapeOf(context), size), size) * 0.6;
        return TweenAnimationBuilder<double>(
          tween: Tween(end: on ? 1.0 : 0.0),
          duration: const Duration(milliseconds: 420),
          curve: W.spring,
          builder: (context, v, ch) => Container(
            padding: EdgeInsets.all(padding).add(inset),
            decoration: ShapeDecoration(
              color: Color.lerp(pressed ? P.surfaceHi : P.surface, P.on, v.clamp(0.0, 1.0)),
              shape: pebbleBorderOf(context, press: 0.65 * v),
            ),
            child: ch,
          ),
          child: child,
        );
      }
      if (look.widget) {
        return AnimatedScale(
          scale: pressed ? 0.94 : 1,
          duration: pressed ? W.quick : W.medium,
          curve: pressed ? Curves.easeOut : W.spring,
          child: on
              ? AnimatedContainer(
                  duration: W.medium,
                  padding: EdgeInsets.all(padding),
                  decoration: ShapeDecoration(
                    color: Colors.white,
                    shape: round ? const CircleBorder() : widgetShape(size),
                  ),
                  child: child,
                )
              : round
              ? Container(
                  padding: EdgeInsets.all(padding),
                  decoration: const ShapeDecoration(
                    shape: CircleBorder(),
                    gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: [Color(0xFF2A2A2E), Color(0xFF1C1C1F)]),
                  ),
                  child: child,
                )
              : Surface(padding: EdgeInsets.all(padding), child: child),
        );
      }
      return AnimatedScale(
        scale: pressed ? 0.94 : 1,
        duration: const Duration(milliseconds: 110),
        curve: Curves.easeOut,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 180),
          padding: EdgeInsets.all(padding),
          decoration: BoxDecoration(
            color: on ? Colors.white : (pressed ? kTileHi : kTile),
            shape: round ? BoxShape.circle : BoxShape.rectangle,
            borderRadius: round ? null : BorderRadius.circular(moduleRadius(size)),
          ),
          child: child,
        ),
      );
    },
  );
}

// ---- buttons, toggles, touchpad ----------------------------------------------

class PressTile extends StatefulWidget {
  const PressTile({super.key, required this.tile, required this.state, this.toggle = false, this.opensTouchpad = false});
  final TileDef tile;
  final DeckState state;
  final bool toggle, opensTouchpad;
  @override
  State<PressTile> createState() => _PressTileState();
}

class _PressTileState extends State<PressTile> {
  bool _down = false;

  Timer? _hold;

  @override
  void dispose() {
    _hold?.cancel();
    super.dispose();
  }

  void _set(bool down) {
    if (_down == down) return;
    setState(() => _down = down);
    if (down) HapticFeedback.lightImpact();
    // Mute toggles: holding flips them only while held (push to talk /
    // push to mute); a firm tick says the hold took.
    _hold?.cancel();
    if (down && widget.toggle) {
      _hold = Timer(const Duration(milliseconds: 350), () {
        if (mounted && _down) HapticFeedback.heavyImpact();
      });
    }
    if (widget.opensTouchpad) {
      if (!down) Navigator.of(context).push(MaterialPageRoute(builder: (_) => const TouchpadScreen()));
      return;
    }
    // Phone-side media toggles act locally.
    final m = widget.state.phoneMedia;
    switch (widget.tile.kind) {
      case 'PhoneMic':
        if (!down) m.toggleMic();
        return;
      case 'PhoneCamera':
        if (!down) m.toggleCamera();
        return;
      case 'PcAudioHere':
        if (!down) m.togglePcAudio();
        return;
    }
    down ? widget.state.press(widget.tile.id) : widget.state.release(widget.tile.id);
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.tile;
    final m = widget.state.phoneMedia;
    final on = switch (t.kind) {
      'PhoneMic' => m.mic,
      'PhoneCamera' => m.camera,
      'PcAudioHere' => m.pcAudio,
      _ => widget.toggle && widget.state.tileStates[t.id] == true,
    };
    final label = t.label.isEmpty ? t.id : t.label;
    // Mute toggles light up orange/red like iOS when active.
    final onColor = (t.icon ?? '').contains('mic') ? kOrange : ((t.icon ?? '').contains('volume') ? kRed : Colors.black);
    // Widget style mic/speaker mutes: tap, drag for volume, hold to push.
    final target = t.kind == 'Toggle' ? audioTarget(t.icon, t.label) : null;
    if (look.widget && target != null) {
      return WAudioControl(state: widget.state, target: target, label: label, round: t.w == 1 && t.h == 1);
    }
    if (look.widget) {
      final icon = t.icon ?? '';
      // Colour by meaning: a muted mic is orange, a muted speaker red.
      final tint = icon.contains('mic') ? W.orange : (icon.contains('volume') ? W.red : Colors.black);
      return Semantics(
        label: label,
        button: true,
        child: Listener(
          onPointerDown: (_) => _set(true),
          onPointerUp: (_) => _set(false),
          onPointerCancel: (_) => _set(false),
          child: WControl(
            icon: kindIcon(t.kind, t.icon),
            label: label,
            on: on,
            pressed: _down,
            onColor: tint,
            sub: widget.toggle ? (on ? 'On' : 'Off') : null,
            round: t.w == 1 && t.h == 1,
          ),
        ),
      );
    }
    return Listener(
      onPointerDown: (_) => _set(true),
      onPointerUp: (_) => _set(false),
      onPointerCancel: (_) => _set(false),
      child: LayoutBuilder(
        builder: (context, c) {
          // 1×1 controls are always perfect circles (Control Center).
          final square = t.w == 1 && t.h == 1;
          final icon = Icon(kindIcon(t.kind, t.icon), color: on ? onColor : kText);
          if (square) {
            // Round Control Center button: icon only.
            final d = math.min(c.maxWidth, c.maxHeight);
            return Semantics(
              label: label,
              button: true,
              child: Center(
                child: SizedBox.square(
                  dimension: d,
                  child: Module(
                    on: on,
                    pressed: _down,
                    padding: 0,
                    circle: true,
                    child: Center(
                      child: IconTheme(data: IconThemeData(size: (d * 0.38).clamp(20, 64)), child: icon),
                    ),
                  ),
                ),
              ),
            );
          }
          if (c.maxWidth < c.maxHeight || c.maxWidth < c.maxHeight * 1.4) {
            // Tall or squarish (2×2, portrait): icon above the label.
            return Module(
              on: on,
              pressed: _down,
              padding: 8,
              child: Column(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  IconTheme(
                    data: IconThemeData(size: (math.min(c.maxWidth, c.maxHeight) * 0.3).clamp(18, 56)),
                    child: icon,
                  ),
                  const SizedBox(height: 8),
                  Text(
                    label,
                    maxLines: 2,
                    textAlign: TextAlign.center,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      color: on ? Colors.black : kText,
                      fontSize: (math.min(c.maxWidth, c.maxHeight) * 0.09).clamp(12, 18),
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  if (widget.toggle && c.maxHeight > 120)
                    Text(on ? 'On' : 'Off', style: TextStyle(color: on ? Colors.black54 : kMuted, fontSize: 12)),
                ],
              ),
            );
          }
          // Wide module: icon badge + title + state.
          final h = math.min(c.maxHeight, c.maxWidth);
          return Module(
            on: on,
            pressed: _down,
            padding: (h * 0.16).clamp(10, 20),
            child: Row(
              children: [
                Container(
                  width: (h * 0.56).clamp(30, 64),
                  height: (h * 0.56).clamp(30, 64),
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: on ? onColor.withValues(alpha: 0.12) : kTileHi,
                  ),
                  child: IconTheme(data: IconThemeData(size: (h * 0.28).clamp(18, 34)), child: icon),
                ),
                SizedBox(width: (h * 0.14).clamp(8, 16)),
                Expanded(
                  child: Column(
                    mainAxisAlignment: MainAxisAlignment.center,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        label,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: on ? Colors.black : kText,
                          fontSize: (h * 0.17).clamp(13, 20),
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      if (widget.toggle)
                        Text(
                          on ? 'On' : 'Off',
                          style: TextStyle(color: on ? Colors.black54 : kMuted, fontSize: (h * 0.14).clamp(11, 16)),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          );
        },
      ),
    );
  }
}

// ---- slider ---------------------------------------------------------------------

/// Claims the pointer as soon as it lands: nothing else (the page swipe)
/// gets it. Used for edit-mode drags and slider tiles.
class EagerPan extends PanGestureRecognizer {
  @override
  void addAllowedPointer(PointerDownEvent event) {
    super.addAllowedPointer(event);
    resolve(GestureDisposition.accepted);
  }
}

/// A horizontal drag that wins after 2 px, well before the page swipe
/// (18 px), while vertical moves still scroll lists.
class QuickHorizontalDrag extends HorizontalDragGestureRecognizer {
  @override
  bool hasSufficientGlobalDistanceToAccept(PointerDeviceKind pointerDeviceKind, double? deviceTouchSlop) =>
      globalDistanceMoved.abs() > 2;
}

class SliderTile extends StatefulWidget {
  const SliderTile({super.key, required this.tile, required this.state, this.value, this.onSet, this.pill = false});
  final TileDef tile;
  final DeckState state;

  /// Outside a tile (Home's volume): the value to show and where to send it.
  final double? value;
  final ValueChanged<double>? onSet;

  /// Fully round ends (the pebbles layout).
  final bool pill;
  @override
  State<SliderTile> createState() => _SliderTileState();
}

class _SliderTileState extends State<SliderTile> {
  double? _drag;
  double _start = 0; // value when the finger landed
  double _moved = 0; // finger travel along the slider, in px
  Offset _downAt = Offset.zero;
  DateTime _lastSent = DateTime(0);

  void _update(double frac) {
    final v = frac.clamp(0.0, 1.0);
    setState(() => _drag = v);
    final now = DateTime.now();
    if (now.difference(_lastSent).inMilliseconds > 40) {
      _lastSent = now;
      _send(v);
    }
  }

  void _send(double v) => widget.onSet != null ? widget.onSet!(v) : widget.state.slider(widget.tile.id, v);

  void _end() {
    if (_drag != null) _send(_drag!);
    setState(() => _drag = null);
  }

  @override
  Widget build(BuildContext context) {
    final remote = widget.state.tileStates[widget.tile.id];
    final v = _drag ?? widget.value ?? (remote is double ? remote : 0.0);
    return LayoutBuilder(
      builder: (context, c) {
        final vertical = c.maxHeight > c.maxWidth;
        double frac(Offset p) => vertical ? 1 - p.dy / c.maxHeight : p.dx / c.maxWidth;
        final thick = vertical ? c.maxWidth : c.maxHeight;
        final radius = widget.pill || look.widget ? thick / 2 : math.min(thick / 2, 34.0);
        // Icon sits at the start; it turns dark once the white fill covers it.
        final covered = v > (thick * 0.6) / (vertical ? c.maxHeight : c.maxWidth);
        final iconName = widget.tile.icon ?? 'volume_up';
        final icon = Icon(
          v == 0 && iconName.contains('volume') ? Icons.volume_off_rounded : iconFor(iconName),
          color: covered ? Colors.black : kText,
          size: (thick * 0.34).clamp(18, 34),
        );
        final length = vertical ? c.maxHeight : c.maxWidth;
        return RawGestureDetector(
          behavior: HitTestBehavior.opaque,
          // Any swipe that starts on a slider moves the slider (never the
          // page). Dragging is relative, like Control Center; a tap sets it.
          gestures: {
            EagerPan: GestureRecognizerFactoryWithHandlers<EagerPan>(EagerPan.new, (r) {
              r
                ..onDown = ((d) {
                  _start = v;
                  _moved = 0;
                  _downAt = d.localPosition;
                })
                ..onUpdate = ((d) {
                  final along = vertical ? -d.delta.dy : d.delta.dx;
                  _moved += along.abs();
                  _update((_drag ?? _start) + along / length);
                })
                ..onEnd = ((_) {
                  if (_moved < 6) _update(frac(_downAt)); // a tap
                  _end();
                })
                ..onCancel = _end;
            }),
          },
          child: AnimatedScale(
            scale: _drag != null ? 1.03 : 1,
            duration: const Duration(milliseconds: 150),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(radius),
              child: Stack(
                children: [
                  Container(color: look.widget ? W.control : kTile),
                  Align(
                    alignment: vertical ? Alignment.bottomCenter : Alignment.centerLeft,
                    child: FractionallySizedBox(
                      widthFactor: vertical ? 1 : v.clamp(0.0, 1.0),
                      heightFactor: vertical ? v.clamp(0.0, 1.0) : 1,
                      child: Container(color: Colors.white),
                    ),
                  ),
                  Align(
                    alignment: vertical ? Alignment.bottomCenter : Alignment.centerLeft,
                    child: Padding(padding: EdgeInsets.all(thick * 0.3), child: icon),
                  ),
                  if (_drag != null || !vertical)
                    Align(
                      alignment: vertical ? Alignment.topCenter : Alignment.centerRight,
                      child: Padding(
                        padding: EdgeInsets.all(thick * 0.28),
                        child: Text(
                          '${(v * 100).round()}%',
                          style: TextStyle(
                            color: !vertical && v > 0.85 ? Colors.black : kMuted,
                            fontWeight: FontWeight.w600,
                            fontFeatures: const [FontFeature.tabularFigures()],
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

// ---- now playing ------------------------------------------------------------------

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
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && widget.state.nowPlaying?.playing == true) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  Widget _btn(IconData i, String cmd, double size) => IconButton(
    onPressed: () {
      HapticFeedback.lightImpact();
      widget.state.media(cmd);
    },
    iconSize: size,
    color: kText,
    padding: EdgeInsets.zero,
    icon: Icon(i),
  );

  Widget _art(NowPlaying? np, double radius) {
    final bytes = np?.artKey == null ? null : widget.state.art[np!.artKey];
    return ClipRRect(
      borderRadius: BorderRadius.circular(radius),
      child: bytes != null
          ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
          : Container(
              decoration: const BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topLeft,
                  end: Alignment.bottomRight,
                  colors: [Color(0xFF3A2F6B), Color(0xFF2C2C2E)],
                ),
              ),
              child: const Center(child: Icon(Icons.music_note_rounded, color: Colors.white38, size: 40)),
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final np = widget.state.nowPlaying;
    return LayoutBuilder(
      builder: (context, c) {
        final s = math.min(c.maxWidth, c.maxHeight);
        final pad = (s * 0.07).clamp(10.0, 22.0);
        final wide = c.maxWidth > c.maxHeight * 1.5;
        final pos = np?.positionMs, len = np?.lengthMs;

        final info = Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              np == null ? 'Not Playing' : (np.title.isEmpty ? 'Unknown' : np.title),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: kText, fontSize: (s * 0.075).clamp(15, 26), fontWeight: FontWeight.w700),
            ),
            Text(
              np == null ? 'Play something on your PC' : [np.artist, np.player].where((e) => e.isNotEmpty).join(' · '),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: kMuted, fontSize: (s * 0.055).clamp(12, 18)),
            ),
            SizedBox(height: pad * 0.6),
            ClipRRect(
              borderRadius: BorderRadius.circular(3),
              child: LinearProgressIndicator(
                value: (pos != null && len != null && len > 0) ? pos / len : 0,
                minHeight: 5,
                color: Colors.white,
                backgroundColor: Colors.white24,
              ),
            ),
            const SizedBox(height: 4),
            Row(
              children: [
                Text(_mmss(pos), style: const TextStyle(color: kMuted, fontSize: 11)),
                const Spacer(),
                Text(_mmss(len), style: const TextStyle(color: kMuted, fontSize: 11)),
              ],
            ),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceEvenly,
              children: [
                _btn(Icons.fast_rewind_rounded, 'Previous', (s * 0.12).clamp(26, 44)),
                _btn(
                  np?.playing == true ? Icons.pause_rounded : Icons.play_arrow_rounded,
                  'PlayPause',
                  (s * 0.16).clamp(32, 58),
                ),
                _btn(Icons.fast_forward_rounded, 'Next', (s * 0.12).clamp(26, 44)),
              ],
            ),
          ],
        );

        return Module(
          padding: pad,
          circle: false,
          child: wide
              ? Row(
                  children: [
                    AspectRatio(aspectRatio: 1, child: _art(np, 14)),
                    SizedBox(width: pad),
                    Expanded(child: Center(child: info)),
                  ],
                )
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(
                      child: Align(
                        alignment: Alignment.topLeft,
                        child: AspectRatio(aspectRatio: 1, child: _art(np, 16)),
                      ),
                    ),
                    SizedBox(height: pad * 0.7),
                    info,
                  ],
                ),
        );
      },
    );
  }
}

// ---- mixer ----------------------------------------------------------------------

class MixerTile extends StatelessWidget {
  const MixerTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final a = state.audio;
    final rows = [...a.outputs.where((s) => s.isDefault), ...a.inputs.where((s) => s.isDefault), ...a.apps];
    return Module(
      padding: 10,
      circle: false,
      child: rows.isEmpty
          ? const Center(child: Text('No audio streams', style: TextStyle(color: kMuted)))
          : look.widget
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Padding(padding: EdgeInsets.fromLTRB(6, 4, 6, 4), child: WHeader(icon: Icons.tune_rounded, title: 'Mixer')),
                Expanded(
                  child: ListView(
                    padding: EdgeInsets.zero,
                    children: [for (final s in rows) _MixerRow(stream: s, state: state)],
                  ),
                ),
              ],
            )
          : ListView(
              padding: EdgeInsets.zero,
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
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: Row(
        children: [
          IconButton(
            icon: Icon(icon, color: s.mute ? kRed : kText),
            onPressed: () => widget.state.setMute(s.id, !s.mute),
          ),
          SizedBox(
            width: 110,
            child: Text(s.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: look.widget ? W.title(14, weight: FontWeight.w500) : const TextStyle(color: kText)),
          ),
          Expanded(
            child: SliderTheme(
              data: SliderTheme.of(context).copyWith(
                activeTrackColor: Colors.white,
                thumbColor: Colors.white,
                inactiveTrackColor: kTileHi,
                trackHeight: 6,
              ),
              child: _MixerBar(
                value: (_drag ?? s.volume).clamp(0.0, 1.0),
                onChanged: (v) {
                  setState(() => _drag = v);
                  widget.state.setVolume(s.id, v);
                },
                onChangeEnd: () => setState(() => _drag = null),
              ),
            ),
          ),
          SizedBox(
            width: 36,
            child: Text(
              '${((_drag ?? s.volume) * 100).round()}',
              textAlign: TextAlign.right,
              style: const TextStyle(color: kMuted),
            ),
          ),
          const SizedBox(width: 8),
        ],
      ),
    );
  }
}

// ---- stats ------------------------------------------------------------------------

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
  Widget build(BuildContext context) => ListenableBuilder(listenable: state.statsTick, builder: (context, _) => _build(context));

  Widget _build(BuildContext context) {
    final st = state.stats;
    final metric = tile.metric ?? 'cpu';
    String value = '–', sub = '';
    List<double> hist = const [];
    double max = 100;
    var color = kGreen;
    if (st != null) {
      switch (metric) {
        case 'cpu':
          final pct = (st['cpu_pct'] as num).toDouble();
          value = '${pct.round()}%';
          final t = st['cpu_temp_c'];
          sub = t == null ? 'CPU' : 'CPU · ${(t as num).round()}°';
          hist = state.cpuHistory;
          color = pct > 80 ? kRed : (pct > 50 ? kOrange : kGreen);
        case 'mem':
          value = '${((st['mem_used'] as num) / (st['mem_total'] as num) * 100).round()}%';
          sub = 'Memory · ${_bytes(st['mem_used'])}';
          color = kAccent;
        case 'net':
          value = '${_bytes((st['net_rx_bps'] as num) + (st['net_tx_bps'] as num))}/s';
          sub = 'Network';
          hist = state.netHistory;
          max = hist.isEmpty ? 1 : hist.reduce(math.max).clamp(1, double.infinity);
          color = const Color(0xFF64D2FF);
        default:
          sub = metric;
      }
    }
    return Module(
      circle: false,
      child: LayoutBuilder(
        builder: (context, c) {
          final big = c.maxHeight > 90;
          final valueText = Text(
            value,
            style: const TextStyle(
              color: kText,
              fontSize: 32,
              fontWeight: FontWeight.w700,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
          );
          final label = Text(
            sub.isEmpty ? tile.label : sub,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(color: kMuted, fontSize: 13, fontWeight: FontWeight.w600),
          );
          if (c.maxHeight < 64) {
            // Short tile: one line, label left, value right.
            return Row(
              children: [
                Expanded(child: label),
                const SizedBox(width: 8),
                Flexible(child: FittedBox(fit: BoxFit.scaleDown, child: valueText)),
              ],
            );
          }
          return Stack(
            children: [
              if (hist.length > 1 && big)
                Positioned.fill(top: 26, bottom: 44, child: CustomPaint(painter: _Spark(hist, max, color))),
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  label,
                  const Spacer(),
                  Flexible(flex: 0, child: FittedBox(fit: BoxFit.scaleDown, child: valueText)),
                ],
              ),
            ],
          );
        },
      ),
    );
  }
}

class _Spark extends CustomPainter {
  _Spark(this.values, this.max, this.color);
  final List<double> values;
  final double max;
  final Color color;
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
    canvas.drawPath(
      fill,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [color.withValues(alpha: 0.35), color.withValues(alpha: 0)],
        ).createShader(Offset.zero & size),
    );
    canvas.drawPath(
      path,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.2
        ..strokeJoin = StrokeJoin.round,
    );
  }

  @override
  bool shouldRepaint(covariant _Spark old) => true;
}

// ---- weather (WMO codes from Open-Meteo) ----------------------------------------------

(IconData, String) wmo(int code, bool day) => switch (code) {
  0 => (day ? Icons.wb_sunny_rounded : Icons.nightlight_round, 'Clear'),
  1 || 2 => (day ? Icons.wb_cloudy_rounded : Icons.nights_stay_rounded, code == 1 ? 'Mostly clear' : 'Partly cloudy'),
  3 => (Icons.cloud_rounded, 'Overcast'),
  45 || 48 => (Icons.foggy, 'Fog'),
  51 || 53 || 55 || 56 || 57 => (Icons.grain_rounded, 'Drizzle'),
  61 || 63 || 65 || 66 || 67 || 80 || 81 || 82 => (Icons.water_drop_rounded, code >= 80 ? 'Showers' : 'Rain'),
  71 || 73 || 75 || 77 || 85 || 86 => (Icons.ac_unit_rounded, 'Snow'),
  95 || 96 || 99 => (Icons.thunderstorm_rounded, 'Thunderstorm'),
  _ => (Icons.cloud_queue_rounded, '—'),
};

Color wmoColor(int code, bool day) => switch (code) {
  0 || 1 => day ? const Color(0xFFFFD60A) : const Color(0xFFBF9BFF),
  95 || 96 || 99 => kOrange,
  >= 51 && <= 82 => const Color(0xFF64D2FF),
  _ => const Color(0xFFD1D1D6),
};

class WeatherTile extends StatelessWidget {
  const WeatherTile({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final w = state.weather;
    if (w == null) {
      return const Module(
        circle: false,
        child: Center(
          child: Text('Set a city in the admin panel\n(Integrations → Weather)',
              textAlign: TextAlign.center, style: TextStyle(color: kMuted)),
        ),
      );
    }
    final day = w['is_day'] == true;
    final code = (w['code'] as num).toInt();
    final (icon, desc) = wmo(code, day);
    final unit = (w['unit'] as String).replaceAll('C', '').replaceAll('F', '');
    String t(num v) => '${v.round()}$unit';
    final hourly = (w['hourly'] as List).cast<List>();
    return Module(
      circle: false,
      child: LayoutBuilder(
        builder: (context, c) {
          final tall = c.maxHeight > 150;
          final big = (c.maxHeight * (tall ? 0.26 : 0.42)).clamp(28.0, 84.0);
          final head = Row(
            children: [
              Icon(icon, size: big * 0.85, color: wmoColor(code, day)),
              SizedBox(width: big * 0.25),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    FittedBox(
                      fit: BoxFit.scaleDown,
                      child: Text(t(w['temp'] as num),
                          style: TextStyle(color: kText, fontSize: big, fontWeight: FontWeight.w700, height: 1)),
                    ),
                    Text('$desc · H ${t(w['high'] as num)} L ${t(w['low'] as num)}',
                        maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted)),
                  ],
                ),
              ),
            ],
          );
          return Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text((w['place'] as String).split(',').first,
                  maxLines: 1, overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kMuted, fontSize: 13, fontWeight: FontWeight.w600)),
              Expanded(child: Center(child: head)),
              if (tall)
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: [
                    for (final h in hourly.take(6))
                      Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text('${h[0]}', style: const TextStyle(color: kMuted, fontSize: 12)),
                          const SizedBox(height: 4),
                          Icon(wmo((h[2] as num).toInt(), true).$1, size: 20, color: wmoColor((h[2] as num).toInt(), true)),
                          const SizedBox(height: 4),
                          Text(t(h[1] as num), style: const TextStyle(color: kText, fontWeight: FontWeight.w600)),
                        ],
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

// ---- AI sessions gallery ------------------------------------------------------------------

String _tok(num n) => n >= 1e6 ? '${(n / 1e6).toStringAsFixed(1)}M' : (n >= 1e3 ? '${(n / 1e3).toStringAsFixed(0)}k' : '$n');

class AiSessionsTile extends StatelessWidget {
  const AiSessionsTile({super.key, required this.state, this.embedded = false});
  final DeckState state;
  final bool embedded;

  @override
  Widget build(BuildContext context) => ListenableBuilder(listenable: state.aiTick, builder: (context, _) => _build(context));

  Widget _build(BuildContext context) {
    final ai = state.ai;
    final sessions = ((ai?['sessions'] as List?) ?? const []).cast<Map>();
    return Module(
      circle: false,
      padding: 14,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (look.widget)
            WHeader(
              icon: Icons.auto_awesome_rounded,
              title: 'AI sessions',
              trailing: ai == null ? null : '${_tok(ai['tokens_5h'] as num)} in 5h · ${_tok(ai['tokens_today'] as num)} today',
            )
          else
          Row(
            children: [
              const Icon(Icons.auto_awesome_rounded, color: kAccent, size: 18),
              const SizedBox(width: 8),
              const Text('AI sessions', style: TextStyle(color: kText, fontWeight: FontWeight.w700, fontSize: 15)),
              const Spacer(),
              if (ai != null)
                Text('${_tok(ai['tokens_5h'] as num)} in 5h · ${_tok(ai['tokens_today'] as num)} today',
                    style: const TextStyle(color: kMuted, fontSize: 12)),
            ],
          ),
          const SizedBox(height: 10),
          Expanded(
            child: sessions.isEmpty
                ? const Center(child: Text('No recent Claude Code sessions', style: TextStyle(color: kMuted)))
                : LayoutBuilder(
                    builder: (context, c) {
                      final cols = (c.maxWidth / 260).floor().clamp(1, 4);
                      return GridView.count(
                        physics: embedded ? const NeverScrollableScrollPhysics() : null,
                        primary: embedded ? false : null,
                        padding: EdgeInsets.zero,
                        crossAxisCount: cols,
                        mainAxisSpacing: 10,
                        crossAxisSpacing: 10,
                        // Room for the text at the phone's font size.
                        childAspectRatio: (c.maxWidth / cols) / MediaQuery.textScalerOf(context).scale(118),
                        children: [for (final s in sessions) _AiCard(s: s, state: state)],
                      );
                    },
                  ),
          ),
        ],
      ),
    );
  }
}

class _AiCard extends StatelessWidget {
  const _AiCard({required this.s, required this.state});
  final Map s;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final status = s['status'] as String;
    final (color, label) = switch (status) {
      'waiting' => (kOrange, 'Needs you'),
      'working' => (const Color(0xFF64D2FF), 'Working'),
      'your-turn' => (kGreen, 'Your turn'),
      _ => (kMuted, 'Idle'),
    };
    final age = DateTime.now().millisecondsSinceEpoch ~/ 1000 - (s['last_activity'] as num).toInt();
    final ago = age < 60 ? 'now' : (age < 3600 ? '${age ~/ 60}m' : '${age ~/ 3600}h');
    final detail = (s['detail'] as String).isNotEmpty ? s['detail'] as String : s['last_prompt'] as String;
    final model = (s['model'] as String).replaceFirst('claude-', '');
    final agents = (s['agents_running'] as num?)?.toInt() ?? 0;
    final toks = (s['tokens_today'] as num?) ?? 0;
    return GestureDetector(
      onTap: () => openAiSession(context, state, s['id']),
      child: Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: rowFill,
        gradient: look.widget && !look.pebble && status == 'waiting'
            ? LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [W.orange.withValues(alpha: 0.22), W.orange.withValues(alpha: 0.06)])
            : null,
        borderRadius: BorderRadius.circular(look.pebble ? 26 : (look.widget ? 18 : 16)),
        border: Border.all(color: status == 'waiting' ? kOrange.withValues(alpha: look.widget ? 0.5 : 1) : Colors.transparent, width: look.widget ? 1 : 1.5),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                decoration: BoxDecoration(color: color.withValues(alpha: 0.16), borderRadius: BorderRadius.circular(99)),
                child: Text(label, style: TextStyle(color: color, fontSize: 11, fontWeight: FontWeight.w700)),
              ),
              const Spacer(),
              Text('$model · $ago', style: const TextStyle(color: kMuted, fontSize: 11)),
            ],
          ),
          const SizedBox(height: 6),
          Text(s['title'] as String,
              maxLines: 1, overflow: TextOverflow.ellipsis,
              style: const TextStyle(color: kText, fontWeight: FontWeight.w700)),
          Text(
              [s['project'], s['branch'], if (agents > 0) '$agents agent${agents == 1 ? '' : 's'}', if (toks > 0) tokens(toks)]
                  .where((x) => (x as String).isNotEmpty)
                  .join(' · '),
              maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted, fontSize: 12)),
          const Spacer(),
          Text(detail, maxLines: 1, overflow: TextOverflow.ellipsis,
              style: TextStyle(color: status == 'waiting' || detail.contains('approval') ? kOrange : kMuted, fontSize: 12)),
        ],
      ),
    ));
  }
}

// ---- PC notifications ---------------------------------------------------------------------

class NotificationsTile extends StatelessWidget {
  const NotificationsTile({super.key, required this.state, this.embedded = false});
  final DeckState state;

  /// Inside a scrolling page (Glance): never scroll by itself.
  final bool embedded;

  String _ago(int t) {
    final s = DateTime.now().millisecondsSinceEpoch ~/ 1000 - t;
    return s < 60 ? 'now' : (s < 3600 ? '${s ~/ 60}m' : '${s ~/ 3600}h');
  }

  @override
  Widget build(BuildContext context) {
    final list = state.notifications;
    return Module(
      circle: false,
      padding: 12,
      child: look.widget && !embedded
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                WHeader(icon: Icons.notifications_rounded, title: 'Notifications', trailing: list.isEmpty ? null : '${list.length}'),
                const SizedBox(height: 8),
                Expanded(child: _notifList(list)),
              ],
            )
          : _notifList(list),
    );
  }

  Widget _notifList(List<Map<String, dynamic>> list) =>
      list.isEmpty
          ? const Center(child: Text('No notifications', style: TextStyle(color: kMuted)))
          : ListView.separated(
              physics: embedded ? const NeverScrollableScrollPhysics() : null,
              primary: embedded ? false : null,
              padding: EdgeInsets.zero,
              itemCount: list.length,
              separatorBuilder: (_, _) => const Divider(height: 10, color: kLine),
              itemBuilder: (context, i) {
                final n = list[i];
                return Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Icon(Icons.notifications_rounded, size: 18, color: kMuted),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text('${n['title']}', maxLines: 1, overflow: TextOverflow.ellipsis,
                              style: const TextStyle(color: kText, fontWeight: FontWeight.w600)),
                          if ((n['body'] as String).isNotEmpty)
                            Text('${n['body']}', maxLines: 2, overflow: TextOverflow.ellipsis,
                                style: const TextStyle(color: kMuted, fontSize: 12.5)),
                        ],
                      ),
                    ),
                    Text('${n['app']} · ${_ago((n['time'] as num).toInt())}',
                        style: const TextStyle(color: kMuted, fontSize: 11)),
                  ],
                );
              },
            );
}

// ---- checklist -------------------------------------------------------------------------

class NotesTile extends StatelessWidget {
  const NotesTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  Future<void> _add(BuildContext context, String note) async {
    final ctl = TextEditingController();
    final text = await showDialog<String>(
      context: context,
      builder: (c) => AlertDialog(
        backgroundColor: kTile,
        title: const Text('Add item'),
        content: TextField(controller: ctl, autofocus: true, onSubmitted: (v) => Navigator.pop(c, v)),
        actions: [
          TextButton(onPressed: () => Navigator.pop(c), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(c, ctl.text), child: const Text('Add')),
        ],
      ),
    );
    if (text != null && text.trim().isNotEmpty) state.noteOp({'Add': {'note': note, 'text': text.trim()}});
  }

  @override
  Widget build(BuildContext context) {
    final id = tile.metric ?? 'todo';
    final n = state.notes[id];
    final items = ((n?['items'] as List?) ?? const []).cast<Map>();
    final done = items.where((i) => i['done'] == true).length;
    return Module(
      circle: false,
      padding: 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (look.widget)
            WHeader(
              icon: Icons.checklist_rounded,
              title: n?['title'] as String? ?? tile.label,
              trailing: items.isEmpty ? null : '$done of ${items.length}',
              action: GestureDetector(
                onTap: n == null ? null : () => _add(context, id),
                child: const Padding(padding: EdgeInsets.only(left: 8), child: Icon(Icons.add_circle_rounded, color: W.orange, size: 22)),
              ),
            )
          else
          Row(
            children: [
              Expanded(
                child: Text(
                  n?['title'] as String? ?? tile.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kText, fontWeight: FontWeight.w700, fontSize: 15),
                ),
              ),
              if (done > 0)
                IconButton(
                  tooltip: 'Clear done',
                  visualDensity: VisualDensity.compact,
                  onPressed: () => state.noteOp({'ClearDone': {'note': id}}),
                  icon: const Icon(Icons.cleaning_services_rounded, size: 18, color: kMuted),
                ),
              IconButton(
                tooltip: 'Add',
                visualDensity: VisualDensity.compact,
                onPressed: n == null ? null : () => _add(context, id),
                icon: const Icon(Icons.add_circle_rounded, color: kOrange),
              ),
            ],
          ),
          Expanded(
            child: n == null
                ? const Center(child: Text('Checklist not found', style: TextStyle(color: kMuted)))
                : items.isEmpty
                ? const Center(child: Text('Nothing here. Tap + to add.', style: TextStyle(color: kMuted)))
                : ListView.builder(
                    padding: EdgeInsets.zero,
                    itemCount: items.length,
                    itemBuilder: (context, i) {
                      final it = items[i];
                      final d = it['done'] == true;
                      return InkWell(
                        onTap: () {
                          HapticFeedback.selectionClick();
                          state.noteOp({'Toggle': {'note': id, 'index': i}});
                        },
                        child: Padding(
                          padding: const EdgeInsets.symmetric(vertical: 5),
                          child: Row(
                            children: [
                              Icon(d ? Icons.check_circle_rounded : Icons.radio_button_unchecked_rounded,
                                  size: 22, color: d ? kOrange : kMuted),
                              const SizedBox(width: 10),
                              Expanded(
                                child: Text(
                                  it['text'] as String? ?? '',
                                  style: TextStyle(
                                    color: d ? kMuted : kText,
                                    decoration: d ? TextDecoration.lineThrough : null,
                                  ),
                                ),
                              ),
                            ],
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

// ---- plugin widget card ------------------------------------------------------------

class CardTile extends StatelessWidget {
  const CardTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final c = state.tileStates[tile.id];
    final card = c is Map ? c : const {};
    final title = (card['title'] as String?)?.isNotEmpty == true ? card['title'] as String : tile.label;
    // Webhook values may also be plain text, numbers or on/off.
    final value = switch (c) {
      Map() => (card['value'] as String?) ?? '…',
      String s => s,
      double v => v == v.roundToDouble() ? v.toStringAsFixed(0) : v.toStringAsFixed(2),
      bool b => b ? 'On' : 'Off',
      _ => '…',
    };
    final sub = (card['sub'] as String?) ?? '';
    return Module(
      circle: false,
      child: LayoutBuilder(
        builder: (context, c) {
          final short = c.maxHeight < 64;
          final titleW = Text(
            look.widget ? title.toUpperCase() : title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: look.widget ? W.eyebrow(11) : const TextStyle(color: kMuted, fontSize: 13, fontWeight: FontWeight.w600),
          );
          final valueW = FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: Text(value, style: look.widget ? W.display(34) : const TextStyle(color: kText, fontSize: 30, fontWeight: FontWeight.w700)),
          );
          if (short) {
            return Row(children: [Expanded(child: titleW), const SizedBox(width: 8), Flexible(child: valueW)]);
          }
          return Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              titleW,
              const Spacer(),
              valueW,
              if (sub.isNotEmpty)
                Text(sub, maxLines: 2, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted, fontSize: 12)),
            ],
          );
        },
      ),
    );
  }
}

// ---- clock (StandBy style) ----------------------------------------------------------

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
    const days = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];
    const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    final hh = n.hour.toString().padLeft(2, '0'), mm = n.minute.toString().padLeft(2, '0');
    // No module: StandBy draws the clock straight on black.
    return LayoutBuilder(
      builder: (context, c) => Padding(
        padding: EdgeInsets.symmetric(horizontal: c.maxWidth * 0.04),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              '${days[n.weekday - 1]}, ${n.day} ${months[n.month - 1]}',
              style: TextStyle(color: kRed, fontSize: (c.maxHeight * 0.1).clamp(12, 26), fontWeight: FontWeight.w600),
            ),
            Flexible(
              child: FittedBox(
                child: Text(
                  '$hh:$mm',
                  style: const TextStyle(
                    color: kText,
                    fontSize: 120,
                    height: 1.0,
                    fontWeight: FontWeight.w700,
                    letterSpacing: -2,
                    fontFeatures: [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

// ---- feeds (calendar, GitHub, play queue, streams) ---------------------------

IconData feedIcon(String id) => switch (id.split(':').first) {
  'calendar' => Icons.event_rounded,
  'github' => Icons.merge_type_rounded,
  'queue' => Icons.queue_music_rounded,
  'twitch' => Icons.live_tv_rounded,
  'youtube' => Icons.smart_display_rounded,
  'mqtt' => Icons.sensors_rounded,
  _ => Icons.view_list_rounded,
};

/// A list row's fill inside a widget.
Color get rowFill => look.pebble ? P.surfaceHi : (look.widget ? W.row : kTileHi);

Color accentColor(String a) => switch (a) {
  'red' => kRed,
  'orange' => kOrange,
  'green' => kGreen,
  'blue' => const Color(0xFF64D2FF),
  'purple' => kAccent,
  _ => kMuted,
};

class FeedTile extends StatelessWidget {
  const FeedTile({super.key, required this.tile, required this.state, this.embedded = false});
  final TileDef tile;
  final DeckState state;
  final bool embedded;

  @override
  Widget build(BuildContext context) {
    final id = tile.metric ?? '';
    final f = state.feeds[id];
    final items = ((f?['items'] as List?) ?? const []).cast<Map>();
    final title = (f?['title'] as String?) ?? (tile.label.isNotEmpty ? tile.label : id);
    return Module(
      circle: false,
      padding: 14,
      child: LayoutBuilder(builder: (context, c) {
        final compact = c.maxHeight < 90;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (look.widget)
              WHeader(icon: feedIcon(id), title: title, trailing: f?['status'] as String?)
            else
            Row(children: [
              Icon(feedIcon(id), color: kAccent, size: 18),
              const SizedBox(width: 8),
              Expanded(
                child: Text(title,
                    maxLines: 1, overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: kText, fontWeight: FontWeight.w700, fontSize: 15)),
              ),
              if ((f?['status'] as String? ?? '').isNotEmpty)
                Flexible(
                  child: Text(f!['status'],
                      maxLines: 1, overflow: TextOverflow.ellipsis,
                      style: const TextStyle(color: kMuted, fontSize: 12)),
                ),
            ]),
            if (!compact) const SizedBox(height: 8),
            Expanded(
              child: f == null
                  ? const Center(child: Text('Not set up — see Integrations', style: TextStyle(color: kMuted)))
                  : items.isEmpty
                      ? const Center(child: Text('Nothing here', style: TextStyle(color: kMuted)))
                      : ListView.separated(
                          physics: embedded ? const NeverScrollableScrollPhysics() : null,
                          primary: embedded ? false : null,
                          padding: EdgeInsets.zero,
                          itemCount: items.length,
                          separatorBuilder: (_, _) => const SizedBox(height: 6),
                          itemBuilder: (context, i) => _FeedRow(
                            item: items[i],
                            onTap: items[i]['tap'] == null ? null : () => state.feedTap(id, items[i]['tap']),
                          ),
                        ),
            ),
          ],
        );
      }),
    );
  }
}

class _FeedRow extends StatelessWidget {
  const _FeedRow({required this.item, this.onTap});
  final Map item;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final sub = item['sub'] as String? ?? '';
    final trailing = item['trailing'] as String? ?? '';
    // Pebble: stacked pills.
    final pill = look.pebble;
    return Material(
      color: rowFill,
      shape: pill ? const StadiumBorder() : RoundedRectangleBorder(borderRadius: BorderRadius.circular(look.widget ? 14 : 12)),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap,
        child: Padding(
          padding: EdgeInsets.symmetric(horizontal: pill ? 16 : 10, vertical: 8),
          child: Row(children: [
            Container(
              width: 8, height: 8,
              decoration: BoxDecoration(color: accentColor(item['accent'] as String? ?? ''), shape: BoxShape.circle),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                Text(item['title'] as String? ?? '',
                    maxLines: 1, overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: kText, fontSize: 14, fontWeight: FontWeight.w600)),
                if (sub.isNotEmpty)
                  Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(color: kMuted, fontSize: 12)),
              ]),
            ),
            if (trailing.isNotEmpty) ...[
              const SizedBox(width: 8),
              Text(trailing, style: const TextStyle(color: kMuted, fontSize: 12, fontFeatures: [FontFeature.tabularFigures()])),
            ],
          ]),
        ),
      ),
    );
  }
}

/// Mixer volume bar: sideways swipes always move it (never the page);
/// vertical swipes still scroll the mixer.
class _MixerBar extends StatelessWidget {
  const _MixerBar({required this.value, required this.onChanged, required this.onChangeEnd});
  final double value;
  final ValueChanged<double> onChanged;
  final VoidCallback onChangeEnd;

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    final w = c.maxWidth;
    double at(double x) => (x / w).clamp(0.0, 1.0);
    return RawGestureDetector(
      behavior: HitTestBehavior.opaque,
      gestures: {
        QuickHorizontalDrag: GestureRecognizerFactoryWithHandlers<QuickHorizontalDrag>(QuickHorizontalDrag.new, (r) {
          r
            ..onUpdate = ((d) => onChanged(at(d.localPosition.dx)))
            ..onEnd = ((_) => onChangeEnd())
            ..onCancel = onChangeEnd;
        }),
        TapGestureRecognizer: GestureRecognizerFactoryWithHandlers<TapGestureRecognizer>(TapGestureRecognizer.new, (r) {
          r.onTapUp = (d) {
            onChanged(at(d.localPosition.dx));
            onChangeEnd();
          };
        }),
      },
      child: SizedBox(
        height: 36,
        child: Center(
          child: SizedBox(
            height: 18,
            child: Stack(alignment: Alignment.centerLeft, clipBehavior: Clip.none, children: [
            Container(height: look.widget ? 8 : 6, decoration: BoxDecoration(color: look.widget ? W.control : kTileHi, borderRadius: BorderRadius.circular(4))),
            FractionallySizedBox(
              widthFactor: value,
              child: Container(height: look.widget ? 8 : 6, decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(4))),
            ),
            Positioned(
              left: (w - 18) * value,
              child: Container(
                width: 18,
                height: 18,
                decoration: const BoxDecoration(color: Colors.white, shape: BoxShape.circle,
                    boxShadow: [BoxShadow(color: Colors.black45, blurRadius: 4)]),
              ),
            ),
          ]),
          ),
        ),
      ),
    );
  });
}
