// Pairing, the phone side: the code to type on the PC, and the PCs found
// on this network. The link (Rust) runs the handshake; this only shows it.
//
// * A PC that doesn't know this phone (on the USB cable once the user taps
//   "Pair over USB", or picked from the list) gets a Noise XX handshake.
//   Nothing pairs by itself. Both ends derive the same 6-digit code; the
//   phone shows it here and the PC's user types it on the PC.
//   A man in the middle would get two different codes.
// * Only once the PC confirms does the phone remember the PC's key.
// * The network list is a hint: a found PC gets nothing until that
//   handshake succeeds, and one that claims a known name with another key
//   is shown as changed and has to be paired again.

import 'dart:async';

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';

/// A pairing waiting for the PC's user.
class PairingInfo {
  PairingInfo(this.code, this.host, this.os, this.fingerprint, this.path, this.expiresAt);
  final String code, host, os, fingerprint, path;
  final DateTime expiresAt;
}

/// A PC advertising Mira on this network (`_mira._tcp`).
class FoundPc {
  FoundPc(this.name, this.address, this.port, this.host, this.os, this.fp);
  final String name, address, host, os, fp;
  final int port;

  String get url => 'ws://$address:$port/link';

  static FoundPc? fromMap(Map<String, dynamic> m) {
    final addr = m['address'] as String?;
    final port = (m['port'] as num?)?.toInt() ?? 7701;
    if (addr == null || addr.isEmpty || port <= 0 || port > 65535) return null;
    String s(String k) => (m[k] as String? ?? '').trim();
    final fp = s('fp').toLowerCase();
    return FoundPc(s('name'), addr, port, s('host').isEmpty ? s('name') : s('host'), s('os'), RegExp(r'^[0-9a-f]{16}$').hasMatch(fp) ? fp : '');
  }
}

enum FoundStatus { paired, changed, unpaired }

IconData osIcon(String os) => switch (os) {
  'windows' => Icons.desktop_windows_rounded,
  'macos' => Icons.laptop_mac_rounded,
  _ => Icons.computer_rounded,
};

/// "ab12cd34ef56…" as "ab12 cd34 ef56 7890".
String spacedFingerprint(String fp) =>
    [for (var i = 0; i < fp.length; i += 4) fp.substring(i, (i + 4).clamp(0, fp.length))].join(' ');

/// The code to type on the PC, big; or why pairing stopped.
class PairingPanel extends StatefulWidget {
  const PairingPanel({super.key, required this.state});
  final DeckState state;

  @override
  State<PairingPanel> createState() => _PairingPanelState();
}

class _PairingPanelState extends State<PairingPanel> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final p = s.pairing;
    final failed = s.pairFailed;
    final left = p == null ? 0 : p.expiresAt.difference(DateTime.now()).inSeconds.clamp(0, 999);
    final via = p?.path == 'usb' ? 'USB' : 'Wi‑Fi';
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 16),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 460),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(p == null ? Icons.link_rounded : osIcon(p.os), size: 34, color: failed == null ? W.ink2 : W.orange),
              const SizedBox(height: 12),
              Text(
                failed != null ? 'Not paired' : 'Pair with ${p?.host ?? 'your PC'}',
                textAlign: TextAlign.center,
                style: W.title(20),
              ),
              const SizedBox(height: 6),
              Text(
                failed ?? 'Type this code on your PC, in the Mira prompt or Admin → Devices (or `mirad pair`).',
                textAlign: TextAlign.center,
                style: W.body(14, color: W.ink3),
              ),
              const SizedBox(height: 22),
              if (p != null && failed == null) ...[
                Semantics(
                  label: 'Pairing code ${p.code.split('').join(' ')}',
                  child: FittedBox(
                    child: Text(p.code, style: W.display(64, weight: FontWeight.w500)),
                  ),
                ),
                const SizedBox(height: 14),
                Text('Over $via · ${left > 0 ? '${left ~/ 60}:${(left % 60).toString().padLeft(2, '0')} left' : 'timing out'}', style: W.eyebrow(11)),
                const SizedBox(height: 6),
                if (p.fingerprint.isNotEmpty)
                  Text('PC key ${spacedFingerprint(p.fingerprint)}', style: W.eyebrow(10)),
                const SizedBox(height: 22),
                TextButton(
                  onPressed: () {
                    Fb.tick();
                    s.cancelPairing();
                  },
                  child: Text('Cancel', style: W.body(15, color: W.ink2, weight: FontWeight.w500)),
                ),
              ] else
                Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    TextButton(
                      onPressed: () {
                        Fb.tick();
                        s.dismissPairing();
                      },
                      child: Text('Close', style: W.body(15, color: W.ink2, weight: FontWeight.w500)),
                    ),
                    const SizedBox(width: 12),
                    FilledButton(
                      style: FilledButton.styleFrom(backgroundColor: W.blue),
                      onPressed: () {
                        Fb.tick();
                        s.retryPairing();
                      },
                      child: const Text('Try again'),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// "Pair over USB": the PC on the cable may pair once. With a PC already
/// paired the user confirms first, since a new pairing switches to it.
Future<bool> askPairOverUsb(BuildContext context, DeckState s) async {
  if (s.pcKey != null || s.pcs.isNotEmpty) {
    final name = s.pcs.where((p) => p.key == s.activePc).firstOrNull?.name ?? s.host ?? 'your PC';
    final go = await showDialog<bool>(
      context: context,
      builder: (c) => AlertDialog(
        title: const Text('Pair the PC on the USB cable?'),
        content: Text(
          'This phone is paired with $name. If the PC on the cable is another one, '
          'Mira shows a code to type on it and then switches to that PC. '
          'Only go on if you are pairing a PC yourself.',
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(c, false), child: const Text('Cancel')),
          TextButton(onPressed: () => Navigator.pop(c, true), child: const Text('Pair')),
        ],
      ),
    );
    if (go != true) return false;
  }
  await s.pairOverUsb();
  return true;
}

