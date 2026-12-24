// The phone camera and phone mic tiles: a live preview on the camera tile
// for a few seconds after it starts (tap to see it again), and a sheet
// (hold the tile) to pick the lens or the mic input.
import 'dart:async';
import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'media.dart';
import 'morph.dart' show showSheet;
import 'theme.dart';
import 'tiles.dart' show kindIcon, tapSlopOf;
import 'wtiles.dart' show WControl;

/// The live camera picture, filling its box (cropped to fit). The phone
/// already draws it upright (it is the PC's picture), so [CameraPreview.turns]
/// and [CameraPreview.mirror] are normally 0 / false.
class CameraPreviewView extends StatelessWidget {
  const CameraPreviewView({super.key, required this.preview});
  final CameraPreview preview;

  @override
  Widget build(BuildContext context) => ClipRect(
    child: FittedBox(
      fit: BoxFit.cover,
      clipBehavior: Clip.hardEdge,
      child: RotatedBox(
        quarterTurns: preview.turns,
        child: Transform.flip(
          flipX: preview.mirror,
          child: SizedBox(
            width: preview.width.toDouble(),
            height: preview.height.toDouble(),
            child: Texture(textureId: preview.texture),
          ),
        ),
      ),
    ),
  );
}

/// The lenses as a row of pills ("0.5×  1×  2×  Front"); nothing when the
/// phone has only one camera.
class LensChips extends StatelessWidget {
  const LensChips({super.key, required this.lenses, required this.current, required this.onPick, this.compact = false});
  final List<CameraLens> lenses;
  final String? current;
  final ValueChanged<String> onPick;

  /// Short names ("0.5×") rather than full ones ("Ultra-wide 0.5×").
  final bool compact;

  @override
  Widget build(BuildContext context) {
    if (lenses.length < 2) return const SizedBox.shrink();
    return SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      child: Row(
        children: [
          for (final l in lenses)
            Padding(
              padding: const EdgeInsets.only(right: 8),
              child: _Pill(
                key: ValueKey('lens-${l.id}'),
                label: compact ? l.short : l.label,
                icon: l.facing == 'front' ? Icons.person_rounded : null,
                selected: l.id == current,
                onTap: () {
                  Fb.tick();
                  onPick(l.id);
                },
              ),
            ),
        ],
      ),
    );
  }
}

class _Pill extends StatelessWidget {
  const _Pill({super.key, required this.label, required this.selected, required this.onTap, this.icon});
  final String label;
  final bool selected;
  final IconData? icon;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    selected: selected,
    label: label,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: onTap,
      child: AnimatedContainer(
        duration: W.quick,
        curve: W.ease,
        height: 34,
        padding: const EdgeInsets.symmetric(horizontal: 14),
        decoration: ShapeDecoration(
          color: selected ? Colors.white : W.raised,
          shape: const StadiumBorder(side: BorderSide(color: W.hairline)),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (icon != null) ...[Icon(icon, size: 15, color: selected ? Colors.black : W.ink2), const SizedBox(width: 6)],
            Text(label, style: W.title(13.5, color: selected ? Colors.black : W.ink, weight: FontWeight.w600)),
          ],
        ),
      ),
    ),
  );
}

IconData micInputIcon(String kind) => switch (kind) {
  'bt' => Icons.bluetooth_audio_rounded,
  'wired' => Icons.headset_mic_rounded,
  'usb' => Icons.usb_rounded,
  _ => Icons.smartphone_rounded,
};

/// The phone's inputs (only those present), the one in use ticked.
class MicSourceList extends StatelessWidget {
  const MicSourceList({super.key, required this.inputs, required this.active, required this.onPick});
  final List<MicInput> inputs;
  final String active;
  final ValueChanged<String> onPick;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    children: [
      for (final i in inputs)
        GestureDetector(
          key: ValueKey('mic-${i.id}'),
          behavior: HitTestBehavior.opaque,
          onTap: () {
            Fb.tick();
            onPick(i.id);
          },
          child: SizedBox(
            height: 46,
            child: Row(
              children: [
                Icon(micInputIcon(i.kind), size: 20, color: i.id == active ? W.green : W.ink2),
                const SizedBox(width: 12),
                Expanded(child: Text(i.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(15, weight: FontWeight.w500))),
                if (i.id == active) const Icon(Icons.check_rounded, size: 20, color: W.green),
              ],
            ),
          ),
        ),
    ],
  );
}

