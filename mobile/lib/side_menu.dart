// The left menu: half the screen, slides over the deck. Connection and PC,
// live previews of every screen, touchpad / edit / settings, and the clock
// with what's playing. Opened by swiping right past Home, a long press on
// empty space, or a two-finger tap (see DeckScreen).

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'main.dart' show DeckGrid;
import 'tiles.dart';
import 'touchpad.dart';

class SideMenu extends StatefulWidget {
  const SideMenu({
    super.key,
    required this.state,
    required this.deck,
    required this.page,
    required this.deckSize,
    required this.onPage,
    required this.onEdit,
    required this.onSettings,
    required this.onClose,
  });
  final DeckState state;
  final DeckLayout deck;
  final int page; // 0 = Home
  final Size deckSize; // the page area, for true-to-shape previews
  final ValueChanged<int> onPage;
  final VoidCallback onEdit, onSettings, onClose;

  @override
  State<SideMenu> createState() => _SideMenuState();
}

class _SideMenuState extends State<SideMenu> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 10), (_) => setState(() {}));
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final (icon, color, how) = switch (s.path) {
      LinkPath.usb => (Icons.usb_rounded, kGreen, s.wifiUp ? 'USB · Wi‑Fi ready' : 'USB'),
      LinkPath.wifi => (Icons.wifi_rounded, const Color(0xFF64D2FF), 'Wi‑Fi'),
      LinkPath.remote => (Icons.public_rounded, kOrange, 'Remote'),
      LinkPath.offline => (Icons.link_off_rounded, kRed, 'Offline'),
    };
    final now = clockNow();
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final count = 1 + widget.deck.pages.length;
    final aspect = widget.deckSize.width / widget.deckSize.height.clamp(1, double.infinity);
    return Material(
      color: const Color(0xFF0E0E10),
      child: SafeArea(
        right: false,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(18, 14, 18, 14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // Connection + PC.
              Row(
                children: [
                  Container(
                    width: 34,
                    height: 34,
                    decoration: BoxDecoration(color: color.withValues(alpha: 0.16), shape: BoxShape.circle),
                    child: Icon(icon, size: 18, color: color),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          s.host ?? 'Not connected',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(color: kText, fontSize: 15, fontWeight: FontWeight.w700),
                        ),
                        Text(how, style: const TextStyle(color: kMuted, fontSize: 12)),
                      ],
                    ),
                  ),
                  IconButton(
                    onPressed: widget.onClose,
                    icon: const Icon(Icons.chevron_left_rounded, color: kMuted),
                  ),
                ],
              ),
              const SizedBox(height: 14),
              const Text(
                'SCREENS',
                style: TextStyle(color: kMuted, fontSize: 11.5, fontWeight: FontWeight.w700, letterSpacing: 1),
              ),
              const SizedBox(height: 8),
              // Live previews, true to shape.
              Expanded(
                child: GridView.builder(
                  padding: EdgeInsets.zero,
                  gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                    crossAxisCount: 3,
                    mainAxisSpacing: 8,
                    crossAxisSpacing: 8,
                    childAspectRatio: aspect * 0.8,
                  ),
                  itemCount: count,
                  itemBuilder: (context, i) => _Thumb(
                    label: i == 0 ? 'Home' : widget.deck.pages[i - 1].name,
                    current: i == widget.page,
                    aspect: aspect,
                    onTap: () {
                      HapticFeedback.selectionClick();
                      widget.onPage(i);
                    },
                    child: i == 0 ? _HomeThumb(state: s) : _PagePreview(state: s, deck: widget.deck, page: widget.deck.pages[i - 1], size: widget.deckSize),
                  ),
                ),
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  _Action(Icons.mouse_rounded, 'Touchpad', () {
                    widget.onClose();
                    Navigator.of(context).push(MaterialPageRoute(builder: (_) => const TouchpadScreen()));
                  }),
                  const SizedBox(width: 8),
                  _Action(Icons.edit_rounded, 'Edit', widget.onEdit),
                  const SizedBox(width: 8),
                  _Action(Icons.tune_rounded, 'Settings', widget.onSettings),
                ],
              ),
              const SizedBox(height: 14),
              // Clock + what's playing.
              Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Text(
                    '${now.hour.toString().padLeft(2, '0')}:${now.minute.toString().padLeft(2, '0')}',
                    style: const TextStyle(color: kText, fontSize: 34, fontWeight: FontWeight.w300, height: 1, fontFeatures: [FontFeature.tabularFigures()]),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: np == null
                        ? const Text('Nothing playing', style: TextStyle(color: kMuted))
                        : Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                np.title,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: const TextStyle(color: kText, fontWeight: FontWeight.w600),
                              ),
                              Text(
                                np.artist,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: const TextStyle(color: kMuted, fontSize: 12),
                              ),
                            ],
                          ),
                  ),
                  if (np != null)
                    IconButton(
                      onPressed: () {
                        HapticFeedback.selectionClick();
                        s.media('PlayPause');
                      },
                      icon: Icon(np.playing ? Icons.pause_rounded : Icons.play_arrow_rounded, color: kText),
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

class _Thumb extends StatelessWidget {
  const _Thumb({required this.label, required this.current, required this.aspect, required this.onTap, required this.child});
  final String label;
  final bool current;
  final double aspect;
  final VoidCallback onTap;
  final Widget child;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onTap: onTap,
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 200),
            decoration: BoxDecoration(
              color: Colors.black,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: current ? Colors.white : Colors.white12, width: current ? 2 : 1),
            ),
            clipBehavior: Clip.antiAlias,
            child: child,
          ),
        ),
        const SizedBox(height: 4),
        Text(
          label,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(color: current ? kText : kMuted, fontSize: 12, fontWeight: current ? FontWeight.w700 : FontWeight.w500),
        ),
      ],
    ),
  );
}

