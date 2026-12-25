import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'ask_layer.dart';
import 'ai_screen.dart';
import 'apps_tiles.dart';
import 'deck_state.dart';
import 'dev_tiles.dart';
import 'glance.dart';
import 'phone_media.dart' show PhoneMediaTile;
import 'controls.dart' show ControlsGroup;
import 'away.dart' show AwayTile;
import 'steer.dart';
import 'notif_actions.dart';
import 'theme.dart';
import 'timers.dart';
import 'touchpad.dart';
import 'wdesktop.dart' show desktopFeed;
import 'wtiles.dart';
import 'waudio.dart';
import 'waudio_devices.dart' show AudioDevicesTile;
import 'wmusic_view.dart' show musicView;
import 'wweather.dart';
import 'feedback.dart';
import 'wsheets.dart' show askText;
import 'zoom_morph.dart' show laidFor;

// StandBy / Control Center palette: true black (OLED), iOS dark grays,
// white for "on".
const kBg = Color(0xFF000000);
const kTile = Color(0xFF1C1C1E);
const kTileHi = Color(0xFF2C2C2E);
const kLine = Color(0x14FFFFFF);
const kText = Color(0xFFFFFFFF);
const kMuted = Color(0x99EBEBF5);
const kAccent = Color(0xFF9B8CFF);
const kRed = Color(0xFFFF453A);
const kOrange = Color(0xFFFF9F0A);
const kGreen = Color(0xFF30D158);


IconData iconFor(String? name) => switch (name) {
  'skip_previous' => Icons.skip_previous_rounded,
  'skip_next' => Icons.skip_next_rounded,
  'play_pause' => Icons.play_arrow_rounded,
  'mic' => Icons.mic_rounded,
  'mic_off' => Icons.mic_off_rounded,
  'discord_mute' || 'obs_mute' => Icons.mic_off_rounded,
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
  'headset_off' => Icons.headset_off_rounded,
  'call_end' => Icons.call_end_rounded,
  'pan_tool' => Icons.pan_tool_rounded,
  'videocam_off' => Icons.videocam_off_rounded,
  'groups' => Icons.groups_rounded,
  'pause' => Icons.pause_rounded,
  'visibility' => Icons.visibility_rounded,
  // Desktop widgets.
  'desk_prev' => Icons.keyboard_double_arrow_left_rounded,
  'desk_next' => Icons.keyboard_double_arrow_right_rounded,
  'snap_left' => Icons.align_horizontal_left_rounded,
  'snap_right' => Icons.align_horizontal_right_rounded,
  'maximize' => Icons.crop_square_rounded,
  'fullscreen' => Icons.fullscreen_rounded,
  'center' => Icons.center_focus_strong_rounded,
  'tile' => Icons.grid_view_rounded,
  'layout' => Icons.dashboard_rounded,
  'monitor' => Icons.monitor_rounded,
  'brightness' => Icons.brightness_6_rounded,
  'speed' => Icons.speed_rounded,
  'eco' => Icons.eco_rounded,
  'balance' => Icons.balance_rounded,
  'focus' => Icons.do_not_disturb_on_total_silence_rounded,
  'coffee' => Icons.coffee_rounded,
  'snippet' => Icons.short_text_rounded,
  'slide_next' => Icons.chevron_right_rounded,
  'slide_prev' => Icons.chevron_left_rounded,
  'slide_black' => Icons.dark_mode_rounded,
  'panic_mute' => Icons.volume_off_rounded,
  'bedtime' => Icons.bedtime_rounded,
  'stop' => Icons.stop_rounded,
  'campaign' => Icons.campaign_rounded,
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
  child: AwayTile(state: s, kind: t.kind, child: _tileOf(t, s)),
);

