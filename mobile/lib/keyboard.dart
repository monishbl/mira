// Mira's own keyboard: types into the PC in any of the phone's languages,
// with sticky Ctrl/Alt/Win/Shift for shortcuts, F-keys, arrows and
// space-bar cursor swipes. Characters go to the PC as text, so they come
// out right whatever keyboard layout the PC uses.

import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import 'theme.dart' show SafeClamp;
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'keyboard_layouts.dart';
import 'src/rust/api/client.dart' as link;
import 'tiles.dart';

/// Where key presses go (the PC link; tests capture them).
class KeySink {
  const KeySink();
  void text(String t) => link.typeText(text: t);
  void combo(String c) => link.keyCombo(combo: c);
}

enum _Mod { off, once, locked }

enum _Page { letters, sym1, sym2 }

class MiraKeyboard extends StatefulWidget {
  const MiraKeyboard({super.key, this.sink = const KeySink(), this.onSystemKeyboard, this.height});
  final KeySink sink;

  /// Switch to the phone's own keyboard (for Chinese, Japanese, Korean…).
  final VoidCallback? onSystemKeyboard;
  final double? height;

  @override
  State<MiraKeyboard> createState() => MiraKeyboardState();
}

class MiraKeyboardState extends State<MiraKeyboard> {
  List<String> enabled = ['en'];
  int current = 0;
  _Page page = _Page.letters;
  final mods = <String, _Mod>{'shift': _Mod.off, 'ctrl': _Mod.off, 'alt': _Mod.off, 'super': _Mod.off};
  DateTime _lastShiftTap = DateTime(0);

