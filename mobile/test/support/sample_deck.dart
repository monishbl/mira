// Shared by the motion and profiling tests: the real fonts and a deck
// with sample data on every screen (the daemon's starter layout).
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:mira/deck_state.dart';

Future<void> loadTestFonts() async {
  final dir = '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  Future<void> load(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      final bytes = File('$dir/$f').readAsBytesSync();
      loader.addFont(Future.value(ByteData.sublistView(bytes)));
    }
    await loader.load();
  }

  await load('Roboto', ['Roboto-Regular.ttf', 'Roboto-Medium.ttf', 'Roboto-Bold.ttf', 'Roboto-Black.ttf']);
  await load('MaterialIcons', ['MaterialIcons-Regular.otf']);
  Future<void> own(String family, List<String> files) async {
    final loader = FontLoader(family);
    for (final f in files) {
      loader.addFont(Future.value(ByteData.sublistView(File('assets/fonts/$f').readAsBytesSync())));
    }
    await loader.load();
  }

  await own('Inter', ['Inter-Light.ttf', 'Inter-Regular.ttf', 'Inter-Medium.ttf', 'Inter-SemiBold.ttf', 'Inter-Bold.ttf']);
  await own('JetBrainsMono', ['JetBrainsMono-Regular.ttf', 'JetBrainsMono-Medium.ttf']);
}

/// The daemon's real starter config, so previews can't drift from it.
Map<String, dynamic> starterLayout() {
  final cfg = jsonDecode(File('../crates/mira-daemon/src/starter-config.json').readAsStringSync());
  final phone = cfg['layouts']['phone'] as Map<String, dynamic>;
  return {
    'form': 'phone',
    'cols': phone['cols'],
    'rows': phone['rows'],
    'pages': [
      for (final p in phone['pages'] as List)
        {
          'id': p['id'],
          'name': p['name'],
          'tiles': [
            for (final t in p['tiles'] as List)
              {
                'id': t['id'], 'x': t['x'], 'y': t['y'], 'w': t['w'] ?? 1, 'h': t['h'] ?? 1,
                'label': t['label'] ?? '', 'icon': t['icon'], 'kind': t['kind'],
              }
          ],
        }
    ],
  };
}

