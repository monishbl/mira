import 'deck_state.dart';

/// Grid placement for edit mode. Moving or resizing a tile onto others
/// pushes them to the nearest free spots (scanning row by row), like
/// iOS. Returns null when there's no room.
List<TileDef>? placeTile(List<TileDef> tiles, String id, int x, int y, int w, int h, int cols, int rows) {
  if (w < 1 || h < 1 || x < 0 || y < 0 || x + w > cols || y + h > rows) return null;
  final next = [for (final t in tiles) t.copy()];
  final moved = next.firstWhere((t) => t.id == id)
    ..x = x
    ..y = y
    ..w = w
    ..h = h;
  final settled = <TileDef>[moved];
  // Keep untouched tiles where they are; displaced ones go to free spots.
  final displaced = <TileDef>[];
  for (final t in next) {
    if (identical(t, moved)) continue;
    if (t.overlaps(moved.x, moved.y, moved.w, moved.h)) {
      displaced.add(t);
    } else {
      settled.add(t);
    }
  }
  for (final t in displaced) {
    final spot = freeSpot(settled, t.w, t.h, cols, rows, near: (t.x, t.y));
    if (spot == null) return null;
    t
      ..x = spot.$1
      ..y = spot.$2;
    settled.add(t);
  }
  return next;
}

/// Free top-left cell for a w×h tile, nearest to [near] if given.
(int, int)? freeSpot(List<TileDef> tiles, int w, int h, int cols, int rows, {(int, int)? near}) {
  (int, int)? best;
  var bestD = 1 << 30;
  for (var y = 0; y + h <= rows; y++) {
    for (var x = 0; x + w <= cols; x++) {
      if (tiles.any((t) => t.overlaps(x, y, w, h))) continue;
      if (near == null) return (x, y);
      final d = (x - near.$1).abs() + (y - near.$2).abs();
      if (d < bestD) {
        bestD = d;
        best = (x, y);
      }
    }
  }
  return best;
}

/// The largest empty w×h area (by cells, then squarest), as (x, y, w, h).
/// With [contains], only areas covering that cell count. Null: no free cell.
(int, int, int, int)? largestFree(List<TileDef> tiles, int cols, int rows, {(int, int)? contains, String? ignore}) {
  final busy = List.generate(rows, (_) => List.filled(cols, false));
  for (final t in tiles) {
    if (t.id == ignore) continue;
    for (var y = t.y; y < t.y + t.h && y < rows; y++) {
      for (var x = t.x; x < t.x + t.w && x < cols; x++) {
        if (x >= 0 && y >= 0) busy[y][x] = true;
      }
    }
  }
  (int, int, int, int)? best;
  var bestArea = 0, bestSkew = 1 << 30;
  for (var y = 0; y < rows; y++) {
    for (var x = 0; x < cols; x++) {
      if (busy[y][x]) continue;
      for (var h = 1; y + h <= rows; h++) {
        for (var w = 1; x + w <= cols; w++) {
          var free = true;
          for (var yy = y; yy < y + h && free; yy++) {
            for (var xx = x; xx < x + w; xx++) {
              if (busy[yy][xx]) {
                free = false;
                break;
              }
            }
          }
          if (!free) break;
          if (contains != null && !(contains.$1 >= x && contains.$1 < x + w && contains.$2 >= y && contains.$2 < y + h)) continue;
          final area = w * h, skew = (w - h).abs();
          if (area > bestArea || (area == bestArea && skew < bestSkew)) {
            bestArea = area;
            bestSkew = skew;
            best = (x, y, w, h);
          }
        }
      }
    }
  }
  return best;
}

/// The smallest a widget of [kind] may be (cells): controls 1×1; clock,
/// weather, stats 2×1; music and lists 2×2.
(int, int) minSize(String kind) => switch (kind) {
  'Button' || 'Toggle' || 'Slider' || 'Touchpad' || 'PhoneMic' || 'PhoneCamera' || 'PcAudioHere' || 'Timer' || 'Stopwatch' || 'Pomodoro' => (1, 1),
  'Clock' || 'Weather' || 'WeatherView' || 'Stat' || 'Display' || 'Plugin' => (2, 1),
  'Controls' => (2, 1),
  _ => (2, 2), // music, lists, notes, AI, glance…
};
