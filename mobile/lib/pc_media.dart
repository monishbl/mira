// The PC's music as an Android media session (lock screen, Quick Settings,
// a headset's buttons), and its microphone as a Quick Settings tile. The
// Android side is PcMedia.kt; the commands are the deck's own messages.

import 'dart:async';

import 'package:flutter/services.dart';

import 'deck_state.dart';

class PcMedia {
  PcMedia(this.state) {
    _ch.setMethodCallHandler(_onCall);
    state.addListener(_sync);
    _sync();
  }
  final DeckState state;
  static const _ch = MethodChannel('mira/pcmedia');

  /// What Android shows now: the song and state, and where it was when.
  Object? _shown;
  int _pos = 0;
  DateTime _at = DateTime(0);
  bool? _mic;

  void dispose() {
    state.removeListener(_sync);
    _ch.setMethodCallHandler(null);
  }

  /// Only while the PC can be reached: controls that do nothing are worse
  /// than none.
  bool get _here => state.path != LinkPath.offline;

  void _sync() {
    _syncMic();
    final np = state.nowPlaying;
    if (!_here || np == null || np.title.isEmpty) {
      if (_shown != null) _send('clear');
      _shown = null;
      return;
    }
    final art = np.artKey == null ? null : state.art[np.artKey!];
    final now = (np.title, np.artist, np.album, np.playing, np.lengthMs, art == null ? null : np.artKey);
    final pos = np.positionMs ?? 0;
    // Android counts on by itself: only a jump needs telling.
    final expected = np.playing ? _pos + clockNow().difference(_at).inMilliseconds : _pos;
    if (now == _shown && (pos - expected).abs() < 2000) return;
    _shown = now;
    _pos = pos;
    _at = clockNow();
    _send('update', {
      'title': np.title,
      'artist': np.artist,
      'album': np.album,
      'playing': np.playing,
      'position': pos,
      'length': np.lengthMs,
      'canSeek': np.json['can_seek'] == true,
      'art': art,
    });
  }

  AudioStream? get _micStream => state.audio.inputs.where((s) => s.isDefault).firstOrNull;

  void _syncMic() {
    final mute = _here ? _micStream?.mute : null;
    if (mute == _mic) return;
    _mic = mute;
    _send('mic', {'muted': mute});
  }

  Future<Object?> _onCall(MethodCall call) async {
    switch (call.method) {
      case 'cmd':
        state.media(call.arguments as String);
      case 'toggleMic':
        final mic = _micStream;
        if (mic != null && _here) state.setMute('in:default', !mic.mute);
    }
    return null;
  }

  void _send(String method, [Object? args]) => unawaited(_ch.invokeMethod<void>(method, args).catchError((_) {}));
}
