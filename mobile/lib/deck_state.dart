import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart' show ImageProvider, MemoryImage, ResizeImage, ResizeImagePolicy;
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'background.dart';
import 'media.dart';
import 'pairing.dart';
import 'pc_media.dart';
import 'pc_sleep.dart';
import 'screen_timeout.dart';
import 'debug_borders.dart';
import 'feedback.dart';
import 'files.dart';
import 'find_phone.dart' show PhoneRing;
import 'phone_sync.dart';
import 'voice.dart' show Dictation;
import 'theme.dart';
import 'timers.dart';
import 'src/rust/api/client.dart' as link;

/// The clock the ask cards count with (tests set it).
int Function() askNow = () => DateTime.now().millisecondsSinceEpoch;

// ---- models (mirror mira-proto, decoded from JSON) --------------------------

/// Time source for clocks; tests pin it for stable screenshots.
DateTime Function() clockNow = DateTime.now;

class TileDef {
  TileDef(this.id, this.x, this.y, this.w, this.h, this.label, this.icon, this.kind, this.metric, {this.stack = const []});
  final String id;
  int x, y, w, h; // mutable during edit-mode drags
  final String label;
  final String? icon;
  final String kind; // Button, Toggle, Slider, NowPlaying, Mixer, Stat, Clock
  final String? metric; // for Stat

  /// A Smart Stack's widgets (kind `Stack`), at this tile's size; or a
  /// panel's buttons and toggles (kind `Panel`).
  final List<TileDef> stack;

  /// A tile of kind JSON [k] (`"Clock"` or `{"Stat": {"metric": "cpu"}}`).
  factory TileDef.ofKind(String id, int x, int y, int w, int h, String label, String? icon, Object k) {
    final kind = k is String ? k : (k as Map).keys.first as String;
    // Kind arguments: Stat{metric}, Notes{note} (reuses the same slot).
    final args = k is Map ? k.values.first as Map : const {};
    final metric = (args['metric'] ?? args['note'] ?? args['feed'] ?? args['view']) as String?;
    final items = kind == 'Stack' ? (args['items'] as List? ?? const []) : const [];
    // A panel's parts come whole (their own ids `<panel>/<n>`, labels, icons).
    final parts = kind == 'Panel' ? (args['parts'] as List? ?? const []) : const [];
    return TileDef(id, x, y, w, h, label, icon, kind, metric, stack: [
      for (var i = 0; i < items.length; i++) TileDef.ofKind('$id#$i', x, y, w, h, '', null, items[i] as Object),
      for (final p in parts) TileDef.fromJson((p as Map).cast<String, dynamic>()),
    ]);
  }

  factory TileDef.fromJson(Map<String, dynamic> j) =>
      TileDef.ofKind(j['id'], j['x'], j['y'], j['w'], j['h'], j['label'] ?? '', j['icon'], j['kind'] as Object);

  TileDef copy() => TileDef(id, x, y, w, h, label, icon, kind, metric, stack: stack);

  bool overlaps(int ox, int oy, int ow, int oh) => x < ox + ow && ox < x + w && y < oy + oh && oy < y + h;
}

/// A control the user can add from the gallery.
class CatalogEntry {
  CatalogEntry(this.id, this.name, this.category, this.icon, this.kind, this.w, this.h, [this.kindJson]);
  final String id, name, category, kind;
  final String? icon;
  final int w, h;

  /// The full kind with its arguments (a feed's id, a stack's widgets).
  final Object? kindJson;
  factory CatalogEntry.fromJson(Map<String, dynamic> j) {
    final k = j['kind'];
    return CatalogEntry(j['id'], j['name'], j['category'], j['icon'], k is String ? k : (k as Map).keys.first, j['w'], j['h'], k);
  }
}

class PageDef {
  PageDef(this.id, this.name, this.tiles, [this.apps = const []]);
  final String id, name;
  final List<TileDef> tiles;

  /// Apps on the PC that auto-show this screen.
  final List<String> apps;
}

class DeckLayout {
  DeckLayout(this.form, this.cols, this.rows, this.pages);
  final String form;
  final int cols, rows;
  final List<PageDef> pages;

  factory DeckLayout.fromJson(Map<String, dynamic> j) => DeckLayout(j['form'] ?? 'phone', j['cols'], j['rows'], [
    for (final p in j['pages'] as List)
      PageDef(p['id'], p['name'], [
        for (final t in p['tiles'] as List) TileDef.fromJson(t),
      ], [for (final a in (p['apps'] as List?) ?? const []) a as String]),
  ]);
}

class NowPlaying {
  NowPlaying(this.json) : receivedAt = clockNow();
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
    final now = playing ? p + clockNow().difference(receivedAt).inMilliseconds : p;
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

/// How the phone reaches the PC. Only USB (the accessory bridge or adb),
/// USB tethering and the LAN (Wi-Fi, or Ethernet through an adapter): the
/// phone never goes online, so there's no "remote" path (the Rust link
/// refuses any address that isn't this device or the LAN, and anything
/// only mobile data would carry).
enum LinkPath { offline, usb, tether, wifi, ethernet }

/// Android's USB tethering interfaces (rndis0, ncm0, usb0).
bool isTetherIface(String name) => RegExp(r'^(rndis|ncm|usb)\d+$').hasMatch(name);

/// Mobile data and VPN interfaces: never used for the PC (the link refuses
/// them too; this is for what Settings shows).
bool isCellularOrVpnIface(String name, String transport) =>
    transport == 'cellular' ||
    transport == 'vpn' ||
    RegExp(r'^(rmnet|v4-|ccmni|pdp|seth|sipa|clat|wwan|r_rmnet|tun|ppp|ipsec|wg|tailscale)').hasMatch(name);

/// A PC this phone has paired with (F5: one phone, several PCs).
class PcEntry {
  PcEntry(this.key, this.name, this.urls, [this.macs = const []]);
  final String key; // base64 public key
  String name;
  List<String> urls;

  /// Its network cards, for waking it (Wake-on-LAN); empty if it never said.
  List<String> macs;

  /// The key's fingerprint, as the PC advertises it on the network.
  String get fingerprint => _fps[key] ??= fingerprintOf(base64Decode(key));
  static final _fps = <String, String>{};

  /// The link's fingerprint function (tests swap it: no native library).
  static String Function(Uint8List key) fingerprintOf = (k) => link.keyFingerprint(key: k);
  Map<String, dynamic> toJson() => {'key': key, 'name': name, 'urls': urls, 'macs': macs};
  factory PcEntry.fromJson(Map<String, dynamic> j) =>
      PcEntry(j['key'], j['name'] ?? 'PC', [for (final u in (j['urls'] as List? ?? const [])) u as String], [
        for (final m in (j['macs'] as List? ?? const [])) m as String,
      ]);
}

// ---- state ------------------------------------------------------------------

/// Album art from [bytes], decoded no larger than [max] px a side. Covers
/// were decoded at full size (often far bigger than any place they're
/// shown) and kept that way in the image cache. One size for every big
/// place, so the same cover is one cache entry (and no swap flash) as it
/// moves between Home, the player and the queue; smaller places (40 px
/// thumbnails) pass their own.
/// A Claude Code profile as people name it: the config dir `claude`
/// (~/.claude) is "default", `claude-sol` (~/.claude-sol) is "sol".
String profileLabel(String p) {
  final d = p.startsWith('.') ? p.substring(1) : p;
  if (d.isEmpty) return '';
  if (d == 'claude') return 'default';
  return d.startsWith('claude-') && d.length > 7 ? d.substring(7) : d;
}

ImageProvider artImage(Uint8List bytes, {int max = 768}) => _bounded(MemoryImage(bytes), max);

ImageProvider _bounded(ImageProvider p, [int max = 768]) =>
    ResizeImage(p, width: max, height: max, policy: ResizeImagePolicy.fit);

/// Cover art bytes by key, least recently used out first, bounded by total
/// bytes as well as count: a queue of large covers (some PCs send 600 px+
/// JPEGs) held 120 arrays forever, tens of MB of native heap.
class ArtCache {
  ArtCache({this.maxBytes = 8 << 20, this.maxCount = 120});
  final int maxBytes, maxCount;
  final _m = <String, Uint8List>{}; // insertion order = use order
  int _bytes = 0;

  int get bytes => _bytes;
  int get length => _m.length;
  bool containsKey(String key) => _m.containsKey(key);

  /// A hit becomes the most recently used (what's on screen stays).
  Uint8List? operator [](String? key) {
    if (key == null) return null;
    final b = _m.remove(key);
    if (b != null) _m[key] = b;
    return b;
  }

  void operator []=(String key, Uint8List bytes) => put(key, bytes);

  void put(String key, Uint8List bytes) {
    final old = _m.remove(key);
    if (old != null) _bytes -= old.length;
    _m[key] = bytes;
    _bytes += bytes.length;
    // Keep at least the newest (a single huge cover still shows).
    while (_m.length > 1 && (_bytes > maxBytes || _m.length > maxCount)) {
      final k = _m.keys.first;
      _bytes -= _m.remove(k)!.length;
    }
  }

  void clear() {
    _m.clear();
    _bytes = 0;
  }
}

class DeckState extends ChangeNotifier {
  DeckState() {
    // Here, not in [start]: that runs again on every PC switch.
    phoneMedia
      ..onError = _toastNow
      ..onDenied = _denied
      ..addListener(notifyListeners);
  }

  void _toastNow(String m) {
    lastToast = m;
    toastSeq++;
    notifyListeners();
  }

  /// The user (or Android) said no to the microphone or the camera.
  void _denied(String what) {
    toastAction = ('Open settings', openAppDetails);
    _toast('Mira isn’t allowed to use the $what. You can allow it in Android’s settings.', seconds: 8);
  }

  DeckLayout? layout;
  final Map<String, Object> tileStates = {}; // bool (On) | double (Value) | String (Text) | Map (Card)
  NowPlaying? nowPlaying;

  /// Tracks played before the current one (newest last), for the Glance carousel.
  final List<NowPlaying> history = [];
  Map<String, dynamic>? weather;

  /// Settings → Widgets → Music services: {id, name, state, detail,
  /// can_connect, guide} each; empty from a PC older than 1.11.
  List<Map<String, dynamic>> musicServices = [];

  /// Session details by id (AI screen; requested while a detail page is open).
  Map<String, Map<String, dynamic>> aiDetails = {};

  /// List feeds by id (calendar, github, queue, twitch…).
  Map<String, Map<String, dynamic>> feeds = {};

  /// Log lines by source (`task:…`, `docker:…`, `service:…`), filled
  /// while a log sheet asks for them. Log sheets listen to [logsTick].
  Map<String, ({String title, List<String> lines})> logs = {};
  final logsTick = ChangeNotifier();

  /// AI coding sessions + usage.
  Map<String, dynamic>? ai;

  /// AI agents waiting for an answer (permission, question, plan), oldest
  /// first; [askSeq] counts new ones. [askGot]: when each arrived here (ms),
  /// for the countdown to the terminal taking over.
  List<Map<String, dynamic>> agentAsks = [];
  final Map<String, int> askGot = {};
  int askSeq = 0;

  /// Asks put away on the pop-up (still answerable from the AI widget).
  final Set<String> asksHidden = {};

  /// Settings → Widgets → AI agent questions: 'popup' (a card over
  /// everything, screensaver too) or 'widget' (only in the AI widget, which
  /// shows it needs attention). [askSound]: a soft chime with the pop-up.
  String askMode = 'popup';
  bool askSound = true;

  /// Some screen has the AI sessions widget (else asks always pop up).
  bool get hasAiWidget => layout?.pages.any((p) => p.tiles.any((t) => t.kind == 'AiSessions')) ?? false;
  bool get asksPopUp => askMode == 'popup' || !hasAiWidget;

  /// Answers ask [id]: 'Allow', 'Deny', 'AlwaysAllow', 'Approve',
  /// 'ApproveAcceptEdits', 'KeepPlanning', 'OpenOnPc', {'DenyWith': text},
  /// {'AlwaysAllowAt': index}, {'KeepPlanningWith': text} or
  /// {'Answers': [[question, answer], …]}.
  void answerAsk(String id, Object answer) {
    _toAsker(id, 'AgentAnswer', {'answer': answer});
    answeredHere.add(id);
    // Gone here at once; the PC's next list agrees.
    agentAsks = [for (final a in agentAsks) if (a['id'] != id) a];
    notifyListeners();
  }

  /// "Open on PC": the PC brings that terminal to the front; the ask keeps
  /// waiting until [answerAsk] 'OpenOnPc' hands it over.
  void focusAsk(String id) => _toAsker(id, 'AgentFocus', const {});

  // ---- the other paired PCs ----
  // While one PC's deck is on screen, the others are followed on a narrow
  // link of their own (client.rs, watch_start): their AI agents' questions
  // join [agentAsks] and their notifications drop in, both with the PC's
  // name. Nothing else of theirs is taken. An ask of theirs is known here
  // as "<PC's key>/<its id>".

  /// Settings → Connection: follow the other paired PCs too.
  bool watchOthers = true;
  final Map<String, StreamSubscription<link.LinkEvent>> _watchSubs = {};

  /// Which of them answer now.
  final Set<String> othersUp = {};

  /// Tests: what would go to another PC.
  @visibleForTesting
  void Function(String pc, String json)? otherSink;

  static String _askKey(String pc, Object? id) => pc.isEmpty ? '$id' : '$pc/$id';

  /// The other PC an ask is from ('' = the one on screen).
  String askPc(String id) => pcs.map((p) => p.key).where((k) => k != activePc && id.startsWith('$k/')).firstOrNull ?? '';

  /// Questions waiting on [pc].
  int asksOn(String pc) => agentAsks.where((a) => askPc('${a['id']}') == pc).length;

  void _toAsker(String id, String type, Map<String, Object?> body) {
    final pc = askPc(id);
    if (pc.isEmpty) return _sendMsg({type: {'id': id, ...body}});
    final json = jsonEncode({type: {'id': id.substring(pc.length + 1), ...body}});
    if (otherSink != null) return otherSink!(pc, json);
    link.watchSend(pcKey: base64Decode(pc), json: json);
  }

  Future<void> setWatchOthers(bool on) async {
    watchOthers = on;
    _watchTheOthers();
    notifyListeners();
    await _prefs?.setBool('watch_others', on);
  }

  void _stopWatching() {
    for (final s in _watchSubs.values) {
      unawaited(s.cancel());
    }
    if (_watchSubs.isNotEmpty) link.watchStop();
    _watchSubs.clear();
    for (final pc in othersUp.toList()) {
      _otherGone(pc);
    }
  }

