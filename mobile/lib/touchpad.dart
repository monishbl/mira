import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'src/rust/api/client.dart' as link;
import 'keyboard.dart';
import 'tiles.dart';
import 'deck_state.dart';
import 'feedback.dart';
import 'voice.dart';

/// Full-screen trackpad + keyboard (A7).
///
/// * 1 finger: move · tap: left click · long-press then move: drag
/// * 2 fingers: scroll · 2-finger tap: right click
class TouchpadScreen extends StatefulWidget {
  const TouchpadScreen({super.key, this.state});

  /// For voice typing.
  final DeckState? state;
  @override
  State<TouchpadScreen> createState() => _TouchpadScreenState();
}

class _TouchpadScreenState extends State<TouchpadScreen> {
  final _pointers = <int, Offset>{};
  int _maxFingers = 0;
  DateTime _downAt = DateTime(0);
  double _travel = 0;
  double _accX = 0, _accY = 0; // sub-pixel remainders
  double _scrollX = 0, _scrollY = 0;
  bool _dragging = false;
  Timer? _longPress;
  bool _keyboard = false;
  bool _systemKeyboard = false; // the phone's own keyboard instead of Mira's
  double sensitivity = 1.6;

  void _down(PointerDownEvent e) {
    if (_pointers.isEmpty) {
      _maxFingers = 0;
      _travel = 0;
      _downAt = DateTime.now();
      _longPress = Timer(const Duration(milliseconds: 380), () {
        if (_pointers.length == 1 && _travel < 12) {
          Fb.click();
          setState(() => _dragging = true);
          link.pointerButton(button: 0, down: true);
        }
      });
    }
    _pointers[e.pointer] = e.localPosition;
    _maxFingers = math.max(_maxFingers, _pointers.length);
    if (_pointers.length > 1) _longPress?.cancel();
  }

  void _move(PointerMoveEvent e) {
    final prev = _pointers[e.pointer];
    if (prev == null) return;
    _pointers[e.pointer] = e.localPosition;
    final d = e.localPosition - prev;
    _travel += d.distance;
    if (_travel > 12) _longPress?.cancel();

    if (_pointers.length == 1) {
      // Simple acceleration: faster swipes travel further.
      final speed = d.distance;
      final gain = sensitivity * (1 + math.min(speed / 12, 2.5));
      _accX += d.dx * gain;
      _accY += d.dy * gain;
      final ix = _accX.truncate(), iy = _accY.truncate();
      if (ix != 0 || iy != 0) {
        _accX -= ix;
        _accY -= iy;
        link.pointerMove(dx: ix, dy: iy);
      }
    } else if (_pointers.length == 2 && e.pointer == _pointers.keys.first) {
      // Natural scrolling: content follows the fingers.
      const step = 28.0;
      _scrollY += d.dy / step;
      _scrollX -= d.dx / step;
      final iy = _scrollY.truncate(), ix = _scrollX.truncate();
      if (ix != 0 || iy != 0) {
        _scrollX -= ix;
        _scrollY -= iy;
        link.pointerScroll(dx: ix, dy: iy);
      }
    }
  }

  void _up(PointerEvent e) {
    _pointers.remove(e.pointer);
    if (_pointers.isNotEmpty) return;
    _longPress?.cancel();
    if (_dragging) {
      link.pointerButton(button: 0, down: false);
      setState(() => _dragging = false);
      return;
    }
    final quick = DateTime.now().difference(_downAt).inMilliseconds < 250;
    if (quick && _travel < 14) {
      final button = _maxFingers >= 2 ? 1 : 0;
      Fb.tick();
      link.pointerButton(button: button, down: true);
      link.pointerButton(button: button, down: false);
    }
    _accX = _accY = _scrollX = _scrollY = 0;
  }

