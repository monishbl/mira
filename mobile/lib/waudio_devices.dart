// The PC's speakers and microphones (feed `audio:devices`, see the
// daemon's audiodev.rs): no wire changes, taps go back as feed taps.
// An item's `trailing` carries `dir=out|in;kind=…;default=1`; its `tap`
// (`out:<name>` / `in:<name>`) makes it the default and moves what plays
// (or records) over. `next:out` / `next:in` cycle.

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'morph.dart' show showSheet;
import 'theme.dart';
import 'tiles.dart' show Module;
import 'waudio.dart' show feedMeta;
import 'zoom_morph.dart' show laidFor;

const kAudioDevicesFeed = 'audio:devices';

class AudioDevice {
  AudioDevice(this.item) : meta = feedMeta(item['trailing'] as String?);
  final Map item;
  final Map<String, String> meta;

  bool get out => meta['dir'] != 'in';
  String get kind => meta['kind'] ?? '';
  bool get isDefault => meta['default'] == '1';
  String get title => item['title'] as String? ?? '';
  String get sub => item['sub'] as String? ?? '';
  String? get tap => item['tap'] as String?;
  IconData get icon => audioDeviceIcon(kind, out: out);
}

IconData audioDeviceIcon(String kind, {required bool out}) => switch (kind) {
  'headset' => Icons.headset_mic_rounded,
  'headphones' => Icons.headphones_rounded,
  'hdmi' => Icons.tv_rounded,
  'bluetooth' => Icons.bluetooth_audio_rounded,
  'usb' => out ? Icons.usb_rounded : Icons.mic_external_on_rounded,
  'webcam' => Icons.videocam_rounded,
  'phone' => Icons.smartphone_rounded,
  'mic' => Icons.mic_rounded,
  _ => out ? Icons.speaker_rounded : Icons.mic_rounded,
};

List<AudioDevice> audioDevices(DeckState s) => [
  for (final i in ((s.feeds[kAudioDevicesFeed]?['items'] as List?) ?? const []).cast<Map>()) AudioDevice(i),
];

void _switchAudio(DeckState s, String tap) {
  Fb.click();
  s.feedTap(kAudioDevicesFeed, tap);
}

/// "Phone mic" was picked before the phone streamed it: it becomes the
/// PC's mic as soon as the PC lists it (within a few seconds).
DateTime? _phoneMicWanted;

void _pickPhoneMic(DeckState s, List<AudioDevice> devices) {
  final phone = devices.where((d) => d.kind == 'phone').firstOrNull;
  if (phone?.tap != null) return _switchAudio(s, phone!.tap!);
  Fb.click();
  _phoneMicWanted = DateTime.now();
  if (!s.phoneMedia.mic) s.phoneMedia.toggleMic();
}

/// Finishes [_pickPhoneMic] once the PC lists the phone mic.
void _finishPhoneMic(DeckState s, List<AudioDevice> devices) {
  final at = _phoneMicWanted;
  if (at == null) return;
  if (DateTime.now().difference(at) > const Duration(seconds: 15)) {
    _phoneMicWanted = null;
    return;
  }
  final phone = devices.where((d) => d.kind == 'phone').firstOrNull;
  if (phone == null || phone.tap == null) return;
  _phoneMicWanted = null;
  if (!phone.isDefault) WidgetsBinding.instance.addPostFrameCallback((_) => s.feedTap(kAudioDevicesFeed, phone.tap!));
}

/// The PC's speakers and microphones. Small: what's on now (a tap opens
/// both lists, the arrow switches to the next one); bigger: both lists.
class AudioDevicesTile extends StatelessWidget {
  const AudioDevicesTile({super.key, required this.tile, required this.state});
  final TileDef tile;
  final DeckState state;

  @override
  Widget build(BuildContext context) => LayoutBuilder(builder: (context, c) {
    final f = state.feeds[kAudioDevicesFeed];
    final devices = audioDevices(state);
    _finishPhoneMic(state, devices);
    final lk = laidFor(context, c);
    final compact = lk.height < 150 || (lk.width < 260 && lk.height < 260);
    if (compact) return AudioNow(state: state, devices: devices, waiting: f == null, short: lk.height < 100);
    final outs = devices.where((d) => d.out).toList();
    final ins = devices.where((d) => !d.out).toList();
    final split = lk.width >= lk.height * 1.7;
    Widget list(String head, List<AudioDevice> l, {bool input = false}) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(padding: const EdgeInsets.fromLTRB(2, 0, 2, 4), child: Text(head, style: W.eyebrow(10.5, color: W.ink3))),
        for (final d in l) DeviceRow(device: d, onTap: d.tap == null ? null : () => _switchAudio(state, d.tap!)),
        if (input && !l.any((d) => d.kind == 'phone')) _PhoneMicRow(state: state, devices: devices),
      ],
    );
    return Module(
      circle: false,
      padding: 12,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          WHeader(icon: Icons.speaker_group_rounded, title: tile.label.isNotEmpty ? tile.label : 'Audio devices', trailing: f?['status'] as String?),
          const SizedBox(height: 8),
          Expanded(
            child: f == null
                ? const _Empty(icon: Icons.speaker_group_rounded, title: 'Waiting for the PC…')
                : devices.isEmpty
                ? const _Empty(icon: Icons.volume_off_rounded, title: 'No audio devices')
                : split
                ? Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Expanded(child: SingleChildScrollView(child: list('OUTPUT', outs))),
                    const SizedBox(width: 10),
                    Expanded(child: SingleChildScrollView(child: list('INPUT', ins, input: true))),
                  ])
                : ListView(padding: EdgeInsets.zero, children: [
                    list('OUTPUT', outs),
                    const SizedBox(height: 10),
                    list('INPUT', ins, input: true),
                  ]),
          ),
        ],
      ),
    );
  });
}