/// A screen, drawn at full size and scaled down (not interactive).
class _PagePreview extends StatelessWidget {
  const _PagePreview({required this.state, required this.deck, required this.page, required this.size});
  final DeckState state;
  final DeckLayout deck;
  final PageDef page;
  final Size size;

  @override
  Widget build(BuildContext context) => IgnorePointer(
    child: ExcludeSemantics(
      child: RepaintBoundary(
        child: FittedBox(
          fit: BoxFit.contain,
          child: SizedBox(
            width: size.width,
            height: size.height,
            child: Padding(
              padding: const EdgeInsets.all(8),
              child: DeckGrid(layout: deck, page: page, state: state, onDragging: (_) {}, onMoveTo: (_) {}),
            ),
          ),
        ),
      ),
    ),
  );
}

class _HomeThumb extends StatelessWidget {
  const _HomeThumb({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) {
    final np = state.nowPlaying;
    final bytes = np?.artKey == null ? null : state.art[np!.artKey];
    return Stack(
      fit: StackFit.expand,
      children: [
        if (bytes != null) Opacity(opacity: 0.35, child: Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)),
        Center(
          child: AspectRatio(
            aspectRatio: 1,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(8),
                child: bytes != null
                    ? Image.memory(bytes, fit: BoxFit.cover, gaplessPlayback: true)
                    : const ColoredBox(
                        color: kTile,
                        child: Icon(Icons.music_note_rounded, color: kMuted),
                      ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _Action extends StatelessWidget {
  const _Action(this.icon, this.label, this.onTap);
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Expanded(
    child: Material(
      color: kTile,
      borderRadius: BorderRadius.circular(16),
      child: InkWell(
        borderRadius: BorderRadius.circular(16),
        onTap: () {
          HapticFeedback.selectionClick();
          onTap();
        },
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 11),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Icon(icon, color: kText, size: 20),
              const SizedBox(width: 8),
              Text(label, style: const TextStyle(color: kText, fontSize: 13, fontWeight: FontWeight.w600)),
            ],
          ),
        ),
      ),
    ),
  );
}
