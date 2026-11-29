// Pieces the morph views (expand.dart) share: the clock face parts (flip,
// dial, time zones and the world-clock city picker), the music stage
// insets and the weather sky colours.

import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:timezone/data/latest.dart' as tzdata;
import 'package:timezone/timezone.dart' as tz;

import 'deck_state.dart';
import 'tiles.dart';

// ---- clock faces ----------------------------------------------------------------------

String hhmm(DateTime d) =>
    '${d.hour.toString().padLeft(2, '0')}:${d.minute.toString().padLeft(2, '0')}';

class FlipClock extends StatelessWidget {
  const FlipClock({required this.now});
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final s = hhmm(now).replaceAll(':', '');
    return LayoutBuilder(
      builder: (context, c) {
        final w = math.min(c.maxWidth * 0.18, c.maxHeight * 0.42);
        Widget flap(String d) => _Flap(digit: d, width: w);
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            flap(s[0]),
            SizedBox(width: w * 0.08),
            flap(s[1]),
            Padding(
              padding: EdgeInsets.symmetric(horizontal: w * 0.12),
              child: Text(
                ':',
                style: TextStyle(
                  color: Colors.white38,
                  fontSize: w * 0.6,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            flap(s[2]),
            SizedBox(width: w * 0.08),
            flap(s[3]),
          ],
        );
      },
    );
  }
}

/// One split-flap digit: flips over when it changes.
class _Flap extends StatelessWidget {
  const _Flap({required this.digit, required this.width});
  final String digit;
  final double width;

  @override
  Widget build(BuildContext context) => SizedBox(
    width: width,
    height: width * 1.38,
    child: AnimatedSwitcher(
      duration: const Duration(milliseconds: 600),
      transitionBuilder: (child, a) => AnimatedBuilder(
        animation: a,
        child: child,
        builder: (context, child) {
          final incoming = child!.key == ValueKey(digit);
          final t = incoming ? a.value : 1 - a.value;
          final angle = incoming ? (1 - t) * math.pi / 2 : t * -math.pi / 2;
          return Opacity(
            opacity: incoming ? (t > 0.5 ? 1 : 0) : (t < 0.5 ? 1 : 0),
            child: Transform(
              alignment: Alignment.center,
              transform: Matrix4.identity()
                ..setEntry(3, 2, 0.002)
                ..rotateX(angle),
              child: child,
            ),
          );
        },
      ),
      child: Container(
        key: ValueKey(digit),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(width * 0.1),
          gradient: const LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: [0.5, 0.5],
            colors: [Color(0xFF1F1F23), Color(0xFF17171A)],
          ),
          boxShadow: const [
            BoxShadow(
              color: Colors.black54,
              blurRadius: 16,
              offset: Offset(0, 8),
            ),
          ],
        ),
        alignment: Alignment.center,
        child: Stack(
          alignment: Alignment.center,
          children: [
            Text(
              digit,
              style: TextStyle(
                color: kText,
                fontSize: width * 0.95,
                fontWeight: FontWeight.w600,
                height: 1,
              ),
            ),
            Container(height: 2, color: Colors.black),
          ],
        ),
      ),
    ),
  );
}

class Dial extends CustomPainter {
  Dial(this.now, {this.fade = 1});
  final DateTime now;

  /// Dims through the paint colours (no offscreen layer).
  final double fade;

  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.shortestSide / 2;
    canvas.drawCircle(
      c,
      r,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..color = Colors.white24.withValues(alpha: Colors.white24.a * fade),
    );
    for (var i = 0; i < 12; i++) {
      final a = i * math.pi / 6;
      final o = Offset(math.sin(a), -math.cos(a));
      canvas.drawLine(
        c + o * r * 0.86,
        c + o * r * (i % 3 == 0 ? 0.74 : 0.8),
        Paint()
          ..strokeWidth = i % 3 == 0 ? 3 : 1.5
          ..strokeCap = StrokeCap.round
          ..color = Colors.white54.withValues(alpha: Colors.white54.a * fade),
      );
    }
    void hand(double turns, double len, double w, Color col) {
      final a = turns * 2 * math.pi;
      canvas.drawLine(
        c,
        c + Offset(math.sin(a), -math.cos(a)) * r * len,
        Paint()
          ..strokeWidth = w
          ..strokeCap = StrokeCap.round
          ..color = col.withValues(alpha: col.a * fade),
      );
    }

