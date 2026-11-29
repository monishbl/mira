import 'dart:async';
import 'dart:ui' show FrameTiming;

import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import 'deck_state.dart';
import 'theme.dart';
import 'wweather.dart' show fxAwake, fxUsers;

/// Settings → Screen: what the phone is doing right now, e.g.
/// "Idle · 1 fps · 60 Hz · effects asleep". Counts drawn frames each second.
class PowerLine extends StatefulWidget {
  const PowerLine({super.key, required this.state});
  final DeckState state;
  @override
  State<PowerLine> createState() => _PowerLineState();
}

class _PowerLineState extends State<PowerLine> {
  int _frames = 0, _fps = 0;
  Timer? _t;

  void _count(List<FrameTiming> t) => _frames += t.length;

  @override
  void initState() {
    super.initState();
    SchedulerBinding.instance.addTimingsCallback(_count);
    _t = Timer.periodic(const Duration(seconds: 1), (_) {
      if (!mounted) return;
      // This line's own redraw is one of them.
      setState(() => _fps = (_frames - 1).clamp(0, 999));
      _frames = 0;
    });
  }

  @override
  void dispose() {
    _t?.cancel();
    SchedulerBinding.instance.removeTimingsCallback(_count);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final hz = widget.state.displayRate.value;
    final fx = !look.effects || look.pebble || fxUsers.value == 0 ? 'no effects' : (fxAwake.value ? 'effects running' : 'effects asleep');
    return Text('${_fps <= 2 ? 'Idle' : 'Drawing'} · $_fps fps · $hz Hz · $fx', style: W.body(13, color: W.ink2));
  }
}
