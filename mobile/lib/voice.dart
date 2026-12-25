// Talking instead of typing. Android's on-device recogniser (Speech.kt)
// where the phone has one; else the PC writes it down with its own
// whisper.cpp, over Mira's link (crates/mira-daemon/src/speech.rs). Never a
// network recogniser: the phone never goes online. The words land in a text
// field first: nothing is sent or typed until the user says so.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';
import 'wsheets.dart' show WGroup, WSheet, showCard;

/// The sound of speech for the PC (mira_proto::STREAM_DICTATION).
const kStreamDictation = 4;
const _rate = 16000;

enum Hearing { idle, listening, writing }

class Dictation {
  static const _ch = MethodChannel('mira/speech');
  static bool? _onPhone;
  static Future<bool>? _asked;
  static void Function(String text, bool done)? _onWords;
  static void Function(String? why)? _onEnd;

  /// What it's doing, for the mic buttons ([owner] is the one it works for).
  static final hearing = ValueNotifier<Hearing>(Hearing.idle);
  static Object? owner;

  /// The recording the PC is to write down.
  static DeckState? _pc;
  static int _id = 0;
  static Timer? _limit;

  /// The phone can do it by itself.
  static Future<bool> get available => _asked ??= _ch
      .invokeMethod<bool>('available')
      .then((v) => _onPhone = v ?? false)
      .catchError((_) => _onPhone = false);

  @visibleForTesting
  static void forTest({required bool onPhone}) {
    _onPhone = onPhone;
    _asked = Future.value(onPhone);
    _finish(null);
  }

  /// Somebody can: the phone, else the PC it's connected to.
  static bool ready(DeckState s) => _onPhone == true || (_onPhone == false && s.pcHears);

  /// [onEnd] gets why it didn't work, if it didn't.
  static Future<void> start(DeckState s, {required void Function(String text, bool done) onWords, required void Function(String? why) onEnd, Object? by}) async {
    _abandon();
    _onWords = onWords;
    _onEnd = onEnd;
    owner = by;
    _ch.setMethodCallHandler(_native);
    hearing.value = Hearing.listening;
    if (await available) {
      return _ch.invokeMethod<void>('start').catchError((_) => _finish(null));
    }
    _pc = s;
    final id = ++_id;
    s.sendDictation(id, 'start', _rate);
    // As long as the PC keeps of it.
    _limit = Timer(const Duration(seconds: 115), stop);
    return _ch.invokeMethod<void>('record').catchError((_) {
      if (id == _id) _finish('The microphone isn’t available');
    });
  }

  static Future<void> _native(MethodCall call) async {
    switch (call.method) {
      case 'words':
        final m = Map<String, dynamic>.from(call.arguments as Map);
        _onWords?.call('${m['text']}', m['final'] == true);
      case 'pcm':
        if (hearing.value == Hearing.listening) _pc?.sendMedia(kStreamDictation, call.arguments as Uint8List);
      case 'end':
        _finish(null);
    }
  }

  /// Done talking: the words come (from the PC a moment later).
  static void stop() {
    if (hearing.value != Hearing.listening) return;
    final pc = _pc;
    if (pc == null) {
      _ch.invokeMethod<void>('stop').catchError((_) {});
      return;
    }
    hearing.value = Hearing.writing;
    final id = _id;
    _ch.invokeMethod<void>('recordStop').catchError((_) {});
    // The last of the sound is still on its way (it isn't in the queue the
    // messages take).
    Timer(const Duration(milliseconds: 200), () {
      if (id == _id && _pc != null) pc.sendDictation(id, 'stop', _rate);
    });
    _limit?.cancel();
    _limit = Timer(const Duration(seconds: 95), () => _finish('The PC didn’t answer'));
  }

  /// What the PC heard ([ok]) or why not.
  static void fromPc(int id, bool ok, String text) {
    if (id != _id || _pc == null) return;
    if (ok) _onWords?.call(text, true);
    _finish(ok ? null : text);
  }

  /// The link to the PC went.
  static void pcGone() {
    if (_pc != null) _finish('The PC went away');
  }

  /// Never mind (its field closed).
  static void cancel(Object by) {
    if (owner == by) _abandon();
  }

  static void _abandon() {
    if (hearing.value == Hearing.idle) return;
    if (_pc == null) {
      _ch.invokeMethod<void>('stop').catchError((_) {});
    } else {
      _pc!.sendDictation(_id, 'cancel', _rate);
    }
    _onWords = null;
    _finish(null);
  }

  static void _finish(String? why) {
    if (_pc != null) _ch.invokeMethod<void>('recordStop').catchError((_) {});
    _limit?.cancel();
    _pc = null;
    _id++;
    owner = null;
    final end = _onEnd;
    _onWords = null;
    _onEnd = null;
    hearing.value = Hearing.idle;
    end?.call(why);
  }
}

