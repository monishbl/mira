import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'src/rust/api/client.dart' as link;

const kStreamMic = 1, kStreamCamera = 2, kStreamPcAudio = 3;

/// One of the phone's cameras ("Ultra-wide 0.5×", "Main 1×", "Front").
class CameraLens {
  const CameraLens({required this.id, required this.label, required this.facing});
  final String id, label;

  /// front, back or external.
  final String facing;

  factory CameraLens.fromMap(Map m) =>
      CameraLens(id: m['id'] as String, label: m['label'] as String? ?? '', facing: m['facing'] as String? ?? 'back');

  /// The short name on a chip: the zoom for back lenses ("0.5×"), else the name.
  String get short {
    final x = RegExp(r'(\d+(?:\.\d+)?×)').firstMatch(label);
    return x != null ? x.group(1)! : label;
  }
}

/// One phone input the PC's mic can come from.
class MicInput {
  const MicInput({required this.id, required this.label, required this.kind});
  final String id, label;

  /// builtin, wired, usb or bt.
  final String kind;

  factory MicInput.fromMap(Map m) =>
      MicInput(id: m['id'] as String, label: m['label'] as String? ?? '', kind: m['kind'] as String? ?? 'builtin');
}

/// The live camera picture on a Flutter texture, and how to turn it upright.
class CameraPreview {
  const CameraPreview({required this.texture, this.width = 640, this.height = 360, this.turns = 0, this.mirror = false});
  final int texture, width, height, turns;
  final bool mirror;

  CameraPreview merge(Map m) => CameraPreview(
    texture: (m['texture'] as num?)?.toInt() ?? texture,
    width: (m['width'] as num?)?.toInt() ?? width,
    height: (m['height'] as num?)?.toInt() ?? height,
    turns: (m['turns'] as num?)?.toInt() ?? turns,
    mirror: m['mirror'] as bool? ?? mirror,
  );
}

/// Phone mic / camera to the PC and PC audio to the phone. Native capture
/// and playback live in MediaPlugin.kt; data rides the Rust link as
/// datagrams so it follows USB↔Wi-Fi failover.
class MediaController extends ChangeNotifier {
  final _ch = const MethodChannel('mira/media');
  final _out = const EventChannel('mira/media/out');
  StreamSubscription<dynamic>? _sub;

  bool mic = false, camera = false, pcAudio = false;

  /// Where the PC put it, or why it failed.
  String? micDetail, cameraDetail;
  void Function(String message)? onError;

  /// Android said no to 'microphone' or 'camera' (the shell offers its settings).
  void Function(String what)? onDenied;

  /// Turned down the last time it was asked for (its sheet says so).
  bool micDenied = false, cameraDenied = false;

  void _failed(PlatformException e, {required bool camera}) {
    final denied = e.code == 'permission';
    camera ? cameraDenied = denied : micDenied = denied;
    if (denied) {
      onDenied?.call(camera ? 'camera' : 'microphone');
    } else {
      onError?.call('${camera ? 'Camera' : 'Microphone'}: ${e.message}');
    }
  }

  /// Messages to the PC (tests swap this out; the app sends over the link).
  @visibleForTesting
  void Function(Map<String, dynamic> msg) send = _linkSend;
  static void _linkSend(Map<String, dynamic> msg) => link.sendMessage(json: jsonEncode(msg));

  // ---- cameras -----------------------------------------------------------------

  /// Every usable camera (a switcher shows only when there's more than one).
  List<CameraLens> lenses = const [];

  /// The picked lens (remembered); null = the phone's front camera.
  String? lens;

  /// Phone held upright: send the whole picture with black bars at the
  /// sides (true) instead of cropping it to fill the PC's 16:9 (remembered).
  bool cameraFit = false;

  /// The live picture while the camera runs (null when off or unsupported).
  CameraPreview? preview;

  /// Shown on the camera tile right now.
  bool previewVisible = false;
  Timer? _previewOff;
  int _previewHolds = 0;

  static const previewFor = Duration(seconds: 5);

  /// The lens in use (or that will be): the pick, else the front camera.
  CameraLens? get currentLens {
    for (final l in lenses) {
      if (l.id == lens) return l;
    }
    for (final l in lenses) {
      if (l.facing == 'front') return l;
    }
    return lenses.isEmpty ? null : lenses.first;
  }

