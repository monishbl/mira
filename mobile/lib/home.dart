// Home: the built-in first screen (not editable). The music cover-flow in
// the middle; swipe down for quick PC toggles beside notifications, swipe
// up for Today (weather, calendar, AI, GitHub). The three loop, so swiping
// keeps cycling. When idle the whole deck dims onto the music (see
// DeckScreen) — the same screen, never a separate one.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'glance.dart';
import 'main.dart' show showToast;
import 'tiles.dart';

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.state, this.dimmed = false});
  final DeckState state;

  /// Idle: controls tuck away, only the covers stay (dimmed by the deck).
  final bool dimmed;

  @override
  State<HomeScreen> createState() => HomeScreenState();
}

class HomeScreenState extends State<HomeScreen> {
  // Far from 0 so it can loop both ways; multiples of 3 are the music.
  static const _base = 3000;
  final _pager = PageController(initialPage: _base);

  @override
  void dispose() {
    _pager.dispose();
    super.dispose();
  }

  int get _page => _pager.hasClients ? (_pager.page ?? _base.toDouble()).round() : _base;

  /// Glide back to the music (nearest copy, so it's at most one screen).
  void showMusic() {
    if (!_pager.hasClients) return;
    final p = _page;
    final r = p % 3;
    final target = r == 0 ? p : (r == 1 ? p - 1 : p + 1);
    if (target != p || (_pager.page! - p).abs() > 0.001) {
      _pager.animateToPage(target, duration: const Duration(milliseconds: 520), curve: Curves.easeInOutCubic);
    }
    coverFlowRecall.fire();
  }

  @override
  Widget build(BuildContext context) => Stack(
    children: [
      PageView.builder(
        controller: _pager,
        scrollDirection: Axis.vertical,
        physics: widget.dimmed ? const NeverScrollableScrollPhysics() : const PageScrollPhysics(),
        onPageChanged: (_) => HapticFeedback.selectionClick(),
        itemBuilder: (context, i) {
          final screen = switch (i % 3) {
            0 => _Music(state: widget.state, dimmed: widget.dimmed),
            1 => TodayScreen(state: widget.state), // finger up
            _ => QuickScreen(state: widget.state), // finger down
          };
          // Screens ease back and fade a touch as they leave.
          return AnimatedBuilder(
            animation: _pager,
            builder: (context, child) {
              final d = _pager.hasClients && _pager.position.haveDimensions ? ((_pager.page ?? i.toDouble()) - i).abs().clamp(0.0, 1.0) : 0.0;
              return Opacity(
                opacity: 1 - d * 0.55,
                child: Transform.scale(scale: 1 - d * 0.05, child: child),
              );
            },
            child: RepaintBoundary(child: screen),
          );
        },
      ),
      // Where you are in the loop.
      Positioned(
        right: 0,
        top: 0,
        bottom: 0,
        child: IgnorePointer(
          child: AnimatedOpacity(
            opacity: widget.dimmed ? 0 : 1,
            duration: const Duration(milliseconds: 400),
            child: Center(
              child: AnimatedBuilder(
                animation: _pager,
                builder: (context, _) {
                  final cur = _page % 3;
                  // Top to bottom: quick (above), music, today (below).
                  const order = [2, 0, 1];
                  return Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (final k in order)
                        AnimatedContainer(
                          duration: const Duration(milliseconds: 220),
                          margin: const EdgeInsets.symmetric(vertical: 3),
                          width: 4,
                          height: cur == k ? 16 : 5,
                          decoration: BoxDecoration(color: cur == k ? Colors.white70 : Colors.white24, borderRadius: BorderRadius.circular(3)),
                        ),
                    ],
                  );
                },
              ),
            ),
          ),
        ),
      ),
    ],
  );
}

/// Covers on top, title + controls below; the controls tuck away when dim.
class _Music extends StatelessWidget {
  const _Music({required this.state, required this.dimmed});
  final DeckState state;
  final bool dimmed;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(right: 12),
    child: Column(
      children: [
        Expanded(child: CoverFlowStage(state: state)),
        AnimatedSize(
          duration: const Duration(milliseconds: 480),
          curve: Curves.easeInOutCubic,
          child: dimmed
              ? const SizedBox(width: double.infinity)
              : Padding(
                  padding: const EdgeInsets.only(top: 12, bottom: 4),
                  child: PlayerCapsule(state: state),
                ),
        ),
      ],
    ),
  );
}