/// A mic for the text field of [controller]: tap, talk, tap again. Not
/// there when neither the phone nor the PC can turn speech into text.
class MicButton extends StatefulWidget {
  const MicButton({super.key, required this.state, required this.controller, this.size = 48, this.onChanged});
  final DeckState state;
  final TextEditingController controller;
  final double size;
  final VoidCallback? onChanged;

  @override
  State<MicButton> createState() => _MicButtonState();
}

class _MicButtonState extends State<MicButton> {
  @override
  void initState() {
    super.initState();
    Dictation.available.then((_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    // Not during the tree's teardown: ending tells the other mic buttons.
    final me = this;
    scheduleMicrotask(() => Dictation.cancel(me));
    super.dispose();
  }

  void _tap() {
    Fb.tick();
    if (Dictation.owner == this) return Dictation.stop();
    final before = widget.controller.text.trim();
    Dictation.start(
      widget.state,
      by: this,
      // Words come in after what was typed.
      onWords: (t, _) {
        if (!mounted) return;
        final text = [if (before.isNotEmpty) before, t].join(' ');
        widget.controller.value = TextEditingValue(text: text, selection: TextSelection.collapsed(offset: text.length));
        widget.onChanged?.call();
      },
      onEnd: (why) {
        if (mounted && why != null) widget.state.say(why);
      },
    );
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([Dictation.hearing, widget.state]),
    builder: (context, _) {
      final now = Dictation.owner == this ? Dictation.hearing.value : Hearing.idle;
      if (now == Hearing.idle && !Dictation.ready(widget.state)) return const SizedBox.shrink();
      final on = now == Hearing.listening;
      return Semantics(
        label: switch (now) {
          Hearing.idle => 'Speak',
          Hearing.listening => 'Stop listening',
          Hearing.writing => 'Writing it down',
        },
        button: true,
        excludeSemantics: true,
        onTap: now == Hearing.writing ? null : _tap,
        child: Material(
          color: on ? Colors.white : W.control,
          shape: const CircleBorder(),
          clipBehavior: Clip.antiAlias,
          child: InkWell(
            onTap: now == Hearing.writing ? null : _tap,
            child: SizedBox.square(
              dimension: widget.size,
              child: now == Hearing.writing
                  ? Padding(padding: EdgeInsets.all(widget.size * 0.28), child: const CircularProgressIndicator(strokeWidth: 2.5))
                  : Icon(on ? Icons.stop_rounded : Icons.mic_none_rounded, size: widget.size * 0.46, color: on ? Colors.black : W.ink),
            ),
          ),
        ),
      );
    },
  );
}

/// Talk, check the words, then type them into the window that's in front on
/// the PC. [type] and [enter] do the typing.
Future<void> showVoiceTyping(BuildContext context, DeckState state, {required void Function(String) type, required VoidCallback enter}) =>
    showCard<void>(context, builder: (_) => _VoiceTyping(state: state, type: type, enter: enter));

class _VoiceTyping extends StatefulWidget {
  const _VoiceTyping({required this.state, required this.type, required this.enter});
  final DeckState state;
  final void Function(String) type;
  final VoidCallback enter;
  @override
  State<_VoiceTyping> createState() => _VoiceTypingState();
}

class _VoiceTypingState extends State<_VoiceTyping> {
  final _text = TextEditingController();

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  void _go({required bool enter}) {
    final t = _text.text.trim();
    if (t.isEmpty || widget.state.refused()) return;
    widget.type(t);
    if (enter) widget.enter();
    Navigator.pop(context);
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_text, widget.state]),
    builder: (context, _) {
      final empty = _text.text.trim().isEmpty;
      final app = widget.state.focusedApp;
      return WSheet(
        title: 'Voice typing',
        subtitle: app == null || app.isEmpty ? 'Goes into the window in front on your PC' : 'Goes into $app on your PC',
        action: FilledButton(
          onPressed: empty ? null : () => _go(enter: false),
          style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
          child: const Text('Type it'),
        ),
        children: [
          WGroup(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 4, 8, 8),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    Expanded(
                      child: TextField(
                        key: const ValueKey('voice-text'),
                        controller: _text,
                        minLines: 2,
                        maxLines: 6,
                        style: W.body(15.5, color: W.ink),
                        decoration: InputDecoration(border: InputBorder.none, hintText: 'Tap the mic and talk', hintStyle: W.body(15.5, color: W.ink3)),
                      ),
                    ),
                    const SizedBox(width: 8),
                    MicButton(state: widget.state, controller: _text),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: TextButton(onPressed: empty ? null : () => _go(enter: true), child: const Text('Type it and press Enter')),
          ),
        ],
      );
    },
  );
}
