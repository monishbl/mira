// Files: send photos, videos, files and the clipboard to the PC, see what's
// on its way either way, answer the PC's offers. Widget (Apple) style: a
// card with grouped inset lists, like Settings.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'feedback.dart';
import 'files.dart';
import 'theme.dart';
import 'wsheets.dart';

void showFilesSheet(BuildContext context, DeckState s) =>
    showCard<void>(context, maxWidth: 560, builder: (_) => FilesSheet(files: s.files, pc: s.host ?? 'PC'));

class FilesSheet extends StatelessWidget {
  const FilesSheet({super.key, required this.files, required this.pc});
  final FileShare files;
  final String pc;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: files,
    builder: (context, _) => WSheet(
      title: 'Files',
      subtitle: files.ready ? 'Connected to $pc' : 'Not connected: files wait for $pc',
      children: [FilesGroups(files: files, pc: pc)],
    ),
  );
}

/// The groups (also on Settings → Files).
class FilesGroups extends StatelessWidget {
  const FilesGroups({super.key, required this.files, required this.pc});
  final FileShare files;
  final String pc;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: files,
    builder: (context, _) {
      final list = files.transfers.where((t) => t.status != 'asking').toList();
      final finished = list.where((t) => t.finished).length;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (files.offers.isNotEmpty)
            WGroup(
              title: '$pc wants to send',
              children: [for (final o in files.offers) _OfferRow(offer: o, files: files)],
            ),
          WGroup(
            title: 'Send to $pc',
            footer: files.ready ? null : "Not connected right now: what you send waits on the phone and goes as soon as $pc is back.",
            children: [
              WRow(
                icon: Icons.photo_library_rounded,
                iconColor: W.blue,
                title: 'Photos & videos',
                chevron: true,
                onTap: () => files.pickMedia(),
              ),
              WRow(icon: Icons.folder_rounded, iconColor: W.orange, title: 'Files', chevron: true, onTap: () => files.pickFiles()),
              WRow(
                icon: Icons.content_paste_rounded,
                iconColor: W.purple,
                title: 'The clipboard',
                sub: 'A text or link: it lands on $pc\'s clipboard',
                onTap: () async {
                  final d = await Clipboard.getData(Clipboard.kTextPlain);
                  final t = d?.text?.trim() ?? '';
                  if (t.isEmpty) return;
                  files.sendText(t);
                },
              ),
            ],
          ),
          if (list.isNotEmpty)
            WGroup(
              title: 'Recent',
              footer: 'Files from $pc are in Download/Mira; photos and videos also in the gallery (Pictures/Mira, Movies/Mira).',
              children: [
                for (final t in list) TransferRow(t: t, files: files, pc: pc),
                if (finished > 0) WRow(icon: Icons.clear_all_rounded, iconColor: W.raised, title: 'Clear finished', onTap: files.clear),
              ],
            ),
          WGroup(
            title: 'Receiving',
            children: [
              WRow(
                icon: Icons.verified_user_rounded,
                iconColor: W.green,
                title: 'Ask before accepting files from the PC',
                sub: files.askFirst ? 'You answer each file here' : 'Files from your paired PC just arrive',
                trailing: wSwitch(files.askFirst, files.setAskFirst),
              ),
            ],
          ),
        ],
      );
    },
  );
}

class _OfferRow extends StatelessWidget {
  const _OfferRow({required this.offer, required this.files});
  final FileOffer offer;
  final FileShare files;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
    child: Row(
      children: [
        _Kind(mime: offer.mime, incoming: true),
        const SizedBox(width: 12),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(offer.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(15.5, color: W.ink, weight: FontWeight.w500)),
              Text(humanSize(offer.size), style: W.body(12.5, color: W.ink3)),
            ],
          ),
        ),
        _Pill(label: 'Decline', onTap: () => files.decline(offer)),
        const SizedBox(width: 8),
        _Pill(label: 'Accept', primary: true, onTap: () => files.accept(offer)),
      ],
    ),
  );
}

/// One transfer: what, which way, how far; cancel while it's on, open or
/// share once a file from the PC is here.
class TransferRow extends StatelessWidget {
  const TransferRow({super.key, required this.t, required this.files, required this.pc});
  final Xfer t;
  final FileShare files;
  final String pc;