DeckState sampleDeck({bool editing = false, int page = 0}) {
  final s = DeckState();
  final layout = starterLayout();
  // A test-only screen with list feeds.
  (layout['pages'] as List).add({
    'id': 'feeds', 'name': 'Today',
    'tiles': [
      {'id': 'cal', 'x': 0, 'y': 0, 'w': 3, 'h': 4, 'label': 'Calendar', 'icon': null, 'kind': {'Feed': {'feed': 'calendar'}}},
      {'id': 'gh', 'x': 3, 'y': 0, 'w': 3, 'h': 2, 'label': 'GitHub', 'icon': null, 'kind': {'Feed': {'feed': 'github'}}},
      {'id': 'tw', 'x': 3, 'y': 2, 'w': 3, 'h': 2, 'label': 'Twitch', 'icon': null, 'kind': {'Feed': {'feed': 'twitch:chat'}}},
      {'id': 'q', 'x': 6, 'y': 0, 'w': 2, 'h': 4, 'label': 'Up next', 'icon': null, 'kind': {'Feed': {'feed': 'queue'}}},
    ],
  });
  if (page != 0) {
    final pages = layout['pages'] as List;
    pages.insert(0, pages.removeAt(page));
  }
  s.applyMessage({'Welcome': {'daemon_version': '0.1.0', 'host': 'system1', 'os': 'linux', 'lan_urls': []}});
  s.applyMessage({'Layout': layout});
  s.applyMessage({'TileState': {'tile': 'vol', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'home-vol', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'home-mic', 'state': {'On': true}}});
  s.applyMessage({'TileState': {'tile': 'mic', 'state': {'On': true}}});
  s.applyMessage({'TileState': {'tile': 'vol2', 'state': {'Value': 0.62}}});
  s.applyMessage({'TileState': {'tile': 'micvol', 'state': {'Value': 0.8}}});
  s.applyMessage({'Audio': {'outputs': [{'id': 'out:spk', 'label': 'Speakers', 'volume': 0.62, 'mute': false, 'is_default': true}], 'inputs': [{'id': 'in:mic', 'label': 'Microphone', 'volume': 0.8, 'mute': true, 'is_default': true}], 'apps': [{'id': 'app:Spotify', 'label': 'Spotify', 'volume': 0.9, 'mute': false, 'is_default': false}, {'id': 'app:Firefox', 'label': 'Firefox', 'volume': 0.4, 'mute': false, 'is_default': false}]}});
  s.applyMessage({
    'NowPlaying': {
      'player': 'spotify', 'title': 'Midnight City', 'artist': 'M83', 'album': "Hurry Up, We're Dreaming",
      'playing': false, 'position_ms': 95000, 'length_ms': 243000, 'can_seek': true, 'art_key': null,
    }
  });
  for (final c in [12, 18, 25, 22, 30, 41, 35, 28, 33, 38, 27, 24]) {
    s.applyMessage({
      'Stats': {
        'cpu_pct': c, 'per_core_pct': [], 'mem_used': 12 << 30, 'mem_total': 32 << 30, 'swap_used': 0,
        'swap_total': 0, 'cpu_temp_c': 52.0, 'net_rx_bps': 1200, 'net_tx_bps': 800, 'disks': [], 'uptime_s': 3600,
      }
    });
  }
  s.applyMessage({
    'Weather': {
      'place': 'Bengaluru, Karnataka, IN', 'unit': '°C', 'temp': 22.9, 'feels': 23.4, 'code': 2, 'is_day': true,
      'humidity': 80, 'wind_kmh': 9.0, 'high': 28.5, 'low': 20.2,
      'hourly': [[20, 22.7, 3], [21, 21.5, 3], [22, 20.9, 61], [23, 20.6, 61], [0, 20.4, 3], [1, 20.3, 2]],
    }
  });
  final t0 = DateTime.now().millisecondsSinceEpoch ~/ 1000;
  s.applyMessage({
    'Ai': {
      'tokens_today': 4720364, 'tokens_5h': 1053387,
      'usage': {
        'cost_today': 112.4, 'cost_week': 980.2, 'tokens_week': 90000000,
        'models': [{'model': 'opus-5-5', 'input': 1000, 'output': 2100000, 'cache_read': 400000000, 'cache_write': 5000000, 'cost': 110.2}],
        'days': [for (final (i, d) in ['Sat', 'Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri'].indexed) {'day': d, 'tokens': 1000000 * (i + 1), 'cost': 20.0 * ((i * 37) % 7 + 1)}],
        'profiles': [{'profile': 'claude', 'tokens_today': 3000000, 'cost_today': 90.0, 'block': [t0 - 7200, t0 + 10800], 'block_tokens': 2400000, 'block_cost': 40.0}],
        'quota': [
          {'profile': 'claude', 'label': 'Week', 'used_pct': 51.0, 'resets_at': t0 + 480000},
          {'profile': 'claude', 'label': 'Week · Fable', 'used_pct': 0.0, 'resets_at': t0 + 480000},
          {'profile': 'claude-sol', 'label': 'Week', 'used_pct': 39.0, 'resets_at': t0 + 300000},
          {'profile': 'claude-sol', 'label': 'Week · Fable', 'used_pct': 6.0, 'resets_at': t0 + 300000},
        ],
        'shares': [
          {'profile': 'claude', 'name': 'Claude Code', 'percent_of_limit': 50.0},
          {'profile': 'claude-sol', 'name': 'Claude Code', 'percent_of_limit': 31.0},
          {'profile': 'claude-sol', 'name': 'Cowork', 'percent_of_limit': 8.0},
        ],
        'quota_note': 'claude-mov: login expired (open this Claude Code profile once to refresh it)',
      },
      'sessions': [
        {'tool': 'claude', 'id': 'a', 'title': 'Fix flaky login test', 'project': 'webapp', 'branch': 'main', 'model': 'claude-opus-5-5',
         'status': 'waiting', 'detail': 'Claude needs your permission to use Bash', 'last_activity': t0 - 20, 'last_prompt': '', 'tokens_today': 12000, 'cost_today': 1.2, 'agents_running': 0, 'profile': 'claude'},
        {'tool': 'claude', 'id': 'b', 'title': 'Mira M7 integrations', 'project': 'mira', 'branch': 'main', 'model': 'claude-opus-5-5',
         'status': 'working', 'detail': '', 'last_activity': t0 - 2, 'last_prompt': 'add the AI sessions gallery', 'tokens_today': 900000, 'cost_today': 98.4, 'agents_running': 3, 'profile': 'claude-sol'},
        {'tool': 'claude', 'id': 'c', 'title': 'Tessera audit findings', 'project': 'iRice', 'branch': 'audit-fixes', 'model': 'claude-opus-5-5',
         'status': 'your-turn', 'detail': '', 'last_activity': t0 - 70, 'last_prompt': 'summarise the remaining issues', 'tokens_today': 300000, 'cost_today': 12.1, 'agents_running': 0, 'profile': 'claude'},
        {'tool': 'claude', 'id': 'd', 'title': 'Spaces on Cloudflare D1', 'project': 'Spaces', 'branch': 'd1-migration', 'model': 'claude-sonnet-5-5',
         'status': 'idle', 'detail': '', 'last_activity': t0 - 9900, 'last_prompt': 'migrate the schema', 'tokens_today': 40000, 'cost_today': 0.0, 'agents_running': 0, 'profile': 'claude'},
      ],
    }
  });
  Map<String, dynamic> item(String t, String sub, String trail, String accent) =>
      {'title': t, 'sub': sub, 'trailing': trail, 'accent': accent, 'tap': 'open:https://example.com'};
  s.applyMessage({'Feed': {'id': 'calendar', 'feed': {'title': 'Calendar', 'status': '3 today', 'items': [
    item('Standup', 'Today 18:00–18:15 · Meet', 'now', 'green'),
    item('Design review', 'Today 18:30–19:30', 'in 16m', 'blue'),
    item('Dinner with Sam', 'Today 20:00–21:30 · Toit', 'in 1h', 'blue'),
    item('Christmas', 'Fri 25 · all day', '', 'purple'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'github', 'feed': {'title': 'GitHub', 'status': '1 to review', 'items': [
    item('Fix flaky login test', 'Review requested · acme/webapp#412 · sam', 'review', 'orange'),
    item('Multi-PC support', 'monishbl/mira#7 · approved', '✓ checks', 'green'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'twitch:chat', 'feed': {'title': '#chess chat', 'status': 'live chat', 'items': [
    item('what an opening', 'knightrider', '', 'purple'),
    item('gg', 'pawnstar', '', 'purple'),
  ]}}});
  s.applyMessage({'Feed': {'id': 'queue', 'feed': {'title': 'Up next · Spotify', 'status': '12 queued', 'items': [
    item('Midnight City', 'Now playing · M83', '4:03', 'green'),
    item('Outro', 'M83', '4:07', ''),
    item('Wait', 'M83', '5:43', ''),
    item('Reunion', 'M83', '3:59', ''),
  ]}}});
  s.editing = editing;
  s.path = LinkPath.usb;
  s.wifiUp = true;
  return s;
}

