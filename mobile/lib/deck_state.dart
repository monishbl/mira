import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'background.dart';
import 'src/rust/api/client.dart' as link;

// ---- models (mirror mira-proto, decoded from JSON) --------------------------

class TileDef {
  TileDef(this.id, this.x, this.y, this.w, this.h, this.label, this.icon, this.kind, this.metric);
  final String id;
  final int x, y, w, h;
  final String label;
  final String? icon;
  final String kind; // Button, Toggle, Slider, NowPlaying, Mixer, Stat, Clock
  final String? metric; // for Stat

  factory TileDef.fromJson(Map<String, dynamic> j) {
    final k = j['kind'];
    final kind = k is String ? k : (k as Map).keys.first as String;
    final metric = k is Map ? (k.values.first as Map)['metric'] as String? : null;
    return TileDef(j['id'], j['x'], j['y'], j['w'], j['h'], j['label'] ?? '', j['icon'], kind, metric);
  }
}

class PageDef {
  PageDef(this.id, this.name, this.tiles);
  final String id, name;
  final List<TileDef> tiles;
}

class DeckLayout {
  DeckLayout(this.cols, this.rows, this.pages);
  final int cols, rows;
  final List<PageDef> pages;

  factory DeckLayout.fromJson(Map<String, dynamic> j) => DeckLayout(j['cols'], j['rows'], [
    for (final p in j['pages'] as List)
      PageDef(p['id'], p['name'], [for (final t in p['tiles'] as List) TileDef.fromJson(t)]),
  ]);
}

class NowPlaying {
  NowPlaying(this.json) : receivedAt = DateTime.now();
  final Map<String, dynamic> json;
  final DateTime receivedAt;
  String get player => json['player'] ?? '';
  String get title => json['title'] ?? '';
  String get artist => json['artist'] ?? '';
  String get album => json['album'] ?? '';
  bool get playing => json['playing'] == true;
  int? get lengthMs => json['length_ms'];
  String? get artKey => json['art_key'];

  /// Position extrapolated since the last update while playing.
  int? get positionMs {
    final p = json['position_ms'] as int?;
    if (p == null) return null;
    final now = playing ? p + DateTime.now().difference(receivedAt).inMilliseconds : p;
    final len = lengthMs;
    return len != null && now > len ? len : now;
  }
}

class AudioStream {
  AudioStream(this.id, this.label, this.volume, this.mute, this.isDefault);
  final String id, label;
  final double volume;
  final bool mute, isDefault;
  factory AudioStream.fromJson(Map<String, dynamic> j) =>
      AudioStream(j['id'], j['label'], (j['volume'] as num).toDouble(), j['mute'], j['is_default']);
}

class Audio {
  Audio(this.outputs, this.inputs, this.apps);
  final List<AudioStream> outputs, inputs, apps;
  static Audio empty() => Audio([], [], []);
  factory Audio.fromJson(Map<String, dynamic> j) => Audio(
    [for (final s in j['outputs'] as List) AudioStream.fromJson(s)],
    [for (final s in j['inputs'] as List) AudioStream.fromJson(s)],
    [for (final s in j['apps'] as List) AudioStream.fromJson(s)],
  );
}

enum LinkPath { offline, usb, wifi, remote }

// ---- state ------------------------------------------------------------------

class DeckState extends ChangeNotifier {
  DeckLayout? layout;
  final Map<String, Object> tileStates = {}; // bool (On) | double (Value) | String (Text)
  NowPlaying? nowPlaying;
  Audio audio = Audio.empty();
  Map<String, dynamic>? stats;
  final List<double> cpuHistory = [];
  final List<double> netHistory = [];
  final Map<String, Uint8List> art = {};
  LinkPath path = LinkPath.offline;
  bool usbUp = false, wifiUp = false;
  String? host;
  List<String> lanUrls = [];
  String deviceName = 'Phone';

  /// Keep the link alive with the screen off (Android foreground service).
  bool stayConnected = true;
  String _notified = '';

  StreamSubscription<link.LinkEvent>? _sub;
  SharedPreferences? _prefs;

  Future<void> start({required int screenW, required int screenH}) async {
    _prefs ??= await SharedPreferences.getInstance();
    lanUrls = _prefs!.getStringList('lan_urls') ?? [];
    deviceName = _prefs!.getString('device_name') ?? deviceName;
    stayConnected = _prefs!.getBool('stay_connected') ?? true;
    if (stayConnected) unawaited(Background.start(statusText));
    await _sub?.cancel();
    _sub = link
        .start(
          cfg: link.ClientConfig(
            usbUrl: 'ws://127.0.0.1:7701/link',
            lanUrls: lanUrls,
            deviceName: deviceName,
            platform: defaultTargetPlatform.name,
            appVersion: '0.1.0',
            screenW: screenW,
            screenH: screenH,
          ),
        )
        .listen(_onEvent);
  }

