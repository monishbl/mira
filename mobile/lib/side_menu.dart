// The left menu: half the screen, slides over the deck. Connection and PC,
// live previews of every screen, touchpad / edit / settings, and the clock
// with what's playing. Opened by swiping right past Home, a long press on
// empty space, or a two-finger tap (see DeckScreen).

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'deck_state.dart';
import 'main.dart' show DeckGrid;
import 'theme.dart';
import 'tiles.dart';
import 'touchpad.dart';
import 'feedback.dart';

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
    this.onFiles,
  });
  final DeckState state;
  final DeckLayout deck;
  final int page; // the pager's index
  final Size deckSize; // the page area, for true-to-shape previews
  final ValueChanged<int> onPage;
  final VoidCallback onEdit, onSettings, onClose;

  /// "Send": files and texts to the PC (and what's on its way).
  final VoidCallback? onFiles;

  @override
  State<SideMenu> createState() => _SideMenuState();
}

class _SideMenuState extends State<SideMenu> {
  Timer? _tick;

  // The clock and link state refresh every 10 s, only while the menu is
  // open: closed, it stays built (offstage, TickerMode off) and this timer
  // rebuilt it unseen every 10 s.
  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final open = shownAt(context);
    if (open && _tick == null) {
      _tick = Timer.periodic(const Duration(seconds: 10), (_) => setState(() {}));
    } else if (!open) {
      _tick?.cancel();
      _tick = null;
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    final (icon, color) = switch (s.path) {
      LinkPath.usb || LinkPath.tether => (Icons.usb_rounded, kGreen),
      LinkPath.wifi => (Icons.wifi_rounded, const Color(0xFF64D2FF)),
      LinkPath.ethernet => (Icons.settings_ethernet_rounded, const Color(0xFF64D2FF)),
      LinkPath.offline => (Icons.link_off_rounded, kRed),
    };
    final how = linkChipText(s.path, wifiUp: s.wifiUp, tetherUp: s.tetherUp, lanVia: s.lanVia);
    final now = clockNow();
    final np = (s.nowPlaying?.title.isNotEmpty ?? false) ? s.nowPlaying : null;
    final count = widget.deck.pages.length;
    final aspect = widget.deckSize.width / widget.deckSize.height.clamp(1, double.infinity);
    return _widgetMenu(context, s, icon, color, how, now, np, count, aspect);
  }
}

