import 'dart:math' as math;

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

/// The grid shapes the long-press menu offers (iOS-like families).
const kShapes = [(1, 1), (2, 1), (1, 2), (2, 2), (4, 2), (4, 4)];

/// The sizes a [kind] widget can take on a cols×rows grid: the [kShapes]
/// at or above its [minSize] that fit the grid, plus its [current] size if
/// that's an odd one; smallest first.
List<(int, int)> sizeChoices(String kind, int cols, int rows, (int, int) current) {
  final (mw, mh) = minSize(kind);
  final out = [for (final (w, h) in kShapes) if (w >= mw && h >= mh && w <= cols && h <= rows) (w, h)];
  if (!out.contains(current)) out.add(current);
  out.sort((a, b) => a.$1 * a.$2 != b.$1 * b.$2 ? (a.$1 * a.$2).compareTo(b.$1 * b.$2) : b.$1.compareTo(a.$1));
  return out;
}

/// The size a new widget asks for: the catalog's ([w]×[h]), never below
/// its kind's [minSize] nor bigger than the grid.
(int, int) naturalSize(String kind, int w, int h, int cols, int rows) {
  final (mw, mh) = minSize(kind);
  return (math.max(w, mw).clamp(1, cols), math.max(h, mh).clamp(1, rows));
}

/// Where a tap in the picker puts a new [kind] widget of natural size
/// nw×nh: at that size, covering [at] if given (else the first free spot,
/// row by row). Doesn't fit: the largest free area (covering [at]) cut to
/// the natural size, if that's still at least its [minSize]. Null: no room.
(int, int, int, int)? naturalSpot(List<TileDef> tiles, String kind, int nw, int nh, int cols, int rows, {(int, int)? at}) {
  if (at == null) {
    final s = freeSpot(tiles, nw, nh, cols, rows);
    if (s != null) return (s.$1, s.$2, nw, nh);
  } else {
    // Nearest to the tapped cell being its top-left, among spots covering it.
    (int, int)? best;
    var bestD = 1 << 30;
    for (var y = math.max(0, at.$2 - nh + 1); y <= at.$2 && y + nh <= rows; y++) {
      for (var x = math.max(0, at.$1 - nw + 1); x <= at.$1 && x + nw <= cols; x++) {
        if (tiles.any((t) => t.overlaps(x, y, nw, nh))) continue;
        final d = (at.$1 - x) + (at.$2 - y);
        if (d < bestD) {
          bestD = d;
          best = (x, y);
        }
      }
    }
    if (best != null) return (best.$1, best.$2, nw, nh);
  }
  final r = largestFree(tiles, cols, rows, contains: at);
  if (r == null) return null;
  final (ax, ay, aw, ah) = r;
  final (mw, mh) = minSize(kind);
  final fw = math.min(nw, aw), fh = math.min(nh, ah);
  if (fw < mw || fh < mh) return null;
  final x = at == null ? ax : at.$1.clamp(ax, ax + aw - fw);
  final y = at == null ? ay : at.$2.clamp(ay, ay + ah - fh);
  return (x, y, fw, fh);
}

/// [t] one cell smaller along its longer side (the other one when that's at
/// its minimum), giving up the edge that faces [near] so the room opens
/// where it's wanted. Null: already at its [minSize].
TileDef? _shrunk(TileDef t, (int, int)? near) {
  final (mw, mh) = minSize(t.kind);
  final canW = t.w > mw, canH = t.h > mh;
  if (!canW && !canH) return null;
  final c = t.copy();
  if (canW && (t.w >= t.h || !canH)) {
    if (near != null && near.$1 < t.x + t.w / 2) c.x++;
    c.w--;
  } else {
    if (near != null && near.$2 < t.y + t.h / 2) c.y++;
    c.h--;
  }
  return c;
}

/// Room for a w×h widget on a full screen: the others shrink toward their
/// [minSize] (largest first, one cell at a time along its longer side)
/// until it fits. Returns copies of everyone ([ignore] left out, [keep]
/// never shrunk) and the free spot nearest [near]; null when it still
/// doesn't fit with all of them as small as they go.
({List<TileDef> tiles, int x, int y})? makeRoom(
  List<TileDef> tiles,
  int w,
  int h,
  int cols,
  int rows, {
  (int, int)? near,
  String? ignore,
  Set<String> keep = const {},
}) {
  if (w < 1 || h < 1 || w > cols || h > rows) return null;
  final cur = [for (final t in tiles) if (t.id != ignore) t.copy()];
  while (true) {
    final spot = freeSpot(cur, w, h, cols, rows, near: near);
    if (spot != null) return (tiles: cur, x: spot.$1, y: spot.$2);
    // The biggest one that can still give up a cell.
    int? pick;
    TileDef? next;
    for (var i = 0; i < cur.length; i++) {
      final t = cur[i];
      if (keep.contains(t.id)) continue;
      if (pick != null && t.w * t.h <= cur[pick].w * cur[pick].h) continue;
      final s = _shrunk(t, near);
      if (s == null) continue;
      pick = i;
      next = s;
    }
    if (pick == null) return null;
    cur[pick] = next!;
  }
}