  void _watchTheOthers() {
    _stopWatching();
    if (!watchOthers || pressSink != null || activePc == null || _pairUrl != null || _devPriv == null) return;
    for (final p in pcs) {
      if (p.key == activePc || p.urls.isEmpty) continue;
      _watchSubs[p.key] = link
          .watchStart(pcKey: base64Decode(p.key), lanUrls: p.urls, devicePrivate: _devPriv!, devicePublic: _devPub!)
          .listen((ev) {
            switch (ev) {
              case link.LinkEvent_Status(:final lan):
                lan ? othersUp.add(p.key) : _otherGone(p.key);
              case link.LinkEvent_Message(:final json):
                onOtherPc(p.key, jsonDecode(json) as Map<String, dynamic>);
              default:
                return;
            }
            notifyListeners();
          });
    }
  }

  void _otherGone(String pc) {
    othersUp.remove(pc);
    _richOthers.remove(pc);
    _stepPcs.remove(pc);
    _takeAsks(const [], pc);
    _takeSteps(const [], pc, false);
    askInTerminal.removeWhere((id) => askPc(id) == pc);
  }

  final Set<String> _richOthers = {};

  /// A message of a PC that isn't on screen.
  @visibleForTesting
  void onOtherPc(String pc, Map<String, dynamic> m) {
    final e = pcs.where((p) => p.key == pc).firstOrNull;
    if (e == null || pc == activePc) return;
    othersUp.add(pc);
    final body = m.values.first;
    Map<String, dynamic> own(Map a) => {...Map<String, dynamic>.from(a), 'id': _askKey(pc, a['id']), 'pc': e.name};
    switch (m.keys.first) {
      case 'AgentAsks' when !_richOthers.contains(pc):
        _takeAsks([for (final a in body as List) own(a as Map)], pc);
      case 'AgentQueue':
        _richOthers.add(pc);
        for (final x in body['ended'] as List? ?? const []) {
          askEnds[_askKey(pc, x['id'])] = Map<String, dynamic>.from(x);
        }
        _takeAsks([for (final x in body['asks'] as List) own({...x['ask'] as Map, ...Map.of(x as Map)..remove('ask')})], pc);
      case 'AgentProfiles':
        // By session, which are unique wherever they run.
        agentProfiles = {...agentProfiles, for (final x in (body['sessions'] as Map).entries) x.key as String: '${x.value}'};
      case 'AgentSteps':
        _takeSteps([for (final x in body as List) {...x as Map, 'id': _askKey(pc, x['id'])}], pc);
      case 'AgentInTerminal':
        askInTerminal = {...askInTerminal.where((id) => askPc(id) != pc), for (final id in body as List) _askKey(pc, id)};
      case 'Notification':
        if (!_wantsPcNotif(body as Map)) break;
        if (pcNotifs != 'popup') break; // (the widget is the PC on screen's)
        banner = {...Map<String, dynamic>.from(body), 'app': '${body['app']} · ${e.name}'};
        bannerSeq++;
    }
  }

  // ---- what the phone does for the PC, and the PC for the phone ----

  /// The PC can write down what the phone hears.
  bool pcHears = false;

  void sendDictation(int id, String op, int rate) => _sendMsg({'Dictate': {'id': id, 'op': op, 'rate': rate}});
  void sendMedia(int stream, Uint8List data) {
    if (pressSink == null) link.sendMedia(stream: stream, data: data);
  }

  /// A line at the bottom.
  void say(String text) => _toast(text);

  /// What can be done with the PC's notifications (NotifControls).
  List<Map<String, dynamic>> notifControls = [];

  /// [n]'s, while it's still showing on the PC.
  Map<String, dynamic>? controlOf(Map n) =>
      notifControls.where((c) => c['app'] == n['app'] && c['title'] == n['title'] && c['time'] == n['time']).firstOrNull;

  void actOnNotification(Map control, String act, [String text = '']) =>
      _sendMsg({'NotifAct': {'id': control['id'], 'act': act, 'text': text}});


  /// Asks this phone answered (their end needs no telling), and how others
  /// ended, by id: {how: answered|terminal|timeout|handoff|gone, result}.
  final Set<String> answeredHere = {};
  final Map<String, Map<String, dynamic>> askEnds = {};
  bool _richAsks = false;

  /// Question asks' progress, from PCs since 1.13.1 (else empty): by id,
  /// {step, answers: [[question, answer]…], since, until}. Each question
  /// (and the review) has its own countdown of `until - since`, counted
  /// from [stepGot] (when that step began here, ms: the clocks needn't
  /// agree). [askMoved] counts moves made on another phone, which the card
  /// here follows.
  final Map<String, Map<String, dynamic>> askSteps = {};
  final Map<String, int> stepGot = {};
  final Map<String, int> askMoved = {};
  /// PCs that send steps ('' = the one on screen).
  final Set<String> _stepPcs = {};
  // This phone's recent moves per ask: the PC echoes each one to every
  // phone, and an echo can land after the next move here, so it mustn't
  // read as a move from elsewhere (the card would jump back).
  final Map<String, List<String>> _sentSteps = {};

  static String _stepKey(Object? step, Object? answers) => jsonEncode([step, answers]);

  /// The user moved through question ask [id] here: on [step] (== the
  /// number of questions: the review) with [answers] so far. The PC starts
  /// that step's own two minutes and tells the other phones.
  void askProgress(String id, int step, List<List<String>> answers) {
    final cur = askSteps[id];
    // An older PC neither counts per question nor knows the message.
    if (!_stepPcs.contains(askPc(id)) || cur == null) return;
    final key = _stepKey(step, answers);
    if (_stepKey(cur['step'], cur['answers']) == key) return;
    if (cur['step'] != step) stepGot[id] = askNow();
    askSteps[id] = {...cur, 'step': step, 'answers': answers};
    final sent = _sentSteps.putIfAbsent(id, () => []);
    sent.add(key);
    if (sent.length > 8) sent.removeAt(0);
    _toAsker(id, 'AgentProgress', {'step': step, 'answers': answers});
  }

  void _takeSteps(List list, [String pc = '', bool knows = true]) {
    if (knows) _stepPcs.add(pc);
    final now = askNow();
    final ids = <String>{};
    for (final raw in list) {
      final e = Map<String, dynamic>.from(raw as Map);
      final id = e['id'] as String;
      ids.add(id);
      final prev = askSteps[id];
      final key = _stepKey(e['step'], e['answers']);
      final sent = _sentSteps[id] ?? const <String>[];
      // The PC restarted the step's clock: a touch on the card (here or on
      // another phone) turned its 10 s glance into two minutes. A new
      // length tells that apart from our own move coming back (whose clock
      // started here when we moved).
      int len(Map m) => ((m['until'] as num? ?? 0) - (m['since'] as num? ?? 0)).toInt();
      final reclocked = prev != null && (prev['since'] != e['since'] || prev['until'] != e['until']);
      if (prev != null && sent.contains(key)) {
        // Our own move back from the PC: its clock, our step. An older
        // one is stale (we've moved since).
        if (key == sent.last) {
          if (len(prev) != len(e)) stepGot[id] = now;
          askSteps[id] = {...prev, 'since': e['since'], 'until': e['until']};
        }
        continue;
      }
      if (prev == null) {
        stepGot[id] = e['step'] == 0 ? (askGot[id] ?? now) : now;
      } else {
        if (prev['step'] != e['step'] || reclocked) stepGot[id] = now;
        // Only the clock changed: nothing for the card to follow.
        if (_stepKey(prev['step'], prev['answers']) != key) askMoved[id] = (askMoved[id] ?? 0) + 1;
      }
      askSteps[id] = e;
    }
    bool over(String id) => !ids.contains(id) && askPc(id) == pc;
    askSteps.removeWhere((id, _) => over(id));
    stepGot.removeWhere((id, _) => over(id));
    askMoved.removeWhere((id, _) => over(id));
    _sentSteps.removeWhere((id, _) => over(id));
  }

  /// Session id → Claude Code profile ("default", "sol"…) of waiting asks.
  Map<String, String> agentProfiles = {};

  /// The profile an ask came from: the PC's word for it (from the hook's
  /// transcript path), else the AI overview's for the session.
  String _profileOf(Map a) {
    final p = agentProfiles['${a['session']}'];
    if (p != null && p.isNotEmpty) return p;
    final s = ((ai?['sessions'] as List?) ?? const []).cast<Map>().where((s) => s['id'] == a['session']).firstOrNull;
    return profileLabel('${s?['profile'] ?? ''}');
  }

  /// All the asks of [pc] now ('' = the PC on screen).
  void _takeAsks(List<Map<String, dynamic>> list, [String pc = '']) {
    for (final a in list) {
      final p = _profileOf(a);
      if (p.isNotEmpty) a['profile'] = p;
    }
    final now = DateTime.now().millisecondsSinceEpoch;
    final fresh = list.where((a) => !askGot.containsKey(a['id'])).toList();
    for (final a in fresh) {
      askGot[a['id'] as String] = now;
    }
    agentAsks = [for (final a in agentAsks) if (askPc('${a['id']}') != pc) a, ...list];
    final ids = {for (final a in agentAsks) a['id']};
    askGot.removeWhere((id, _) => !ids.contains(id));
    asksHidden.removeWhere((id) => !ids.contains(id));
    _asksSeen.removeWhere((id) => !ids.contains(id));
    // Kept a little: a card that was showing says how its ask ended.
    if (askEnds.length > 32) askEnds.remove(askEnds.keys.first);
    if (answeredHere.length > 32) answeredHere.remove(answeredHere.first);
    if (fresh.isNotEmpty) askSeq++;
  }

  /// Asks the PC was told someone touched the card of. A PC since 1.14
  /// shows a new ask here only for a 10 s glance ("phone first"), since
  /// its hook blocks the terminal's own dialog meanwhile: a touch on the
  /// card keeps it, with two minutes per question from then on. Only the
  /// card counts, not the phone being in use: the user may be at the PC.
  final Set<String> _asksSeen = {};

  /// A finger on ask [id]'s card (a tap, a scroll, typing): once per ask.
  void touchAsk(String id) {
    if (agentAsks.any((a) => a['id'] == id) && _asksSeen.add(id)) _toAsker(id, 'AgentSeen', const {});
  }

  /// Settings → Widgets → AI questions, from PCs since 1.14 (else null):
  /// where Claude Code's questions go ('both' | 'phone_first' | 'terminal'
  /// | 'phone'), and each Claude Code profile's own ('' = that default),
  /// in the PC's order.
  String? askRoute;
  List<(String, String)> askRouteProfiles = [];

  /// Sets the default ([profile] null) or one profile's route ('' drops
  /// it). Shown at once; the PC's AskRoutes confirms.
  void setAskRoute(String route, {String? profile}) {
    if (profile == null) {
      askRoute = route;
    } else {
      askRouteProfiles = [for (final (p, r) in askRouteProfiles) (p, p == profile ? route : r)];
    }
    _sendMsg({'SetAskRoute': {'profile': profile ?? '', 'route': route}});
    notifyListeners();
  }

  /// Asks Claude Code's own box has now ("Both" when the phone's glance ran
  /// out untouched): their cards only say it's answered in the terminal,
  /// and fold once it is. From PCs that know it (else empty).
  Set<String> askInTerminal = {};

  /// Notices already shown (each once).
  final Set<String> _noticesSeen = {};

  /// Asks that went to the terminal, as a short toast: "Claude is asking
  /// in the terminal · sol · Run the tests".
  void _takeNotices(List list) {
    for (final raw in list) {
      final n = Map<String, dynamic>.from(raw as Map);
      if (!_noticesSeen.add('${n['id']}')) continue;
      lastToast = [n['text'], n['profile'], n['title']].map((x) => '${x ?? ''}').where((x) => x.isNotEmpty).join(' · ');
      toastSeconds = 6;
      toastSeq++;
    }
    if (_noticesSeen.length > 64) _noticesSeen.remove(_noticesSeen.first);
  }

  /// Puts the pop-up away (the AI widget still has it).
  void hideAsk(String id) {
    asksHidden.add(id);
    notifyListeners();
  }

  Future<void> setAskMode(String mode) async {
    askMode = mode;
    notifyListeners();
    await _prefs?.setString('ask_mode', mode);
  }

  Future<void> setAskSound(bool on) async {
    askSound = on;
    notifyListeners();
    await _prefs?.setBool('ask_sound', on);
  }

  // ---- which of the PC's notifications show here (Settings → PC notifications) ----

  /// 'popup', 'list' (only in the Notifications widget) or 'off'.
  String pcNotifs = 'popup';

  /// Music players' "now playing" notes: the music widget says it already.
  bool pcNotifSongs = false;

  /// Apps seen (newest first), and those switched off.
  List<String> pcNotifApps = [];
  Set<String> pcNotifMuted = {};

  void setPcNotifs({String? show, bool? songs}) {
    if (show != null) pcNotifs = show;
    if (songs != null) pcNotifSongs = songs;
    if (pcNotifs == 'off') notifications = [];
    notifyListeners();
    _prefs?.setString('pc_notifs', pcNotifs);
    _prefs?.setBool('pc_notif_songs', pcNotifSongs);
  }

  void setPcNotifApp(String app, bool on) {
    pcNotifMuted = {...pcNotifMuted}..remove(app);
    if (!on) {
      pcNotifMuted.add(app);
      notifications = [for (final n in notifications) if (n['app'] != app) n];
    }
    notifyListeners();
    _prefs?.setStringList('pc_notif_muted', [...pcNotifMuted]);
  }

  static const _players = [
    'spotify', 'cider', 'applemusic', 'itunes', 'youtubemusic', 'ytmusic', 'tidal', 'deezer', 'amazonmusic', 'rhythmbox', 'strawberry', //
    'clementine', 'elisa', 'amberol', 'feishin', 'lollypop', 'foobar2000', 'musicbee', 'winamp', 'vlc', 'plexamp', 'audacious',
  ];

  /// A player saying what plays now: by its name, by being the player that's
  /// on now, or by naming the song and its artist.
  bool _isSong(Map n) {
    String plain(Object? s) => '${s ?? ''}'.toLowerCase().replaceAll(RegExp(r'[^a-z0-9]'), '');
    final app = plain(n['app']), np = nowPlaying;
    // (Windows names it whole, Linux players add a word: "Spotify (snap)".)
    if (_players.any((p) => app == p || (p.length > 6 && app.startsWith(p)))) return true;
    if (np == null || np.title.isEmpty) return false;
    final text = '${n['title']} ${n['body']}'.toLowerCase();
    return np.artist.isNotEmpty && text.contains(np.title.toLowerCase()) && text.contains(np.artist.toLowerCase());
  }

  bool _wantsPcNotif(Map n) {
    final app = '${n['app']}';
    if (app.isNotEmpty && !pcNotifApps.contains(app)) {
      pcNotifApps = [app, ...pcNotifApps.take(39)];
      _prefs?.setStringList('pc_notif_apps', pcNotifApps);
    }
    return pcNotifs != 'off' && !pcNotifMuted.contains(app) && (pcNotifSongs || !_isSong(n));
  }

