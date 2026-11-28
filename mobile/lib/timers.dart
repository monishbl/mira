import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'theme.dart';
import 'tiles.dart';

/// Phone-local timers, kept outside the widgets so they survive page
/// switches and rebuilds. One ticker drives every running one.
class TimeTools extends ChangeNotifier {
  final Map<String, Countdown> countdowns = {};
  final Map<String, PomodoroRun> pomodoros = {};
  final Map<String, StopwatchRun> stopwatches = {};
  Timer? _tick;

  Countdown countdown(String id) => countdowns.putIfAbsent(id, Countdown.new);
  PomodoroRun pomodoro(String id) => pomodoros.putIfAbsent(id, PomodoroRun.new);
  StopwatchRun stopwatch(String id) => stopwatches.putIfAbsent(id, StopwatchRun.new);

  void _ensureTicking() {
    final any = countdowns.values.any((c) => c.running) ||
        pomodoros.values.any((p) => p.running) ||
        stopwatches.values.any((s) => s.running);
    if (any && _tick == null) {
      _tick = Timer.periodic(const Duration(milliseconds: 200), (_) => _onTick());
    } else if (!any) {
      _tick?.cancel();
      _tick = null;
    }
  }

  void _onTick() {
    for (final c in countdowns.values) {
      if (c.running && c.remaining <= Duration.zero) {
        c.finish();
        _alert();
      }
    }
    for (final p in pomodoros.values) {
      if (p.running && p.remaining <= Duration.zero) {
        p.next();
        _alert();
      }
    }
    _ensureTicking();
    notifyListeners();
  }

  void _alert() {
    HapticFeedback.heavyImpact();
    Future.delayed(const Duration(milliseconds: 250), HapticFeedback.heavyImpact);
    Future.delayed(const Duration(milliseconds: 500), HapticFeedback.heavyImpact);
    SystemSound.play(SystemSoundType.alert);
  }

  void changed() {
    _ensureTicking();
    notifyListeners();
  }
}

class Countdown {
  Duration total = Duration.zero;
  Duration _left = Duration.zero;
  DateTime? _endsAt;
  bool done = false;

  bool get running => _endsAt != null;
  bool get idle => !running && _left == Duration.zero && !done;
  Duration get remaining => _endsAt?.difference(DateTime.now()) ?? _left;

  void start(Duration d) {
    total = d;
    done = false;
    _endsAt = DateTime.now().add(d);
  }

  void toggle() {
    if (running) {
      _left = remaining;
      _endsAt = null;
    } else if (_left > Duration.zero) {
      _endsAt = DateTime.now().add(_left);
    }
  }

  void reset() {
    _endsAt = null;
    _left = Duration.zero;
    done = false;
  }

  void finish() {
    _endsAt = null;
    _left = Duration.zero;
    done = true;
  }
}

class PomodoroRun {
  static const work = Duration(minutes: 25), short = Duration(minutes: 5), long = Duration(minutes: 15);
  int completed = 0; // work sessions done
  bool onBreak = false;
  final cd = Countdown();
  bool get running => cd.running;
  Duration get remaining => cd.remaining;
  Duration get phaseTotal => onBreak ? (completed % 4 == 0 ? long : short) : work;

  void toggle() {
    if (cd.idle || cd.done) {
      cd.start(phaseTotal);
    } else {
      cd.toggle();
    }
  }

  void next() {
    if (!onBreak) completed++;
    onBreak = !onBreak;
    cd.start(phaseTotal); // flows straight into the next phase
  }

  void reset() {
    completed = 0;
    onBreak = false;
    cd.reset();
  }
}

class StopwatchRun {
  final _sw = Stopwatch();
  bool get running => _sw.isRunning;
  Duration get elapsed => _sw.elapsed;
  void toggle() => _sw.isRunning ? _sw.stop() : _sw.start();
  void reset() => _sw
    ..stop()
    ..reset();
}

String mmss(Duration d) {
  final s = d.inSeconds.clamp(0, 359999);
  final h = s ~/ 3600, m = (s % 3600) ~/ 60, sec = s % 60;
  return h > 0 ? '$h:${m.toString().padLeft(2, '0')}:${sec.toString().padLeft(2, '0')}' : '$m:${sec.toString().padLeft(2, '0')}';
}

class _Ring extends CustomPainter {
  _Ring(this.progress, this.color);
  final double progress;
  final Color color;
  @override
  void paint(Canvas canvas, Size size) {
    final r = math.min(size.width, size.height) / 2 - 6;
    final c = size.center(Offset.zero);
    final base = Paint()
      ..color = Colors.white12
      ..style = PaintingStyle.stroke
      ..strokeWidth = 8;
    canvas.drawCircle(c, r, base);
    canvas.drawArc(
      Rect.fromCircle(center: c, radius: r),
      -math.pi / 2,
      2 * math.pi * progress.clamp(0, 1),
      false,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeCap = StrokeCap.round
        ..strokeWidth = 8,
    );
  }

