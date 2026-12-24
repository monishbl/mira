// Quick toggles: the round controls (mic, speaker, push-to-talk, PC
// audio, …) and the Controls widget that groups them.

import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'theme.dart';
import 'tiles.dart' show kOrange, kText, kTileTag;
import 'feedback.dart';
import 'wsheets.dart' show showCard, WSheet, WGroup, WRow;

/// Everything a Home control slot can be.
const homeControlNames = {
  'mic': 'Mic mute',
  'mute': 'Speaker mute',
  'ptt': 'Push to talk',
  'pcaudio': 'PC audio here',
  'play': 'Play / pause',
  'next': 'Next track',
  'display': 'Display off',
  'dnd': 'Do not disturb',
  'lock': 'Lock PC (hold)',
};

/// Each Home control's icon in lists (the controls themselves show state).
const homeControlIcons = {
  'mic': Icons.mic_rounded,
  'mute': Icons.volume_up_rounded,
  'ptt': Icons.record_voice_over_rounded,
  'pcaudio': Icons.speaker_phone_rounded,
  'play': Icons.play_arrow_rounded,
  'next': Icons.skip_next_rounded,
  'display': Icons.desktop_windows_rounded,
  'dnd': Icons.do_not_disturb_on_rounded,
  'lock': Icons.lock_rounded,
};

/// The Quick toggles widget's "Choose toggles": tick up to four controls.
/// Saved on every tap; the widget shows them in the order they were ticked.
void showToggleChooser(BuildContext context, DeckState state) => showCard<void>(
  context,
  builder: (context) => ListenableBuilder(
    listenable: state,
    builder: (context, _) {
      final on = state.homeControls;
      return WSheet(
        title: 'Quick toggles',
        subtitle: 'Choose up to 4 · ${on.length} chosen',
        children: [
          WGroup(
            children: [
              for (final MapEntry(key: id, value: name) in homeControlNames.entries)
                WRow(
                  icon: homeControlIcons[id] ?? Icons.toggle_on_rounded,
                  iconColor: on.contains(id) ? W.blue : W.raised,
                  title: name,
                  trailing: Icon(
                    on.contains(id) ? Icons.check_circle_rounded : Icons.circle_outlined,
                    color: on.contains(id) ? W.blue : W.ink4,
                    size: 22,
                  ),
                  onTap: () {
                    if (on.contains(id)) {
                      state.setHomeControls([...on.where((e) => e != id)]);
                    } else if (on.length >= 4) {
                      Fb.bump(); // four is all the widget holds
                    } else {
                      state.setHomeControls([...on, id]);
                    }
                  },
                ),
            ],
          ),
        ],
      );
    },
  ),
);

/// Marks a round control in hit tests (holding one isn't holding its widget).
const kRoundControl = 'mira.roundControl';

/// One round control (mic, speaker, push-to-talk, PC audio, …).
class RoundControl extends StatefulWidget {
  const RoundControl({super.key, required this.state, required this.id, this.iconSize, this.offColor, this.onColor});
  final DeckState state;
  final String id;
  final double? iconSize;

  /// Fill when off / on (default: near-black / white).
  final Color? offColor, onColor;
  @override
  State<RoundControl> createState() => _RoundControlState();
}

class _RoundControlState extends State<RoundControl> {
  bool _down = false;

  void _lift(bool ptt) {
    if (ptt && _down) s.setMute('in:default', true, release: true);
    if (mounted) setState(() => _down = false);
  }