Widget _tileOf(TileDef t, DeckState s) {
  // A volume slider for the mic or speaker: the mic/speaker control.
  final audio = t.kind == 'Slider' ? audioTarget(t.icon, t.label) : null;
  if (audio != null) return WAudioControl(state: s, target: audio, label: t.label, round: false);
  return switch (t.kind) {
    'NowPlaying' => WMusic(state: s),
    'Clock' => WClock(state: s),
    'Weather' => WWeather(state: s),
    'Stat' => WStat(metric: t.metric ?? 'cpu', label: t.label, state: s, tileId: t.id),
    'WeatherView' => weatherView(t.metric ?? 'sky', s),
    'MusicView' => musicView(t.metric ?? 'vinyl', s),
    'Controls' => ControlsGroup(state: s),
    'Button' => PressTile(tile: t, state: s),
    'Toggle' => PressTile(tile: t, state: s, toggle: true),
    'Touchpad' => PressTile(tile: t, state: s, opensTouchpad: true),
    'PhoneMic' || 'PhoneCamera' => PhoneMediaTile(tile: t, state: s),
    'PcAudioHere' => PressTile(tile: t, state: s, toggle: true),
    'Slider' => SliderTile(tile: t, state: s),
    'Mixer' => MixerTile(state: s),
    'Plugin' || 'Display' => CardTile(tile: t, state: s),
    'Notes' => NotesTile(tile: t, state: s),
    'Notifications' => NotificationsTile(state: s),
    'AiSessions' => AiSessionsTile(state: s),
    'Glance' => GlanceTile(state: s),
    'AiUsage' => AiUsageTile(state: s),
    'Timer' => TimerTile(id: t.id, tools: s.time),
    'Pomodoro' => PomodoroTile(id: t.id, tools: s.time),
    'Stopwatch' => StopwatchTile(id: t.id, tools: s.time),
    'Feed' when (t.metric ?? '').startsWith('task:') => TaskTile(tile: t, state: s),
    'Feed' when (t.metric ?? '').startsWith('desktop:') => desktopFeed(t, s),
    'Feed' => switch (t.metric) {
        'soundboard' => SoundboardTile(tile: t, state: s),
        'sound:panic' => PanicTile(tile: t, state: s),
        'sound:sleep' => SleepTile(tile: t, state: s),
        'sound:duck' => DuckTile(tile: t, state: s),
        'audio:routes' => RoutesTile(tile: t, state: s),
        'audio:devices' => AudioDevicesTile(tile: t, state: s),
        _ => feedWidget(t, s),
      },
    'Stack' => SmartStackTile(tile: t, state: s),
    'Panel' => PanelTile(tile: t, state: s),
    _ => Module(child: Center(child: Text(t.kind, style: const TextStyle(color: kMuted)))),
  };
}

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

/// How far a finger may move and still be tapping: past this the pager
/// takes the touch as a swipe (Android's own figure on a phone).
double tapSlopOf(BuildContext context) => MediaQuery.maybeGestureSettingsOf(context)?.touchSlop ?? kTouchSlop;

class _PressTileState extends State<PressTile> {
  bool _down = false;

  /// A press went to the PC and its release hasn't.
  bool _sent = false;

  /// The finger left the tile's tap (a page swipe): nothing fires.
  bool _swiped = false;
  Offset _at = Offset.zero, _still = Offset.zero;
  int? _pointer; // the finger that counts (a second one changes nothing)

  Timer? _hold, _fire;

  /// A finger resting this long on a button means it: the press goes out
  /// while it's still down. The PC doesn't say which buttons do something
  /// on release (push to talk), so every button can be held.
  static const _rest = Duration(milliseconds: 120);

  /// Touchpad and phone-side toggles act here, on lift.
  bool get _local => widget.opensTouchpad || const {'PhoneMic', 'PhoneCamera', 'PcAudioHere'}.contains(widget.tile.kind);

  @override
  void dispose() {
    _hold?.cancel();
    _fire?.cancel();
    _pointer = null; // its finger may still be down: no more events here
    _release(); // gone while held (the screen changed): never leave it pressed
    super.dispose();
  }

  void _press() {
    _fire?.cancel();
    if (!_sent) _sent = widget.state.press(widget.tile.id);
  }

  void _release() {
    if (!_sent) return;
    _sent = false;
    widget.state.release(widget.tile.id);
  }

  void _pointerDown(PointerDownEvent e) {
    if (_pointer != null) return;
    _pointer = e.pointer;
    _swiped = false;
    _at = _still = e.position;
    if (!_local) _restSoon();
    setState(() => _down = true);
    if (!widget.state.linkLost) Fb.click();
  }