  /// Recent PC notifications (newest first) and the latest one as a banner.
  List<Map<String, dynamic>> notifications = [];
  Map<String, dynamic>? banner;
  int bannerSeq = 0;

  /// Checklists by id: {title, items: [{text, done}]}.
  Map<String, Map<String, dynamic>> notes = {};
  Audio audio = Audio.empty();
  Map<String, dynamic>? stats;
  final List<double> cpuHistory = [];
  final List<double> netHistory = [];
  final List<double> memHistory = [];
  final List<double> cpuTempHistory = [];
  final List<double> gpuHistory = [];

  /// Player shuffle / repeat (0 off, 1 track, 2 all) / liked; null = the
  /// player can't say (the button hides).
  bool? shuffle, liked;
  int? repeat;

  /// Lyrics of the playing song: key "title\x1fartist", synced, lines [{ms, text}].
  String? lyricsKey;
  bool lyricsSynced = false;
  List<Map<String, dynamic>> lyrics = const [];

  /// Lyrics that belong to the song playing now (empty if none).
  List<Map<String, dynamic>> get currentLyrics {
    final np = nowPlaying;
    if (np == null || lyricsKey != '${np.title}\x1f${np.artist}') return const [];
    return lyrics.where((l) => (l['text'] as String).isNotEmpty || lyricsSynced).toList();
  }

  /// Audio levels (16 bands 0..1) while a visualizer watches.
  final levels = ValueNotifier<List<double>>(const []);
  int _levelWatchers = 0;

  /// A visualizer appeared / went away: the PC streams levels while any is up.
  void watchLevels(bool on) {
    final before = _levelWatchers > 0;
    _levelWatchers = math.max(0, _levelWatchers + (on ? 1 : -1));
    final now = _levelWatchers > 0;
    if (now != before) _sendMsg({'WatchLevels': {'on': now}});
  }

  /// Claude usage limits on screen somewhere: the PC fetches them only then
  /// (Anthropic rate-limits that endpoint).
  int _quotaWatchers = 0;
  void watchQuota(bool on) {
    final before = _quotaWatchers > 0;
    _quotaWatchers = math.max(0, _quotaWatchers + (on ? 1 : -1));
    final now = _quotaWatchers > 0;
    // Only with a link (tests and previews before connecting have none).
    if (now != before && (pressSink != null || _vitals != null)) _sendMsg({'WatchQuota': {'on': now}});
  }

  /// Next 24 hours and 7 days: {hourly: [...], daily: [...]}.
  Map<String, dynamic>? forecast;

  /// Hardware sensors from the PC: temps, fans, gpu, battery (null = none yet).
  Map<String, dynamic>? sensors;

  /// Every GPU and battery / UPS of the PC, and its lite mode:
  /// {gpus: [...], power: [...], lite: bool} (null: an older PC).
  Map<String, dynamic>? hardware;

  /// The PC runs in lite mode (a small PC): draw at 60 Hz at most.
  bool get pcLite => hardware?['lite'] == true;

  /// The rate to ask of the display: [frameRate], capped in lite mode.
  int get wantedRate => pcLite ? math.min(frameRate, 60) : frameRate;

  /// Gallery entries (catalog ids) this PC can't show.
  Set<String> unsupported = {};

  /// Per tile: 'gauge', 'graph' or 'number' (stats), or a face name.
  Map<String, String> tileStyles = {};

  String tileStyle(String tileId, String fallback) => tileStyles[tileId] ?? fallback;

  Future<void> setTileStyle(String tileId, String style) async {
    tileStyles = {...tileStyles, tileId: style};
    await _prefs?.setString('tile_styles', jsonEncode(tileStyles));
    notifyListeners();
  }
  /// Cover art the PC sent, by key; bounded by bytes (see [ArtCache]).
  final art = ArtCache();

  /// A cover by its URL (or other art key): the copy the PC sent, or null
  /// until it comes (callers show a placeholder). The phone never fetches
  /// it itself, since it never goes online: a missing one is asked of the
  /// PC (WantArt), once per key per session.
  ImageProvider? cover(String url) {
    final b = art[url];
    if (b != null) return artImage(b);
    if (_artAsked.add(url)) _sendMsg({'WantArt': {'key': url}});
    return null;
  }

  final Set<String> _artAsked = {};
  LinkPath path = LinkPath.offline;

  /// The deck is showing but its PC can't be reached: offline for over
  /// [lostAfter] (a USB/Wi-Fi hop is shorter), or a remembered deck shown
  /// before the PC answered. PC tiles are dimmed and nothing is sent.
  /// (Not the same as [path] being offline: that's also true before
  /// anything ever connected.)
  bool linkLost = false;
  static const lostAfter = Duration(seconds: 1);
  Timer? _lostTimer;

  void _setLost(bool lost) {
    _lostTimer?.cancel();
    _lostTimer = null;
    if (lost == linkLost) return;
    linkLost = lost;
    if (lost) editing = false; // the PC keeps the layout: nothing to edit now
    notifyListeners();
  }

  void _syncLost() {
    if (path != LinkPath.offline) return _setLost(false);
    if (layout == null || linkLost) return;
    _lostTimer ??= Timer(lostAfter, () {
      if (path == LinkPath.offline && layout != null) _setLost(true);
    });
  }

  /// Why the PC can't be reached, as the link found: 'no_network',
  /// 'not_found', 'refused' (it doesn't know this phone any more), or ''.
  String trouble = '';

  /// Connected, but the PC sent something this version can't read.
  bool updateNeeded = false;

  /// The phone has a local network (Wi-Fi or Ethernet) of its own.
  bool _onLan = false;

  /// "Wake PC" makes sense: it's away, and on a network a packet can reach
  /// it by.
  bool get canWakePc => path == LinkPath.offline && _onLan && _activeMacs.isNotEmpty;
  List<String> get _activeMacs => pcs.where((p) => p.key == activePc).firstOrNull?.macs ?? const [];

  /// Sends the wake-up packets (tests swap it: no native library).
  FutureOr<int> Function(List<String> macs) wakeSender = (m) => link.wakePc(macs: m);

  /// Asks the PC to wake up: false if no packet could be sent.
  Future<bool> wakePc() async {
    try {
      return await wakeSender(_activeMacs) > 0;
    } catch (_) {
      return false;
    }
  }

  /// The PC doesn't know this phone any more: a new code, from where it was
  /// last seen (over the cable if it's plugged in).
  Future<void> pairAgain() async {
    trouble = '';
    if (pressSink == null && (await _native.invokeMethod<bool>('usb').catchError((_) => false) ?? false)) return pairOverUsb();
    final here = found.values.where((f) => statusOf(f).$2?.key == activePc).firstOrNull?.url;
    final url = here ?? lanUrls.where((u) => !isTailnetUrl(u)).firstOrNull;
    url == null ? await pairOverUsb() : await pairWith(url);
  }

  DateTime _refusedAt = DateTime(0);

  /// True (with the refusal haptic) while the PC can't be reached: the
  /// caller neither sends nor shows a change that didn't happen. (Sent, it
  /// would only act at some later moment, when the link is back.)
  bool refused() {
    if (!linkLost) return false;
    final now = DateTime.now();
    // A dragged slider asks many times a second.
    if (now.difference(_refusedAt) > const Duration(milliseconds: 400)) {
      _refusedAt = now;
      Fb.bump();
    }
    return true;
  }

  /// Which paths are up: USB (accessory / adb), USB tethering, and the
  /// LAN ([wifiUp]: Wi-Fi or Ethernet, see [lanVia]).
  bool usbUp = false, wifiUp = false, tetherUp = false;

  /// What the LAN path runs over: "wifi", "ethernet" or "" (unknown).
  String lanVia = '';

  /// USB tethering is on (the phone shares its network to the PC over the
  /// cable): the link looks for the PC there.
  bool tetherOn = false;
  String? host;
  List<String> lanUrls = [];

  /// Known PCs and the one we connect to.
  List<PcEntry> pcs = [];
  String? activePc;

  // ---- pairing (code shown here, typed on the PC) ----

  /// A pairing waiting for the PC's user, or one that just failed
  /// ([pairFailed]): the pairing panel shows it.
  PairingInfo? pairing;
  String? pairFailed;

  /// "Paired with …", shown briefly after success.
  String? pairedWith;

  /// No pairing starts by itself: over USB only once the user asks
  /// ([pairOverUsb], [retryPairing]), over Wi‑Fi only with a PC they picked.
  bool pairBlocked = true;
  bool _usbPairAsked = false;

  /// Pairing over Wi-Fi with this PC (picked from the network list or typed).
  String? _pairUrl;
  bool _pairDismissed = false;

  /// PCs running Mira on this network, by service name (mDNS).
  final Map<String, FoundPc> found = {};
  static const _discovery = MethodChannel('mira/discovery');
  int _discovering = 0; // screens listing PCs right now
  String deviceName = 'Phone';

  List<CatalogEntry> catalog = [];

  /// Phone-local timers / pomodoro / stopwatch.
  final time = TimeTools();

  /// The PC's music on the lock screen and its mic in Quick Settings.
  PcMedia? _pcMedia;

  /// Phone mic/camera → PC, PC audio → phone.
  final phoneMedia = MediaController();
  LinkPath _lastPath = LinkPath.offline;

  /// iOS-style edit mode (jiggle, drag, resize, add/remove).
  bool editing = false;

  /// Message from the PC (e.g. a plugin result), shown as a snackbar.
  String? lastToast;
  int toastSeq = 0;

  /// Files and texts to and from the PC (see files.dart).
  late final files = FileShare()
    ..toast = _toastNow
    ..wantSheet = () {
      filesSheetSeq++;
      notifyListeners();
    };

  /// Phone notifications on the PC, the PC's clipboard here (see
  /// phone_sync.dart).
  late final phoneSync = PhoneSync(send: _sendMsg);

  /// Bumped when the Files sheet should open (an offer to answer, a share).
  int filesSheetSeq = 0;

  /// How long the next toast shows (the shell sets it back to 3 after).
  int toastSeconds = 3;

  /// The next toast offers "Update" (the shell clears it after showing).
  bool toastUpdate = false;

  /// Another button for the next toast (cleared after showing).
  (String, VoidCallback)? toastAction;

  void _toast(String text, {int seconds = 4}) {
    lastToast = text;
    toastSeconds = seconds;
    toastSeq++;
    notifyListeners();
  }

  /// Last refused edit, shown as a snackbar; [errorSeq] bumps on each one.
  String? lastError;
  int errorSeq = 0;

  /// App focused on the PC (class/exe), if known.
  String? focusedApp;

  /// Screen the PC asked us to show (its apps matched); [showSeq] bumps.
  String? showPageId;
  int showSeq = 0;

  /// "phone" or "tablet" (shortest side >= 600 dp).
  String form = 'phone';

  /// Allow portrait (the deck is designed landscape-first, like StandBy).
  bool allowPortrait = false;

  /// Home dims (with burn-in protection) after this many idle seconds (0 = never).
  int dimAfter = 30;

  Future<void> setDimAfter(int seconds) async {
    dimAfter = seconds;
    await _prefs?.setInt('dim_after', seconds);
    notifyListeners();
  }

  // ---- screensaver (Settings → Screensaver) ----

  /// The backlight while the screensaver shows (the window's brightness, 0..1).
  double saverBrightness = 0.12;

  /// Burn-in care (OLED): the screensaver's content moves a few pixels each minute.
  bool saverShift = true;

  /// Night mode: 'off', 'hours' (between [nightFrom] and [nightTo]) or
  /// 'dark' (when the room is dark; by the hours if there's no light sensor).
  /// At night the screensaver is dimmer, red, and only the clock.
  String saverNight = 'hours';
  int nightFrom = 22, nightTo = 7;

  /// The phone has a light sensor (asked once; null = not known yet).
  bool? hasLightSensor;

  /// The room's light at the last reading (lux), null = none yet.
  double? roomLux;

  /// The room counts as dark below this (a lamp across the room reads ~10).
  static const darkLux = 4.0;

  Future<void> setSaver({double? brightness, bool? shift, String? night, int? from, int? to}) async {
    if (brightness != null) saverBrightness = brightness;
    if (shift != null) saverShift = shift;
    if (night != null) saverNight = night;
    if (from != null) nightFrom = from;
    if (to != null) nightTo = to;
    notifyListeners();
    await _prefs?.setDouble('saver_brightness', saverBrightness);
    await _prefs?.setBool('saver_shift', saverShift);
    await _prefs?.setString('saver_night', saverNight);
    await _prefs?.setInt('night_from', nightFrom);
    await _prefs?.setInt('night_to', nightTo);
  }

  /// Night mode applies now (at [now], with the room at [lux]).
  bool nightAt(DateTime now, {double? lux}) {
    bool hours() {
      final h = now.hour;
      return nightFrom == nightTo || (nightFrom < nightTo ? h >= nightFrom && h < nightTo : h >= nightFrom || h < nightTo);
    }

    return switch (saverNight) {
      'off' => false,
      // No sensor (or no reading yet): by the hours.
      'dark' => hasLightSensor == true && lux != null ? lux < darkLux : hours(),
      _ => hours(),
    };
  }

  bool get nightNow => nightAt(clockNow(), lux: roomLux);

  /// Asks the phone whether it has a light sensor (once).
  Future<void> checkLightSensor() async {
    if (hasLightSensor != null) return;
    hasLightSensor = await _native.invokeMethod<bool>('lightSensor').catchError((_) => false) ?? false;
    notifyListeners();
  }

  /// One reading of the room's light (only in "when the room is dark" mode).
  Future<double?> readRoomLight() async {
    if (saverNight != 'dark' || hasLightSensor != true) return null;
    final v = await _native.invokeMethod<double>('lux').catchError((_) => null);
    if (v != null) roomLux = v;
    return v;
  }

  /// Ambient motion at rest: 'static' (only when touched) or 'living'.
  String motion = 'static';

  /// Behind the widgets: 'black' or 'wallpaper' (dark, follows the art/sky).
  String canvas = 'black';

  /// Real background blur: 'never', 'imagery' (over art/gradients) or 'all'.
  String glass = 'never';

  /// Widget colour: 'subtle' | 'vivid' | 'full', and 'uniform' | 'dynamic'.
  String gradient = 'vivid';
  String gradientMode = 'dynamic';

  /// Widget effects (animated sky, vinyl, visualizer).
  bool effects = true;

  Future<void> setLook({String? motion, String? canvas, String? glass, String? gradient, String? gradientMode, bool? effects}) async {
    if (gradient != null) this.gradient = gradient;
    if (gradientMode != null) this.gradientMode = gradientMode;
    if (effects != null) this.effects = effects;
    await _prefs?.setString('gradient', this.gradient);
    await _prefs?.setString('gradient_mode', this.gradientMode);
    await _prefs?.setBool('effects', this.effects);
    if (motion != null) this.motion = motion;
    if (canvas != null) this.canvas = canvas;
    if (glass != null) this.glass = glass;
    _syncLook();
    await _prefs?.setString('motion', this.motion);
    await _prefs?.setString('canvas', this.canvas);
    await _prefs?.setString('glass', this.glass);
    notifyListeners();
  }