  @override
  void dispose() {
    // Gone while held (screen changed): never leave the mic open.
    if (_down && widget.id == 'ptt') s.setMute('in:default', true, release: true);
    super.dispose();
  }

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
    'dnd' => (s.pcDnd == null ? Icons.do_not_disturb_off_rounded : Icons.do_not_disturb_on_rounded, s.pcDnd ?? false),
    _ => (Icons.help_outline_rounded, false),
  };

  void _lock() {
    Fb.bump();
    s.system('Lock');
  }

  void _tap() {
    Fb.click();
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
      case 'dnd':
        if (s.pcDnd != null) s.system(s.pcDnd! ? 'DndOff' : 'DndOn');
    }
  }

  @override
  Widget build(BuildContext context) {
    final (icon, on) = _look;
    final lit = on || _down;
    final ptt = widget.id == 'ptt', hold = widget.id == 'lock';
    return LayoutBuilder(
      builder: (context, c) => MetaData(
        metaData: kRoundControl,
        behavior: HitTestBehavior.translucent,
        child: Semantics(
        label: homeControlNames[widget.id] ?? widget.id,
        button: true,
        toggled: switch (widget.id) {
          'next' || 'lock' => null,
          'ptt' => !(_in?.mute ?? true), // the mic is open
          _ => on,
        },
        // Push to talk can't be held here: a tap opens the mic, another closes it.
        onTap: hold ? null : (ptt ? () => s.setMute('in:default', !(_in?.mute ?? true)) : _tap),
        onLongPress: hold ? _lock : null,
        excludeSemantics: true,
        child: Listener(
          // Push to talk: mic open while held.
          onPointerDown: (_) {
            if (ptt) {
              Fb.click();
              s.setMute('in:default', false);
            }
            setState(() => _down = true);
          },
          // Mute first (always), then redraw if still on screen.
          onPointerUp: (_) => _lift(ptt),
          onPointerCancel: (_) => _lift(ptt),
          child: GestureDetector(
            onTap: ptt || hold ? null : _tap,
            onLongPress: hold ? _lock : null,
            child: AnimatedScale(
              scale: _down ? 0.93 : 1,
              duration: const Duration(milliseconds: 120),
              child: AnimatedContainer(
                duration: const Duration(milliseconds: 200),
                decoration: BoxDecoration(shape: BoxShape.circle, color: lit ? (widget.onColor ?? Colors.white) : (widget.offColor ?? const Color(0xFF1E1E21))),
                child: Icon(
                  icon,
                  color: lit ? (widget.id == 'mic' && on ? kOrange : Colors.black) : kText,
                  size: widget.iconSize ?? (c.maxWidth * 0.36).clamp(18, 34),
                ),
              ),
            ),
          ),
        ),
        ),
      ),
    );
  }
}

/// Quick toggles widget: round toggles (the Home controls) in a rounded
/// square, like a control centre group; in one row when the widget is wide.
class ControlsGroup extends StatelessWidget {
  const ControlsGroup({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => MetaData(
    metaData: kTileTag,
    behavior: HitTestBehavior.translucent,
    child: LayoutBuilder(
      builder: (context, c) {
        final ids = state.homeControls.take(4).toList();
        final n = ids.length;
        final wide = c.maxWidth > c.maxHeight * 1.6, tall = c.maxHeight > c.maxWidth * 1.6;
        final cols = wide ? n : (tall ? 1 : 2);
        final rows = (n / cols).ceil();
        final pad = c.biggest.shortestSide * 0.08;
        final gap = pad * 0.8;
        final d = math.min((c.maxWidth - 2 * pad - gap * (cols - 1)) / cols, (c.maxHeight - 2 * pad - gap * (rows - 1)) / rows);
        return Container(
          padding: EdgeInsets.all(pad),
          decoration: ShapeDecoration(
            color: const Color(0xFF1C1C1F),
            shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(math.min(c.maxWidth, c.maxHeight) * 0.3)),
          ),
          child: Center(
            child: Wrap(
              spacing: gap,
              runSpacing: gap,
              children: [
                for (final id in ids)
                  SizedBox.square(
                    dimension: d,
                    child: RoundControl(
                      state: state,
                      id: id,
                      offColor: const Color(0xFF2C2C30),
                      onColor: Colors.white,
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    ),
  );
}