// ---- quick screen ------------------------------------------------------------------

class _Quick {
  const _Quick(this.id, this.label, this.icon, {this.onIcon, this.hold = false});
  final String id, label;
  final IconData icon;
  final IconData? onIcon;

  /// Needs a hold (actions you don't want by accident).
  final bool hold;
}

const _quickAll = [
  _Quick('mute', 'Speaker', Icons.volume_up_rounded, onIcon: Icons.volume_off_rounded),
  _Quick('mic', 'Mic', Icons.mic_rounded, onIcon: Icons.mic_off_rounded),
  _Quick('pcaudio', 'PC audio here', Icons.speaker_phone_rounded),
  _Quick('play', 'Play', Icons.play_arrow_rounded, onIcon: Icons.pause_rounded),
  _Quick('next', 'Next track', Icons.skip_next_rounded),
  _Quick('display', 'Display off', Icons.desktop_windows_rounded, onIcon: Icons.desktop_access_disabled_rounded),
  _Quick('lock', 'Lock PC', Icons.lock_rounded, hold: true),
];

class QuickScreen extends StatelessWidget {
  const QuickScreen({super.key, required this.state});
  final DeckState state;

  bool _on(String id) {
    final out = state.audio.outputs.where((o) => o.isDefault).firstOrNull;
    final inp = state.audio.inputs.where((o) => o.isDefault).firstOrNull;
    return switch (id) {
      'mute' => out?.mute ?? false,
      'mic' => inp?.mute ?? false,
      'pcaudio' => state.phoneMedia.pcAudio,
      'play' => state.nowPlaying?.playing ?? false,
      'display' => state.displayOff,
      _ => false,
    };
  }

  void _act(String id) {
    switch (id) {
      case 'mute':
        state.setMute('out:default', !_on(id));
      case 'mic':
        state.setMute('in:default', !_on(id));
      case 'pcaudio':
        state.phoneMedia.togglePcAudio();
      case 'play':
        state.media('PlayPause');
      case 'next':
        state.media('Next');
      case 'display':
        state.system(state.displayOff ? 'DisplayOn' : 'DisplayOff');
      case 'lock':
        state.system('Lock');
    }
  }

  @override
  Widget build(BuildContext context) {
    final shown = [for (final id in state.quick) ..._quickAll.where((q) => q.id == id)];
    final out = state.audio.outputs.where((o) => o.isDefault).firstOrNull;
    return Padding(
      padding: const EdgeInsets.fromLTRB(0, 4, 16, 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            flex: 5,
            child: Column(
              children: [
                Row(
                  children: [
                    const Padding(
                      padding: EdgeInsets.only(left: 6),
                      child: Text(
                        'QUICK',
                        style: TextStyle(color: kMuted, fontSize: 12, fontWeight: FontWeight.w700, letterSpacing: 1),
                      ),
                    ),
                    const Spacer(),
                    IconButton(
                      tooltip: 'Choose toggles',
                      visualDensity: VisualDensity.compact,
                      onPressed: () => _choose(context),
                      icon: const Icon(Icons.tune_rounded, color: kMuted, size: 20),
                    ),
                  ],
                ),
                if (out != null) _VolumePill(state: state, value: out.volume, muted: out.mute),
                const SizedBox(height: 10),
                Expanded(
                  child: LayoutBuilder(
                    builder: (context, c) {
                      final cols = shown.length <= 4 ? 2 : 3;
                      final rows = (shown.length / cols).ceil().clamp(1, 4);
                      const gap = 10.0;
                      final w = (c.maxWidth - gap * (cols - 1)) / cols;
                      final h = ((c.maxHeight - gap * (rows - 1)) / rows).clamp(48.0, 120.0);
                      return Wrap(
                        spacing: gap,
                        runSpacing: gap,
                        children: [
                          for (final q in shown)
                            SizedBox(
                              width: w,
                              height: h,
                              child: _QuickButton(q: q, on: _on(q.id), onTap: () => _act(q.id)),
                            ),
                        ],
                      );
                    },
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 14),
          Expanded(flex: 6, child: NotificationsTile(state: state)),
        ],
      ),
    );
  }

  void _choose(BuildContext context) => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    showDragHandle: true,
    builder: (_) => ListenableBuilder(
      listenable: state,
      builder: (context, _) => ListView(
        shrinkWrap: true,
        padding: const EdgeInsets.fromLTRB(8, 0, 8, 20),
        children: [
          for (final q in _quickAll)
            CheckboxListTile(
              value: state.quick.contains(q.id),
              secondary: Icon(q.icon, color: kText),
              title: Text(q.label, style: const TextStyle(color: kText)),
              subtitle: q.hold ? const Text('Hold to use', style: TextStyle(color: kMuted)) : null,
              onChanged: (v) {
                final next = [
                  for (final x in _quickAll)
                    if (x.id == q.id ? v == true : state.quick.contains(x.id)) x.id,
                ];
                state.setQuick(next);
              },
            ),
        ],
      ),
    ),
  );
}

class _QuickButton extends StatefulWidget {
  const _QuickButton({required this.q, required this.on, required this.onTap});
  final _Quick q;
  final bool on;
  final VoidCallback onTap;

