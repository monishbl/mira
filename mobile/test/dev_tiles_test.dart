import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/dev_tiles.dart';
import 'package:mira/tiles.dart';

DeckState _state(List<String> sent) {
  final s = DeckState()..pressSink = sent.add;
  s.applyMessage({
    'Feed': {
      'id': 'task:app/pnpm:dev',
      'feed': {
        'title': 'dev',
        'status': 'running',
        'items': [
          {'title': 'dev', 'sub': 'ready in 312 ms', 'trailing': 'running', 'accent': 'green', 'tap': 'toggle:task:app/pnpm:dev', 'image': null},
        ],
      },
    },
  });
  s.applyMessage({
    'Feed': {
      'id': 'dev:docker',
      'feed': {
        'title': 'Containers',
        'status': '0/1 running',
        'items': [
          {'title': 'db', 'sub': 'postgres · Exited (1)', 'trailing': 'exited', 'accent': 'red', 'tap': 'toggle:docker:db', 'image': null},
        ],
      },
    },
  });
  return s;
}

Widget _host(Widget child) => MaterialApp(
      home: Scaffold(backgroundColor: kBg, body: Center(child: SizedBox(width: 320, height: 150, child: child))),
    );

void main() {
  testWidgets('task tile starts/stops and opens its live log', (tester) async {
    final sent = <String>[];
    final s = _state(sent);
    final tile = TileDef('t1', 0, 0, 2, 1, 'dev', null, 'Feed', 'task:app/pnpm:dev');
    await tester.pumpWidget(_host(buildTile(tile, s)));
    expect(find.byType(TaskTile), findsOneWidget);
    expect(find.text('dev'), findsOneWidget);
    expect(find.text('ready in 312 ms'), findsOneWidget);

    await tester.tap(find.byIcon(Icons.stop_rounded));
    expect(sent.last, 'feed:task:app/pnpm:dev:toggle:task:app/pnpm:dev');

    await tester.tap(find.text('ready in 312 ms'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 600));
    expect(find.byType(DevSheet), findsOneWidget);
    expect(sent.last, contains('"Logs":{"source":"task:app/pnpm:dev","follow":true}'));

    s.applyMessage({
      'Logs': {'source': 'task:app/pnpm:dev', 'title': 'dev', 'lines': ['\$ pnpm run dev', 'VITE ready', 'Local: http://localhost:5173']},
    });
    await tester.pump();
    expect(find.text('Local: http://localhost:5173'), findsOneWidget);

    await tester.tap(find.text('Restart'));
    expect(sent.last, 'feed:task:app/pnpm:dev:restart:task:app/pnpm:dev');

    // Closing the sheet stops the log stream.
    Navigator.of(tester.element(find.byType(DevSheet))).pop();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 600));
    expect(sent.last, contains('"Logs":{"source":"","follow":false}'));
  });

  testWidgets('dev list rows open the sheet instead of toggling', (tester) async {
    final sent = <String>[];
    final s = _state(sent);
    final tile = TileDef('t2', 0, 0, 4, 4, 'Containers', null, 'Feed', 'dev:docker');
    await tester.pumpWidget(_host(buildTile(tile, s)));
    expect(find.byType(FeedTile), findsOneWidget);
    await tester.tap(find.text('db'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 600));
    expect(find.byType(DevSheet), findsOneWidget);
    expect(sent.where((m) => m.startsWith('feed:')), isEmpty, reason: 'a tap must not stop/start anything');
    expect(find.text('Start'), findsOneWidget); // it's exited
    await tester.tap(find.text('Start'));
    expect(sent.last, 'feed:dev:docker:start:docker:db');
  });

  testWidgets('a dev server somebody else started can only be stopped', (tester) async {
    final sent = <String>[];
    final s = _state(sent);
    feed(List items) => s.applyMessage({
          'Feed': {
            'id': 'dev:servers',
            'feed': {'title': 'Dev servers', 'status': '', 'items': items},
          },
        });
    feed([
      {'title': 'shop/web', 'sub': 'vite · 40 MB · 2 h', 'trailing': ':5173', 'accent': 'green', 'tap': 'toggle:server:30.1030', 'image': null},
    ]);
    await tester.pumpWidget(_host(buildTile(TileDef('t3', 0, 0, 4, 3, 'Dev servers', null, 'Feed', 'dev:servers'), s)));
    await tester.tap(find.text('shop/web'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 600));
    expect(find.text('Dev server'), findsOneWidget);
    expect(find.text('Restart'), findsNothing);
    expect(sent.where((m) => m.startsWith('feed:')), isEmpty);
    await tester.tap(find.text('Stop'));
    expect(sent.last, 'feed:dev:servers:stop:server:30.1030');
    feed([]);
    await tester.pump();
    expect(find.text('Stopped'), findsOneWidget);
    expect(find.text('Start'), findsNothing);
  });
}