  /// Display refresh rate while you use the phone (it drops to 60 Hz, the
  /// panel's lowest, when idle). Some phones hold apps at 60 unless asked.
  int frameRate = 120;

  /// The rate asked of the display right now.
  final displayRate = ValueNotifier<int>(120);

  Future<void> setFrameRate(int fps) async {
    frameRate = fps;
    notifyListeners();
    await _prefs?.setInt('frame_rate', fps);
    displayRate.value = fps;
    _native.invokeMethod('frameRate', {'fps': fps, 'save': true}).catchError((_) => null);
  }

  void applyFrameRate(int fps) {
    if (displayRate.value == fps) return;
    displayRate.value = fps;
    _native.invokeMethod('frameRate', {'fps': fps, 'save': false}).catchError((_) => null);
  }

  /// Back in front: asks for [displayRate] again, even though it hasn't
  /// changed here. Android may have reset the window's display mode while
  /// the app was away; [applyFrameRate] would skip an unchanged rate, so the
  /// display could stay at 120 Hz while this side believes it asked for 60.
  void resendFrameRate() =>
      _native.invokeMethod('frameRate', {'fps': displayRate.value, 'save': false}).catchError((_) => null);

  /// The power locks the link needs now (Locks.kt holds them): the CPU
  /// while something streams to or from the PC or an AI ask waits (only
  /// matters with the screen off), and Wi-Fi low-latency while Wi-Fi
  /// carries the link, or is about to because USB went down. Re-checked on
  /// every change; sent only when it differs.
  ({bool cpu, bool wifi}) get wantedLocks => (
    cpu: phoneMedia.mic || phoneMedia.camera || phoneMedia.pcAudio || agentAsks.isNotEmpty ||
        // Dark for the PC: awake enough to hear it come back (the screen is
        // off, so only the lock keeps the link's timers running). With no
        // PC at all, only on the charger.
        (pcDark.value && (path != LinkPath.offline || _charging)),
    wifi: path == LinkPath.wifi || (wifiUp && lanVia != 'ethernet' && !usbUp && !tetherUp),
  );
  ({bool cpu, bool wifi})? _locksSent;

  void _syncLocks() {
    final want = wantedLocks;
    if (want == _locksSent) return;
    _locksSent = want;
    if (pressSink != null) return; // tests and previews: no phone
    _native.invokeMethod('locks', {'cpu': want.cpu, 'wifi': want.wifi}).catchError((_) => null);
  }

  @override
  void notifyListeners() {
    _syncLocks();
    super.notifyListeners();
  }

  /// Screensaver: the backlight dims to [saverBrightness] (less again at
  /// [night]); off = back to the system's. Dark for the PC: stays at 0.
  void saverBacklight(bool on, {bool night = false}) => _native
      .invokeMethod('brightness', {'level': pcDark.value ? 0.0 : (on ? saverLevel(night: night) : -1.0)})
      .catchError((_) => null);

  // ---- sleep with the PC (Settings → Display) ----

  /// When to go dark (see pc_sleep.dart).
  final pcSleep = PcSleep();

  /// The screen is dark for the PC right now (Home draws black over
  /// everything; Android's screen timeout, shortened to [screenOffAfter]
  /// meanwhile, turns it off).
  final pcDark = ValueNotifier<bool>(false);

  /// The setting: the screen goes off while nobody's at the PC.
  bool sleepWithPc = true;

  /// "Turn the screen off after" (ms; 0 = Android's own timeout): how long
  /// the dark screen stays on with no touches (see screen_timeout.dart).
  int screenOffAfter = defaultScreenOff;

  /// On the charger (asked when the screen goes dark).
  bool _charging = false;
  Timer? _sleepTimer;

  /// The clock "sleep with the PC" counts its grace with (tests set it).
  @visibleForTesting
  DateTime Function() sleepClock = DateTime.now;

  /// Tests: what would be asked of the phone (dark?, wake the screen?).
  @visibleForTesting
  void Function(bool dark, bool wake)? onPcDark;

  /// Why the screen is (or would be) dark: 'Locked', 'DisplayOff',
  /// 'Sleeping', 'Idle', 'offline'; null = someone's at the PC.
  String? get pcAway => pcSleep.reason(sleepClock());

  Future<void> setSleepWithPc(bool on) async {
    sleepWithPc = on;
    await _prefs?.setBool('sleep_with_pc', on);
    _evalSleep();
    notifyListeners();
  }

  Future<void> setScreenOffAfter(int ms) async {
    screenOffAfter = screenOffChoice(ms);
    await _prefs?.setInt('screen_off_after', screenOffAfter);
    // Dark right now: the new timeout at once.
    if (pcDark.value) _sendSleep(true, false);
    notifyListeners();
  }

  /// You touched the dark screen: it stays on until the PC is back.
  void wakeByHand() {
    pcSleep.wakeByHand();
    _evalSleep();
    notifyListeners();
  }

  void _evalSleep() {
    final now = sleepClock();
    pcSleep.enabled = sleepWithPc && stayConnected;
    final dark = pcSleep.dark(now);
    _sleepTimer?.cancel();
    final next = pcSleep.nextCheck(now);
    if (next != null) {
      _sleepTimer = Timer(next.difference(now) + const Duration(milliseconds: 50), () {
        _evalSleep();
        notifyListeners();
      });
    }
    if (dark == pcDark.value) return;
    pcDark.value = dark;
    _syncStatsIfLinked();
    // Lit again because the PC is back (not by hand or the setting): the
    // phone turns its screen on by itself.
    final wake = !dark && pcSleep.reason(now) == null;
    onPcDark?.call(dark, wake);
    _sendSleep(dark, wake);
    if (pressSink != null) return; // tests and previews: no phone
    if (dark) {
      unawaited(
        _native.invokeMethod<Map>('battery').then((b) {
          _charging = b?['charging'] == true;
          _syncLocks();
        }).catchError((_) {}),
      );
      WakelockPlus.disable().catchError((_) {});
    } else {
      WakelockPlus.enable().catchError((_) {});
    }
  }

  /// The phone's side of going dark / lit, in order (a lit can't overtake
  /// the dark before it while that asks for the screen timeout).
  Future<void> _sleepSent = Future.value();

  /// Tests: send "sleep with the PC" to the (mocked) phone even with a
  /// [pressSink].
  @visibleForTesting
  bool sleepToPhone = false;

  /// Settled once every [_sendSleep] so far has reached the phone.
  @visibleForTesting
  Future<void> get sleepSent => _sleepSent;

  void _sendSleep(bool dark, bool wake) {
    if (pressSink != null && !sleepToPhone) return; // tests and previews: no phone
    _sleepSent = _sleepSent.then((_) async {
      var ms = 0;
      if (dark && screenOffAfter != androidTimeout) {
        final t = await _native.invokeMethod<Map>('screenTimeout').catchError((_) => null);
        ms = darkTimeout(chosenMs: screenOffAfter, userMs: (t?['user'] as num?)?.toInt(), canWrite: t?['canWrite'] == true) ?? 0;
      }
      await _native.invokeMethod('pcSleep', {'on': dark, 'timeoutMs': ms, 'wake': wake}).catchError((_) => null);
    });
  }

  /// Turns the screen on (a PC asking to pair: the code must be readable).
  void wakeScreen() {
    if (pcDark.value || pressSink != null) return; // dark for the PC (no one to type it) / tests
    _native.invokeMethod('wakeForPairing').catchError((_) => null);
  }

  /// The screensaver's backlight: night is a third of it (never quite off).
  double saverLevel({bool night = false}) => night ? (saverBrightness / 3).clamp(0.01, 0.05) : saverBrightness;

  /// Touch feedback strengths (0 = off … 1), see feedback.dart.
  Future<void> setFeedback({double? haptic, double? sound}) async {
    if (haptic != null) Fb.haptic = haptic;
    if (sound != null) Fb.sound = sound;
    notifyListeners();
    await _prefs?.setDouble('fb_haptic', Fb.haptic);
    await _prefs?.setDouble('fb_sound', Fb.sound);
  }

  Future<void> setFpsMeter(bool on) async {
    fpsMeter.value = on;
    await _prefs?.setBool('fps_meter', on);
  }

  Future<void> setLayoutBorders(bool on) async {
    layoutBorders.value = on;
    await _prefs?.setBool('layout_borders', on);
  }

  /// Run edge to edge past the camera cutout (off: keep clear of it).
  bool edgeToEdge = false;

  Future<void> setEdgeToEdge(bool on) async {
    edgeToEdge = on;
    cutoutArea.value = on;
    notifyListeners();
    await _prefs?.setBool('edge_to_edge_on', on);
  }

  void _syncLook() {
    cutoutArea.value = edgeToEdge;
    _syncLookPrefs();
  }

  void _syncLookPrefs() => look
    ..gradient = gradient
    ..gradientMode = gradientMode
    ..effects = effects
    ..motion = motion
    ..canvas = canvas
    ..glass = glass;

  /// The round controls of the Controls widget (up to four).
  List<String> homeControls = ['mic', 'mute', 'ptt', 'pcaudio'];

  Future<void> setHomeControls(List<String> ids) async {
    homeControls = ids;
    await _prefs?.setStringList('home_controls', ids);
    notifyListeners();
  }

  /// World clock cities (IANA names, e.g. "America/New_York").
  List<String> worldCities = [];

  /// The clock face picked last (0 big digits, 1 flip, 2 analog, 3 world):
  /// the clock and the screensaver open on it.
  int clockFace = 0;

  void setClockFace(int i) {
    if (i == clockFace) return;
    clockFace = i;
    _prefs?.setInt('clock_face', i);
  }

  /// The PC answers with fresh MusicServices (and maybe a Toast).
  void musicConnect(String id) => _sendMsg({'MusicConnect': {'id': id}});

  /// Saved on the PC (the admin panel edits them too) and kept here for offline.
  Future<void> setWorldCities(List<String> ids, {bool fromPc = false}) async {
    worldCities = ids;
    if (!fromPc) _sendMsg({'SetWorldCities': {'cities': ids}});
    await _prefs?.setStringList('world_cities', ids);
    notifyListeners();
  }

  /// The PC's display was turned off from here (Display toggle).
  bool displayOff = false;

  /// The PC's do-not-disturb (null: the PC can't toggle it).
  bool? pcDnd;

  // ---- app updates from the PC (no adb needed) ----

  static const _native = MethodChannel('mira/native');

  /// This app's version (versionName).
  String appVersion = '0.1.0';

  /// The PC offers this update: {version, size, sha256}; null: up to date.
  Map<String, dynamic>? appUpdate;

  /// 0..1 while the update downloads; null otherwise.
  double? updateProgress;
  String? updateError;

  /// The screen on show (its page id).
  String? _visible;
  bool? _statsSent;

  /// Reported by the deck at every change, its first layout included.
  void setVisiblePage(String? pageId) {
    if (_visible == pageId) return;
    _visible = pageId;
    _syncStatsIfLinked();
  }

  /// The deck can't be seen: the screensaver is up, or the app is hidden.
  /// (Dark for the PC counts too, see [_syncStats].)
  bool _saverUp = false, _appHidden = false;

  void setDeckCovered({bool? saver, bool? hidden}) {
    _saverUp = saver ?? _saverUp;
    _appHidden = hidden ?? _appHidden;
    _syncStatsIfLinked();
  }

  /// Tests: send WatchStats to the [pressSink].
  @visibleForTesting
  bool statsToSink = false;

  // Only with a real link (not in tests).
  bool get _statsLinked => _vitals != null || statsToSink;
  void _syncStatsIfLinked() {
    if (_statsLinked) _syncStats();
  }

  /// PC stats are sampled and sent only while a screen showing them is up.
  void _syncStats({bool force = false}) {
    final pages = layout?.pages ?? const [];
    final seen = !_saverUp && !_appHidden && !pcDark.value;
    final on = seen && pages.any((p) => p.id == _visible && p.tiles.any(showsLiveData));
    if (on == _statsSent && !force) return;
    _statsSent = on;
    _sendMsg({'WatchStats': {'on': on}});
  }

  /// PC stats, and feeds the PC reads only while one is on screen
  /// (batteries, truck telemetry, Minecraft), also inside a Smart Stack.
  static bool showsLiveData(TileDef t) =>
      t.kind == 'Stat' ||
      (t.kind == 'Feed' && const {'peripherals', 'ets2', 'minecraft', 'obs:stats'}.contains(t.metric)) ||
      t.stack.any(showsLiveData);

  // ---- Smart Stack, templates, remote over Tailscale ----------------------

  /// Smart Stacks turn to the widget that matters (Settings → Widgets).
  bool stackAutoRotate = true;
  void setStackAutoRotate(bool on) {
    stackAutoRotate = on;
    _prefs?.setBool('stack_auto_rotate', on);
    notifyListeners();
  }

  /// "Remote over Tailscale" (off by default): the phone may also dial the
  /// PC's Tailscale address (learned over USB, or typed in). Never the
  /// general internet: the link layer still refuses everything else.
  bool tailscale = false;
  Future<void> setTailscale(bool on) async {
    tailscale = on;
    await _prefs?.setBool('tailscale', on);
    notifyListeners();
    // Restart the link so saved addresses are checked again.
    if (_devPriv != null && pressSink == null) await start(screenW: _screenW, screenH: _screenH, form: form);
  }

  /// 100.64.0.0/10 or fd7a:115c:a1e0::/48 (as `mira_link::local` decides).
  static bool isTailnetUrl(String url) {
    final m = RegExp(r'^wss?://(\[[^\]]+\]|[^/:]+)').firstMatch(url);
    if (m == null) return false;
    final host = m.group(1)!.replaceAll(RegExp(r'[\[\]]'), '').toLowerCase();
    if (host.startsWith('fd7a:115c:a1e0:')) return true;
    final o = host.split('.').map(int.tryParse).toList();
    return o.length == 4 && o[0] == 100 && o[1] != null && o[1]! >= 64 && o[1]! < 128;
  }

  /// Home screen templates from the PC (Streaming, Coding…), and undo.
  List<Map> get templates => ((feeds['templates']?['items'] as List?) ?? const []).cast<Map>();
  void applyTemplate(String tap) => feedTap('templates', '$tap@$form');

  Timer? _vitals;