  KbLayout get layout => layoutById(enabled[current.within(0, enabled.length - 1)]);

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final prefs = await SharedPreferences.getInstance();
    final saved = prefs.getStringList('kb_layouts');
    final device = [for (final l in ui.PlatformDispatcher.instance.locales) l.languageCode];
    if (!mounted) return;
    setState(() {
      enabled = (saved != null && saved.isNotEmpty) ? saved : defaultLayouts(device);
      current = (prefs.getInt('kb_current') ?? 0).within(0, enabled.length - 1);
    });
  }

  Future<void> _save() async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setStringList('kb_layouts', enabled);
    await prefs.setInt('kb_current', current);
  }

  // ---- sending ---------------------------------------------------------------

  bool get _shortcut => ['ctrl', 'alt', 'super'].any((m) => mods[m] != _Mod.off);
  bool get _shifted => mods['shift'] != _Mod.off;

  List<String> _held({bool withShift = true}) => [
    for (final m in ['ctrl', 'alt', 'super', if (withShift) 'shift'])
      if (mods[m] != _Mod.off) m,
  ];

  void _consumeOnce() {
    var changed = false;
    for (final m in mods.keys.toList()) {
      if (mods[m] == _Mod.once) {
        mods[m] = _Mod.off;
        changed = true;
      }
    }
    if (changed) setState(() {});
  }

  /// A character key at (row, col) of the letters page, or any symbol.
  void typeKey(String k, {int? row, int? col}) {
    HapticFeedback.selectionClick();
    if (_shortcut) {
      // Shortcut: the Latin letter shown, else the US key in that position.
      String? name;
      final lower = k.toLowerCase();
      if (RegExp(r'^[a-z0-9]$').hasMatch(lower)) {
        name = lower;
      } else if (row != null && col != null && row < usRows.length && col < usRows[row].length) {
        name = usRows[row][col];
      } else {
        name = const {
          ',': 'comma', '.': 'period', '/': 'slash', ';': 'semicolon', '\'': 'apostrophe', '[': 'lbracket',
          ']': 'rbracket', '-': 'minus', '=': 'equal', '`': 'grave', '\\': 'backslash', ' ': 'space',
        }[k];
      }
      if (name != null) {
        widget.sink.combo([..._held(), name].join('+'));
      } else {
        widget.sink.text(k);
      }
    } else {
      widget.sink.text(k);
    }
    _consumeOnce();
  }

  /// A named key (enter, backspace, left, f5…), with held modifiers.
  void namedKey(String name) {
    HapticFeedback.selectionClick();
    widget.sink.combo([..._held(), name].join('+'));
    _consumeOnce();
  }

  void toggleMod(String m) {
    HapticFeedback.selectionClick();
    setState(() {
      final now = DateTime.now();
      final double = m == 'shift' && now.difference(_lastShiftTap).inMilliseconds < 350;
      if (m == 'shift') _lastShiftTap = now;
      mods[m] = switch (mods[m]!) {
        _Mod.off => double ? _Mod.locked : _Mod.once,
        _Mod.once => double ? _Mod.locked : (m == 'shift' ? _Mod.off : _Mod.locked),
        _Mod.locked => _Mod.off,
      };
    });
  }

  void nextLayout() {
    HapticFeedback.selectionClick();
    setState(() {
      current = (current + 1) % enabled.length;
      page = _Page.letters;
    });
    _save();
  }

  // ---- layout picker ------------------------------------------------------------

  Future<void> _pickLayouts() async {
    final chosen = [...enabled];
    final device = [for (final l in ui.PlatformDispatcher.instance.locales) l.languageCode];
    final needIme = device.where(needsSystemKeyboard).toList();
    await showModalBottomSheet(
      context: context,
      backgroundColor: kTile,
      showDragHandle: true,
      isScrollControlled: true,
      constraints: const BoxConstraints(maxWidth: double.infinity),
      builder: (c) => StatefulBuilder(
        builder: (c, set) => SizedBox(
          height: MediaQuery.of(c).size.height * 0.85,
          child: ListView(
            padding: const EdgeInsets.fromLTRB(20, 0, 20, 20),
            children: [
              const Text('Keyboard languages', style: TextStyle(color: kText, fontSize: 20, fontWeight: FontWeight.w700)),
              Text(
                'Phone languages: ${device.join(', ')}. 🌐 switches between the ones you pick. '
                'Text arrives on the PC exactly as typed, whatever its keyboard layout.',
                style: const TextStyle(color: kMuted),
              ),
              if (needIme.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(
                    '${needIme.join(', ')} need a full input method: use the phone keyboard (⌨ in the key strip).',
                    style: const TextStyle(color: kOrange),
                  ),
                ),
              const SizedBox(height: 8),
              Wrap(spacing: 8, runSpacing: 8, children: [
                for (final l in layouts)
                  FilterChip(
                    label: Text(l.name),
                    selected: chosen.contains(l.id),
                    onSelected: (on) => set(() {
                      if (on) {
                        chosen.add(l.id);
                      } else if (chosen.length > 1) {
                        chosen.remove(l.id);
                      }
                    }),
                  ),
              ]),
              const SizedBox(height: 12),
              Row(children: [
                TextButton(
                  onPressed: () => set(() => chosen
                    ..clear()
                    ..addAll(defaultLayouts(device))),
                  child: const Text('Use phone languages'),
                ),
                const Spacer(),
                FilledButton(
                  onPressed: () => Navigator.pop(c),
                  style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black),
                  child: const Text('Done'),
                ),
              ]),
            ],
          ),
        ),
      ),
    );
    if (!mounted) return;
    setState(() {
      final cur = layout.id;
      enabled = chosen;
      current = enabled.indexOf(cur).within(0, enabled.length - 1);
    });
    _save();
  }

  // ---- UI ---------------------------------------------------------------------------

  Widget _strip() {
    Widget k(String label, String name, {bool repeat = false, IconData? icon}) => _Key(
      label: icon == null ? label : null,
      icon: icon,
      onTap: () => namedKey(name),
      repeat: repeat,
      special: true,
      compact: true,
    );
    Widget m(String label, String mod) => _Key(
      label: label,
      onTap: () => toggleMod(mod),
      special: true,
      compact: true,
      on: mods[mod] != _Mod.off,
      locked: mods[mod] == _Mod.locked,
    );
    return SizedBox(
      height: 34,
      child: Row(children: [
        Expanded(
          child: ListView(
            scrollDirection: Axis.horizontal,
            children: [
              k('Esc', 'esc'),
              k('Tab', 'tab'),
              m('Ctrl', 'ctrl'),
              m('Alt', 'alt'),
              m('Win', 'super'),
              k('←', 'left', repeat: true, icon: Icons.keyboard_arrow_left_rounded),
              k('↓', 'down', repeat: true, icon: Icons.keyboard_arrow_down_rounded),
              k('↑', 'up', repeat: true, icon: Icons.keyboard_arrow_up_rounded),
              k('→', 'right', repeat: true, icon: Icons.keyboard_arrow_right_rounded),
              k('Home', 'home'),
              k('End', 'end'),
              k('PgUp', 'pageup', repeat: true),
              k('PgDn', 'pagedown', repeat: true),
              k('Del', 'delete', repeat: true),
              k('Ins', 'insert'),
              k('PrtSc', 'printscreen'),
              for (var f = 1; f <= 12; f++) k('F$f', 'f$f'),
            ],
          ),
        ),
        IconButton(
          tooltip: 'Keyboard languages',
          visualDensity: VisualDensity.compact,
          onPressed: _pickLayouts,
          icon: const Icon(Icons.language_rounded, color: kMuted, size: 20),
        ),
        if (widget.onSystemKeyboard != null)
          IconButton(
            tooltip: 'Phone keyboard',
            visualDensity: VisualDensity.compact,
            onPressed: widget.onSystemKeyboard,
            icon: const Icon(Icons.keyboard_alt_outlined, color: kMuted, size: 20),
          ),
      ]),
    );
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    final h = widget.height ?? 260;
    // Number row only when there's room for it.
    final rowsBelowStrip = page == _Page.letters ? 5 : 4;
    final rowH = ((h - 34 - 6) / rowsBelowStrip).clamp(30.0, 52.0);
    final showNumbers = page == _Page.letters && rowH >= 36;
    final rh = showNumbers ? rowH : ((h - 34 - 6) / 4).clamp(30.0, 56.0);
    final l = layout;
    final shift = _shifted;
    final letterRows = page == _Page.letters
        ? (shift ? l.shiftKeys : l.keys)
        : [for (final r in (page == _Page.sym1 ? symbolRows1 : symbolRows2)) r.split(' ')];

    Widget row(List<Widget> keys) => SizedBox(height: rh, child: Row(children: keys));
    Widget charKey(String k, {int? r, int? col, int flex = 10}) => Expanded(
      flex: flex,
      child: _Key(
        label: k,
        onTap: () => typeKey(k, row: r, col: col),
        alternates: (alternates[k.toLowerCase()] ?? '').split(' ').where((a) => a.isNotEmpty).map((a) => shift ? l.upper(a) : a).toList(),
        onAlternate: (a) => typeKey(a),
      ),
    );
    final maxKeys = letterRows.map((r) => r.length).fold(10, (a, b) => a > b ? a : b);

    final children = <Widget>[
      _strip(),
      const SizedBox(height: 6),
      if (showNumbers)
        row([
          for (final (i, k) in (shift ? numberShiftRow : numberRow).split(' ').indexed)
            charKey(k, r: null, col: i),
        ]),
      for (var r = 0; r < letterRows.length; r++)
        row([
          if (r == 2)
            Expanded(
              flex: 15,
              child: page == _Page.letters
                  ? _Key(
                      icon: mods['shift'] == _Mod.locked ? Icons.keyboard_capslock_rounded : Icons.arrow_upward_rounded,
                      onTap: () => toggleMod('shift'),
                      special: true,
                      on: shift,
                      locked: mods['shift'] == _Mod.locked,
                    )
                  : _Key(
                      label: page == _Page.sym1 ? '=\\<' : '?123',
                      onTap: () => setState(() => page = page == _Page.sym1 ? _Page.sym2 : _Page.sym1),
                      special: true,
                    ),
            ),
          // Shorter rows are centred like a real keyboard.
          if (r < 2 && letterRows[r].length < maxKeys) Spacer(flex: (maxKeys - letterRows[r].length) * 5),
          for (var i = 0; i < letterRows[r].length; i++)
            charKey(letterRows[r][i], r: page == _Page.letters ? r : null, col: i),
          if (r < 2 && letterRows[r].length < maxKeys) Spacer(flex: (maxKeys - letterRows[r].length) * 5),
          if (r == 2)
            Expanded(flex: 15, child: _Key(icon: Icons.backspace_outlined, onTap: () => namedKey('backspace'), repeat: true, special: true)),
        ]),
      row([
        Expanded(
          flex: 15,
          child: _Key(
            label: page == _Page.letters ? '?123' : 'ABC',
            onTap: () => setState(() => page = page == _Page.letters ? _Page.sym1 : _Page.letters),
            special: true,
          ),
        ),
        if (enabled.length > 1)
          Expanded(
            flex: 10,
            child: _Key(icon: Icons.language_rounded, onTap: nextLayout, onLongPress: _pickLayouts, special: true),
          ),
        Expanded(flex: 10, child: _Key(label: ',', onTap: () => typeKey(','))),
        Expanded(
          flex: 50,
          child: _SpaceBar(
            label: l.name,
            onTap: () => typeKey(' '),
            onCursor: (right) => namedKey(right ? 'right' : 'left'),
          ),
        ),
        Expanded(flex: 10, child: _Key(label: '.', onTap: () => typeKey('.'), alternates: (alternates['.'] ?? '').split(' '), onAlternate: typeKey)),
        Expanded(flex: 20, child: _Key(icon: Icons.keyboard_return_rounded, onTap: () => namedKey('enter'), special: true, accent: true)),
      ]),
    ];
    return SizedBox(
      height: h,
      child: Column(mainAxisSize: MainAxisSize.min, children: children),
    );
  });
}