  // ---- mic inputs --------------------------------------------------------------

  /// Inputs present now (the phone mic, a headset…).
  List<MicInput> micInputs = const [];

  /// The picked input (remembered); used whenever it's plugged in.
  String micSource = 'builtin';

  /// What the mic records from now: the pick, or the phone mic when it's gone.
  String get micActive => micInputs.any((i) => i.id == micSource) ? micSource : 'builtin';

  MicInput? get micActiveInput {
    for (final i in micInputs) {
      if (i.id == micActive) return i;
    }
    return null;
  }

  SharedPreferences? _prefs;

  void init() {
    _sub ??= _out.receiveBroadcastStream().listen(_onEvent);
    _loadDevices();
  }

  void _onEvent(dynamic e) {
    final m = e as Map;
    switch (m['event']) {
      case 'micInputs':
        micInputs = [for (final i in (m['inputs'] as List? ?? const [])) MicInput.fromMap(i as Map)];
        notifyListeners();
        return;
      case 'preview':
        final info = m['info'];
        if (camera && preview != null && info is Map) {
          preview = preview!.merge(info);
          notifyListeners();
        }
        return;
    }
    // A call took the mic/camera, or gave it back: say so.
    if (m['status'] != null) {
      if (m['status'] == 'mic') micDetail = m['text'] as String?;
      if (m['status'] == 'camera') cameraDetail = m['text'] as String?;
      onError?.call(m['text'] as String);
      notifyListeners();
      return;
    }
    link.sendMedia(stream: m['stream'] as int, data: m['data'] as Uint8List);
  }

  Future<void> _loadDevices() async {
    try {
      _prefs = await SharedPreferences.getInstance();
      lens = _prefs?.getString('camera_lens');
      cameraFit = _prefs?.getBool('camera_fit') ?? false;
      micSource = _prefs?.getString('mic_source') ?? 'builtin';
    } catch (_) {}
    try {
      final cams = await _ch.invokeMethod<List>('listCameras');
      lenses = [for (final c in cams ?? const []) CameraLens.fromMap(c as Map)];
      final ins = await _ch.invokeMethod<Map>('listMicInputs');
      micInputs = [for (final i in (ins?['inputs'] as List? ?? const [])) MicInput.fromMap(i as Map)];
    } catch (_) {
      // No native side (tests) or an old phone: no pickers.
    }
    notifyListeners();
  }

  Future<void> toggleMic() async {
    if (mic) {
      mic = false;
      await _ch.invokeMethod('stopMic');
      send({'MediaClose': {'stream': kStreamMic}});
    } else {
      send({
        'MediaOpen': {
          'stream': kStreamMic,
          'kind': {'Mic': {'rate': 48000, 'channels': 1}},
        },
      });
      try {
        await _ch.invokeMethod('startMic', {'rate': 48000, 'source': micSource});
        mic = true;
        micDenied = false;
      } on PlatformException catch (e) {
        send({'MediaClose': {'stream': kStreamMic}});
        _failed(e, camera: false);
      }
    }
    notifyListeners();
  }

  /// Record from [id] (live if the mic is on); remembered for next time.
  Future<void> setMicSource(String id) async {
    if (micSource == id) return;
    micSource = id;
    notifyListeners();
    await _prefs?.setString('mic_source', id);
    try {
      await _ch.invokeMethod('setMicSource', {'source': id});
    } catch (_) {}
  }

  Future<void> toggleCamera() async {
    if (camera) {
      camera = false;
      _hidePreviewNow();
      preview = null;
      await _ch.invokeMethod('stopCamera');
      send({'MediaClose': {'stream': kStreamCamera}});
    } else {
      send({
        'MediaOpen': {
          'stream': kStreamCamera,
          'kind': {'Camera': {'width': 1280, 'height': 720, 'fps': 30}},
        },
      });
      try {
        final r = await _ch.invokeMethod('startCamera', {'width': 1280, 'height': 720, 'fps': 30, 'front': true, 'lens': lens, 'fit': cameraFit});
        camera = true;
        cameraDenied = false;
        final tex = r is Map ? (r['texture'] as num?)?.toInt() ?? -1 : -1;
        preview = tex >= 0 ? CameraPreview(texture: tex) : null;
        showPreview();
      } on PlatformException catch (e) {
        send({'MediaClose': {'stream': kStreamCamera}});
        _failed(e, camera: true);
      }
    }
    notifyListeners();
  }