  /// Battery, memory and link path to the PC every 5 minutes (its log shows
  /// how the phone holds up over hours).
  void _startVitals() {
    if (pressSink != null || _vitals != null) return;
    _vitals = Timer.periodic(const Duration(minutes: 5), (_) => sendVitals());
    // Android tells us when the percentage or charging changes: the PC
    // hears it at once (its tray, low-battery notices, rules).
    _native.setMethodCallHandler((call) async {
      if (call.method == 'updateStatus' && call.arguments is Map) {
        _installStatus(call.arguments as Map);
      } else if (call.method == 'battery' && call.arguments is Map) {
        final b = call.arguments as Map;
        if (batteryChanged(_lastBattery, b)) unawaited(sendVitals(battery: b));
      }
      return null;
    });
  }

  /// The battery the PC heard last ({level, charging}).
  Map? _lastBattery;

  /// Worth telling the PC: another percentage or charging state.
  static bool batteryChanged(Map? before, Map now) =>
      before == null || before['level'] != now['level'] || (before['charging'] == true) != (now['charging'] == true);

  Future<void> sendVitals({Map? battery}) async {
    if (path == LinkPath.offline) return;
    final b = battery ?? await _native.invokeMethod<Map>('battery').catchError((_) => null);
    if (b != null) _lastBattery = b;
    _sendMsg({
      'Vitals': {
        'battery': (b?['level'] as int?) ?? -1,
        'charging': b?['charging'] == true,
        'rss_mb': ProcessInfo.currentRss ~/ (1024 * 1024),
        'path': path.name,
      },
    });
  }

  /// May Mira reopen itself after an update ("Display over other apps")?
  bool canReopen = true;

  Future<void> checkReopen() async {
    if (pressSink != null) return;
    canReopen = await _native.invokeMethod<bool>('canReopen').catchError((_) => true) ?? true;
    notifyListeners();
  }

  void allowReopen() => _native.invokeMethod('allowReopen');

  // ---- permissions (the first-launch setup, Settings → Permissions) ----

  /// What Android has granted: 'notifications', 'battery' (not battery
  /// optimized), 'overlay' (display over other apps), 'writeSettings'
  /// (modify system settings). Empty until first asked.
  final perms = ValueNotifier<Map<String, bool>>(const {});

  /// May Mira shorten the screen timeout while dark? (See screen_timeout.dart.)
  bool get canWriteSettings => perms.value['writeSettings'] ?? false;

  /// Reads them again (on start, and whenever Mira comes back to the front:
  /// most are granted on a system settings page).
  Future<void> checkPerms() async {
    final m = await _native.invokeMethod<Map>('perms').catchError((_) => null);
    if (m == null) return;
    final now = {for (final e in m.entries) '${e.key}': e.value == true};
    if (mapEquals(now, perms.value)) return;
    perms.value = now;
    canReopen = now['overlay'] ?? canReopen;
    notifyListeners();
  }

  /// That permission's system prompt or settings page; the answer shows on
  /// resume ([checkPerms]).
  Future<void> askPerm(String id) async {
    await _native.invokeMethod('askPerm', {'id': id}).catchError((_) => null);
    await checkPerms();
  }

  /// Mira's page in Android's settings (where ColorOS, MIUI and One UI keep
  /// "allow background activity").
  void openAppDetails() => _native.invokeMethod('appDetails').catchError((_) => null);

  /// Show the first-launch setup (until it's done or skipped).
  final setupShowing = ValueNotifier<bool>(false);

  /// Brings the setup up over everything unless it was done or skipped.
  void _offerSetup() {
    if (defaultTargetPlatform == TargetPlatform.android && !(_prefs?.getBool('setup_done') ?? false)) setupShowing.value = true;
  }

  /// The setup is done (or skipped): never shown by itself again.
  Future<void> finishSetup() async {
    setupShowing.value = false;
    _prefs ??= await SharedPreferences.getInstance();
    await _prefs!.setBool('setup_done', true);
  }
  RandomAccessFile? _apk;
  String? _apkPath;
  int _apkNext = 0;
  DateTime _apkLast = DateTime(0);
  Timer? _apkWatch;

  /// Ask for the next piece; again if it doesn't come (path switch, re-plug).
  void _askApk(int offset) {
    _apkNext = offset;
    _apkLast = DateTime.now();
    _sendMsg({'ApkChunk': {'offset': offset}});
    _apkWatch ??= Timer.periodic(const Duration(seconds: 2), (_) {
      if (_apk == null) {
        _apkWatch?.cancel();
        _apkWatch = null;
      } else if (_apkNext >= 0 && DateTime.now().difference(_apkLast) > const Duration(seconds: 5)) {
        _askApk(_apkNext);
      }
    });
  }

  /// Whether version [a] is newer than [b] (1.10.0 is newer than 1.9.2).
  static bool newerVersion(String a, String b) {
    List<int> parts(String v) => [for (final p in v.split(RegExp(r'[-+]')).first.split('.')) int.tryParse(p) ?? 0];
    final x = parts(a), y = parts(b);
    for (var i = 0; i < 3; i++) {
      final m = i < x.length ? x[i] : 0, n = i < y.length ? y[i] : 0;
      if (m != n) return m > n;
    }
    return false;
  }

  /// The offer is gone (another PC, or up to date), and so is a download of it.
  void _dropOffer() {
    _apk?.close().ignore();
    _apk = null;
    _apkNext = -1;
    appUpdate = null;
    updateProgress = null;
    updateError = null;
  }

  void _offer(Map<String, dynamic> u) {
    final sha = '${u['sha256']}';
    // Already running this version, or a newer one (a PC that's behind;
    // Android wouldn't go back anyway): nothing to do, and an older offer
    // no longer stands. (Not "the install started": a cancelled or failed
    // install must be offered again.)
    if (!newerVersion('${u['version']}', appVersion)) return _dropOffer();
    final fresh = appUpdate?['sha256'] != sha;
    // The PC has another file now: half of the old one is no use.
    if (fresh) _dropOffer();
    appUpdate = u;
    unawaited(checkReopen());
    if (fresh) {
      lastToast = 'Mira ${u['version']} is ready';
      toastUpdate = true;
      toastSeconds = 12;
      toastSeq++;
    }
  }

  /// Android's answer once an install ends: {status, message}.
  void _installStatus(Map m) {
    final status = m['status'] as int? ?? -99;
    final msg = '${m['message'] ?? ''}';
    updateProgress = null;
    switch (status) {
      case 0: // success: Android restarts the app into the new version
        return;
      case 3: // aborted: the user said no
        updateError = 'Update cancelled; tap Update to try again';
      case 5: // conflict: another signature or a newer version installed
        updateError = 'Android refused the update: the installed Mira is signed differently (an old test build?). Uninstall it once; after that updates install over it.';
      case 6:
        updateError = 'Not enough space on the phone for the update';
      default:
        updateError = 'Update failed${msg.isEmpty ? '' : ': $msg'}';
    }
    _toast(updateError!, seconds: 8);
  }

  /// Download the offered update from the PC, then hand it to Android's installer.
  Future<void> installUpdate() async {
    final u = appUpdate;
    if (u == null || updateProgress != null) return;
    updateError = null;
    try {
      if (await _native.invokeMethod<bool>('canInstall') != true) {
        updateError = 'Allow Mira to install apps, then tap Update again';
        _toast(updateError!, seconds: 6);
        return;
      }
      _apkPath = await _native.invokeMethod<String>('apkPath');
      _apk = await File(_apkPath!).open(mode: FileMode.write);
      updateProgress = 0;
      _toast('Getting Mira ${u['version']} from your PC…');
      _askApk(0);
    } catch (e) {
      _updateFailed('$e');
    }
  }

  Future<void> _apkChunk(int offset, int total, Uint8List bytes) async {
    final f = _apk;
    if (f == null || offset != _apkNext) return; // a repeat: already have it
    _apkNext = -2; // writing: ignore repeats meanwhile
    _apkLast = DateTime.now();
    try {
      await f.setPosition(offset);
      await f.writeFrom(bytes);
      final next = offset + bytes.length;
      updateProgress = total == 0 ? 1 : next / total;
      notifyListeners();
      if (next < total && bytes.isNotEmpty) {
        _askApk(next);
        return;
      }
      _apkNext = -1;
      await f.close();
      _apk = null;
      final sha = '${appUpdate?['sha256']}';
      final r = await _native.invokeMethod<String>('install', {'path': _apkPath, 'sha256': sha});
      updateProgress = null;
      switch (r) {
        case 'started':
          break;
        case 'allow':
          updateError = 'Allow Mira to install apps, then tap Update again';
        case 'bad-hash':
          updateError = 'The download was damaged; try again';
      }
      if (updateError != null) _toast(updateError!, seconds: 6);
      notifyListeners();
    } catch (e) {
      _updateFailed('$e');
    }
  }

  void _updateFailed(String e) {
    _apk?.close();
    _apk = null;
    updateProgress = null;
    updateError = 'Update failed: $e';
    _toast(updateError!, seconds: 6);
  }

  /// PC quick action: Lock, DisplayOff, DisplayOn.
  void system(String cmd) {
    if (refused()) return;
    if (cmd == 'DisplayOff' || cmd == 'DisplayOn') {
      displayOff = cmd == 'DisplayOff';
      notifyListeners();
    }
    if (cmd == 'DndOn' || cmd == 'DndOff') {
      pcDnd = cmd == 'DndOn'; // the PC confirms within ~2 s
      notifyListeners();
    }
    pressSink != null ? pressSink!('system:$cmd') : link.sendMessage(json: jsonEncode({'System': {'cmd': cmd}}));
  }

  /// Keep the link alive with the screen off (Android foreground service).
  bool stayConnected = true;
  String _notified = '';

  /// This device's key pair and the PC's key (base64 in prefs).
  Uint8List? _devPriv, _devPub, pcKey;
  int _screenW = 0, _screenH = 0;

  StreamSubscription<link.LinkEvent>? _sub;
  SharedPreferences? _prefs;

  Future<void> loadPrefs() async {
    _prefs ??= await SharedPreferences.getInstance();
    allowPortrait = _prefs!.getBool('allow_portrait') ?? false;
    dimAfter = _prefs!.getInt('dim_after') ?? 30;
    saverBrightness = _prefs!.getDouble('saver_brightness') ?? 0.12;
    saverShift = _prefs!.getBool('saver_shift') ?? true;
    saverNight = _prefs!.getString('saver_night') ?? 'hours';
    nightFrom = _prefs!.getInt('night_from') ?? 22;
    nightTo = _prefs!.getInt('night_to') ?? 7;
    homeControls = _prefs!.getStringList('home_controls') ?? homeControls;
    motion = _prefs!.getString('motion') ?? 'static';
    canvas = _prefs!.getString('canvas') ?? 'black';
    glass = _prefs!.getString('glass') ?? 'never';
    gradient = _prefs!.getString('gradient') ?? 'vivid';
    gradientMode = _prefs!.getString('gradient_mode') ?? 'dynamic';
    effects = _prefs!.getBool('effects') ?? true;
    fpsMeter.value = _prefs!.getBool('fps_meter') ?? false;
    frameRate = _prefs!.getInt('frame_rate') ?? 120;
    Fb.haptic = _prefs!.getDouble('fb_haptic') ?? 0.6;
    Fb.sound = _prefs!.getDouble('fb_sound') ?? 0;
    layoutBorders.value = _prefs!.getBool('layout_borders') ?? false;
    edgeToEdge = _prefs!.getBool('edge_to_edge_on') ?? false;
    sleepWithPc = _prefs!.getBool('sleep_with_pc') ?? true;
    screenOffAfter = screenOffChoice(_prefs!.getInt('screen_off_after'));
    time.restore(_prefs!);
    // A PC first, the permissions after: they only make sense once it's
    // paired (then [_offerSetup] is asked again).
    if ((_prefs!.getString('pcs') ?? '[]') != '[]' || _prefs!.getString('pc_key') != null) _offerSetup();
    _syncLook();
    worldCities = _prefs!.getStringList('world_cities') ?? const [];
    try {
      tileStyles = Map<String, String>.from(jsonDecode(_prefs!.getString('tile_styles') ?? '{}') as Map);
    } catch (_) {}
    clockFace = _prefs!.getInt('clock_face') ?? 0;
    pcNotifs = _prefs!.getString('pc_notifs') ?? 'popup';
    pcNotifSongs = _prefs!.getBool('pc_notif_songs') ?? false;
    pcNotifApps = _prefs!.getStringList('pc_notif_apps') ?? [];
    pcNotifMuted = {...?_prefs!.getStringList('pc_notif_muted')};
    askMode = _prefs!.getString('ask_mode') ?? 'popup';
    askSound = _prefs!.getBool('ask_sound') ?? true;
    // The 1.11–1.12 PC offline switch is gone (the PC always has the
    // internet); drop its saved copy.
    _prefs!.remove('offline');
  }

  Future<void> setAllowPortrait(bool on) async {
    allowPortrait = on;
    await _prefs?.setBool('allow_portrait', on);
    notifyListeners();
  }

  Future<void> start({required int screenW, required int screenH, required String form}) async {
    this.form = form;
    _screenW = screenW;
    _screenH = screenH;
    if (pressSink != null) return _showCachedLayout(); // tests and previews: no link
    phoneMedia.init();
    _prefs ??= await SharedPreferences.getInstance();
    if (pressSink == null) unawaited(files.init(_prefs!));
    if (pressSink == null) unawaited(phoneSync.init());
    if (pressSink == null) {
      appVersion = await _native.invokeMethod<String>('version').catchError((_) => null) ?? appVersion;
    }
    _loadPcs();
    deviceName = _prefs!.getString('device_name') ?? deviceName;
    stayConnected = _prefs!.getBool('stay_connected') ?? true;
    watchOthers = _prefs!.getBool('watch_others') ?? true;
    stackAutoRotate = _prefs!.getBool('stack_auto_rotate') ?? true;
    tailscale = _prefs!.getBool('tailscale') ?? false;
    link.setTailscale(enabled: tailscale);
    if (pressSink == null) await _watchNet();
    // Device identity: generated once, kept in app-private storage.
    final p = _prefs!.getString('device_priv'), q = _prefs!.getString('device_pub');
    if (p == null || q == null) {
      final (priv, pub) = link.generateIdentity();
      _devPriv = priv;
      _devPub = pub;
      await _prefs!.setString('device_priv', base64Encode(priv));
      await _prefs!.setString('device_pub', base64Encode(pub));
    } else {
      _devPriv = base64Decode(p);
      _devPub = base64Decode(q);
    }
    final active = pcs.where((p) => p.key == activePc).firstOrNull;
    pcKey = active == null ? null : base64Decode(active.key);
    lanUrls = active?.urls ?? (_prefs!.getStringList('lan_urls') ?? []);
    _showCachedLayout();
    if (stayConnected) unawaited(Background.start(statusText));
    _startVitals();
    _pcMedia ??= PcMedia(this);
    if (pressSink == null) unawaited(checkPerms());
    // Not awaited: while the link is offline its stream is quiet and the
    // cancel only completes once the old link stops, which link.start
    // below does. Awaiting it hung every restart (picking a PC to pair
    // with, forgetting one) while no PC was connected.
    unawaited(_sub?.cancel());
    // A new link never pairs until asked (the PC picked below is asking).
    pairBlocked = _pairUrl == null;
    _sub = link
        .start(
          cfg: link.ClientConfig(
            usbUrl: 'unix:@mira-usb|ws://127.0.0.1:7701/link',
            lanUrls: lanUrls,
            deviceName: deviceName,
            platform: defaultTargetPlatform.name,
            appVersion: appVersion,
            screenW: screenW,
            screenH: screenH,
            form: form,
            devicePrivate: _devPriv!,
            devicePublic: _devPub!,
            // Pairing with a picked PC: no key yet, its address only.
            pcKey: _pairUrl == null ? pcKey : null,
            pairUrl: _pairUrl,
          ),
        )
        .listen(_onEvent);
    _watchTheOthers();
  }

