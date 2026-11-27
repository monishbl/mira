import 'package:flutter_test/flutter_test.dart';
import 'package:mira/timers.dart';

void main() {
  test('countdown pauses and resumes', () async {
    final c = Countdown();
    expect(c.idle, isTrue);
    c.start(const Duration(seconds: 10));
    expect(c.running, isTrue);
    await Future.delayed(const Duration(milliseconds: 120));
    c.toggle(); // pause
    final left = c.remaining;
    await Future.delayed(const Duration(milliseconds: 120));
    expect(c.remaining, left, reason: 'paused timers don\'t move');
    c.toggle(); // resume
    expect(c.running, isTrue);
    c.reset();
    expect(c.idle, isTrue);
  });

  test('pomodoro cycles work/break with a long break after 4', () {
    final p = PomodoroRun();
    expect(p.phaseTotal, PomodoroRun.work);
    p.toggle();
    for (var i = 1; i <= 4; i++) {
      p.next(); // work done -> break
      expect(p.onBreak, isTrue);
      expect(p.phaseTotal, i == 4 ? PomodoroRun.long : PomodoroRun.short);
      p.next(); // break done -> work
      expect(p.onBreak, isFalse);
    }
    expect(p.completed, 4);
  });

  test('mmss formats', () {
    expect(mmss(const Duration(seconds: 65)), '1:05');
    expect(mmss(const Duration(hours: 1, minutes: 2, seconds: 3)), '1:02:03');
  });
}