/// The Phone mic / Phone camera tile: tap to switch on and off, hold for
/// the sheet. The camera tile shows its live picture for a few seconds
/// after it starts; while on, a tap shows it again (a tap on the picture
/// turns the camera off).
class PhoneMediaTile extends StatefulWidget {
  const PhoneMediaTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;
  @override
  State<PhoneMediaTile> createState() => _PhoneMediaTileState();
}

class _PhoneMediaTileState extends State<PhoneMediaTile> {
  bool _down = false, _held = false;
  Offset _at = Offset.zero;
  bool _moved = false;
  Timer? _hold;

  bool get _camera => widget.tile.kind == 'PhoneCamera';
  MediaController get _m => widget.state.phoneMedia;

  @override
  void dispose() {
    _hold?.cancel();
    super.dispose();
  }

  void _press(Offset at) {
    _at = at;
    _moved = false;
    _held = false;
    setState(() => _down = true);
    if (!widget.state.linkLost) Fb.click();
    _hold?.cancel();
    _hold = Timer(const Duration(milliseconds: 450), () {
      if (!mounted || !_down || _moved) return;
      _held = true;
      Fb.bump();
      setState(() => _down = false);
      _openSheet();
    });
  }

  void _openSheet() => _camera ? showCameraSheet(context, widget.state) : showMicSheet(context, widget.state);

  void _release({bool cancel = false}) {
    _hold?.cancel();
    if (!mounted || !_down) return;
    setState(() => _down = false);
    if (cancel || _held || _moved) return;
    _toggle();
  }