  void _restSoon() {
    _fire?.cancel();
    _fire = Timer(_rest, () {
      if (!mounted || !_down || _swiped) return;
      _press();
      // Mute toggles: holding flips them only while held (push to talk /
      // push to mute); a firm tick says the hold took (the PC counts from
      // the press too).
      _hold?.cancel();
      if (widget.toggle) {
        _hold = Timer(const Duration(milliseconds: 350), () {
          if (mounted && _down) Fb.bump();
        });
      }
    });
  }

  void _pointerMove(PointerMoveEvent e) {
    if (e.pointer != _pointer || _swiped || _sent) return;
    if ((e.position - _at).distance > tapSlopOf(context)) {
      _swiped = true;
      _fire?.cancel();
      _hold?.cancel();
      setState(() => _down = false);
    } else if (!_local && (e.position - _still).distance > 3) {
      // Still on its way somewhere (a slow swipe): not resting yet.
      _still = e.position;
      _restSoon();
    }
  }

  void _pointerUp(PointerEvent e) {
    if (e.pointer != _pointer) return;
    _pointer = null;
    _fire?.cancel();
    _hold?.cancel();
    final tapped = _down && !_swiped && e is PointerUpEvent;
    if (tapped && !_local) _press(); // a quick tap: both now
    _release();
    if (_down) setState(() => _down = false);
    if (tapped && _local) _act();
  }

  void _act() {
    if (widget.opensTouchpad) {
      Navigator.of(context).push(MaterialPageRoute(builder: (_) => TouchpadScreen(state: widget.state)));
      return;
    }
    final m = widget.state.phoneMedia;
    // Away from the PC: turning off works, turning on has nowhere to go.
    final on = switch (widget.tile.kind) {
      'PhoneMic' => m.mic,
      'PhoneCamera' => m.camera,
      _ => m.pcAudio,
    };
    if (!on && widget.state.refused()) return;
    switch (widget.tile.kind) {
      case 'PhoneMic':
        m.toggleMic();
      case 'PhoneCamera':
        m.toggleCamera();
      case 'PcAudioHere':
        m.togglePcAudio();
    }
  }

