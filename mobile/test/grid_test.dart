// Edit-mode grid placement: pushing, shrinking to make room, splitting a
// widget on drop, and where a carried widget lands.
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/grid.dart';

TileDef _t(String id, int x, int y, int w, int h, [String kind = 'Button']) => TileDef(id, x, y, w, h, id, null, kind, null);

/// No two tiles overlap and all are on the grid.
void _valid(List<TileDef> ts, [int cols = 8, int rows = 4]) {
  for (final t in ts) {
    expect(t.x >= 0 && t.y >= 0 && t.x + t.w <= cols && t.y + t.h <= rows, isTrue, reason: '${t.id} off the grid');
    for (final o in ts) {
      if (!identical(o, t)) expect(t.overlaps(o.x, o.y, o.w, o.h), isFalse, reason: '${t.id} overlaps ${o.id}');
    }
  }
}

(int, int, int, int) _r(TileDef t) => (t.x, t.y, t.w, t.h);

void main() {
  group('makeRoom', () {
    test('fits without shrinking when there is room', () {
      final r = makeRoom([_t('a', 0, 0, 4, 4, 'NowPlaying')], 2, 2, 8, 4)!;
      expect((r.x, r.y), (4, 0));
      expect(_r(r.tiles.single), (0, 0, 4, 4));
    });

    test('shrinks the largest widget, along its longer side, toward the spot', () {
      // Two halves: a 6×4 and a 2×4. Room for a 2×2 comes out of the big one.
      final tiles = [_t('big', 0, 0, 6, 4, 'NowPlaying'), _t('side', 6, 0, 2, 4, 'Notes')];
      final r = makeRoom(tiles, 2, 2, 8, 4, near: (6, 0))!;
      final big = r.tiles.firstWhere((t) => t.id == 'big'), side = r.tiles.firstWhere((t) => t.id == 'side');
      expect(_r(side), (6, 0, 2, 4), reason: 'the smaller one is left alone');
      expect((big.w, big.h), (4, 4), reason: 'one cell at a time until a 2×2 fits');
      _valid([...r.tiles, _t('new', r.x, r.y, 2, 2)]);
      expect(tiles.first.w, 6, reason: 'the input is not changed');
    });

    test('null when everything is already at its minimum', () {
      final full = [for (var y = 0; y < 4; y++) for (var x = 0; x < 8; x++) _t('b$x$y', x, y, 1, 1)];
      expect(makeRoom(full, 1, 1, 8, 4), isNull);
      // Lists can't go below 2×2: four of them fill the screen.
      final lists = [for (var i = 0; i < 4; i++) _t('l$i', i * 2, 0, 2, 4, 'Notes')];
      final r = makeRoom(lists, 2, 2, 8, 4);
      expect(r, isNotNull, reason: 'a 2×4 list can still give up two rows');
      final mins = [for (var i = 0; i < 4; i++) for (var j = 0; j < 2; j++) _t('m$i$j', i * 2, j * 2, 2, 2, 'Notes')];
      expect(makeRoom(mins, 2, 2, 8, 4), isNull);
    });

    test('ignore and keep', () {
      final tiles = [_t('a', 0, 0, 8, 4, 'NowPlaying')];
      expect(makeRoom(tiles, 2, 2, 8, 4, ignore: 'a')!.tiles, isEmpty);
      expect(makeRoom(tiles, 2, 2, 8, 4, keep: {'a'}), isNull);
      expect(makeRoom(tiles, 9, 1, 8, 4), isNull, reason: 'bigger than the grid');
    });
  });

  group('placeOrShrink', () {
    test('same as placeTile when there is room', () {
      final tiles = [_t('a', 0, 0, 1, 1), _t('b', 1, 0, 1, 1)];
      final p = placeOrShrink(tiles, 'a', 1, 0, 1, 1, 8, 4)!;
      expect(_r(p.firstWhere((t) => t.id == 'a')), (1, 0, 1, 1));
      _valid(p);
    });

    test('pushed widgets get room by shrinking the others', () {
      // A full screen: 4×4 music, two 2×4 lists. Growing a list to 4 wide
      // pushes the other list; the music shrinks to give it room.
      final tiles = [_t('m', 0, 0, 4, 4, 'NowPlaying'), _t('l1', 4, 0, 2, 4, 'Notes'), _t('l2', 6, 0, 2, 4, 'Notes')];
      expect(placeTile(tiles, 'l1', 4, 0, 4, 4, 8, 4), isNull);
      final p = placeOrShrink(tiles, 'l1', 4, 0, 4, 4, 8, 4)!;
      _valid(p);
      expect(_r(p.firstWhere((t) => t.id == 'l1')), (4, 0, 4, 4), reason: 'the placed one keeps its size');
      expect(p.map((t) => t.id).toList(), ['m', 'l1', 'l2'], reason: 'same order as given');
    });

    test('null when nothing can shrink', () {
      final full = [for (var y = 0; y < 4; y++) for (var x = 0; x < 8; x++) _t('b$x$y', x, y, 1, 1)];
      expect(placeOrShrink(full, 'b00', 0, 0, 2, 1, 8, 4), isNull);
    });
  });

  group('splitDrop', () {
    test('a 4×2 splits into two 2×2, the dropped one under the finger', () {
      final t = _t('t', 2, 0, 4, 2, 'NowPlaying');
      final right = splitDrop(t, 'Button', 5.5, 1);
      expect(right.ok, isTrue);
      expect(right.moved, (4, 0, 2, 2));
      expect(right.target, (2, 0, 2, 2));
      final left = splitDrop(t, 'Button', 2.5, 1);
      expect(left.moved, (2, 0, 2, 2));
      expect(left.target, (4, 0, 2, 2));
    });

    test('tall widgets stack', () {
      final s = splitDrop(_t('t', 0, 0, 2, 4, 'Notes'), 'Notes', 1, 3.2);
      expect((s.ok, s.moved, s.target), (true, (0, 2, 2, 2), (0, 0, 2, 2)));
    });

    test('odd lengths: smaller half unless the dropped one needs more', () {
      final t = _t('t', 0, 0, 3, 1, 'Button');
      expect(splitDrop(t, 'Button', 0.2, 0.5).moved, (0, 0, 1, 1));
      expect(splitDrop(t, 'Button', 2.8, 0.5).moved, (2, 0, 1, 1));
      // A clock (2×1 at least) takes the larger half.
      final c = splitDrop(t, 'Clock', 2.8, 0.5);
      expect((c.ok, c.moved, c.target), (true, (1, 0, 2, 1), (0, 0, 1, 1)));
    });

    test('refused when a half would be below a minimum', () {
      expect(splitDrop(_t('t', 0, 0, 2, 2, 'Notes'), 'Button', 0.5, 0.5).ok, isFalse, reason: 'a list stays 2×2');
      expect(splitDrop(_t('t', 0, 0, 4, 1, 'Stat'), 'NowPlaying', 0.5, 0.5).ok, isFalse, reason: 'music needs two rows');
      expect(splitDrop(_t('t', 0, 0, 1, 1), 'Button', 0.5, 0.5).ok, isFalse);
      expect(splitDrop(_t('t', 0, 0, 2, 1), 'Button', 0.5, 0.5).ok, isTrue);
    });
  });

  group('landAt', () {
    test('right there when free', () {
      final l = landAt([_t('a', 0, 0, 2, 2)], 3, 1, 2, 2, (1, 1), (3, 1), 8, 4)!;
      expect((l.x, l.y, l.w, l.h), (3, 1, 2, 2));
    });

    test('else the free area around the finger, cut to fit', () {
      // Only column 7 is free: a 2×2 becomes 1×2 (a button can go to 1×1).
      final tiles = [_t('a', 0, 0, 7, 4, 'NowPlaying')];
      final l = landAt(tiles, 6, 0, 2, 2, (1, 1), (7, 1), 8, 4)!;
      expect((l.x, l.w), (7, 1));
      expect(l.h, 2);
      expect(_r(l.tiles.single), (0, 0, 7, 4), reason: 'nobody had to shrink');
    });

    test('anywhere: the largest free area when the finger is on a widget', () {
      final tiles = [_t('a', 0, 0, 4, 4, 'NowPlaying')];
      expect(landAt(tiles, 0, 0, 2, 2, (1, 1), (1, 1), 8, 4), isNotNull, reason: 'the nearest free spot otherwise');
      final l = landAt(tiles, 0, 0, 2, 2, (1, 1), (1, 1), 8, 4, anywhere: true)!;
      expect(l.x, greaterThanOrEqualTo(4));
      expect(_r(l.tiles.single), (0, 0, 4, 4));
    });

    test('shrinks others when the screen is full; null when it can not', () {
      final tiles = [_t('m', 0, 0, 8, 4, 'NowPlaying')];
      final l = landAt(tiles, 0, 0, 2, 2, (2, 2), (0, 0), 8, 4)!;
      _valid([...l.tiles, _t('new', l.x, l.y, l.w, l.h)]);
      expect((l.w, l.h), (2, 2));
      final full = [for (var y = 0; y < 4; y++) for (var x = 0; x < 8; x++) _t('b$x$y', x, y, 1, 1)];
      expect(landAt(full, 0, 0, 1, 1, (1, 1), (0, 0), 8, 4), isNull);
      expect(landAt(full, 0, 0, 1, 1, (1, 1), (0, 0), 8, 4, ignore: 'b00'), isNotNull, reason: 'its own old spot');
    });
  });
}