/// One key: tap, optional auto-repeat, long-press alternates with a slide
/// to pick, and a preview bubble.
class _Key extends StatefulWidget {
  const _Key({
    this.label,
    this.icon,
    required this.onTap,
    this.onLongPress,
    this.repeat = false,
    this.special = false,
    this.compact = false,
    this.on = false,
    this.locked = false,
    this.accent = false,
    this.alternates = const [],
    this.onAlternate,
  });
  final String? label;
  final IconData? icon;
  final VoidCallback onTap;
  final VoidCallback? onLongPress;
  final bool repeat, special, compact, on, locked, accent;
  final List<String> alternates;
  final ValueChanged<String>? onAlternate;
  @override
  State<_Key> createState() => _KeyState();
}

class _KeyState extends State<_Key> {
  bool _down = false;
  Timer? _hold, _repeatTimer;
  OverlayEntry? _popup;
  int _alt = 0;
  bool _usedLong = false;
  Offset _finger = Offset.zero; // global
  double _popupLeft = 0;

  @override
  void dispose() {
    _cancel();
    super.dispose();
  }

  void _cancel() {
    _hold?.cancel();
    _repeatTimer?.cancel();
    _popup?.remove();
    _popup = null;
  }

  void _onDown(PointerDownEvent e) {
    _finger = e.position;
    setState(() => _down = true);
    _usedLong = false;
    if (widget.repeat) {
      widget.onTap();
      _hold = Timer(const Duration(milliseconds: 380), () {
        _repeatTimer = Timer.periodic(const Duration(milliseconds: 45), (_) => widget.onTap());
      });
    } else if (widget.alternates.isNotEmpty || widget.onLongPress != null) {
      _hold = Timer(const Duration(milliseconds: 380), () {
        _usedLong = true;
        HapticFeedback.mediumImpact();
        if (widget.onLongPress != null) {
          widget.onLongPress!();
        } else {
          _showAlternates();
        }
      });
    }
  }

