// A small frame meter (Settings → About): frames per second, the average
// time a frame took (build + raster), and how many missed the display's
// deadline, over the last half second.

import 'dart:async';
import 'dart:ui' show FrameTiming;

import 'package:flutter/material.dart';
import 'package:flutter/scheduler.dart';

import 'theme.dart';

class FpsMeter extends StatefulWidget {
  const FpsMeter({super.key});
  @override
  State<FpsMeter> createState() => _FpsMeterState();
}

class _FpsMeterState extends State<FpsMeter> {
  final _frames = <FrameTiming>[];
  Timer? _t;
  int _fps = 0, _slow = 0;
  double _avg = 0, _worst = 0;

  @override
  void initState() {
    super.initState();
    SchedulerBinding.instance.addTimingsCallback(_onTimings);
    _t = Timer.periodic(const Duration(milliseconds: 500), (_) => _sum());
  }

  @override
  void dispose() {
    SchedulerBinding.instance.removeTimingsCallback(_onTimings);
    _t?.cancel();
    super.dispose();
  }

  void _onTimings(List<FrameTiming> t) => _frames.addAll(t);

  void _sum() {
    if (!mounted) return;
    final hz = View.of(context).display.refreshRate;
    final budget = 1000 / (hz > 0 ? hz : 60);
    double total = 0, worst = 0;
    var slow = 0;
    for (final f in _frames) {
      final ms = (f.buildDuration + f.rasterDuration).inMicroseconds / 1000;
      total += ms;
      if (ms > worst) worst = ms;
      if (ms > budget) slow++;
    }
    setState(() {
      _fps = _frames.length * 2;
      _avg = _frames.isEmpty ? 0 : total / _frames.length;
      _worst = worst;
      _slow = slow;
    });
    _frames.clear();
  }

  @override
  Widget build(BuildContext context) {
    final color = _slow == 0 ? W.green : (_slow < 3 ? W.orange : W.red);
    return Positioned(
      top: 6,
      right: 8,
      child: IgnorePointer(
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
          decoration: BoxDecoration(color: const Color(0xCC000000), borderRadius: BorderRadius.circular(10)),
          child: Text(
            '$_fps fps · ${_avg.toStringAsFixed(1)} ms · max ${_worst.toStringAsFixed(0)} · $_slow slow',
            style: TextStyle(fontFamily: W.mono, fontSize: 11, color: color, decoration: TextDecoration.none, fontWeight: FontWeight.w500),
          ),
        ),
      ),
    );
  }
}