  Widget _clickBar(String label, int button) => Expanded(
    child: Listener(
      onPointerDown: (_) {
        Fb.click();
        link.pointerButton(button: button, down: true);
      },
      onPointerUp: (_) => link.pointerButton(button: button, down: false),
      onPointerCancel: (_) => link.pointerButton(button: button, down: false),
      child: Container(
        height: 56,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: kTile,
          borderRadius: BorderRadius.circular(14),
          border: Border.all(color: kLine),
        ),
        child: Text(
          label,
          style: const TextStyle(color: kMuted, fontWeight: FontWeight.w600),
        ),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: kBg,
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            children: [
              Row(
                children: [
                  IconButton(
                    onPressed: () => Navigator.pop(context),
                    icon: const Icon(Icons.arrow_back_rounded, color: kText),
                  ),
                  const Text(
                    'Touchpad',
                    style: TextStyle(color: kText, fontSize: 17, fontWeight: FontWeight.w700),
                  ),
                  const Spacer(),
                  const Icon(Icons.speed_rounded, color: kMuted, size: 18),
                  SizedBox(
                    width: 120,
                    child: Slider(
                      value: sensitivity,
                      min: 0.6,
                      max: 3.5,
                      onChanged: (v) => setState(() => sensitivity = v),
                    ),
                  ),
                  if (widget.state case final s?)
                    ListenableBuilder(
                      listenable: s,
                      builder: (context, _) => Dictation.ready(s)
                          ? IconButton(
                              tooltip: 'Voice typing',
                              onPressed: () => showVoiceTyping(context, s, type: (t) => link.typeText(text: t), enter: () => link.keyCombo(combo: 'enter')),
                              icon: const Icon(Icons.mic_none_rounded, color: kText),
                            )
                          : const SizedBox.shrink(),
                    ),
                  IconButton(
                    onPressed: () => setState(() => _keyboard = !_keyboard),
                    icon: Icon(Icons.keyboard_rounded, color: _keyboard ? kAccent : kText),
                  ),
                ],
              ),
              const SizedBox(height: 8),
              Expanded(
                child: Listener(
                  onPointerDown: _down,
                  onPointerMove: _move,
                  onPointerUp: _up,
                  onPointerCancel: _up,
                  child: AnimatedContainer(
                    duration: const Duration(milliseconds: 150),
                    decoration: BoxDecoration(
                      color: _dragging ? kTileHi : kTile,
                      borderRadius: BorderRadius.circular(28),
                      border: Border.all(color: _dragging ? kAccent : kLine, width: _dragging ? 2 : 1),
                    ),
                    child: Center(
                      child: Text(
                        _dragging ? 'Dragging…' : 'Move · tap to click · two fingers to scroll\nTwo-finger tap: right click · long-press: drag',
                        textAlign: TextAlign.center,
                        style: const TextStyle(color: kMuted, height: 1.5),
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(height: 10),
              if (!_keyboard || _systemKeyboard) ...[
                const SizedBox(height: 10),
                Row(children: [_clickBar('Left', 0), const SizedBox(width: 10), _clickBar('Right', 1)]),
              ],
              if (_keyboard && _systemKeyboard) ...[
                const SizedBox(height: 6),
                Row(children: [
                  const Expanded(child: KeyboardPanel()),
                  TextButton(
                    onPressed: () => setState(() => _systemKeyboard = false),
                    child: const Text('Mira keyboard'),
                  ),
                ]),
              ],
              if (_keyboard && !_systemKeyboard) ...[
                const SizedBox(height: 8),
                MiraKeyboard(
                  height: (MediaQuery.of(context).size.height * 0.64).clamp(200.0, 320.0),
                  onSystemKeyboard: () => setState(() => _systemKeyboard = true),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// System keyboard capture + a row of keys phones don't have.
class KeyboardPanel extends StatefulWidget {
  const KeyboardPanel({super.key});
  @override
  State<KeyboardPanel> createState() => _KeyboardPanelState();
}

class _KeyboardPanelState extends State<KeyboardPanel> {
  // A sentinel character lets us see backspace on an "empty" field.
  static const _sentinel = '​';
  final _ctl = TextEditingController(text: _sentinel);
  final _focus = FocusNode();
  final _held = <String>{}; // sticky modifiers

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) => _focus.requestFocus());
  }

  @override
  void dispose() {
    _releaseMods();
    _ctl.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _releaseMods() {
    for (final m in _held) {
      link.key(key: m, down: false);
    }
    if (_held.isNotEmpty) setState(_held.clear);
  }

  void _tap(String key) {
    Fb.tick();
    if (_held.isNotEmpty) {
      link.keyCombo(combo: [..._held, key].join('+'));
      _releaseModsAfterCombo();
    } else {
      link.keyCombo(combo: key);
    }
  }

  /// The combo already pressed the held modifiers; just forget them.
  void _releaseModsAfterCombo() {
    for (final m in _held) {
      link.key(key: m, down: false);
    }
    setState(_held.clear);
  }

  void _toggleMod(String m) {
    Fb.tick();
    setState(() {
      if (_held.remove(m)) {
        link.key(key: m, down: false);
      } else {
        _held.add(m);
        link.key(key: m, down: true);
      }
    });
  }

  void _changed(String v) {
    if (v.length < _sentinel.length || !v.startsWith(_sentinel)) {
      _tap('backspace');
    } else {
      final typed = v.substring(_sentinel.length);
      if (typed.isNotEmpty) {
        if (_held.isNotEmpty && typed.length == 1 && RegExp(r'^[a-zA-Z0-9]$').hasMatch(typed)) {
          _tap(typed.toLowerCase()); // e.g. ctrl + c
        } else {
          link.typeText(text: typed);
        }
      }
    }
    _ctl.value = const TextEditingValue(
      text: _sentinel,
      selection: TextSelection.collapsed(offset: _sentinel.length),
    );
  }

  Widget _key(String label, VoidCallback onTap, {bool active = false}) => Padding(
    padding: const EdgeInsets.only(right: 6),
    child: Material(
      color: active ? kAccent : kTile,
      borderRadius: BorderRadius.circular(10),
      child: InkWell(
        borderRadius: BorderRadius.circular(10),
        onTap: onTap,
        child: Container(
          constraints: const BoxConstraints(minWidth: 46),
          height: 42,
          alignment: Alignment.center,
          padding: const EdgeInsets.symmetric(horizontal: 10),
          child: Text(
            label,
            style: TextStyle(color: active ? Colors.white : kText, fontWeight: FontWeight.w600),
          ),
        ),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    return Column(
      children: [
        SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          child: Row(
            children: [
              for (final m in const ['ctrl', 'alt', 'shift', 'super'])
                _key(
                  m == 'super' ? '⊞ Super' : m[0].toUpperCase() + m.substring(1),
                  () => _toggleMod(m),
                  active: _held.contains(m),
                ),
              _key('Esc', () => _tap('esc')),
              _key('Tab', () => _tap('tab')),
              _key('←', () => _tap('left')),
              _key('↑', () => _tap('up')),
              _key('↓', () => _tap('down')),
              _key('→', () => _tap('right')),
              _key('Del', () => _tap('delete')),
              _key('Home', () => _tap('home')),
              _key('End', () => _tap('end')),
              for (var f = 1; f <= 12; f++) _key('F$f', () => _tap('f$f')),
            ],
          ),
        ),
        // Invisible field that receives the system keyboard.
        SizedBox(
          height: 1,
          child: Opacity(
            opacity: 0,
            child: TextField(
              controller: _ctl,
              focusNode: _focus,
              autocorrect: false,
              enableSuggestions: false,
              keyboardType: TextInputType.visiblePassword, // no autocorrect/predictions
              textInputAction: TextInputAction.send,
              onChanged: _changed,
              onSubmitted: (_) {
                _tap('enter');
                _focus.requestFocus();
              },
            ),
          ),
        ),
      ],
    );
  }
}
