// File sharing with the PC: photos, videos, files, texts and links both
// ways, over whatever link is up. The transfers run in Rust (mira_xfer:
// chunked on the link's low-priority lane, SHA-256 checked, resumed after
// a drop); this keeps the list for the UI, opens what's sent (photo
// picker, file picker, the share sheet) and makes room for what arrives
// (MediaStore: Pictures/Mira, Movies/Mira, Download/Mira). No storage
// permission is needed for any of it.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'src/rust/api/client.dart' as link;

/// One transfer, as the Rust side lists it (`mira_xfer::Transfer`).
class Xfer {
  Xfer({
    required this.id,
    required this.outgoing,
    required this.name,
    required this.size,
    required this.mime,
    required this.done,
    required this.status,
    this.note = '',
    this.path = '',
    this.text,
    this.at = 0,
    this.rate = 0,
  });

  factory Xfer.fromJson(Map m) => Xfer(
    id: (m['id'] as num?)?.toInt() ?? 0,
    outgoing: m['outgoing'] == true,
    name: m['name'] as String? ?? '',
    size: (m['size'] as num?)?.toInt() ?? 0,
    mime: m['mime'] as String? ?? '',
    done: (m['done'] as num?)?.toInt() ?? 0,
    status: m['status'] as String? ?? 'waiting',
    note: m['note'] as String? ?? '',
    path: m['path'] as String? ?? '',
    text: m['text'] as String?,
    at: (m['at'] as num?)?.toInt() ?? 0,
    rate: (m['rate'] as num?)?.toInt() ?? 0,
  );

  final int id, size, done, at, rate;
  final bool outgoing;
  final String name, mime, status, note, path;
  final String? text;

  bool get finished => status == 'done' || status == 'failed' || status == 'cancelled';
  bool get active => status == 'active';
  double get progress => size <= 0 ? (finished ? 1 : 0) : (done / size).clamp(0, 1);
  bool get isImage => mime.startsWith('image/');
  bool get isVideo => mime.startsWith('video/');
}

/// A file the PC offers while "Ask before accepting" is on.
class FileOffer {
  const FileOffer(this.id, this.name, this.size, this.mime);
  final int id, size;
  final String name, mime;
}

/// 2.4 MB, 812 KB, 3 GB.
String humanSize(int n) {
  if (n >= 1 << 30) return '${(n / (1 << 30)).toStringAsFixed(n % (1 << 30) == 0 ? 0 : 1)} GB';
  if (n >= 1 << 20) return '${(n / (1 << 20)).toStringAsFixed(1)} MB';
  if (n >= 1024) return '${(n / 1024).round()} KB';
  return '$n B';
}

/// What a row says under the name.
String statusLine(Xfer t, String pc) {
  final dir = t.outgoing ? 'to' : 'from';
  if (t.text != null) return t.outgoing ? (t.finished ? 'Sent to $pc' : 'Waiting for $pc') : 'From $pc';
  return switch (t.status) {
    'queued' => 'Queued · ${humanSize(t.size)}',
    'waiting' => t.note.isNotEmpty ? t.note : 'Waiting for $pc',
    'asking' => 'Waiting for you to accept · ${humanSize(t.size)}',
    'active' => '${(t.progress * 100).floor()}% of ${humanSize(t.size)}${t.rate > 0 ? ' · ${humanSize(t.rate)}/s' : ''}',
    'done' => t.outgoing ? 'Sent to $pc · ${humanSize(t.size)}' : 'Saved · ${humanSize(t.size)}',
    'cancelled' => t.note.isNotEmpty ? t.note : 'Cancelled',
    _ => t.note.isNotEmpty ? t.note : 'Not sent $dir $pc',
  };
}

/// The native and Rust calls (swapped for a fake in tests).
class FilesBackend {
  static const _ch = MethodChannel('mira/files');

  Future<List<Map>> pickMedia() async => ((await _ch.invokeMethod<List>('pickMedia')) ?? const []).cast<Map>();
  Future<List<Map>> pickFiles() async => ((await _ch.invokeMethod<List>('pickFiles')) ?? const []).cast<Map>();
  Future<List<Map>> takeShared() async => ((await _ch.invokeMethod<List>('takeShared')) ?? const []).cast<Map>();

  /// Shares that arrive while the app runs.
  void onShared(void Function(List<Map>) f) => _ch.setMethodCallHandler((call) async {
    if (call.method == 'shared' && call.arguments is List) f((call.arguments as List).cast<Map>());
    return null;
  });

  /// A place for a file from the PC: {fd, uri}. Throws with the reason.
  Future<Map> create(String name, String mime, int size) async =>
      (await _ch.invokeMethod<Map>('create', {'name': name, 'mime': mime, 'size': size}))!;
  Future<void> publish(String uri, String name, String mime, String from) =>
      _ch.invokeMethod('publish', {'uri': uri, 'name': name, 'mime': mime, 'from': from});
  Future<void> discard(String uri) => _ch.invokeMethod('discard', {'uri': uri});
  Future<bool> open(String uri, String mime) async => await _ch.invokeMethod<bool>('open', {'uri': uri, 'mime': mime}) ?? false;
  Future<bool> share(String uri, String mime) async => await _ch.invokeMethod<bool>('share', {'uri': uri, 'mime': mime}) ?? false;

  int send(int fd, String name, int size, String mime, String path, String? cleanup) =>
      link.filesSend(fd: fd, name: name, size: size, mime: mime, path: path, cleanup: cleanup);
  int sendText(String text) => link.filesSendText(text: text);
  void accept(int id, int fd, String path) => link.filesAccept(id: id, fd: fd, path: path);
  void decline(int id, String reason) => link.filesDecline(id: id, reason: reason);
  void cancel(int id) => link.filesCancel(id: id);
  void clear() => link.filesClear();
  String snapshot() => link.filesSnapshot();
}