  @override
  State<_QuickButton> createState() => _QuickButtonState();
}

class _QuickButtonState extends State<_QuickButton> {
  bool _down = false;

  @override
  Widget build(BuildContext context) {
    final q = widget.q;
    final on = widget.on;
    void fire() {
      HapticFeedback.lightImpact();
      widget.onTap();
    }

    return GestureDetector(
      onTapDown: (_) => setState(() => _down = true),
      onTapUp: (_) => setState(() => _down = false),
      onTapCancel: () => setState(() => _down = false),
      onTap: q.hold
          ? () {
              HapticFeedback.selectionClick();
              showToast(context, 'Hold to ${q.label.toLowerCase()}', seconds: 2);
            }
          : fire,
      onLongPress: q.hold ? fire : null,
      child: AnimatedScale(
        scale: _down ? 0.95 : 1,
        duration: const Duration(milliseconds: 120),
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 200),
          curve: Curves.easeOut,
          padding: const EdgeInsets.symmetric(horizontal: 12),
          decoration: BoxDecoration(color: on ? Colors.white : kTile, borderRadius: BorderRadius.circular(22)),
          child: Row(
            children: [
              Icon(on ? (q.onIcon ?? q.icon) : q.icon, color: on ? Colors.black : kText, size: 24),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  q.label,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: on ? Colors.black : kText, fontSize: 13.5, fontWeight: FontWeight.w600),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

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

// ---- today ---------------------------------------------------------------------------

class TodayScreen extends StatelessWidget {
  const TodayScreen({super.key, required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final feeds = state.feeds;
    final alerts = glanceAlerts(state);
    final hasAi = (state.ai?['sessions'] as List?)?.isNotEmpty ?? false;
    Widget feed(String id, String title) => FeedTile(tile: TileDef('home-$id', 0, 0, 4, 2, title, null, 'Feed', id), state: state);
    const gap = SizedBox(width: 12, height: 12);
    return Padding(
      padding: const EdgeInsets.fromLTRB(0, 4, 16, 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            flex: 4,
            child: Column(
              children: [
                Expanded(flex: 5, child: WeatherTile(state: state)),
                if (feeds.containsKey('calendar')) ...[gap, Expanded(flex: 6, child: feed('calendar', 'Calendar'))],
              ],
            ),
          ),
          if (hasAi) ...[gap, Expanded(flex: 5, child: AiSessionsTile(state: state))],
          if (alerts.isNotEmpty || feeds.containsKey('github')) ...[
            gap,
            Expanded(
              flex: 4,
              child: Column(
                children: [
                  if (alerts.isNotEmpty)
                    Flexible(
                      child: ListView(padding: EdgeInsets.zero, shrinkWrap: true, children: alerts),
                    ),
                  if (feeds.containsKey('github')) ...[if (alerts.isNotEmpty) gap, Expanded(child: feed('github', 'GitHub'))],
                ],
              ),
            ),
          ],
        ],
      ),
    );
  }
}