  // ---- pairing ----

  /// Pairs with a PC on this network (or a typed address): the phone shows
  /// a code, the PC's user types it. Never trusts a PC by itself.
  Future<void> pairWith(String address) async {
    _pairUrl = pcUrl(address);
    pairing = null;
    pairFailed = null;
    pairBlocked = false;
    _pairDismissed = false;
    notifyListeners();
    await start(screenW: _screenW, screenH: _screenH, form: form);
  }

  /// Connects to a PC found on the network that this phone is paired with
  /// (Noise IK with the key it remembered; a PC with another key can't
  /// answer).
  Future<void> connectFound(FoundPc f, PcEntry e) async {
    e.urls = [f.url, ...e.urls.where((u) => u != f.url)];
    _savePcs();
    await switchPc(e.key);
  }

  /// Is [f] a PC this phone is paired with, one that changed its key, or new?
  (FoundStatus, PcEntry?) statusOf(FoundPc f) {
    final same = pcs.where((p) => f.fp.isNotEmpty && p.fingerprint == f.fp).firstOrNull;
    if (same != null) return (FoundStatus.paired, same);
    final named = pcs.where((p) => p.name.toLowerCase() == f.host.toLowerCase()).firstOrNull;
    if (named != null) return (FoundStatus.changed, named);
    return (FoundStatus.unpaired, null);
  }

  void cancelPairing() {
    link.cancelPairing();
    _pairDismissed = true;
    pairBlocked = true;
    _endPairing();
  }

  /// "Pair over USB": the PC on the cable (USB accessory or adb) may
  /// pair once and shows a code. The caller confirms first when a PC is
  /// already paired, since the phone then switches to the new one.
  Future<void> pairOverUsb() async {
    pairFailed = null;
    pairing = null;
    pairBlocked = false;
    _pairDismissed = false;
    notifyListeners();
    if (_pairUrl != null) {
      // Leave the Wi‑Fi pairing; the restarted link is told once it's up.
      _pairUrl = null;
      _usbPairAsked = true;
      await start(screenW: _screenW, screenH: _screenH, form: form);
      pairBlocked = false;
    } else {
      link.retryPairing();
    }
  }

  /// "Try again": over Wi-Fi redial the picked PC, over USB the link
  /// starts a new pairing once allowed.
  Future<void> retryPairing() async {
    pairFailed = null;
    pairing = null;
    pairBlocked = false;
    _pairDismissed = false;
    link.retryPairing();
    notifyListeners();
    if (_pairUrl != null) await start(screenW: _screenW, screenH: _screenH, form: form);
  }

  /// Closes the pairing panel (after a failure, or giving up).
  void dismissPairing() {
    _pairDismissed = true;
    _endPairing();
  }

  void _endPairing() {
    pairing = null;
    pairFailed = null;
    notifyListeners();
    if (_pairUrl != null) {
      _pairUrl = null;
      unawaited(start(screenW: _screenW, screenH: _screenH, form: form)); // back to the paired PC
    }
  }

  /// Lists PCs on this network while the connect screen shows, and those
  /// on a USB tethering link (probed: they don't always answer mDNS there).
  Future<void> startDiscovery() async {
    if (pressSink == null) unawaited(_scanTether());
    if (_discovering++ > 0) return;
    _discovery.setMethodCallHandler((call) async {
      final a = Map<String, dynamic>.from(call.arguments as Map);
      switch (call.method) {
        case 'found':
          final f = FoundPc.fromMap(a);
          if (f != null) {
            found[f.name] = f;
            _learnAddress(f);
          }
        case 'lost':
          found.remove(a['name']);
      }
      notifyListeners();
    });
    await _discovery.invokeMethod('start').catchError((_) => null);
  }

  /// A PC this phone paired with, found on the network (mDNS: its
  /// fingerprint matches): its address is remembered and handed to the
  /// link, which still needs Noise IK with the paired key to use it.
  void _learnAddress(FoundPc f) {
    final (status, e) = statusOf(f);
    if (status != FoundStatus.paired || e == null || e.urls.contains(f.url)) return;
    e.urls = [f.url, ...e.urls];
    if (e.key == activePc) {
      lanUrls = e.urls;
      if (pressSink == null) link.addLanUrl(url: f.url);
    }
    _savePcs();
  }

  /// PCs answering on the USB tether link, for the connect screen. One
  /// this phone paired with (its address came over the link) is listed
  /// as paired; any other only offers pairing with a code, when tapped.
  Future<void> _scanTether() async {
    if (!tetherOn) return;
    final List<String> addrs;
    try {
      addrs = await link.scanTether();
    } catch (_) {
      return;
    }
    if (_discovering == 0) return;
    for (final a in addrs) {
      final f = FoundPc('tether:$a', a, 7701, 'PC on USB tethering ($a)', '', '');
      final mine = pcs.where((p) => p.urls.contains(f.url)).firstOrNull;
      found[f.name] = mine == null ? f : FoundPc(f.name, a, 7701, mine.name, '', mine.fingerprint);
    }
    if (addrs.isNotEmpty) notifyListeners();
  }

  // ---- the phone's networks (USB tethering, Wi-Fi, Ethernet) ----

  static const _net = MethodChannel('mira/net');
  bool _netWatching = false;
  String _netKey = '';
  Timer? _netDiscovery;

  /// Watches the phone's interfaces (Android network callbacks and the
  /// tethering broadcast) and hands them to the link, which then rescans
  /// at once: plugging in with USB tethering on, or an Ethernet adapter,
  /// connects without anyone typing an address.
  Future<void> _watchNet() async {
    if (_netWatching) return;
    _netWatching = true;
    _net.setMethodCallHandler((call) async {
      if (call.method == 'changed') onInterfaces(call.arguments);
    });
    final l = await _net.invokeMethod<List>('start').catchError((_) => null);
    if (l != null) onInterfaces(l);
  }

  /// The interface list from Android ([{name, address, prefix, transport}]).
  @visibleForTesting
  void onInterfaces(Object? raw) {
    final list = [
      for (final m in (raw as List? ?? const []))
        if (m is Map) Map<String, dynamic>.from(m),
    ];
    final usable = [
      for (final m in list)
        if (!isCellularOrVpnIface('${m['name'] ?? ''}', '${m['transport'] ?? ''}')) m,
    ];
    if (pressSink == null) {
      link.setInterfaces(list: [
        for (final m in list)
          link.NetIface(
            name: '${m['name'] ?? ''}',
            address: '${m['address'] ?? ''}',
            prefix: ((m['prefix'] as num?)?.toInt() ?? 0).clamp(0, 32),
            transport: '${m['transport'] ?? ''}',
          ),
      ]);
    }
    final key = [for (final m in usable) '${m['name']}=${m['address']}/${m['prefix']}'].join(',');
    if (key == _netKey) return;
    _netKey = key;
    _onLan = usable.any((m) => const {'wifi', 'ethernet'}.contains('${m['transport'] ?? ''}'));
    tetherOn = usable.any((m) => isTetherIface('${m['name'] ?? ''}'));
    notifyListeners();
    // A network came or went: look for the paired PC's address with mDNS
    // for a few seconds (the link also probes the tether link itself).
    if (pcs.isNotEmpty && usable.isNotEmpty && pressSink == null && _netDiscovery == null) {
      unawaited(startDiscovery());
      _netDiscovery = Timer(const Duration(seconds: 12), () {
        _netDiscovery = null;
        unawaited(stopDiscovery());
      });
    }
  }

  Future<void> stopDiscovery() async {
    if (_discovering == 0 || --_discovering > 0) return;
    found.clear();
    await _discovery.invokeMethod('stop').catchError((_) => null);
  }

  @visibleForTesting
  Future<void> loadPcsForTest() async {
    _prefs ??= await SharedPreferences.getInstance();
    _loadPcs();
  }

  void _loadPcs() {
    final raw = _prefs!.getString('pcs');
    pcs = raw == null ? [] : [for (final p in jsonDecode(raw) as List) PcEntry.fromJson(p)];
    activePc = _prefs!.getString('active_pc');
    // Migrate the single-PC settings of older versions.
    // Once: the old setting goes after it's moved, so a PC forgotten later
    // can't come back from it.
    final legacy = _prefs!.getString('pc_key');
    if (legacy != null) {
      // Only from a version that never saved a list: an empty list means
      // every PC was forgotten.
      if (raw == null) {
        pcs = [PcEntry(legacy, 'PC', _prefs!.getStringList('lan_urls') ?? [])];
        activePc = legacy;
        _savePcs();
      }
      unawaited(_prefs!.remove('pc_key'));
    }
    activePc ??= pcs.firstOrNull?.key;
  }

  void _savePcs() {
    _prefs?.setString('pcs', jsonEncode([for (final p in pcs) p.toJson()]));
    if (activePc != null) _prefs?.setString('active_pc', activePc!);
    _prefs?.setStringList('lan_urls', lanUrls);
  }

  // ---- one PC's deck ----

  /// Drops everything the PC told us, so nothing of one PC shows as
  /// another's. The phone's own things (timers, looks) stay.
  void _clearDeck() {
    layout = null;
    _layoutJson = null;
    pageParents = {};
    editing = false;
    undoSteps = redoSteps = 0;
    _stepPending = false;
    tileStates.clear();
    nowPlaying = null;
    history.clear();
    players = [];
    currentPlayer = '';
    shuffle = liked = null;
    repeat = null;
    lyricsKey = null;
    lyrics = const [];
    levels.value = const [];
    musicServices = [];
    weather = forecast = ai = stats = sensors = hardware = banner = null;
    aiDetails = {};
    steering = null;
    _aiSig = '';
    feeds = {};
    logs = {};
    notes = {};
    notifications = [];
    audio = Audio.empty();
    for (final h in [cpuHistory, netHistory, memHistory, cpuTempHistory, gpuHistory]) {
      h.clear();
    }
    _stopWatching();
    notifControls = [];
    pcHears = false;
    Dictation.pcGone();
    agentAsks = [];
    _richAsks = false;
    _stepPcs.clear();
    _richOthers.clear();
    for (final m in <Map>[askGot, askEnds, askSteps, stepGot, askMoved, _sentSteps]) {
      m.clear();
    }
    for (final s in [asksHidden, answeredHere, _asksSeen]) {
      s.clear();
    }
    agentProfiles = {};
    askInTerminal = {};
    askRoute = null;
    askRouteProfiles = [];
    unsupported = {};
    catalog = [];
    art.clear();
    _artAsked.clear();
    updateNeeded = false;
    displayOff = false;
    pcDnd = null;
    focusedApp = null;
    showPageId = null;
    if (_apk == null) appUpdate = null; // (a download under way ends by itself)
    _visible = null;
    _statsSent = null;
  }

  /// Leaving this PC (switching, forgetting): its deck goes, and nothing
  /// more its link says counts (Rust keeps it going until [start]).
  void _leavePc() {
    _clearDeck();
    unawaited(_sub?.cancel());
    _sub = null;
    trouble = '';
    path = LinkPath.offline;
    usbUp = wifiUp = tetherUp = false;
    _setLost(false);
    // Another PC (or none) isn't "the PC is away": don't go dark for it.
    pcSleep.forget();
    _evalSleep();
  }

  /// The last layout as the PC sent it, kept per PC: shown dimmed at the
  /// next cold start until the PC answers.
  Map<String, dynamic>? _layoutJson;
  static String _layoutKey(String pc) => 'layout:$pc';

  void _cacheLayout() {
    final pc = activePc, l = _layoutJson;
    if (pc == null || l == null || _prefs == null) return;
    unawaited(_prefs!.setString(_layoutKey(pc), jsonEncode({'layout': l, 'parents': pageParents})));
  }

  /// Shows the active PC's remembered deck, if there is one and nothing
  /// newer.
  void _showCachedLayout() {
    final pc = activePc;
    if (layout != null || pc == null || _pairUrl != null || path != LinkPath.offline) return;
    final raw = _prefs?.getString(_layoutKey(pc));
    if (raw == null) return;
    try {
      final m = jsonDecode(raw) as Map<String, dynamic>;
      final l = DeckLayout.fromJson(m['layout'] as Map<String, dynamic>);
      pageParents = Map<String, String>.from(m['parents'] as Map);
      layout = l;
    } catch (_) {
      // From another version: the PC sends a fresh one.
      pageParents = {};
      unawaited(_prefs!.remove(_layoutKey(pc)));
      return;
    }
    _setLost(true);
    notifyListeners();
  }

  @visibleForTesting
  void showCachedLayoutForTest() => _showCachedLayout();

  PcEntry _pcFor(String key) {
    final e = pcs.where((p) => p.key == key).firstOrNull;
    if (e != null) return e;
    final n = PcEntry(key, host ?? 'PC', []);
    pcs.add(n);
    return n;
  }

  /// Connect to another known PC.
  Future<void> switchPc(String key) async {
    if (activePc != key) _leavePc();
    activePc = key;
    final e = _pcFor(key);
    pcKey = base64Decode(key);
    lanUrls = e.urls;
    _savePcs();
    host = e.name;
    await start(screenW: _screenW, screenH: _screenH, form: form);
  }

  /// Forgets a PC: this phone stops trusting it. The one it's connected
  /// to is also told to remove this phone (so neither side reconnects
  /// without a new code), and the link drops it now: its key and saved
  /// addresses go, and the phone moves to another paired PC, if any.
  Future<void> forgetPc(String key) async {
    final current = activePc == key || (pcKey != null && base64Encode(pcKey!) == key);
    if (current && path != LinkPath.offline && pressSink == null) await link.unpair().catchError((_) {});
    _stopWatching(); // its questions go while it's still known whose they are
    pcs.removeWhere((p) => p.key == key);
    if (activePc == key) activePc = pcs.firstOrNull?.key;
    if (activePc == null) await _prefs?.remove('active_pc');
    _savePcs();
    await _prefs?.remove(_layoutKey(key));
    current ? _leavePc() : _watchTheOthers();
    notifyListeners();
    if (current) {
      pcKey = null;
      lanUrls = [];
      host = null;
      await _prefs?.setStringList('lan_urls', lanUrls);
      // Another paired PC, or none: either way the old key is out of the link.
      await start(screenW: _screenW, screenH: _screenH, form: form);
    }
  }