  @override
  Widget build(BuildContext context) {
    final failed = t.status == 'failed';
    final received = !t.outgoing && t.status == 'done' && t.text == null && t.path.isNotEmpty;
    final title = t.text != null ? t.text!.replaceAll('\n', ' ') : t.name;
    return InkWell(
      onTap: received
          ? () {
              Fb.tick();
              files.open(t);
            }
          : null,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
        child: Row(
          children: [
            _Kind(mime: t.text != null ? 'text/plain' : t.mime, incoming: !t.outgoing),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(15, color: W.ink, weight: FontWeight.w500)),
                  const SizedBox(height: 2),
                  Text(
                    statusLine(t, pc),
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: W.body(12.5, color: failed ? W.red : W.ink3),
                  ),
                  if (t.active || (t.status == 'waiting' && t.done > 0)) ...[
                    const SizedBox(height: 6),
                    ClipRRect(
                      borderRadius: BorderRadius.circular(3),
                      child: LinearProgressIndicator(
                        value: t.progress,
                        minHeight: 4,
                        backgroundColor: W.raised,
                        valueColor: AlwaysStoppedAnimation(t.active ? W.blue : W.ink4),
                      ),
                    ),
                  ],
                ],
              ),
            ),
            if (!t.finished)
              _Round(icon: Icons.close_rounded, label: 'Cancel', onTap: () => files.cancel(t))
            else if (received) ...[
              _Round(icon: Icons.ios_share_rounded, label: 'Share', onTap: () => files.share(t)),
            ] else if (t.status == 'done')
              const Icon(Icons.check_circle_rounded, color: W.green, size: 20),
          ],
        ),
      ),
    );
  }
}

/// The file's kind in a coloured squircle, with its direction.
class _Kind extends StatelessWidget {
  const _Kind({required this.mime, required this.incoming});
  final String mime;
  final bool incoming;

  @override
  Widget build(BuildContext context) {
    final (icon, color) = mime.startsWith('image/')
        ? (Icons.photo_rounded, W.blue)
        : mime.startsWith('video/')
        ? (Icons.movie_rounded, W.purple)
        : mime.startsWith('audio/')
        ? (Icons.music_note_rounded, W.red)
        : mime == 'text/plain'
        ? (Icons.notes_rounded, W.teal)
        : (Icons.insert_drive_file_rounded, W.orange);
    return SizedBox(
      width: 30,
      height: 30,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          Container(
            width: 30,
            height: 30,
            decoration: ShapeDecoration(color: color, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(8))),
            child: Icon(icon, size: 18, color: Colors.white),
          ),
          Positioned(
            right: -4,
            bottom: -4,
            child: Container(
              width: 16,
              height: 16,
              decoration: const BoxDecoration(color: Color(0xFF222225), shape: BoxShape.circle),
              child: Icon(incoming ? Icons.south_rounded : Icons.north_rounded, size: 11, color: W.ink2, semanticLabel: incoming ? 'from the PC' : 'to the PC'),
            ),
          ),
        ],
      ),
    );
  }
}

class _Round extends StatelessWidget {
  const _Round({required this.icon, required this.label, required this.onTap});
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: label,
    child: GestureDetector(
      onTap: () {
        Fb.tick();
        onTap();
      },
      child: Container(
        width: 34,
        height: 34,
        margin: const EdgeInsets.only(left: 8),
        decoration: const BoxDecoration(color: W.raised, shape: BoxShape.circle),
        child: Icon(icon, size: 18, color: W.ink2),
      ),
    ),
  );
}

class _Pill extends StatelessWidget {
  const _Pill({required this.label, required this.onTap, this.primary = false});
  final String label;
  final VoidCallback onTap;
  final bool primary;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onTap: () {
      Fb.tick();
      onTap();
    },
    child: Container(
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
      decoration: ShapeDecoration(color: primary ? W.blue : W.raised, shape: const StadiumBorder()),
      child: Text(label, style: W.body(14, color: W.ink, weight: FontWeight.w600)),
    ),
  );
}