  void _toggle() {
    // Away from the PC: turning off works, turning on has nowhere to go.
    final m = widget.state.phoneMedia;
    if (!(_camera ? m.camera : m.mic) && widget.state.refused()) return;
    if (!_camera) {
      _m.toggleMic();
    } else if (_m.camera && !_m.previewVisible && _m.preview != null) {
      _m.showPreview();
    } else {
      _m.toggleCamera();
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = widget.tile;
    final label = t.label.isEmpty ? t.id : t.label;
    final round = t.w == 1 && t.h == 1;
    return ListenableBuilder(
      listenable: _m,
      builder: (context, _) {
        final on = _camera ? _m.camera : _m.mic;
        String? sub = on ? 'On' : 'Off';
        if (_camera && _m.lenses.length > 1) sub = '$sub · ${_m.currentLens?.short ?? ''}';
        if (!_camera && on && _m.micActive != 'builtin') sub = 'On · ${_m.micActiveInput?.label ?? ''}';
        final pv = _m.preview;
        final showing = _camera && _m.previewVisible && pv != null;
        return Semantics(
          label: label,
          button: true,
          toggled: on,
          onTap: _toggle,
          onLongPress: _openSheet,
          excludeSemantics: true,
          child: Listener(
            onPointerDown: (e) => _press(e.localPosition),
            onPointerMove: (e) {
              // A page swipe: not a tap any more.
              if (_moved || !_down || (e.localPosition - _at).distance <= tapSlopOf(context)) return;
              _moved = true;
              _hold?.cancel();
              setState(() => _down = false);
            },
            onPointerUp: (_) => _release(),
            onPointerCancel: (_) => _release(cancel: true),
            child: Stack(
              fit: StackFit.expand,
              children: [
                WControl(
                  icon: kindIcon(t.kind, t.icon),
                  label: label,
                  on: on,
                  pressed: _down,
                  // As the other toggles: a mic icon lights orange.
                  onColor: (t.icon ?? '').contains('mic') ? W.orange : Colors.black,
                  sub: sub,
                  round: round,
                ),
                IgnorePointer(
                  child: AnimatedOpacity(
                    key: const ValueKey('camera-preview-layer'),
                    opacity: showing ? 1 : 0,
                    duration: W.medium,
                    curve: W.ease,
                    child: showing ? _previewLayer(pv, round) : const SizedBox.expand(),
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  /// The picture in the tile's own shape, with the lens in a small pill.
  Widget _previewLayer(CameraPreview pv, bool round) => LayoutBuilder(
    builder: (context, c) {
      final d = math.min(c.maxWidth, c.maxHeight);
      final shape = round ? const CircleBorder() : RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(d / 2)) as ShapeBorder;
      final lens = _m.lenses.length > 1 ? _m.currentLens?.short : null;
      final body = ClipPath(
        clipper: ShapeBorderClipper(shape: shape),
        child: Stack(
          fit: StackFit.expand,
          children: [
            const ColoredBox(color: Colors.black),
            CameraPreviewView(preview: pv),
            Align(
              alignment: const Alignment(0, 0.78),
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                decoration: const ShapeDecoration(color: Color(0x99000000), shape: StadiumBorder()),
                child: Row(mainAxisSize: MainAxisSize.min, children: [
                  Container(width: 6, height: 6, decoration: const BoxDecoration(color: W.red, shape: BoxShape.circle)),
                  if (lens != null) ...[const SizedBox(width: 4), Text(lens, style: W.title(10.5, weight: FontWeight.w600))],
                ]),
              ),
            ),
          ],
        ),
      );
      return AnimatedScale(
        scale: _down ? 0.9 : 1,
        duration: _down ? W.quick : W.medium,
        curve: _down ? Curves.easeOut : W.spring,
        child: round ? Center(child: SizedBox.square(dimension: d, child: body)) : body,
      );
    },
  );
}

Widget _sheetHead(String title, bool on, VoidCallback toggle) => Row(
  children: [
    Expanded(child: Text(title, style: W.title(20, weight: FontWeight.w700))),
    Semantics(
      button: true,
      toggled: on,
      label: on ? 'Turn off' : 'Turn on',
      child: GestureDetector(
        key: const ValueKey('sheet-toggle'),
        onTap: () {
          Fb.tick();
          toggle();
        },
        child: Icon(on ? Icons.toggle_on_rounded : Icons.toggle_off_rounded, size: 44, color: on ? W.green : W.ink3),
      ),
    ),
  ],
);

/// Android said no: what that means, and the way to change it.
class _DeniedNote extends StatelessWidget {
  const _DeniedNote(this.what, this.onSettings);
  final String what;
  final VoidCallback? onSettings;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 8),
    child: Row(
      children: [
        Expanded(child: Text('Mira isn’t allowed to use the $what. Allow it in Android’s settings, then turn it on here.', style: W.body(13.5, color: W.ink2))),
        const SizedBox(width: 12),
        FilledButton(
          key: const ValueKey('open-settings'),
          onPressed: onSettings,
          style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, visualDensity: VisualDensity.compact),
          child: const Text('Open settings'),
        ),
      ],
    ),
  );
}

/// Hold the camera tile: the live picture, the lenses, on/off.
Future<void> showCameraSheet(BuildContext context, DeckState state) =>
    showSheet(context, scrollControlled: true, builder: (_) => CameraSheet(media: state.phoneMedia, onSettings: state.openAppDetails));

class CameraSheet extends StatefulWidget {
  const CameraSheet({super.key, required this.media, this.onSettings});
  final MediaController media;
  final VoidCallback? onSettings;
  @override
  State<CameraSheet> createState() => _CameraSheetState();
}

class _CameraSheetState extends State<CameraSheet> {
  @override
  void initState() {
    super.initState();
    widget.media.holdPreview(true); // live the whole time the sheet is up
  }

  @override
  void dispose() {
    widget.media.holdPreview(false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.media,
    builder: (context, _) {
      final m = widget.media;
      final pv = m.preview;
      return SafeArea(
        top: false,
        child: SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(18, 0, 18, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _sheetHead('Phone camera', m.camera, m.toggleCamera),
              if (m.cameraDenied) _DeniedNote('camera', widget.onSettings),
              const SizedBox(height: 12),
              Center(
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 420),
                  child: AspectRatio(
                    aspectRatio: 16 / 9,
                    child: ClipRSuperellipse(
                      borderRadius: BorderRadius.circular(20),
                      child: ColoredBox(
                        color: W.surfaceLow,
                        child: m.camera && pv != null && m.previewVisible
                            ? CameraPreviewView(preview: pv)
                            : Center(
                                child: Column(mainAxisSize: MainAxisSize.min, children: [
                                  Icon(m.camera ? Icons.videocam_rounded : Icons.videocam_off_rounded, color: W.ink3, size: 30),
                                  const SizedBox(height: 6),
                                  Text(m.camera ? 'Streaming to the PC' : 'Camera is off', style: W.body(13, color: W.ink3)),
                                ]),
                              ),
                      ),
                    ),
                  ),
                ),
              ),
              if (m.lenses.length > 1) ...[
                const SizedBox(height: 16),
                Text('LENS', style: W.eyebrow(11, color: W.ink3)),
                const SizedBox(height: 8),
                LensChips(lenses: m.lenses, current: m.currentLens?.id, onPick: m.setLens),
              ],
              const SizedBox(height: 14),
              _FitRow(on: m.cameraFit, onChanged: m.setCameraFit),
              if ((m.cameraDetail ?? '').isNotEmpty) ...[
                const SizedBox(height: 12),
                Text(m.cameraDetail!, style: W.body(12.5, color: W.ink3)),
              ],
            ],
          ),
        ),
      );
    },
  );
}

/// "Show the whole picture": with the phone upright, black bars at the
/// sides instead of cropping to the PC's 16:9.
class _FitRow extends StatelessWidget {
  const _FitRow({required this.on, required this.onChanged});
  final bool on;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    toggled: on,
    label: 'Show the whole picture',
    child: GestureDetector(
      key: const ValueKey('camera-fit'),
      behavior: HitTestBehavior.opaque,
      onTap: () {
        Fb.tick();
        onChanged(!on);
      },
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text('Show the whole picture', style: W.title(15, weight: FontWeight.w500)),
                const SizedBox(height: 2),
                Text('Phone upright: black bars instead of cropping', style: W.body(12.5, color: W.ink3)),
              ],
            ),
          ),
          const SizedBox(width: 12),
          ExcludeSemantics(
            child: Icon(on ? Icons.toggle_on_rounded : Icons.toggle_off_rounded, size: 40, color: on ? W.green : W.ink3),
          ),
        ],
      ),
    ),
  );
}