  /// A typed address as the link dials it: `192.168.1.5`, with a port or
  /// a whole `ws://` URL.
  static String pcUrl(String address) {
    final a = address.trim();
    if (a.contains('://')) return a;
    return RegExp(r'^[^:]+:\d+$|^\[.+\]:\d+$').hasMatch(a) ? 'ws://$a/link' : 'ws://$a:7701/link';
  }

  Future<void> addPcAddress(String address) async {
    final url = pcUrl(address);
    lanUrls = [url, ...lanUrls.where((u) => u != url)];
    if (activePc != null) _pcFor(activePc!).urls = lanUrls;
    _savePcs();
    link.addLanUrl(url: url);
    notifyListeners();
  }

  String get statusText => path == LinkPath.offline
      ? 'Looking for your PC…'
      : 'Connected to ${host ?? 'your PC'} over ${linkPathName(path)}${standbyText(path, tetherUp: tetherUp, lanUp: wifiUp, lanVia: lanVia)}';

  /// The path as people call it.
  static String linkPathName(LinkPath p) => switch (p) {
    LinkPath.usb => 'USB',
    LinkPath.tether => 'USB tethering',
    LinkPath.wifi => 'Wi-Fi',
    LinkPath.ethernet => 'Ethernet',
    LinkPath.offline => '',
  };

  /// " · Wi-Fi ready": the next path waiting behind a cable.
  static String standbyText(LinkPath p, {required bool tetherUp, required bool lanUp, required String lanVia}) {
    final lan = lanVia == 'ethernet' ? 'Ethernet' : 'Wi-Fi';
    return switch (p) {
      LinkPath.usb when tetherUp => ' · tethering ready',
      LinkPath.usb || LinkPath.tether when lanUp => ' · $lan ready',
      _ => '',
    };
  }

  Future<void> setStayConnected(bool on) async {
    stayConnected = on;
    await _prefs?.setBool('stay_connected', on);
    on ? await Background.start(statusText) : await Background.stop();
    _evalSleep(); // sleeping with the PC needs the link alive with the screen off
    notifyListeners();
  }

  /// Older PCs (before 1.13): pair with the code from the PC's admin panel.
  Future<String?> pairWithCode(String address, String code) async {
    try {
      final key = await link.pair(
        url: address,
        code: code.replaceAll(' ', ''),
        devicePrivate: _devPriv!,
        devicePublic: _devPub!,
      );
      pcKey = Uint8List.fromList(key);
      if (activePc != base64Encode(key)) _leavePc();
      activePc = base64Encode(key);
      _pcFor(activePc!).name = address;
      await addPcAddress(address);
      _offerSetup();
      await start(screenW: _screenW, screenH: _screenH, form: form); // reconnect, encrypted
      return null;
    } catch (e) {
      return e.toString();
    }
  }

  Future<void> forgetPcAddresses() async {
    lanUrls = [];
    await _prefs?.setStringList('lan_urls', lanUrls);
    notifyListeners();
  }

  void _onEvent(link.LinkEvent ev) {
    if (_usbPairAsked) {
      // The new link is up: now it can be told (see [pairOverUsb]).
      _usbPairAsked = false;
      link.retryPairing();
    }
    switch (ev) {
      case link.LinkEvent_Status(:final active, :final usb, :final lan, :final tether, lanVia: final via, host: final h):
        lanVia = via;
        path = switch (active) {
          'usb' => LinkPath.usb,
          'tether' => LinkPath.tether,
          'lan' => via == 'ethernet' ? LinkPath.ethernet : LinkPath.wifi,
          _ => LinkPath.offline,
        };
        usbUp = usb;
        tetherUp = tether;
        wifiUp = lan;
        host = h ?? host;
        files.pcName = host ?? 'PC';
        _syncLost();
        pcSleep.link(path != LinkPath.offline, sleepClock());
        _evalSleep();
        if (path != _lastPath) {
          _lastPath = path;
          if (path != LinkPath.offline) phoneMedia.onPathChanged();
        }
        if (stayConnected && statusText != _notified) {
          _notified = statusText;
          unawaited(Background.update(statusText));
        }
      case link.LinkEvent_Message(:final json):
        // Routine ticks (song position, PC stats) don't rebuild the deck.
        final msg = jsonDecode(json) as Map<String, dynamic>;
        if (!_onMessage(msg)) return;
      case link.LinkEvent_Art(:final key, :final bytes) when key.startsWith('apk:'):
        final p = key.split(':');
        unawaited(_apkChunk(int.parse(p[1]), int.parse(p[2]), bytes));
      case link.LinkEvent_Art(:final key, :final bytes):
        art.put(key, bytes);
      case link.LinkEvent_Reset():
        phoneSync.onReset();
        Dictation.pcGone();
        notifControls = [];
        _artAsked.clear(); // a new session: the PC forgot what it sent
        pcSleep.newSession();
        tileStates.clear();
        nowPlaying = null;
        // The PC offers its update again (a download under way goes on).
        if (_apk == null && updateProgress == null) _dropOffer();
        phoneMedia.onReset();
      case link.LinkEvent_PcKey(:final key):
        // Whichever paired PC we reached (e.g. the one the USB cable is in)
        // becomes active. The link only reports a key this phone paired with.
        final k64 = base64Encode(key);
        pcKey = key;
        if (activePc != k64) {
          _clearDeck(); // its own Layout comes after the Welcome
          _dropOffer(); // the other PC's: this one has its own file
          activePc = k64;
          lanUrls = _pcFor(k64).urls;
          _watchTheOthers();
        }
        final e = _pcFor(k64);
        if (_pairUrl != null && !e.urls.contains(_pairUrl)) {
          e.urls = [_pairUrl!, ...e.urls];
          lanUrls = e.urls;
        }
        _savePcs();
      case link.LinkEvent_Pairing(:final code, host: final h, :final os, :final fingerprint, path: final p, :final expiresIn):
        _pairDismissed = false;
        pairFailed = null;
        pairing = PairingInfo(code, h, os, fingerprint, p, DateTime.now().add(Duration(seconds: expiresIn)));
      case link.LinkEvent_PairResult(:final ok, :final reason):
        final was = pairing;
        pairBlocked = true; // the link pairs once per ask
        if (ok) {
          pairedWith = was?.host ?? host;
          _offerSetup();
          pairing = null;
          pairFailed = null;
          if (was != null) {
            final e = activePc == null ? null : _pcFor(activePc!);
            if (e != null && (e.name == 'PC' || e.name.isEmpty)) e.name = was.host;
            _savePcs();
          }
          _pairUrl = null; // paired: from now on it's an ordinary known PC
          unawaited(Future.delayed(const Duration(seconds: 3), () {
            pairedWith = null;
            notifyListeners();
          }));
        } else {
          if (_pairDismissed) {
            pairing = null;
          } else {
            pairFailed = reason.isEmpty ? 'Pairing failed' : reason;
            pairing ??= was;
          }
        }
      case link.LinkEvent_Media(:final stream, :final bytes):
        phoneMedia.onDatagram(stream, bytes);
        return; // high rate; no rebuild needed
      case link.LinkEvent_Files() ||
          link.LinkEvent_FileOffer() ||
          link.LinkEvent_FileReceived() ||
          link.LinkEvent_FileDiscard() ||
          link.LinkEvent_FileText():
        files.onEvent(ev);
        return; // the Files sheet listens to `files` itself
    }
    notifyListeners();
  }

  /// Applies a daemon message (as JSON). Used by tests and previews.
  /// Applies a link event (status, reset…). Used by tests.
  @visibleForTesting
  void applyEvent(link.LinkEvent ev) => _onEvent(ev);

  @visibleForTesting
  void applyMessage(Map<String, dynamic> m) {
    _onMessage(m);
    notifyListeners();
  }

  /// AI token ticks (AI tiles listen to this).
  final aiTick = ChangeNotifier();
  String _aiSig = '';
  static String _aiSignature(dynamic body) {
    final sessions = ((body?['sessions'] as List?) ?? const []).cast<Map>();
    final quota = (((body?['usage'] as Map?)?['quota'] as List?) ?? const []).cast<Map>();
    return [
      for (final a in sessions) '${a['id']}|${a['title']}|${a['status']}|${a['detail']}|${a['agents_running']}',
      for (final q in quota) '${q['label']}|${(q['used_pct'] as num?)?.round()}',
    ].join(';');
  }

  /// PC stats ticks (StatTiles listen to this, not to the whole state).
  final statsTick = ChangeNotifier();

  /// Applies a message; false = nothing the deck needs to rebuild for.
  bool _onMessage(Map<String, dynamic> m) {
    final type = m.keys.first;
    final body = m[type];
    switch (type) {
      case 'LinkTrouble':
        // From the link itself, not the PC. '' = nothing wrong (any more);
        // a deck this version can't read stays so until one it can.
        final why = body['why'];
        if (why == 'update_app') {
          updateNeeded = true;
        } else {
          trouble = const {'no_network', 'not_found', 'refused'}.contains(why) ? why as String : '';
        }
      case 'Wake':
        final pc = pcs.where((p) => p.key == activePc).firstOrNull;
        if (pc == null) return false;
        pc.macs = [for (final m in (body['macs'] as List? ?? const [])) '$m'];
        _savePcs();
        return false;
      case 'Welcome':
        trouble = '';
        pairBlocked = true; // connected to the paired PC: the link stops pairing too
        pcSleep.welcomed();
        _evalSleep();
        if (_statsLinked) _syncStats(force: true);
        if (_quotaWatchers > 0) _sendMsg({'WatchQuota': {'on': true}}); // a new session
        if (_vitals != null) unawaited(Future.delayed(const Duration(seconds: 5), sendVitals));
        host = body['host'];
        // The PC's Tailscale address is kept only when learned over USB
        // (the link layer dials it only with remote over Tailscale on).
        final urls = [
          for (final u in body['lan_urls'] as List)
            if (path == LinkPath.usb || path == LinkPath.tether || !isTailnetUrl(u as String)) u as String,
        ];
        if (urls.isNotEmpty) lanUrls = [...urls, ...lanUrls.where((u) => !urls.contains(u))];
        if (activePc != null) {
          final e = _pcFor(activePc!);
          e.name = host ?? e.name;
          e.urls = lanUrls;
        }
        _savePcs();
      case 'Layout':
        layout = DeckLayout.fromJson(body);
        updateNeeded = false;
        _layoutJson = body as Map<String, dynamic>;
        _cacheLayout();
        _syncStatsIfLinked();
      case 'TileState':
        final s = body['state'] as Map<String, dynamic>;
        final v = s.values.first;
        tileStates[body['tile']] = switch (s.keys.first) {
          'On' => v as bool,
          'Value' => (v as num).toDouble(),
          'Card' => Map<String, dynamic>.from(v as Map),
          _ => v.toString(),
        };
      case 'AppUpdate':
        _offer(Map<String, dynamic>.from(body));
      case 'WorldCities':
        final pc = [for (final c in body['cities'] as List) '$c'];
        // First connect after cities moved to the PC: hand it the phone's own.
        if (pc.isEmpty && worldCities.isNotEmpty && _prefs?.getBool('world_cities_on_pc') != true) {
          _sendMsg({'SetWorldCities': {'cities': worldCities}});
        } else {
          setWorldCities(pc, fromPc: true);
        }
        _prefs?.setBool('world_cities_on_pc', true);
      // 'Offline' (1.11–1.12 PCs) is deprecated: the PC no longer has an
      // offline mode, so it's ignored.
      case 'MusicServices':
        musicServices = [for (final m in body as List) Map<String, dynamic>.from(m as Map)];
      case 'Dnd':
        pcDnd = body['on'] as bool?;
      case 'Presence':
        pcSleep.presence('${body['state']}');
        _evalSleep();
      case 'Continuity':
        phoneSync.onCaps(body as Map);
        _sendMsg({'PhoneCan': {'ring': true}});
        return false;
      case 'Ring':
        if (body['on'] == true) {
          PhoneRing.start(host ?? 'Your PC', () => _sendMsg('RingEnded'));
        } else {
          PhoneRing.stop();
        }
        return false;
      case 'NotifControls':
        notifControls = [for (final c in body as List) Map<String, dynamic>.from(c as Map)];
      case 'Speech':
        pcHears = body['ready'] == true;
      case 'Dictated':
        Dictation.fromPc((body['id'] as num).toInt(), body['ok'] == true, '${body['text']}');
        return false;
      case 'PhoneNotifDismiss':
        phoneSync.onDismiss('${body['key']}');
        return false;
      case 'PhoneNotifAction':
        phoneSync.onAction(body as Map);
        return false;
      case 'Clipboard':
        phoneSync.onClipboard('${body['text']}');
        return false;
      case 'Players':
        players = [for (final p in (body['list'] as List)) Map<String, dynamic>.from(p)];
        currentPlayer = body['current'] as String? ?? '';
      case 'NowPlaying':
        final next = body == null ? null : NowPlaying(body);
        final prev = nowPlaying;
        // Only the position moved: keep it (it's extrapolated between
        // updates anyway) without rebuilding everything.
        final seeked = !(next?.playing ?? true) && ((prev?.positionMs ?? 0) - (next?.positionMs ?? 0)).abs() > 1500;
        if (prev != null && next != null && _sameTrackState(prev, next) && !seeked) {
          nowPlaying = next;
          return false;
        }
        if (prev != null && prev.title.isNotEmpty && (next == null || next.title != prev.title || next.artist != prev.artist)) {
          history.removeWhere((h) => h.title == prev.title && h.artist == prev.artist);
          history.add(prev);
          if (history.length > 12) history.removeAt(0);
        }
        nowPlaying = next;
      case 'Audio':
        audio = Audio.fromJson(body);
      case 'Stats':
        stats = body;
        _push(cpuHistory, (body['cpu_pct'] as num).toDouble());
        _push(netHistory, ((body['net_rx_bps'] as num) + (body['net_tx_bps'] as num)).toDouble());
        _push(memHistory, (body['mem_used'] as num) / math.max(1, (body['mem_total'] as num)) * 100);
        // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
        statsTick.notifyListeners();
        return false;
      case 'Focus':
        focusedApp = body == null ? null : body['app'] as String?;
      case 'ShowPage':
        showPageId = body['page'];
        showSeq++;
      case 'MediaStatus':
        phoneMedia.onStatus(body['stream'], body['ok'], body['detail']);
      case 'PcAudioFormat':
        phoneMedia.onPcAudioFormat(body['rate'], body['channels']);
      case 'Ai':
        // Token counts tick constantly while an agent works: only the AI
        // views redraw for that; the deck rebuilds when a session's state
        // or the limits change.
        final sig = _aiSignature(body);
        final quiet = ai != null && sig == _aiSig;
        _aiSig = sig;
        if (quiet) {
          ai = body;
          // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
          aiTick.notifyListeners();
          return false;
        }
        ai = Map<String, dynamic>.from(body);
      case 'Notifications':
        notifications = [for (final n in (body as List).reversed) Map<String, dynamic>.from(n)];
      case 'Notification':
        final n = Map<String, dynamic>.from(body);
        if (!_wantsPcNotif(n)) return false;
        notifications = [n, ...notifications.take(19)];
        if (pcNotifs == 'popup') {
          banner = n;
          bannerSeq++;
        }
      case 'Notes':
        notes = {for (final n in body as List) (n as Map)['id'] as String: Map<String, dynamic>.from(n)};
      case 'AiDetail':
        aiDetails = {...aiDetails, body['id'] as String: Map<String, dynamic>.from(body)};
      case 'Weather':
        weather = body == null ? null : Map<String, dynamic>.from(body);
      case 'Feed':
        feeds = {...feeds, body['id'] as String: Map<String, dynamic>.from(body['feed'])};
      case 'Logs':
        logs = {
          ...logs,
          body['source'] as String: (
            title: body['title'] as String? ?? '',
            lines: [for (final l in (body['lines'] as List? ?? const [])) '$l'],
          ),
        };
        // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
        logsTick.notifyListeners();
        return false; // only the open log sheet redraws
      case 'Catalog':
        catalog = [for (final c in body as List) CatalogEntry.fromJson(c)];
      case 'MediaExtras':
        shuffle = body['shuffle'] as bool?;
        repeat = (body['repeat'] as num?)?.toInt();
        liked = body['liked'] as bool?;
      case 'Lyrics':
        lyricsKey = body['key'] as String?;
        lyricsSynced = body['synced'] == true;
        lyrics = [for (final l in body['lines'] as List) Map<String, dynamic>.from(l)];
      case 'Levels':
        levels.value = [for (final b in body['bands'] as List) (b as num) / 255];
        return false;
      case 'AgentAsks':
        // Newer PCs follow it with AgentQueue, which says more.
        if (!_richAsks) _takeAsks([for (final a in body as List) Map<String, dynamic>.from(a)]);
      case 'AgentProfiles':
        // Comes just before AgentQueue: session id → Claude Code profile.
        final theirs = {for (final a in agentAsks) if (askPc('${a['id']}').isNotEmpty) '${a['session']}'};
        agentProfiles = {
          for (final e in agentProfiles.entries) if (theirs.contains(e.key)) e.key: e.value,
          for (final e in (body['sessions'] as Map).entries) e.key as String: '${e.value}',
        };
      case 'AgentQueue':
        _richAsks = true;
        for (final e in body['ended'] as List? ?? const []) {
          askEnds[e['id'] as String] = Map<String, dynamic>.from(e);
        }
        // Each card reads flat: the ask's fields next to the extras.
        _takeAsks([
          for (final x in body['asks'] as List)
            {...Map<String, dynamic>.from(x['ask'] as Map), ...Map<String, dynamic>.from(x as Map)..remove('ask')},
        ]);
      case 'AgentSteps':
        _takeSteps(body as List);
      case 'AgentNotices':
        _takeNotices(body as List);
      case 'AgentInTerminal':
        // Comes just before AgentQueue: those cards are read-only now.
        askInTerminal = {...askInTerminal.where((id) => askPc(id).isNotEmpty), for (final id in body as List) '$id'};
      case 'AiSteering':
        steering = Map<String, dynamic>.from(body);
      case 'AiSteered':
        _steers.remove('${body['id']}')?.complete((body['ok'] == true, '${body['text']}'));
        return false;
      case 'AskRoutes':
        askRoute = '${body['route']}';
        askRouteProfiles = [for (final p in body['profiles'] as List) ('${(p as List)[0]}', '${p[1]}')];
      case 'PageParents':
        pageParents = {for (final l in body['links'] as List) (l as List)[0] as String: l[1] as String};
        _cacheLayout();
      case 'Forecast':
        forecast = Map<String, dynamic>.from(body);
      case 'Unsupported':
        unsupported = {for (final c in (body['catalog'] as List)) c as String};
      case 'Hardware':
        final wasLite = pcLite;
        hardware = Map<String, dynamic>.from(body);
        if (pcLite != wasLite) applyFrameRate(wantedRate);
        // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
        statsTick.notifyListeners();
        return wasLite != pcLite;
      case 'Sensors':
        sensors = Map<String, dynamic>.from(body);
        final temps = ((body['temps'] as List?) ?? const []).cast<Map>();
        final cpu = temps.where((t) => t['group'] == 'cpu').map((t) => (t['value'] as num).toDouble());
        if (cpu.isNotEmpty) _push(cpuTempHistory, cpu.reduce(math.max));
        final g = body['gpu'] as Map?;
        final gv = (g?['load_pct'] ?? g?['temp_c'] ?? g?['mhz']) as num?;
        if (gv != null) _push(gpuHistory, gv.toDouble());
        // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
        statsTick.notifyListeners();
        return false;
      case 'EditRejected':
        lastError = body['reason'];
        errorSeq++;
        if (_stepPending && undoSteps > 0) undoSteps--;
        _stepPending = false;
      case 'Toast':
        lastToast = body['text'];
        toastSeq++;
    }
    return true;
  }