extension on _SideMenuState {
  /// Widget style: a dark glass panel with rounded inner edge, screen
  /// previews as squircles, Control Center-like actions and a mini player.
  Widget _widgetMenu(BuildContext context, DeckState s, IconData icon, Color color, String how, DateTime now, NowPlaying? np, int count, double aspect) {
    final bytes = np?.artKey == null ? null : s.art[np!.artKey];
    Widget action(IconData i, String label, VoidCallback onTap) => Expanded(
      child: GestureDetector(
        onTap: () {
          Fb.tick();
          onTap();
        },
        child: Container(
          height: 64,
          decoration: ShapeDecoration(color: W.control, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(20))),
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Icon(i, color: W.ink, size: 22),
              const SizedBox(height: 4),
              Text(label, style: W.body(12, color: W.ink2, weight: FontWeight.w500)),
            ],
          ),
        ),
      ),
    );
    return Glass(
      tint: look.glass == 'all' ? const Color(0x990B0B0D) : const Color(0xFF0B0B0D),
      overImagery: false,
      shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.horizontal(right: Radius.circular(34))),
      child: Material(
        type: MaterialType.transparency,
        child: SafeArea(
          right: false,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(20, 16, 18, 16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(s.host ?? 'Not connected', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(20, weight: FontWeight.w700)),
                          const SizedBox(height: 4),
                          Container(
                            padding: const EdgeInsets.fromLTRB(6, 3, 10, 3),
                            decoration: ShapeDecoration(color: color.withValues(alpha: 0.16), shape: const StadiumBorder()),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [Icon(icon, size: 14, color: color), const SizedBox(width: 5), Text(how, style: W.body(12, color: color, weight: FontWeight.w600))],
                            ),
                          ),
                        ],
                      ),
                    ),
                    Text(
                      '${now.hour.toString().padLeft(2, '0')}:${now.minute.toString().padLeft(2, '0')}',
                      style: W.display(36, weight: FontWeight.w300),
                    ),
                  ],
                ),
                // The other paired PCs, one tap away.
                if (s.pcs.length > 1)
                  Padding(
                    padding: const EdgeInsets.only(top: 10),
                    child: SingleChildScrollView(
                      scrollDirection: Axis.horizontal,
                      child: Row(
                        children: [
                          for (final pc in s.pcs.where((p) => p.key != s.activePc))
                            Padding(
                              padding: const EdgeInsets.only(right: 8),
                              child: ActionChip(
                                avatar: Icon(Icons.computer_rounded, size: 16, color: s.othersUp.contains(pc.key) ? W.green : W.ink3),
                                label: Text([pc.name, if (s.asksOn(pc.key) > 0) '${s.asksOn(pc.key)} waiting'].join(' · ')),
                                labelStyle: W.body(13, color: W.ink),
                                backgroundColor: W.control,
                                side: BorderSide.none,
                                shape: const StadiumBorder(),
                                tooltip: 'Switch to ${pc.name}',
                                onPressed: () {
                                  Fb.click();
                                  widget.onClose();
                                  s.switchPc(pc.key);
                                },
                              ),
                            ),
                        ],
                      ),
                    ),
                  ),
                const SizedBox(height: 16),
                Text('SCREENS', style: W.eyebrow(11)),
                const SizedBox(height: 8),
                Expanded(
                  child: GridView.builder(
                    padding: EdgeInsets.zero,
                    gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(crossAxisCount: 3, mainAxisSpacing: 10, crossAxisSpacing: 10, childAspectRatio: aspect * 0.78),
                    itemCount: count,
                    itemBuilder: (context, i) {
                      final current = i == widget.page;
                      return GestureDetector(
                        onTap: () {
                          Fb.tick();
                          widget.onPage(i);
                        },
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Expanded(
                              child: AnimatedContainer(
                                duration: W.quick,
                                clipBehavior: Clip.antiAlias,
                                decoration: ShapeDecoration(
                                  color: Colors.black,
                                  shape: RoundedSuperellipseBorder(
                                    borderRadius: BorderRadius.circular(14),
                                    side: BorderSide(color: current ? Colors.white : W.hairline, width: current ? 1.5 : 1),
                                  ),
                                ),
                                child: _PagePreview(state: s, deck: widget.deck, page: widget.deck.pages[i], size: widget.deckSize),
                              ),
                            ),
                            const SizedBox(height: 5),
                            Text(
                              widget.deck.pages[i].name,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: W.body(12, color: current ? W.ink : W.ink3, weight: current ? FontWeight.w600 : FontWeight.w500),
                            ),
                          ],
                        ),
                      );
                    },
                  ),
                ),
                const SizedBox(height: 12),
                Row(
                  children: [
                    action(Icons.mouse_rounded, 'Touchpad', () {
                      widget.onClose();
                      Navigator.of(context).push(MaterialPageRoute(builder: (_) => TouchpadScreen(state: s)));
                    }),
                    const SizedBox(width: 8),
                    action(Icons.apps_rounded, 'Edit', widget.onEdit),
                    const SizedBox(width: 8),
                    if (widget.onFiles != null) ...[
                      action(Icons.ios_share_rounded, 'Send', widget.onFiles!),
                      const SizedBox(width: 8),
                    ],
                    action(Icons.tune_rounded, 'Settings', widget.onSettings),
                  ],
                ),
                const SizedBox(height: 10),
                // Mini player.
                Container(
                  padding: const EdgeInsets.all(8),
                  decoration: ShapeDecoration(color: W.control, shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(20))),
                  child: Row(
                    children: [
                      ClipRSuperellipse(
                        borderRadius: BorderRadius.circular(10),
                        child: SizedBox.square(
                          dimension: 40,
                          child: bytes == null ? const ColoredBox(color: W.raised, child: Icon(Icons.music_note_rounded, color: W.ink4, size: 20)) : Image(image: artImage(bytes, max: 160), fit: BoxFit.cover, gaplessPlayback: true),
                        ),
                      ),
                      const SizedBox(width: 10),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(np?.title ?? 'Nothing playing', maxLines: 1, overflow: TextOverflow.ellipsis, style: W.title(14)),
                            if (np != null) Text(np.artist, maxLines: 1, overflow: TextOverflow.ellipsis, style: W.body(12, color: W.ink3)),
                          ],
                        ),
                      ),
                      if (np != null)
                        IconButton(
                          onPressed: () {
                            Fb.tick();
                            s.media('PlayPause');
                          },
                          icon: Icon(np.playing ? Icons.pause_rounded : Icons.play_arrow_rounded, color: W.ink, size: 28),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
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
              child: DeckGrid(layout: deck, page: page, state: state, onDragging: (_) {}, onMoveTo: (_) {}, preview: true),
            ),
          ),
        ),
      ),
    ),
  );
}

/// The side menu's status chip: how the phone reaches the PC. With no link
/// at all it says "Offline" (no PC), never anything about the internet.
/// `wifiUp`: the LAN path is up (over Wi-Fi, or Ethernet per `lanVia`).
String linkChipText(LinkPath path, {required bool wifiUp, bool tetherUp = false, String lanVia = ''}) {
  final lan = lanVia == 'ethernet' ? 'Ethernet' : 'Wi‑Fi';
  return switch (path) {
    LinkPath.usb when tetherUp => 'USB · tethering ready',
    LinkPath.usb => wifiUp ? 'USB · $lan ready' : 'USB',
    LinkPath.tether => wifiUp ? 'USB tethering · $lan ready' : 'USB tethering',
    LinkPath.wifi => 'Wi‑Fi',
    LinkPath.ethernet => 'Ethernet',
    LinkPath.offline => 'Offline',
  };
}