/// "PCs on this network": tap a paired one to connect, a new one to pair.
class FoundPcList extends StatelessWidget {
  const FoundPcList({super.key, required this.state, this.dense = false, this.onPairing});
  final DeckState state;
  final bool dense;

  /// Pairing starts: whatever covers the deck closes, since the code to
  /// type shows there ([PairingPanel]).
  final VoidCallback? onPairing;

  @override
  Widget build(BuildContext context) {
    final s = state;
    final list = s.found.values.toList()..sort((a, b) => a.host.toLowerCase().compareTo(b.host.toLowerCase()));
    if (list.isEmpty) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        child: Text('No PCs found yet. Mira must be running on a PC on this Wi‑Fi.', style: W.body(13, color: W.ink3)),
      );
    }
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final f in list) _row(context, f),
      ],
    );
  }

  Future<void> _pair(FoundPc f) {
    final started = state.pairWith(f.url);
    onPairing?.call();
    return started;
  }

  Widget _row(BuildContext context, FoundPc f) {
    final (status, entry) = state.statusOf(f);
    final active = entry != null && entry.key == state.activePc && status == FoundStatus.paired;
    final (sub, color) = switch (status) {
      FoundStatus.paired => (active ? 'Paired · this PC' : 'Paired', W.green),
      FoundStatus.changed => ('Its key changed: pair again to trust it', W.orange),
      FoundStatus.unpaired => ('Not paired · tap to pair', W.ink3),
    };
    return InkWell(
      onTap: () async {
        Fb.tick();
        switch (status) {
          case FoundStatus.paired:
            if (!active) await state.connectFound(f, entry!);
          case FoundStatus.changed:
            final go = await showDialog<bool>(
              context: context,
              builder: (c) => AlertDialog(
                title: Text('${f.host} has a different key'),
                content: Text(
                  'This PC answers with another key than the ${entry!.name} you paired with '
                  '(it may have been reinstalled, or it is another machine). '
                  'Mira won\'t trust it until you pair again and type the code on that PC.',
                ),
                actions: [
                  TextButton(onPressed: () => Navigator.pop(c, false), child: const Text('Not now')),
                  TextButton(onPressed: () => Navigator.pop(c, true), child: const Text('Pair again')),
                ],
              ),
            );
            if (go == true) await _pair(f);
          case FoundStatus.unpaired:
            await _pair(f);
        }
      },
      child: Padding(
        padding: EdgeInsets.symmetric(horizontal: 14, vertical: dense ? 7 : 10),
        child: Row(
          children: [
            Container(
              width: 30,
              height: 30,
              decoration: ShapeDecoration(
                color: status == FoundStatus.paired ? W.blue : W.raised,
                shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(8)),
              ),
              child: Icon(osIcon(f.os), size: 18, color: Colors.white),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(f.host, style: W.body(15, color: W.ink, weight: FontWeight.w500)),
                  Text('$sub · ${f.address}', style: W.body(12, color: color)),
                ],
              ),
            ),
            Icon(
              switch (status) {
                FoundStatus.paired => active ? Icons.check_rounded : Icons.chevron_right_rounded,
                FoundStatus.changed => Icons.warning_amber_rounded,
                FoundStatus.unpaired => Icons.add_link_rounded,
              },
              color: status == FoundStatus.changed ? W.orange : W.ink3,
            ),
          ],
        ),
      ),
    );
  }
}