/// Hold the mic tile: which phone input feeds the PC, and on/off.
Future<void> showMicSheet(BuildContext context, DeckState state) =>
    showSheet(context, scrollControlled: true, builder: (_) => MicSheet(media: state.phoneMedia, onSettings: state.openAppDetails));

class MicSheet extends StatelessWidget {
  const MicSheet({super.key, required this.media, this.onSettings});
  final MediaController media;
  final VoidCallback? onSettings;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: media,
    builder: (context, _) {
      final m = media;
      final missing = m.micSource != m.micActive;
      final wanted = m.micSource.contains(':') ? m.micSource.split(':').skip(1).join(':') : switch (m.micSource) {
        'wired' => 'The wired headset',
        _ => 'That input',
      };
      return SafeArea(
        top: false,
        child: SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(18, 0, 18, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _sheetHead('Phone mic', m.mic, m.toggleMic),
              if (m.micDenied) _DeniedNote('microphone', onSettings),
              const SizedBox(height: 12),
              Text('INPUT', style: W.eyebrow(11, color: W.ink3)),
              const SizedBox(height: 4),
              if (m.micInputs.isEmpty)
                MicSourceList(inputs: const [MicInput(id: 'builtin', label: 'Phone mic', kind: 'builtin')], active: 'builtin', onPick: (_) {})
              else
                MicSourceList(inputs: m.micInputs, active: m.micActive, onPick: m.setMicSource),
              if (missing) ...[
                const SizedBox(height: 6),
                Text('${wanted.isEmpty ? 'That input' : wanted} isn\'t connected · using the phone mic until it is', style: W.body(12.5, color: W.ink3)),
              ],
              if ((m.micDetail ?? '').isNotEmpty) ...[
                const SizedBox(height: 8),
                Text(m.micDetail!, style: W.body(12.5, color: W.ink3)),
              ],
            ],
          ),
        ),
      );
    },
  );
}