    hand((now.hour % 12 + now.minute / 60) / 12, 0.5, 6, kText);
    hand((now.minute + now.second / 60) / 60, 0.74, 4, kText);
    hand(now.second / 60, 0.82, 1.6, kRed);
    canvas.drawCircle(
      c,
      5,
      Paint()..color = kRed.withValues(alpha: kRed.a * fade),
    );
  }

  @override
  bool shouldRepaint(Dial old) =>
      old.fade != fade || old.now.second != now.second;
}

bool _tzReady = false;
void ensureTz() {
  if (_tzReady) return;
  tzdata.initializeTimeZones();
  _tzReady = true;
}

String cityOf(String id) => id.split('/').last.replaceAll('_', ' ');

/// Search every time zone city; tap to add it to the world clocks.
Future<void> pickWorldCity(BuildContext context, DeckState state) {
  ensureTz();
  final all =
      tz.timeZoneDatabase.locations.keys
          .where((k) => k.contains('/') && !k.startsWith('Etc/'))
          .toList()
        ..sort((a, b) => cityOf(a).compareTo(cityOf(b)));
  var q = '';
  return showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (context) => StatefulBuilder(
      builder: (context, set) {
        final hits = q.isEmpty
            ? all
            : all
                  .where((k) => k.toLowerCase().contains(q.toLowerCase()))
                  .toList();
        return SizedBox(
          height: MediaQuery.sizeOf(context).height * 0.8,
          child: Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
                child: TextField(
                  autofocus: true,
                  onChanged: (v) => set(() => q = v),
                  style: const TextStyle(color: kText),
                  decoration: const InputDecoration(
                    hintText: 'Search a city',
                    prefixIcon: Icon(Icons.search_rounded),
                  ),
                ),
              ),
              Expanded(
                child: ListView.builder(
                  itemCount: hits.length,
                  itemBuilder: (context, i) => ListTile(
                    title: Text(
                      cityOf(hits[i]),
                      style: const TextStyle(color: kText),
                    ),
                    subtitle: Text(
                      hits[i],
                      style: const TextStyle(color: kMuted),
                    ),
                    onTap: () {
                      if (!state.worldCities.contains(hits[i]))
                        state.setWorldCities([...state.worldCities, hits[i]]);
                      Navigator.pop(context);
                    },
                  ),
                ),
              ),
            ],
          ),
        );
      },
    ),
  );
}

// ---- music --------------------------------------------------------------------------

/// Where the cover-flow sits in the music view: edge to edge, top to
/// bottom (the bar floats over it). The opening morph uses the same.
const musicStageInsets = EdgeInsets.fromLTRB(12, 0, 12, 0);

// ---- weather -------------------------------------------------------------------------

/// Sky for the hour: day blue, warm around sunset, navy at night.
List<Color> skyFor(Map<String, dynamic>? w) {
  final h = clockNow().hour;
  final day = w?['is_day'] == true;
  if (h >= 17 && h <= 19)
    return const [Color(0xFFFF8A4C), Color(0xFF9B4A8C), Color(0xFF1D1840)];
  if (h >= 5 && h <= 7)
    return const [Color(0xFFF6B78C), Color(0xFF7A8FC4), Color(0xFF243156)];
  if (day)
    return const [Color(0xFF3B82D6), Color(0xFF6FAEE8), Color(0xFF1E4F86)];
  return const [Color(0xFF0B1026), Color(0xFF1B2A4A), Color(0xFF060914)];
}