  static bool _sameTrackState(NowPlaying a, NowPlaying b) =>
      a.title == b.title && a.artist == b.artist && a.playing == b.playing && a.artKey == b.artKey && a.lengthMs == b.lengthMs && a.json['player'] == b.json['player'];

  static void _push(List<double> l, double v) {
    l.add(v);
    if (l.length > 60) l.removeAt(0);
  }

  // ---- input --------------------------------------------------------------

  /// Tests capture presses here ("press:id" / "release:id").
  void Function(String)? pressSink;
  /// False: refused, so there is nothing to [release].
  bool press(String tile) {
    if (refused()) return false;
    pressSink != null ? pressSink!('press:$tile') : link.press(tile: tile);
    return true;
  }

  /// Always sent: a press that got through must never stay held.
  void release(String tile) => pressSink != null ? pressSink!('release:$tile') : link.release(tile: tile);
  void slider(String tile, double v) {
    if (refused()) return;
    tileStates[tile] = v; // optimistic
    pressSink != null ? pressSink!('slider:$tile') : link.slider(tile: tile, value: v);
    notifyListeners();
  }

  /// Open media players on the PC (ask with [requestPlayers]).
  List<Map<String, dynamic>> players = [];
  String currentPlayer = '';
  void _sendMsg(Object msg) => pressSink != null ? pressSink!('msg:${jsonEncode(msg)}') : link.sendMessage(json: jsonEncode(msg));
  void requestPlayers() => _sendMsg('Players');
  void selectPlayer(String id) {
    if (refused()) return;
    currentPlayer = id;
    notifyListeners();
    _sendMsg({'MediaSelect': {'player': id}});
  }

  /// Make an output (`out:…`) or input (`in:…`) the PC's default.
  void setDefaultAudio(String target) {
    if (!refused()) _sendMsg({'SetDefaultAudio': {'target': target}});
  }

  void media(String cmd) {
    if (refused()) return;
    pressSink != null ? pressSink!('media:$cmd') : link.media(cmd: cmd);
  }

  // ---- editing (daemon applies, saves and echoes the new layout) -------------

  void setEditing(bool on) {
    if (on == editing) return;
    // The layout lives on the PC: nothing to edit without it.
    if (on && refused()) return;
    editing = on;
    if (on) {
      // A fresh history for this edit session (kept on the PC).
      _send(jsonEncode('BeginEdit'));
      undoSteps = 0;
      redoSteps = 0;
    }
    notifyListeners();
  }

  /// Edit mode: how many changes can be undone / redone (this session).
  int undoSteps = 0, redoSteps = 0;

  void undo() {
    if (undoSteps == 0) return;
    _send(jsonEncode('Undo'));
    _stepPending = false;
    undoSteps--;
    redoSteps++;
    notifyListeners();
  }

  void redo() {
    if (redoSteps == 0) return;
    _send(jsonEncode('Redo'));
    _stepPending = false;
    redoSteps--;
    undoSteps++;
    notifyListeners();
  }

  /// Tests capture layout edits here instead of sending them.
  void Function(String json)? editSink;
  void _send(String json) => editSink != null ? editSink!(json) : link.edit(json: json);
  /// Edits made inside [batch] go to the PC as one change (one undo step).
  /// [join]: they finish the change before them (no step of their own),
  /// e.g. a widget carried onto the screen just made for it.
  List<Object>? _batch;
  void batch(void Function() edits, {bool join = false}) {
    final outer = _batch == null;
    _batch ??= [];
    edits();
    if (!outer) return;
    final ops = _batch!;
    _batch = null;
    if (ops.isEmpty) return;
    if (join) return _edit({'Join': {'edits': ops}}, join: true);
    if (ops.length == 1) return _edit(ops.first);
    _edit({'Batch': {'edits': ops}});
  }

  /// The last edit sent made an undo step here (the PC refusing it takes
  /// that step back: it only keeps changes that happened).
  bool _stepPending = false;

  void _edit(Object op, {bool join = false}) {
    if (refused()) return;
    if (_batch != null) {
      _batch!.add(op);
      return;
    }
    _send(jsonEncode(op));
    _stepPending = false;
    if (editing && (!join || undoSteps == 0)) {
      undoSteps++;
      redoSteps = 0;
      _stepPending = true;
    }
  }

  /// Commits new positions for tiles on [page] (already applied locally).
  void place(String page, List<TileDef> tiles) {
    _edit({
      'Place': {
        'page': page,
        'tiles': [for (final t in tiles) {'tile': t.id, 'x': t.x, 'y': t.y, 'w': t.w, 'h': t.h}],
      },
    });
    notifyListeners();
  }

  void addControl(String page, String catalogId, {(int, int)? at}) =>
      _edit({'Add': {'page': page, 'catalog': catalogId, 'at': at == null ? null : [at.$1, at.$2]}});

  /// Adds a widget at exactly (x, y) with size w×h (cells already free).
  void addControlAt(String page, String catalogId, int x, int y, int w, int h) =>
      _edit({'AddAt': {'page': page, 'catalog': catalogId, 'x': x, 'y': y, 'w': w, 'h': h}});

  void removeTile(String page, String tile) {
    layout?.pages.where((p) => p.id == page).forEach((p) => p.tiles.removeWhere((t) => t.id == tile));
    _edit({'Remove': {'tile': tile}});
    notifyListeners();
  }

  void addPage(String name) => _edit({'AddPage': {'name': name}});
  void addPageBelow(String name, String parent) => _edit({'AddPageBelow': {'name': name, 'parent': parent}});

  /// Sub-page id → the screen it sits under.
  Map<String, String> pageParents = {};

  /// The pages under [pageId] (in layout order).
  List<PageDef> subPages(String pageId) => [for (final p in layout?.pages ?? const <PageDef>[]) if (pageParents[p.id] == pageId) p];

  /// A page that's someone's sub-page (and that someone exists).
  bool isSubPage(String pageId) {
    final parent = pageParents[pageId];
    return parent != null && (layout?.pages.any((p) => p.id == parent) ?? false);
  }
  void removePage(String page) => _edit({'RemovePage': {'page': page}});
  void undoRemove() => _edit('UndoRemove'); // a change of its own on the PC
  void moveTileToPage(String tile, String page) => _edit({'MoveToPage': {'tile': tile, 'page': page}});
  void setTileView(String tile, String view) => _edit({'SetView': {'tile': tile, 'view': view}});
  void setTileLabel(String tile, String label) => _edit({'SetLabel': {'tile': tile, 'label': label}});

  void renamePage(String page, String name) => _edit({'RenamePage': {'page': page, 'name': name}});
  void requestAiDetail(String session) => pressSink != null
      ? pressSink!('ai:$session')
      : link.sendMessage(json: jsonEncode({'AiDetail': {'session': session}}));

  /// What the PC lets this phone do with AI sessions (AiSteering); null: a
  /// PC that doesn't know this.
  Map<String, dynamic>? steering;
  List<Map> get steerProjects => steering?['on'] == true ? ((steering?['projects'] as List?) ?? const []).cast<Map>() : const [];
  Map? steerTarget(String session) =>
      steering?['on'] == true ? ((steering?['sessions'] as List?) ?? const []).cast<Map>().where((s) => s['id'] == session).firstOrNull : null;

  final Map<String, Completer<(bool, String)>> _steers = {};

  /// How long the PC may take (starting Claude Code included).
  static const steerWait = Duration(seconds: 45);

  /// Asks the PC to `send` to / `stop` a session, or `start` a task in a
  /// project. Whether it did, and what it said. Never sent again by itself.
  Future<(bool, String)> aiSteer(String op, String target, String text) async {
    if (refused()) return (false, 'Not connected to the PC.');
    final id = '${DateTime.now().microsecondsSinceEpoch}-${math.Random().nextInt(1 << 32)}';
    final done = _steers[id] = Completer();
    _sendMsg({'AiSteer': {'id': id, 'op': op, 'target': target, 'text': text}});
    try {
      return await done.future.timeout(steerWait);
    } on TimeoutException {
      return (false, 'The PC didn’t answer. Check there before you send it again.');
    } finally {
      _steers.remove(id);
    }
  }

  void feedTap(String feed, String tap) {
    if (refused()) return;
    pressSink != null ? pressSink!('feed:$feed:$tap') : link.sendMessage(json: jsonEncode({'FeedTap': {'feed': feed, 'tap': tap}}));
  }

  void noteOp(Map<String, dynamic> op) {
    if (!refused()) link.sendMessage(json: jsonEncode({'Note': op}));
  }

  /// Ask for a dev task's / container's / service's log; `follow` keeps
  /// it updating until [stopLogs].
  void requestLogs(String source, {bool follow = true}) => _sendMsg({'Logs': {'source': source, 'follow': follow}});
  void stopLogs() => _sendMsg({'Logs': {'source': '', 'follow': false}});

  void setPageApps(String page, List<String> apps) => _edit({
    'SetPageApps': {'page': page, 'apps': apps},
  });
  void movePage(String page, int index) => _edit({'MovePage': {'page': page, 'index': index}});
  void setVolume(String target, double v) {
    if (refused()) return;
    pressSink != null ? pressSink!('volume:$target') : link.setVolume(target: target, volume: v);
  }

  /// [release]: the end of a hold (push to talk), sent whatever the link does.
  void setMute(String target, bool mute, {bool release = false}) {
    if (!release && refused()) return;
    pressSink != null ? pressSink!('mute:$target:$mute') : link.setMute(target: target, mute: mute);
  }
}