/// [placeTile], but when a pushed widget has nowhere to go the others shrink
/// to make room ([makeRoom]), and the pushed one may go down to its own
/// minimum. The placed one keeps its size. Null: no room even so.
List<TileDef>? placeOrShrink(List<TileDef> tiles, String id, int x, int y, int w, int h, int cols, int rows) {
  final p = placeTile(tiles, id, x, y, w, h, cols, rows);
  if (p != null || w < 1 || h < 1 || x < 0 || y < 0 || x + w > cols || y + h > rows) return p;
  final moved = tiles.firstWhere((t) => t.id == id).copy()
    ..x = x
    ..y = y
    ..w = w
    ..h = h;
  var settled = <TileDef>[moved];
  final displaced = <TileDef>[];
  for (final t in tiles) {
    if (t.id == id) continue;
    (t.overlaps(x, y, w, h) ? displaced : settled).add(t.copy());
  }
  // Big ones first: they're the hardest to fit.
  displaced.sort((a, b) => (b.w * b.h).compareTo(a.w * a.h));
  for (final d in displaced) {
    final (mw, mh) = minSize(d.kind);
    var done = false;
    for (final (sw, sh) in [(d.w, d.h), (math.min(mw, d.w), math.min(mh, d.h))]) {
      final r = makeRoom(settled, sw, sh, cols, rows, near: (d.x, d.y), keep: {id});
      if (r == null) continue;
      settled = r.tiles
        ..add(d
          ..x = r.x
          ..y = r.y
          ..w = sw
          ..h = sh);
      done = true;
      break;
    }
    if (!done) return null;
  }
  final byId = {for (final t in settled) t.id: t};
  return [for (final t in tiles) byId[t.id]!];
}

/// Dropping a [kind] widget onto [target] with the finger at ([fx], [fy])
/// (in cells): the target's area splits in two across its longer side; the
/// dropped one takes the half under the finger, the target keeps the other.
/// Odd lengths: the dropped one gets the smaller half unless it needs the
/// larger to reach its [minSize]. [ok] is false when either half is below
/// its widget's minimum (the rects still say where it would go).
({(int, int, int, int) target, (int, int, int, int) moved, bool ok}) splitDrop(TileDef target, String kind, double fx, double fy) {
  final across = target.w >= target.h; // side by side (else stacked)
  final len = across ? target.w : target.h, other = across ? target.h : target.w;
  final (mw, mh) = minSize(kind);
  final (tw, th) = minSize(target.kind);
  final mMin = across ? mw : mh, tMin = across ? tw : th;
  var mine = len ~/ 2;
  if (mine < mMin) mine = len - mine;
  final ok = len >= 2 && mine >= mMin && len - mine >= tMin && other >= (across ? mh : mw);
  final first = (across ? fx - target.x : fy - target.y) < len / 2;
  final (tx, ty, w, h) = (target.x, target.y, target.w, target.h);
  if (len < 2) return (target: (tx, ty, w, h), moved: (tx, ty, w, h), ok: false);
  final rest = len - mine;
  return across
      ? (
          moved: first ? (tx, ty, mine, h) : (tx + rest, ty, mine, h),
          target: first ? (tx + mine, ty, rest, h) : (tx, ty, rest, h),
          ok: ok,
        )
      : (
          moved: first ? (tx, ty, w, mine) : (tx, ty + rest, w, mine),
          target: first ? (tx, ty + mine, w, rest) : (tx, ty, w, rest),
          ok: ok,
        );
}

/// Where a w×h widget (no smaller than [min]) lands when dropped on a screen
/// with its top-left at ([x], [y]) and the finger over [cell]: right there if
/// free; else the largest free area holding [cell] (with [anywhere], then
/// the largest anywhere), cut to fit; else after [makeRoom]. Returns the
/// others' new positions (some maybe shrunk) and its rect, or null: full.
({List<TileDef> tiles, int x, int y, int w, int h})? landAt(
  List<TileDef> tiles,
  int x,
  int y,
  int w,
  int h,
  (int, int) min,
  (int, int) cell,
  int cols,
  int rows, {
  bool anywhere = false,
  String? ignore,
}) {
  w = math.min(w, cols);
  h = math.min(h, rows);
  final (mw, mh) = (math.min(min.$1, w), math.min(min.$2, h));
  x = x.clamp(0, cols - w);
  y = y.clamp(0, rows - h);
  final others = [for (final t in tiles) if (t.id != ignore) t.copy()];
  if (!others.any((t) => t.overlaps(x, y, w, h))) return (tiles: others, x: x, y: y, w: w, h: h);
  ({List<TileDef> tiles, int x, int y, int w, int h})? fit((int, int, int, int)? a) {
    if (a == null) return null;
    final (ax, ay, aw, ah) = a;
    final fw = math.min(w, aw), fh = math.min(h, ah);
    if (fw < mw || fh < mh) return null;
    return (tiles: others, x: x.clamp(ax, ax + aw - fw), y: y.clamp(ay, ay + ah - fh), w: fw, h: fh);
  }

  final c = (cell.$1.clamp(0, cols - 1), cell.$2.clamp(0, rows - 1));
  final r = fit(largestFree(others, cols, rows, contains: c)) ?? (anywhere ? fit(largestFree(others, cols, rows)) : null);
  if (r != null) return r;
  for (final (sw, sh) in [(w, h), (mw, mh)]) {
    final m = makeRoom(others, sw, sh, cols, rows, near: (x, y));
    if (m != null) return (tiles: m.tiles, x: m.x, y: m.y, w: sw, h: sh);
  }
  return null;
}