class _Empty extends StatelessWidget {
  const _Empty({required this.icon, required this.title});
  final IconData icon;
  final String title;
  @override
  Widget build(BuildContext context) => Center(
    child: FittedBox(
      fit: BoxFit.scaleDown,
      child: Column(mainAxisSize: MainAxisSize.min, children: [
        Icon(icon, color: W.ink4, size: 28),
        const SizedBox(height: 6),
        Text(title, textAlign: TextAlign.center, style: W.title(14, color: W.ink2)),
      ]),
    ),
  );
}

/// One device; the one in use is highlighted (and can't be tapped again).
class DeviceRow extends StatelessWidget {
  const DeviceRow({super.key, required this.device, required this.onTap});
  final AudioDevice device;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final on = device.isDefault;
    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Semantics(
        button: true,
        selected: on,
        label: '${device.out ? 'Output' : 'Input'}: ${device.title}${on ? ', in use' : ''}',
        child: Material(
          color: on ? W.rowHi : W.row,
          shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(14)),
          clipBehavior: Clip.antiAlias,
          child: InkWell(
            onTap: on ? null : onTap,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              child: Row(children: [
                Icon(device.icon, size: 20, color: on ? W.blue : W.ink2),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                    Text(device.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                    if (device.sub.isNotEmpty) Text(device.sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(11.5, color: W.ink3)),
                  ]),
                ),
                if (on) const Icon(Icons.check_rounded, size: 18, color: W.blue),
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

/// "Phone mic" while the phone isn't streaming it yet: turns it on, then
/// makes it the PC's microphone.
class _PhoneMicRow extends StatelessWidget {
  const _PhoneMicRow({required this.state, required this.devices});
  final DeckState state;
  final List<AudioDevice> devices;

  @override
  Widget build(BuildContext context) => DeviceRow(
    device: AudioDevice({'title': 'Phone mic', 'sub': state.phoneMedia.mic ? 'Starting…' : 'Use this phone as the mic', 'trailing': 'dir=in;kind=phone'}),
    onTap: () => _pickPhoneMic(state, devices),
  );
}

/// Small sizes: the output and input in use, one line each. A tap opens
/// both lists; the arrow switches to the next one.
class AudioNow extends StatelessWidget {
  const AudioNow({super.key, required this.state, required this.devices, required this.waiting, required this.short});
  final DeckState state;
  final List<AudioDevice> devices;
  final bool waiting, short;

  @override
  Widget build(BuildContext context) {
    AudioDevice? cur(bool out) => devices.where((d) => d.out == out && d.isDefault).firstOrNull;
    Widget line(bool out) {
      final d = cur(out);
      final many = devices.where((x) => x.out == out).length > 1;
      final name = waiting ? '…' : (d?.title ?? (out ? 'No output' : 'No mic'));
      return Row(children: [
        Icon(d?.icon ?? (out ? Icons.speaker_rounded : Icons.mic_rounded), size: short ? 16 : 18, color: d != null ? W.blue : W.ink3),
        SizedBox(width: short ? 6 : 8),
        Expanded(child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(short ? 12.5 : 14))),
        if (many)
          Semantics(
            button: true,
            label: out ? 'Next output' : 'Next microphone',
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => _switchAudio(state, out ? 'next:out' : 'next:in'),
              child: Padding(
                padding: const EdgeInsets.only(left: 4),
                child: Icon(Icons.swap_horiz_rounded, size: short ? 18 : 20, color: W.ink3),
              ),
            ),
          ),
      ]);
    }

    return Semantics(
      button: true,
      label: 'Speakers and mics',
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => showAudioDevices(context, state),
        child: Module(
          circle: false,
          padding: short ? 8 : 12,
          child: Column(mainAxisAlignment: MainAxisAlignment.spaceEvenly, children: [line(true), line(false)]),
        ),
      ),
    );
  }
}

/// Both lists in a sheet (from the small sizes).
void showAudioDevices(BuildContext context, DeckState state) {
  Fb.click();
  showSheet(
    context,
    scrollControlled: true,
    builder: (ctx) => ListenableBuilder(
      listenable: state,
      builder: (ctx, _) {
        final devices = audioDevices(state);
        _finishPhoneMic(state, devices);
        final outs = devices.where((d) => d.out).toList();
        final ins = devices.where((d) => !d.out).toList();
        return SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: SingleChildScrollView(
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Text('Speakers & mics', style: W.title(20, weight: FontWeight.w700)),
                const SizedBox(height: 14),
                Text('OUTPUT', style: W.eyebrow(11, color: W.ink3)),
                const SizedBox(height: 6),
                for (final d in outs) DeviceRow(device: d, onTap: d.tap == null ? null : () => _switchAudio(state, d.tap!)),
                const SizedBox(height: 10),
                Text('INPUT', style: W.eyebrow(11, color: W.ink3)),
                const SizedBox(height: 6),
                for (final d in ins) DeviceRow(device: d, onTap: d.tap == null ? null : () => _switchAudio(state, d.tap!)),
                if (!ins.any((d) => d.kind == 'phone')) _PhoneMicRow(state: state, devices: devices),
              ]),
            ),
          ),
        );
      },
    ),
  );
}