  Future<void> addPcAddress(String address) async {
    final url = address.contains('://') ? address : 'ws://$address:7701/link';
    lanUrls = [url, ...lanUrls.where((u) => u != url)];
    await _prefs?.setStringList('lan_urls', lanUrls);
    link.addLanUrl(url: url);
    notifyListeners();
  }

  String get statusText => switch (path) {
    LinkPath.usb => 'Connected to ${host ?? 'your PC'} over USB${wifiUp ? ' · Wi-Fi ready' : ''}',
    LinkPath.wifi => 'Connected to ${host ?? 'your PC'} over Wi-Fi',
    LinkPath.remote => 'Connected to ${host ?? 'your PC'} remotely',
    LinkPath.offline => 'Looking for your PC…',
  };

  Future<void> setStayConnected(bool on) async {
    stayConnected = on;
    await _prefs?.setBool('stay_connected', on);
    on ? await Background.start(statusText) : await Background.stop();
    notifyListeners();
  }

  Future<void> forgetPcAddresses() async {
    lanUrls = [];
    await _prefs?.setStringList('lan_urls', lanUrls);
    notifyListeners();
  }

  void _onEvent(link.LinkEvent ev) {
    switch (ev) {
      case link.LinkEvent_Status(:final active, :final usb, :final lan, host: final h):
        path = switch (active) {
          'usb' => LinkPath.usb,
          'lan' => LinkPath.wifi,
          'remote' => LinkPath.remote,
          _ => LinkPath.offline,
        };
        usbUp = usb;
        wifiUp = lan;
        host = h ?? host;
        if (stayConnected && statusText != _notified) {
          _notified = statusText;
          unawaited(Background.update(statusText));
        }
      case link.LinkEvent_Message(:final json):
        _onMessage(jsonDecode(json) as Map<String, dynamic>);
      case link.LinkEvent_Art(:final key, :final bytes):
        if (art.length > 40) art.clear();
        art[key] = bytes;
      case link.LinkEvent_Reset():
        tileStates.clear();
        nowPlaying = null;
    }
    notifyListeners();
  }

  /// Applies a daemon message (as JSON). Used by tests and previews.
  @visibleForTesting
  void applyMessage(Map<String, dynamic> m) {
    _onMessage(m);
    notifyListeners();
  }

  void _onMessage(Map<String, dynamic> m) {
    final type = m.keys.first;
    final body = m[type];
    switch (type) {
      case 'Welcome':
        host = body['host'];
        final urls = [for (final u in body['lan_urls'] as List) u as String];
        if (urls.isNotEmpty) {
          lanUrls = [...urls, ...lanUrls.where((u) => !urls.contains(u))];
          _prefs?.setStringList('lan_urls', lanUrls);
        }
      case 'Layout':
        layout = DeckLayout.fromJson(body);
      case 'TileState':
        final s = body['state'] as Map<String, dynamic>;
        final v = s.values.first;
        tileStates[body['tile']] = switch (s.keys.first) {
          'On' => v as bool,
          'Value' => (v as num).toDouble(),
          _ => v.toString(),
        };
      case 'NowPlaying':
        nowPlaying = body == null ? null : NowPlaying(body);
      case 'Audio':
        audio = Audio.fromJson(body);
      case 'Stats':
        stats = body;
        _push(cpuHistory, (body['cpu_pct'] as num).toDouble());
        _push(netHistory, ((body['net_rx_bps'] as num) + (body['net_tx_bps'] as num)).toDouble());
      case 'Toast':
        break;
    }
  }

  static void _push(List<double> l, double v) {
    l.add(v);
    if (l.length > 60) l.removeAt(0);
  }

  // ---- input --------------------------------------------------------------

  void press(String tile) => link.press(tile: tile);
  void release(String tile) => link.release(tile: tile);
  void slider(String tile, double v) {
    tileStates[tile] = v; // optimistic
    link.slider(tile: tile, value: v);
    notifyListeners();
  }

  void media(String cmd) => link.media(cmd: cmd);
  void setVolume(String target, double v) => link.setVolume(target: target, volume: v);
  void setMute(String target, bool mute) => link.setMute(target: target, mute: mute);
}
