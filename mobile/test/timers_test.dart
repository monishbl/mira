import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/timers.dart';
import 'package:shared_preferences/shared_preferences.dart';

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

  group('kept over a restart', () {
    final messenger = TestWidgetsFlutterBinding.ensureInitialized().defaultBinaryMessenger;
    late DateTime now;
    late List<MethodCall> calls, fb;
    setUp(() {
      now = DateTime(2026, 1, 1, 12);
      timerNow = () => now;
      calls = [];
      fb = [];
      SharedPreferences.setMockInitialValues({});
      messenger.setMockMethodCallHandler(const MethodChannel('mira/timers'), (c) async {
        calls.add(c);
        return null;
      });
      messenger.setMockMethodCallHandler(const MethodChannel('mira/feedback'), (c) async {
        fb.add(c);
        return null;
      });
    });
    tearDown(() {
      timerNow = DateTime.now;
      messenger.setMockMethodCallHandler(const MethodChannel('mira/timers'), null);
      messenger.setMockMethodCallHandler(const MethodChannel('mira/feedback'), null);
    });

    Future<TimeTools> tools() async => TimeTools()..restore(await SharedPreferences.getInstance());

    List<Object?> alarms() => (calls.lastWhere((c) => c.method == 'set').arguments as Map)['alarms'] as List;

    /// Pauses everything: no ticker left behind.
    void stop(TimeTools t) {
      for (final c in t.countdowns.values) {
        c.reset();
      }
      for (final p in t.pomodoros.values) {
        p.reset();
      }
      t.changed();
    }

    test('a running timer goes on, and has an alarm', () async {
      final a = await tools();
      a.countdown('t').start(const Duration(minutes: 5));
      a.changed();
      expect(alarms(), [{'id': 't', 'at': now.add(const Duration(minutes: 5)).millisecondsSinceEpoch, 'title': 'Time’s up', 'text': '5:00 timer'}]);
      now = now.add(const Duration(minutes: 2));
      calls.clear();
      final b = await tools();
      expect(alarms(), hasLength(1), reason: 'set again: an app update clears alarms');
      expect(b.countdown('t').running, isTrue);
      expect(b.countdown('t').remaining, const Duration(minutes: 3));
      stop(b);
      expect(alarms(), isEmpty);
      stop(a);
    });

    test('a paused one keeps what was left; one that ended meanwhile is done', () async {
      final a = await tools();
      a.countdown('p').start(const Duration(minutes: 5));
      a.countdown('d').start(const Duration(minutes: 1));
      now = now.add(const Duration(seconds: 30));
      a.countdown('p').toggle();
      a.changed();
      expect(alarms(), hasLength(1));
      now = now.add(const Duration(hours: 1));
      final b = await tools();
      expect(b.countdown('p').running, isFalse);
      expect(b.countdown('p').remaining, const Duration(minutes: 4, seconds: 30));
      expect(b.countdown('d').done, isTrue);
      stop(a);
      stop(b);
    });

    test('a pomodoro whose focus ended meanwhile waits at its break', () async {
      final a = await tools();
      a.pomodoro('p').toggle();
      a.changed();
      now = now.add(const Duration(hours: 8));
      final p = (await tools()).pomodoro('p');
      expect((p.completed, p.onBreak, p.running), (1, true, false));
      expect(p.phaseTotal, PomodoroRun.short);
      stop(a);
    });

    testWidgets('rings itself in front, by notification behind another app', (tester) async {
      final a = await tools();
      a.countdown('t').start(const Duration(seconds: 1));
      a.changed();
      now = now.add(const Duration(seconds: 1));
      await tester.pump(const Duration(milliseconds: 250));
      expect(a.countdown('t').done, isTrue);
      expect((fb.single.arguments as Map)['kind'], 'alarm');
      expect(calls.where((c) => c.method == 'ring'), isEmpty);

      for (final st in [AppLifecycleState.inactive, AppLifecycleState.hidden, AppLifecycleState.paused]) {
        tester.binding.handleAppLifecycleStateChanged(st);
      }
      a.countdown('t').start(const Duration(seconds: 1));
      a.changed();
      now = now.add(const Duration(seconds: 1));
      await tester.pump(const Duration(milliseconds: 250));
      expect(calls.where((c) => c.method == 'ring'), hasLength(1));
      expect(fb, hasLength(1));
      for (final st in [AppLifecycleState.hidden, AppLifecycleState.inactive, AppLifecycleState.resumed]) {
        tester.binding.handleAppLifecycleStateChanged(st);
      }
      stop(a);
    });
  });
}