  @override
  bool shouldRepaint(covariant _Ring old) => old.progress != progress || old.color != color;
}

class TimerTile extends StatelessWidget {
  const TimerTile({super.key, required this.id, required this.tools});
  final String id;
  final TimeTools tools;

  Future<void> _pick(BuildContext context, Countdown c) async {
    final mins = await showModalBottomSheet<int>(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      builder: (_) => Padding(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 24),
        child: Wrap(
          spacing: 12,
          runSpacing: 12,
          children: [
            for (final m in const [1, 3, 5, 10, 15, 20, 30, 45, 60])
              ActionChip(label: Text('$m min'), onPressed: () => Navigator.pop(context, m)),
          ],
        ),
      ),
    );
    if (mins != null) {
      c.start(Duration(minutes: mins));
      tools.changed();
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: tools,
    builder: (context, _) {
      final c = tools.countdown(id);
      final color = c.done ? kRed : (c.running ? kOrange : kMuted);
      final progress = c.total.inMilliseconds == 0 ? 0.0 : c.remaining.inMilliseconds / c.total.inMilliseconds;
      return GestureDetector(
        onTap: () {
          HapticFeedback.selectionClick();
          if (c.idle) {
            _pick(context, c);
          } else if (c.done) {
            c.reset();
          } else {
            c.toggle();
          }
          tools.changed();
        },
        onLongPress: () {
          c.reset();
          tools.changed();
        },
        child: Module(
          circle: false,
          on: c.done && DateTime.now().millisecond < 500, // flash when done
          child: Stack(
            fit: StackFit.expand,
            children: [
              CustomPaint(painter: _Ring(c.idle ? 0 : progress, color)),
              Center(
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(c.done ? Icons.alarm_on_rounded : Icons.timer_rounded, color: color),
                      Text(
                        c.idle ? 'Timer' : (c.done ? 'Done' : mmss(c.remaining)),
                        style: look.widget
                            ? W.display(30)
                            : const TextStyle(color: kText, fontSize: 26, fontWeight: FontWeight.w700, fontFeatures: [FontFeature.tabularFigures()]),
                      ),
                      Text(c.idle ? 'tap to set' : (c.running ? 'tap to pause' : (c.done ? 'tap to clear' : 'paused')),
                          style: const TextStyle(color: kMuted, fontSize: 11)),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      );
    },
  );
}

class PomodoroTile extends StatelessWidget {
  const PomodoroTile({super.key, required this.id, required this.tools});
  final String id;
  final TimeTools tools;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: tools,
    builder: (context, _) {
      final p = tools.pomodoro(id);
      final started = !(p.cd.idle);
      final color = p.onBreak ? kGreen : kRed;
      final progress = started ? p.remaining.inMilliseconds / p.phaseTotal.inMilliseconds : 1.0;
      return GestureDetector(
        onTap: () {
          HapticFeedback.selectionClick();
          p.toggle();
          tools.changed();
        },
        onLongPress: () {
          p.reset();
          tools.changed();
        },
        child: Module(
          circle: false,
          child: Stack(
            fit: StackFit.expand,
            children: [
              CustomPaint(painter: _Ring(progress, color)),
              Center(
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(p.onBreak ? 'Break' : 'Focus', style: TextStyle(color: color, fontWeight: FontWeight.w700)),
                      Text(
                        mmss(started ? p.remaining : p.phaseTotal),
                        style: look.widget
                            ? W.display(30)
                            : const TextStyle(color: kText, fontSize: 26, fontWeight: FontWeight.w700, fontFeatures: [FontFeature.tabularFigures()]),
                      ),
                      Text('${'●' * (p.completed % 4)}${'○' * (4 - p.completed % 4)}',
                          style: const TextStyle(color: kMuted, letterSpacing: 2)),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      );
    },
  );
}

class StopwatchTile extends StatelessWidget {
  const StopwatchTile({super.key, required this.id, required this.tools});
  final String id;
  final TimeTools tools;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: tools,
    builder: (context, _) {
      final s = tools.stopwatch(id);
      final e = s.elapsed;
      final tenths = (e.inMilliseconds % 1000) ~/ 100;
      return GestureDetector(
        onTap: () {
          HapticFeedback.selectionClick();
          s.toggle();
          tools.changed();
        },
        onLongPress: () {
          s.reset();
          tools.changed();
        },
        child: Module(
          circle: false,
          child: Row(
            children: [
              Icon(s.running ? Icons.pause_circle_rounded : Icons.play_circle_rounded,
                  color: s.running ? kOrange : kMuted, size: 30),
              const SizedBox(width: 10),
              Expanded(
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  alignment: Alignment.centerLeft,
                  child: Text('${mmss(e)}.$tenths',
                      style: const TextStyle(color: kText, fontSize: 28, fontWeight: FontWeight.w700,
                          fontFeatures: [FontFeature.tabularFigures()])),
                ),
              ),
            ],
          ),
        ),
      );
    },
  );
}