  /// A screen reader's tap.
  void _tap() {
    Fb.click();
    if (_local) return _act();
    _press();
    _release();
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
    // Widget style mic/speaker mutes: tap, drag for volume, hold to push.
    final target = t.kind == 'Toggle' ? audioTarget(t.icon, t.label) : null;
    if (target != null) {
      return WAudioControl(state: widget.state, target: target, label: label, round: t.w == 1 && t.h == 1);
    }
    final icon = t.icon ?? '';
    // Colour by meaning: a muted mic is orange, a muted speaker red.
    final tint = icon == 'panic_mute' || icon.contains('volume') ? W.red : (icon.contains('mic') || icon.endsWith('_mute') ? W.orange : Colors.black);
    return Semantics(
      label: label,
      button: true,
      toggled: widget.toggle ? on : null,
      onTap: _tap,
      excludeSemantics: true,
      child: Listener(
        onPointerDown: _pointerDown,
        onPointerMove: _pointerMove,
        onPointerUp: _pointerUp,
        onPointerCancel: _pointerUp,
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
  const SliderTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;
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
    Fb.slide(v);
    final now = DateTime.now();
    if (now.difference(_lastSent).inMilliseconds > 40) {
      _lastSent = now;
      _send(v);
    }
  }

  void _send(double v) => widget.state.slider(widget.tile.id, v);

  void _end() {
    Fb.slideEnd();
    if (_drag != null) _send(_drag!);
    setState(() => _drag = null);
  }

  @override
  Widget build(BuildContext context) {
    final remote = widget.state.tileStates[widget.tile.id];
    final v = _drag ?? (remote is double ? remote : 0.0);
    return LayoutBuilder(
      builder: (context, c) {
        final vertical = c.maxHeight > c.maxWidth;
        double frac(Offset p) => vertical ? 1 - p.dy / c.maxHeight : p.dx / c.maxWidth;
        final thick = vertical ? c.maxWidth : c.maxHeight;
        final radius = thick / 2;
        // Icon sits at the start; it turns dark once the white fill covers it.
        final covered = v > (thick * 0.6) / (vertical ? c.maxHeight : c.maxWidth);
        final iconName = widget.tile.icon ?? 'volume_up';
        final icon = Icon(
          v == 0 && iconName.contains('volume') ? Icons.volume_off_rounded : iconFor(iconName),
          color: covered ? Colors.black : kText,
          size: (thick * 0.34).clamp(18, 34),
        );
        final length = vertical ? c.maxHeight : c.maxWidth;
        // A screen reader's step: 5 %.
        void step(double by) => _send((v + by).clamp(0.0, 1.0));
        String pct(double x) => '${(x.clamp(0.0, 1.0) * 100).round()}%';
        return Semantics(
          slider: true,
          label: widget.tile.label.isEmpty ? 'Slider' : widget.tile.label,
          value: pct(v),
          increasedValue: pct(v + 0.05),
          decreasedValue: pct(v - 0.05),
          onIncrease: () => step(0.05),
          onDecrease: () => step(-0.05),
          excludeSemantics: true,
          child: RawGestureDetector(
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
                  Container(color: W.control),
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
          : Column(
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
            tooltip: s.mute ? 'Unmute ${s.label}' : 'Mute ${s.label}',
            icon: Icon(icon, color: s.mute ? kRed : kText),
            onPressed: () => widget.state.setMute(s.id, !s.mute),
          ),
          SizedBox(
            width: 110,
            child: Text(s.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14, weight: FontWeight.w500)),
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
                  Fb.slide(v);
                  widget.state.setVolume(s.id, v);
                },
                onChangeEnd: () {
                  Fb.slideEnd();
                  setState(() => _drag = null);
                },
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
      return Module(
        circle: false,
        child: const Center(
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
          final tall = laidFor(context, c).height > 150;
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
    // Asks waiting: amber ring, and a tap opens the card out of it.
    return AskAttention(
      state: state,
      anchor: !embedded,
      child: Module(
      circle: false,
      padding: 14,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          WHeader(
            icon: Icons.auto_awesome_rounded,
            title: 'AI sessions',
            trailing: ai == null ? null : '${_tok(ai['tokens_5h'] as num)} in 5h · ${_tok(ai['tokens_today'] as num)} today',
            action: state.steerProjects.isEmpty
                ? null
                : Semantics(
                    label: 'New task',
                    button: true,
                    child: GestureDetector(
                      key: const ValueKey('new-task'),
                      behavior: HitTestBehavior.opaque,
                      onTap: () => showNewTask(context, state),
                      child: const Padding(padding: EdgeInsets.only(left: 12), child: Icon(Icons.add_circle_rounded, size: 24, color: W.ink)),
                    ),
                  ),
          ),
          const SizedBox(height: 10),
          // An agent waits for an answer: tap to answer it.
          ListenableBuilder(listenable: state, builder: (context, _) => AskStrip(state: state)),
          Expanded(
            child: sessions.isEmpty
                ? const Center(child: Text('No recent Claude Code sessions', style: TextStyle(color: kMuted)))
                : LayoutBuilder(
                    builder: (context, c) {
                      final cols = (laidFor(context, c).width / 260).floor().clamp(1, 4);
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
        gradient: status == 'waiting'
            ? LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [W.orange.withValues(alpha: 0.22), W.orange.withValues(alpha: 0.06)])
            : null,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: status == 'waiting' ? kOrange.withValues(alpha: 0.5) : Colors.transparent, width: 1),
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
              [profileLabel('${s['profile'] ?? ''}'), s['project'], s['branch'], if (agents > 0) '$agents agent${agents == 1 ? '' : 's'}', if (toks > 0) tokens(toks)]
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
      child: !embedded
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
                return InkWell(
                  onTap: () {
                    Fb.tick();
                    showNotification(context, state, n);
                  },
                  child: Row(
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
                  ),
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
    final text = await askText(context, 'Add item', '');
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
          WHeader(
            icon: Icons.checklist_rounded,
            title: n?['title'] as String? ?? tile.label,
            trailing: items.isEmpty ? null : '$done of ${items.length}',
            action: GestureDetector(
              onTap: n == null ? null : () => _add(context, id),
              child: const Padding(padding: EdgeInsets.only(left: 8), child: Icon(Icons.add_circle_rounded, color: W.orange, size: 22)),
            ),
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
                          Fb.tick();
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
          final short = laidFor(context, c).height < 64;
          final titleW = Text(
            title.toUpperCase(),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: W.eyebrow(11),
          );
          final valueW = FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: Text(value, style: W.display(34)),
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

// ---- feeds (calendar, GitHub, play queue, streams) ---------------------------

IconData feedIcon(String id) => switch (id.split(':').first) {
  'inbox' => Icons.inbox_rounded,
  'agents' => Icons.auto_awesome_rounded,
  'calendar' => Icons.event_rounded,
  'github' => Icons.merge_type_rounded,
  'queue' => Icons.queue_music_rounded,
  'twitch' => Icons.live_tv_rounded,
  'youtube' => Icons.smart_display_rounded,
  'mqtt' => Icons.sensors_rounded,
  'discord' => Icons.headset_mic_rounded,
  'obs' => Icons.videocam_rounded,
  'desktop' => Icons.desktop_windows_rounded,
  'soundboard' => Icons.graphic_eq_rounded,
  'sound' => switch (id) {
      'sound:panic' => Icons.volume_off_rounded,
      'sound:sleep' => Icons.bedtime_rounded,
      _ => Icons.volume_down_rounded,
    },
  'audio' => Icons.alt_route_rounded,
  'task' => Icons.terminal_rounded,
  'dev' => switch (id) {
      'dev:docker' => Icons.inventory_2_rounded,
      'dev:services' => Icons.settings_suggest_rounded,
      'dev:servers' => Icons.dns_rounded,
      _ => Icons.terminal_rounded,
    },
  'projects' => Icons.folder_open_rounded,
  'day' => switch (id) {
      'day:stremio' => Icons.smart_display_rounded,
      'day:episodes' => Icons.new_releases_rounded,
      'day:steam' => Icons.sports_esports_rounded,
      'day:editor' => Icons.code_rounded,
      'day:news' => Icons.newspaper_rounded,
      'day:podcasts' => Icons.podcasts_rounded,
      'day:markets' => Icons.show_chart_rounded,
      'day:sports' => Icons.sports_soccer_rounded,
      'day:tasks' => Icons.task_alt_rounded,
      'day:mail' => Icons.mail_rounded,
      'day:plex' => Icons.live_tv_rounded,
      'day:messages' => Icons.chat_bubble_rounded,
      'day:notes' => Icons.sticky_note_2_rounded,
      'day:files' => Icons.download_done_rounded,
      'day:torrents' => Icons.downloading_rounded,
      'day:habits' => Icons.checklist_rounded,
      'day:github' => Icons.inbox_rounded,
      'day:player' => Icons.movie_rounded,
      'day:books' => Icons.headphones_rounded,
      'day:slack' => Icons.tag_rounded,
      'day:cloud' => Icons.cloud_done_rounded,
      'day:home' => Icons.lightbulb_rounded,
      'day:twitch' => Icons.live_tv_rounded,
      'day:youtube' => Icons.subscriptions_rounded,
      'day:library' => Icons.library_music_rounded,
      'day:devices' => Icons.speaker_group_rounded,
      _ => Icons.view_list_rounded,
    },
  'pc' => switch (id) {
      'pc:wifi' => Icons.wifi_rounded,
      'pc:bluetooth' => Icons.bluetooth_rounded,
      _ => Icons.speed_rounded,
    },
  _ => Icons.view_list_rounded,
};

/// A list row's fill inside a widget.
Color get rowFill => W.row;

Color accentColor(String a) => switch (a) {
  'red' => kRed,
  'orange' => kOrange,
  'green' => kGreen,
  'blue' => const Color(0xFF64D2FF),
  'purple' => kAccent,
  _ => kMuted,
};

/// Lists that take typed words: (button, title, hint, what the tap starts with).
const _typed = {
  'day:library': (Icons.search_rounded, 'Search music', 'Song, artist or album', 'Search', 'find:'),
  'day:tasks': (Icons.add_rounded, 'New task for today', 'What needs doing?', 'Add', 'add:'),
};

class FeedTile extends StatelessWidget {
  const FeedTile({super.key, required this.tile, required this.state, this.embedded = false});
  final TileDef tile;
  final DeckState state;
  final bool embedded;

  Widget? _typing(BuildContext context, String id) {
    final t = _typed[id];
    if (t == null) return null;
    Future<void> ask() async {
      final text = await askText(context, t.$2, '', hint: t.$3, done: t.$4);
      if (text != null && text.trim().isNotEmpty) state.feedTap(id, '${t.$5}${text.trim()}');
    }

    return Semantics(
      label: t.$2,
      button: true,
      excludeSemantics: true,
      onTap: ask,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: ask,
        child: SizedBox(width: 36, height: 24, child: Icon(t.$1, size: 20, color: W.ink)),
      ),
    );
  }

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
        final compact = laidFor(context, c).height < 90;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            WHeader(icon: feedIcon(id), title: title, trailing: f?['status'] as String?, action: f == null || embedded ? null : _typing(context, id)),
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
                          itemBuilder: (context, i) {
                            final item = items[i];
                            // Dev rows open their controls + log (no accidental stops).
                            final dev = isDevFeed(id) ? devSource(item) : null;
                            final pic = '${item['image'] ?? ''}';
                            return _FeedRow(
                              item: item,
                              // An add-on's camera.
                              picture: pic.startsWith('addon:') ? state.cover(pic) : null,
                              pictured: pic.startsWith('addon:'),
                              onTap: dev != null
                                  ? () => showDevSheet(context, state, feed: id, source: dev, title: item['title'] as String? ?? dev)
                                  : item['tap'] == null
                                      ? null
                                      : () {
                                          final tap = '${item['tap']}';
                                          if (!openRow(context, state, tap)) state.feedTap(id, tap);
                                        },
                            );
                          },
                        ),
            ),
          ],
        );
      }),
    );
  }
}

class _KeepLast extends StatefulWidget {
  const _KeepLast({required this.image, required this.label});
  final ImageProvider? image;
  final String label;
  @override
  State<_KeepLast> createState() => _KeepLastState();
}

class _KeepLastState extends State<_KeepLast> {
  ImageProvider? _last;

  @override
  Widget build(BuildContext context) {
    _last = widget.image ?? _last;
    final p = _last;
    return p == null
        ? const Center(child: Icon(Icons.videocam_rounded, color: kMuted))
        : Image(image: p, fit: BoxFit.cover, gaplessPlayback: true, semanticLabel: widget.label, errorBuilder: (_, _, _) => const Center(child: Icon(Icons.videocam_off_rounded, color: kMuted)));
  }
}

class _FeedRow extends StatelessWidget {
  const _FeedRow({required this.item, this.onTap, this.picture, this.pictured = false});
  final Map item;
  final ImageProvider? picture;
  final bool pictured;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final sub = item['sub'] as String? ?? '';
    final trailing = item['trailing'] as String? ?? '';
    if (pictured) {
      final p = picture;
      return ClipRRect(
        borderRadius: BorderRadius.circular(14),
        child: AspectRatio(
          aspectRatio: 16 / 9,
          child: ColoredBox(
            color: rowFill,
            // The last picture stays until the next one is there.
            child: _KeepLast(image: p, label: item['title'] as String? ?? 'Camera'),
          ),
        ),
      );
    }
    return Material(
      color: rowFill,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap,
        child: Padding(
          padding: EdgeInsets.symmetric(horizontal: 10, vertical: 8),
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
            Container(height: 8, decoration: BoxDecoration(color: W.control, borderRadius: BorderRadius.circular(4))),
            FractionallySizedBox(
              widthFactor: value,
              child: Container(height: 8, decoration: BoxDecoration(color: Colors.white, borderRadius: BorderRadius.circular(4))),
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
