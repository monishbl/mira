// The PC can't be reached (see [DeckState.linkLost]): its tiles are dimmed
// and take no touches, and a small capsule at the top says why.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';

/// Tiles that work on the phone alone: never dimmed.
const _phoneOwn = {'Clock', 'Timer', 'Pomodoro', 'Stopwatch'};

/// They stream from this phone: dimmed too, but one that's on can still be
/// turned off (the tile itself refuses turning on).
const _phoneMedia = {'PhoneMic', 'PhoneCamera', 'PcAudioHere'};

/// [child] is the tile of [kind]: dimmed while the PC is away, a tap then
/// gives the refusal haptic. (Always the same structure, so nothing in the
/// tile restarts when the link comes and goes.)
class AwayTile extends StatelessWidget {
  const AwayTile({super.key, required this.state, required this.kind, required this.child});
  final DeckState state;
  final String kind;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    // A Smart Stack only holds tiles; each of them is one of these.
    final away = state.linkLost && !_phoneOwn.contains(kind) && kind != 'Stack';
    final off = away && !_phoneMedia.contains(kind);
    return GestureDetector(
      behavior: off ? HitTestBehavior.opaque : HitTestBehavior.deferToChild,
      excludeFromSemantics: true,
      onTap: off ? state.refused : null,
      child: IgnorePointer(
        ignoring: off,
        child: Dim(on: away, child: child),
      ),
    );
  }
}

/// Paints [child] fainter while [on]. No layer of its own while off (an
/// [Opacity] of 1 still makes one, which costs every tile of the deck).
class Dim extends SingleChildRenderObjectWidget {
  const Dim({super.key, required this.on, super.child});
  final bool on;

  @override
  RenderDim createRenderObject(BuildContext context) => RenderDim(on);
  @override
  void updateRenderObject(BuildContext context, RenderDim renderObject) => renderObject.on = on;
}

class RenderDim extends RenderProxyBox {
  RenderDim(this._on);
  static const alpha = 0x66; // 40 %

  bool _on;
  bool get on => _on;
  set on(bool v) {
    if (v == _on) return;
    _on = v;
    markNeedsCompositingBitsUpdate();
    markNeedsPaint();
  }

  final _opacity = LayerHandle<OpacityLayer>();

  @override
  bool get alwaysNeedsCompositing => _on && child != null;

  @override
  void paint(PaintingContext context, Offset offset) {
    if (!_on) {
      _opacity.layer = null;
      return super.paint(context, offset);
    }
    _opacity.layer = context.pushOpacity(offset, alpha, super.paint, oldLayer: _opacity.layer);
  }

  @override
  void dispose() {
    _opacity.layer = null;
    super.dispose();
  }
}

/// What the link found wrong, in words (null: nothing known).
String? troubleText(DeckState s) => switch (s.trouble) {
  _ when s.updateNeeded && s.path != LinkPath.offline =>
    'Your PC’s Mira is newer than this app and sent something it can’t read. Update Mira on this phone.',
  'no_network' => 'This phone isn’t on Wi‑Fi or Ethernet. Join the network your PC is on, or plug in USB.',
  'not_found' => 'Your PC didn’t answer. It may be off or asleep, on another network, or its firewall may be blocking Mira.',
  'refused' => 'Your PC answered, but doesn’t know this phone any more. Pair again to use it.',
  _ => null,
};

/// The same, short enough for the capsule (null: only "Reconnecting…").
String? _troubleShort(DeckState s, {required bool late}) => switch (s.trouble) {
  _ when s.updateNeeded && !s.linkLost => 'Update Mira on this phone',
  'no_network' => 'Phone isn’t on a network · Help',
  'refused' => 'Your PC doesn’t know this phone · Pair again',
  _ => late ? 'Can’t reach your PC · Help' : null,
};

/// What to do about it: "Pair again" when the PC forgot this phone, "Wake
/// PC" when it may be asleep. Nothing when neither applies.
class TroubleActions extends StatefulWidget {
  const TroubleActions({super.key, required this.state, this.onPairing});
  final DeckState state;

  /// Pairing began (a sheet this is in closes: the code shows on the deck).
  final VoidCallback? onPairing;

  @override
  State<TroubleActions> createState() => _TroubleActionsState();
}

class _TroubleActionsState extends State<TroubleActions> {
  String? _said;

  Future<void> _wake() async {
    Fb.tick();
    final sent = await widget.state.wakePc();
    if (mounted) setState(() => _said = sent ? 'Sent. It can take a minute.' : 'Couldn’t send it: no local network.');
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final style = FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black);
    return Wrap(
      alignment: WrapAlignment.center,
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 10,
      runSpacing: 6,
      children: [
        if (s.trouble == 'refused')
          FilledButton(
            style: style,
            onPressed: () {
              Fb.tick();
              widget.onPairing?.call();
              s.pairAgain();
            },
            child: const Text('Pair again'),
          ),
        // (It answered: it's awake.)
        if (s.canWakePc && s.trouble != 'refused') ...[
          FilledButton.icon(style: style, onPressed: _wake, icon: const Icon(Icons.power_settings_new_rounded, size: 18), label: const Text('Wake PC')),
          if (_said != null)
            Text(_said!, style: W.body(13, color: W.ink2))
          else
            Text('Works if Wake‑on‑LAN is on in the PC’s firmware.', style: W.body(13, color: W.ink3)),
        ],
      ],
    );
  }
}

/// "Reconnecting…" over the deck while the PC is away. Touches go through
/// it, until the reason is known or it has taken a while: then it's a
/// button for help.
class LostCapsule extends StatefulWidget {
  const LostCapsule({super.key, required this.state, required this.onHelp});
  final DeckState state;
  final VoidCallback onHelp;

  static const helpAfter = Duration(seconds: 10);

  @override
  State<LostCapsule> createState() => _LostCapsuleState();
}

class _LostCapsuleState extends State<LostCapsule> {
  Timer? _timer;
  bool _lost = false, _late = false;
  String? _text; // what else to say than "Reconnecting…"

  @override
  void initState() {
    super.initState();
    widget.state.addListener(_sync);
    _sync();
  }

  @override
  void dispose() {
    widget.state.removeListener(_sync);
    _timer?.cancel();
    super.dispose();
  }

  void _sync() {
    final s = widget.state, lost = s.linkLost;
    if (lost != _lost) {
      _timer?.cancel();
      _late = false;
      if (lost) {
        _timer = Timer(LostCapsule.helpAfter, () {
          _late = true;
          _sync();
        });
      }
    }
    final text = lost || (s.updateNeeded && s.layout != null) ? _troubleShort(s, late: _late) : null;
    if (lost == _lost && text == _text) return;
    setState(() {
      _lost = lost;
      _text = text;
    });
  }

  @override
  Widget build(BuildContext context) {
    if (!_lost && _text == null) return const SizedBox.shrink();
    final help = _text != null;
    return IgnorePointer(
      ignoring: !help,
      child: Semantics(
        liveRegion: true,
        button: help,
        child: GestureDetector(
          onTap: help ? widget.onHelp : null,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
            decoration: const ShapeDecoration(color: Color(0xF2262629), shape: StadiumBorder(side: BorderSide(color: W.hairline))),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Icon(Icons.sync_rounded, size: 14, color: W.ink2),
                const SizedBox(width: 6),
                Text(
                  _text ?? 'Reconnecting…',
                  style: W.body(12.5, color: W.ink, weight: FontWeight.w600).copyWith(decoration: TextDecoration.none),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