class FileShare extends ChangeNotifier {
  FileShare({FilesBackend? backend}) : _b = backend;
  FilesBackend? _b;
  FilesBackend get backend => _b ??= FilesBackend();

  /// The PC is connected and takes files.
  bool ready = false;
  List<Xfer> transfers = const [];
  final List<FileOffer> offers = [];

  /// "Ask before accepting files from the PC" (off: they just arrive).
  bool askFirst = false;

  /// What notes and notifications call the PC.
  String pcName = 'PC';

  /// A short message for the user (DeckState shows it as a toast).
  void Function(String message)? toast;

  /// Something wants the Files sheet on screen (an offer to answer, a share).
  VoidCallback? wantSheet;

  SharedPreferences? _prefs;
  bool _started = false;

  Future<void> init(SharedPreferences prefs) async {
    _prefs = prefs;
    askFirst = prefs.getBool('files_ask') ?? false;
    if (_started) return;
    _started = true;
    try {
      backend.onShared(_shared);
      final waiting = await backend.takeShared();
      if (waiting.isNotEmpty) _shared(waiting);
      apply(backend.snapshot());
    } catch (_) {
      // No native side (tests, desktop preview).
    }
  }

  Future<void> setAskFirst(bool on) async {
    askFirst = on;
    await _prefs?.setBool('files_ask', on);
    notifyListeners();
  }

  /// The Rust side's list (JSON of `mira_xfer::Snapshot`).
  void apply(String json) {
    if (json.isEmpty) return;
    final m = jsonDecode(json) as Map;
    ready = m['ready'] == true;
    transfers = ((m['transfers'] as List?) ?? const []).cast<Map>().map(Xfer.fromJson).toList();
    final asking = {for (final t in transfers) if (!t.outgoing && t.status == 'asking') t.id};
    offers.removeWhere((o) => !asking.contains(o.id));
    notifyListeners();
  }

  /// File events from the link. True if it was one.
  bool onEvent(link.LinkEvent ev) {
    switch (ev) {
      case link.LinkEvent_Files(:final json):
        apply(json);
      case link.LinkEvent_FileOffer(:final id, :final name, :final size, :final mime):
        final o = FileOffer(id, name, size, mime);
        if (askFirst) {
          offers.add(o);
          notifyListeners();
          wantSheet?.call();
        } else {
          unawaited(accept(o));
        }
      case link.LinkEvent_FileReceived(:final name, :final mime, :final path):
        unawaited(backend.publish(path, name, mime, pcName).catchError((_) {}));
        toast?.call('${mime.startsWith('image/') ? 'Photo' : mime.startsWith('video/') ? 'Video' : 'File'} from $pcName: $name');
      case link.LinkEvent_FileDiscard(:final path):
        if (path.isNotEmpty) unawaited(backend.discard(path).catchError((_) {}));
      case link.LinkEvent_FileText(:final text):
        unawaited(Clipboard.setData(ClipboardData(text: text)));
        toast?.call('Text from $pcName copied');
      default:
        return false;
    }
    return true;
  }

  /// Accepts a file from the PC: a pending item in MediaStore, written by
  /// the Rust side, published once it's verified.
  Future<void> accept(FileOffer o) async {
    offers.removeWhere((x) => x.id == o.id);
    notifyListeners();
    try {
      final m = await backend.create(o.name, o.mime, o.size);
      backend.accept(o.id, (m['fd'] as num).toInt(), m['uri'] as String);
    } on PlatformException catch (e) {
      backend.decline(o.id, e.message ?? "The phone couldn't save it");
      toast?.call(e.message ?? "Couldn't save ${o.name}");
    } catch (_) {
      backend.decline(o.id, "The phone couldn't save it");
    }
  }

  void decline(FileOffer o) {
    offers.removeWhere((x) => x.id == o.id);
    backend.decline(o.id, 'Declined on the phone');
    notifyListeners();
  }

  /// Photos and videos (Android's photo picker). Returns how many.
  Future<int> pickMedia() async => _send(await backend.pickMedia().catchError((_) => const <Map>[]));

  /// Any files (the system file picker).
  Future<int> pickFiles() async => _send(await backend.pickFiles().catchError((_) => const <Map>[]));

  /// A text or link (e.g. the clipboard).
  void sendText(String text) {
    if (text.trim().isEmpty) return;
    backend.sendText(text.trim());
  }

  void _shared(List<Map> items) {
    if (_send(items) > 0) {
      toast?.call(ready ? 'Sending to $pcName…' : 'Waiting for $pcName: it goes when the PC is connected');
      wantSheet?.call();
    }
  }

  int _send(List<Map> items) {
    var n = 0;
    for (final it in items) {
      final text = it['text'] as String?;
      if (text != null) {
        sendText(text);
        n++;
        continue;
      }
      final fd = (it['fd'] as num?)?.toInt() ?? -1;
      if (fd < 0) continue;
      final id = backend.send(
        fd,
        it['name'] as String? ?? 'file',
        (it['size'] as num?)?.toInt() ?? 0,
        it['mime'] as String? ?? 'application/octet-stream',
        it['path'] as String? ?? '',
        it['cleanup'] as String?,
      );
      if (id >= 0) n++;
    }
    return n;
  }

  void cancel(Xfer t) => backend.cancel(t.id);
  void clear() => backend.clear();
  Future<void> open(Xfer t) async {
    if (!await backend.open(t.path, t.mime).catchError((_) => false)) toast?.call("Can't open ${t.name} here");
  }

  Future<void> share(Xfer t) async {
    await backend.share(t.path, t.mime).catchError((_) => false);
  }
}
