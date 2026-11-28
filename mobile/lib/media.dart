import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'src/rust/api/client.dart' as link;

const kStreamMic = 1, kStreamCamera = 2, kStreamPcAudio = 3;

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

  void init() {
    _sub ??= _out.receiveBroadcastStream().listen((e) {
      final m = e as Map;
      // A call took the mic/camera, or gave it back: say so.
      if (m['status'] != null) {
        if (m['status'] == 'mic') micDetail = m['text'] as String?;
        if (m['status'] == 'camera') cameraDetail = m['text'] as String?;
        onError?.call(m['text'] as String);
        notifyListeners();
        return;
      }
      link.sendMedia(stream: m['stream'] as int, data: m['data'] as Uint8List);
    });
  }

  void _send(Map<String, dynamic> msg) => link.sendMessage(json: jsonEncode(msg));

  Future<void> toggleMic() async {
    if (mic) {
      mic = false;
      await _ch.invokeMethod('stopMic');
      _send({'MediaClose': {'stream': kStreamMic}});
    } else {
      _send({
        'MediaOpen': {
          'stream': kStreamMic,
          'kind': {'Mic': {'rate': 48000, 'channels': 1}},
        },
      });
      try {
        await _ch.invokeMethod('startMic', {'rate': 48000});
        mic = true;
      } on PlatformException catch (e) {
        _send({'MediaClose': {'stream': kStreamMic}});
        onError?.call('Microphone: ${e.message}');
      }
    }
    notifyListeners();
  }

  Future<void> toggleCamera() async {
    if (camera) {
      camera = false;
      await _ch.invokeMethod('stopCamera');
      _send({'MediaClose': {'stream': kStreamCamera}});
    } else {
      _send({
        'MediaOpen': {
          'stream': kStreamCamera,
          'kind': {'Camera': {'width': 1280, 'height': 720, 'fps': 30}},
        },
      });
      try {
        await _ch.invokeMethod('startCamera', {'width': 1280, 'height': 720, 'fps': 30, 'front': true});
        camera = true;
      } on PlatformException catch (e) {
        _send({'MediaClose': {'stream': kStreamCamera}});
        onError?.call('Camera: ${e.message}');
      }
    }
    notifyListeners();
  }

  void togglePcAudio() {
    pcAudio = !pcAudio;
    _send({'PcAudio': {'on': pcAudio}});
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
      _send({
        'MediaOpen': {
          'stream': kStreamMic,
          'kind': {'Mic': {'rate': 48000, 'channels': 1}},
        },
      });
    }
    if (camera) {
      _send({
        'MediaOpen': {
          'stream': kStreamCamera,
          'kind': {'Camera': {'width': 1280, 'height': 720, 'fps': 30}},
        },
      });
      _ch.invokeMethod('keyFrame');
    }
    if (pcAudio) _send({'PcAudio': {'on': true}});
  }
}