  /// Use [id] (live while streaming: the PC's webcam keeps going); remembered.
  Future<void> setLens(String id) async {
    if (lens == id && currentLens?.id == id) return;
    lens = id;
    notifyListeners();
    await _prefs?.setString('camera_lens', id);
    if (camera) {
      try {
        await _ch.invokeMethod('switchCamera', {'lens': id});
      } catch (_) {}
      showPreview();
    }
  }

  /// Whole picture (black bars) vs. cropped when the phone is upright; live, remembered.
  Future<void> setCameraFit(bool fit) async {
    if (cameraFit == fit) return;
    cameraFit = fit;
    notifyListeners();
    await _prefs?.setBool('camera_fit', fit);
    if (camera) {
      try {
        await _ch.invokeMethod('setCameraFit', {'fit': fit});
      } catch (_) {}
    }
  }

  /// Show the live picture on the tile for [previewFor], then the plain tile.
  void showPreview() {
    if (!camera || preview == null) return;
    _previewOff?.cancel();
    if (_previewHolds == 0) _previewOff = Timer(previewFor, _hidePreview);
    if (!previewVisible) {
      previewVisible = true;
      _setNativePreview(true);
      notifyListeners();
    }
  }

  /// Keep the picture on while something shows it (the camera sheet).
  void holdPreview(bool hold) {
    _previewHolds = (_previewHolds + (hold ? 1 : -1)).clamp(0, 99);
    if (hold) {
      _previewOff?.cancel();
      showPreview();
    } else if (_previewHolds == 0 && previewVisible) {
      _previewOff?.cancel();
      _previewOff = Timer(const Duration(milliseconds: 600), _hidePreview);
    }
  }

  void _hidePreview() {
    if (_previewHolds > 0) return;
    _hidePreviewNow();
    notifyListeners();
  }

  void _hidePreviewNow() {
    _previewOff?.cancel();
    if (!previewVisible) return;
    previewVisible = false;
    if (camera) _setNativePreview(false);
  }

  Future<void> _setNativePreview(bool on) async {
    try {
      final info = await _ch.invokeMethod('setPreview', {'on': on});
      if (on && info is Map && preview != null) {
        preview = preview!.merge(info);
        notifyListeners();
      }
    } catch (_) {}
  }

  void togglePcAudio() {
    pcAudio = !pcAudio;
    send({'PcAudio': {'on': pcAudio}});
    if (!pcAudio) _ch.invokeMethod('stopPlayback');
    notifyListeners();
  }

  // ---- from the PC ------------------------------------------------------------

  void onStatus(int stream, bool ok, String detail) {
    if (stream == kStreamMic) micDetail = detail;
    if (stream == kStreamCamera) cameraDetail = detail;
    if (!ok) {
      onError?.call(detail);
      if (stream == kStreamMic && mic) toggleMic();
      if (stream == kStreamCamera && camera) toggleCamera();
      if (stream == kStreamPcAudio && pcAudio) togglePcAudio();
    }
    notifyListeners();
  }

  void onPcAudioFormat(int rate, int channels) =>
      _ch.invokeMethod('startPlayback', {'rate': rate, 'channels': channels});

  void onDatagram(int stream, Uint8List bytes) {
    if (stream == kStreamPcAudio && pcAudio) _ch.invokeMethod('play', {'data': bytes});
  }

  /// After a USB/Wi-Fi switch the PC's decoder needs a fresh key frame.
  void onPathChanged() {
    if (camera) _ch.invokeMethod('keyFrame');
  }

  /// A new session (old one expired): reopen whatever was streaming.
  void onReset() {
    if (mic) {
      send({
        'MediaOpen': {
          'stream': kStreamMic,
          'kind': {'Mic': {'rate': 48000, 'channels': 1}},
        },
      });
    }
    if (camera) {
      send({
        'MediaOpen': {
          'stream': kStreamCamera,
          'kind': {'Camera': {'width': 1280, 'height': 720, 'fps': 30}},
        },
      });
      _ch.invokeMethod('keyFrame');
    }
    if (pcAudio) send({'PcAudio': {'on': true}});
  }

  @override
  void dispose() {
    _previewOff?.cancel();
    _sub?.cancel();
    super.dispose();
  }
}