  void _onMove(PointerMoveEvent e) {
    _finger = e.position;
    if (_popup == null) return;
    final i = ((e.position.dx - _popupLeft) / _altWidth).floor().within(0, widget.alternates.length - 1);
    if (i != _alt) {
      HapticFeedback.selectionClick();
      _alt = i;
      _popup!.markNeedsBuild();
    }
  }

  double get _altWidth => 40;

  void _onUp(PointerEvent e) {
    final hadPopup = _popup != null;
    _cancel();
    setState(() => _down = false);
    if (hadPopup) {
      widget.onAlternate?.call(widget.alternates[_alt]);
    } else if (!widget.repeat && !_usedLong && e is PointerUpEvent) {
      widget.onTap();
    }
  }

  void _showAlternates() {
    final box = context.findRenderObject() as RenderBox;
    final origin = box.localToGlobal(Offset.zero);
    final screenW = MediaQuery.of(context).size.width;
    final width = _altWidth * widget.alternates.length;
    // First alternate right under the finger.
    final left = (_finger.dx - _altWidth / 2).within(4.0, screenW - width - 4);
    _popupLeft = left;
    _alt = ((_finger.dx - left) / _altWidth).floor().within(0, widget.alternates.length - 1);
    _popup = OverlayEntry(
      builder: (_) => Positioned(
        left: left,
        top: origin.dy - 52,
        child: Material(
          color: const Color(0xFF3A3A3C),
          borderRadius: BorderRadius.circular(10),
          elevation: 8,
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            for (var i = 0; i < widget.alternates.length; i++)
              Container(
                width: _altWidth,
                height: 46,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: i == _alt ? kAccent : Colors.transparent,
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Text(widget.alternates[i], style: const TextStyle(color: kText, fontSize: 20)),
              ),
          ]),
        ),
      ),
    );
    Overlay.of(context).insert(_popup!);
  }

  @override
  Widget build(BuildContext context) {
    final bg = widget.on
        ? Colors.white
        : widget.accent
            ? kAccent
            : (_down ? const Color(0xFF4A4A4E) : (widget.special ? kTile : const Color(0xFF3A3A3C)));
    final fg = widget.on ? Colors.black : kText;
    final label = widget.label;
    final big = !widget.special && label != null && label.characters.length <= 2;
    return Listener(
      onPointerDown: _onDown,
      onPointerMove: _onMove,
      onPointerUp: _onUp,
      onPointerCancel: _onUp,
      child: Padding(
        padding: EdgeInsets.symmetric(horizontal: widget.compact ? 3 : 2.5, vertical: 2.5),
        child: Stack(clipBehavior: Clip.none, children: [
          Container(
            constraints: widget.compact ? const BoxConstraints(minWidth: 44) : null,
            padding: widget.compact ? const EdgeInsets.symmetric(horizontal: 10) : EdgeInsets.zero,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color: bg,
              borderRadius: BorderRadius.circular(8),
              border: widget.locked ? Border.all(color: kAccent, width: 2) : null,
            ),
            child: widget.icon != null
                ? Icon(widget.icon, color: fg, size: 20)
                : FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Text(
                      label ?? '',
                      style: TextStyle(color: fg, fontSize: big ? 19 : 13, fontWeight: big ? FontWeight.w400 : FontWeight.w600),
                    ),
                  ),
          ),
          if (_down && big && _popup == null)
            Positioned(
              left: -6,
              right: -6,
              bottom: 38,
              child: IgnorePointer(
                child: Container(
                  height: 48,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: const Color(0xFF5A5A5E),
                    borderRadius: BorderRadius.circular(10),
                    boxShadow: const [BoxShadow(color: Colors.black54, blurRadius: 6)],
                  ),
                  child: Text(label, style: const TextStyle(color: kText, fontSize: 26)),
                ),
              ),
            ),
        ]),
      ),
    );
  }
}

/// Space: tap types a space; sliding left/right moves the PC's cursor.
class _SpaceBar extends StatefulWidget {
  const _SpaceBar({required this.label, required this.onTap, required this.onCursor});
  final String label;
  final VoidCallback onTap;
  final ValueChanged<bool> onCursor;
  @override
  State<_SpaceBar> createState() => _SpaceBarState();
}

class _SpaceBarState extends State<_SpaceBar> {
  double _acc = 0, _travel = 0;
  bool _down = false;

  @override
  Widget build(BuildContext context) => Listener(
    onPointerDown: (_) => setState(() {
      _down = true;
      _acc = 0;
      _travel = 0;
    }),
    onPointerMove: (e) {
      _acc += e.delta.dx;
      _travel += e.delta.dx.abs();
      while (_acc.abs() >= 14) {
        widget.onCursor(_acc > 0);
        _acc -= _acc.sign * 14;
      }
    },
    onPointerUp: (_) {
      if (_travel < 10) widget.onTap();
      setState(() => _down = false);
    },
    onPointerCancel: (_) => setState(() => _down = false),
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 2.5, vertical: 2.5),
      child: Container(
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: _down ? const Color(0xFF4A4A4E) : const Color(0xFF3A3A3C),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Text(
          _travel >= 10 ? '◀  cursor  ▶' : widget.label,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: const TextStyle(color: kMuted, fontSize: 13),
        ),
      ),
    ),
  );
}
