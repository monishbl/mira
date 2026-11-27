import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:wakelock_plus/wakelock_plus.dart';

import 'deck_state.dart';
import 'src/rust/frb_generated.dart';
import 'tiles.dart';
import 'touchpad.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init();
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
  WakelockPlus.enable(); // a desk panel should stay on
  runApp(const MiraApp());
}

class MiraApp extends StatelessWidget {
  const MiraApp({super.key});
  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Mira',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      brightness: Brightness.dark,
      scaffoldBackgroundColor: kBg,
      colorScheme: const ColorScheme.dark(primary: kAccent, secondary: kAccent2, surface: kTile),
      fontFamily: 'Roboto',
    ),
    home: const DeckScreen(),
  );
}

class DeckScreen extends StatefulWidget {
  /// [state] and [autoStart] exist for tests/previews that render the deck
  /// without a live link.
  const DeckScreen({super.key, this.state, this.autoStart = true});
  final DeckState? state;
  final bool autoStart;
  @override
  State<DeckScreen> createState() => _DeckScreenState();
}

class _DeckScreenState extends State<DeckScreen> {
  late final DeckState state = widget.state ?? DeckState();
  final pager = PageController();
  int page = 0;

  @override
  void initState() {
    super.initState();
    if (!widget.autoStart) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final v = View.of(context);
      state.start(screenW: v.physicalSize.width.round(), screenH: v.physicalSize.height.round());
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: ListenableBuilder(
          listenable: state,
          builder: (context, _) {
            final layout = state.layout;
            return Padding(
              padding: const EdgeInsets.fromLTRB(12, 6, 12, 12),
              child: Column(
                children: [
                  _TopBar(
                    state: state,
                    page: page,
                    onPage: (i) =>
                        pager.animateToPage(i, duration: const Duration(milliseconds: 250), curve: Curves.easeOut),
                    onSettings: _settings,
                  ),
                  const SizedBox(height: 10),
                  Expanded(
                    child: layout == null
                        ? _Waiting(state: state)
                        : PageView.builder(
                            controller: pager,
                            itemCount: layout.pages.length,
                            onPageChanged: (i) => setState(() => page = i),
                            itemBuilder: (context, i) => _Grid(layout: layout, page: layout.pages[i], state: state),
                          ),
                  ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }

  void _settings() => showModalBottomSheet(
    context: context,
    backgroundColor: kTile,
    isScrollControlled: true,
    builder: (_) => _Settings(state: state),
  );
}

class _TopBar extends StatelessWidget {
  const _TopBar({required this.state, required this.page, required this.onPage, required this.onSettings});
  final DeckState state;
  final int page;
  final ValueChanged<int> onPage;
  final VoidCallback onSettings;

  @override
  Widget build(BuildContext context) {
    final pages = state.layout?.pages ?? const [];
    return LayoutBuilder(
      builder: (context, c) {
        final narrow = c.maxWidth < 560;
        return SizedBox(
          height: 36,
          child: Row(
            children: [
              Container(
                width: 18,
                height: 18,
                decoration: BoxDecoration(gradient: kGradient, borderRadius: BorderRadius.circular(6)),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  child: Row(
                    children: [
                      for (var i = 0; i < pages.length; i++)
                        Padding(
                          padding: const EdgeInsets.only(right: 4),
                          child: TextButton(
                            onPressed: () => onPage(i),
                            style: TextButton.styleFrom(
                              foregroundColor: i == page ? kText : kMuted,
                              backgroundColor: i == page ? kTileHi : null,
                              padding: const EdgeInsets.symmetric(horizontal: 14),
                              minimumSize: const Size(0, 32),
                            ),
                            child: Text(pages[i].name, style: const TextStyle(fontWeight: FontWeight.w600)),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
              ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 240),
                child: _LinkChip(state: state, compact: narrow),
              ),
              IconButton(
                tooltip: 'Touchpad & keyboard',
                visualDensity: VisualDensity.compact,
                onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const TouchpadScreen())),
                icon: const Icon(Icons.mouse_rounded, color: kMuted),
              ),
              IconButton(
                visualDensity: VisualDensity.compact,
                onPressed: onSettings,
                icon: const Icon(Icons.tune_rounded, color: kMuted),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _LinkChip extends StatelessWidget {
  const _LinkChip({required this.state, this.compact = false});
  final DeckState state;
  final bool compact;
  @override
  Widget build(BuildContext context) {
    final (icon, label, color) = switch (state.path) {
      LinkPath.usb => (Icons.usb_rounded, 'USB', const Color(0xFF34D399)),
      LinkPath.wifi => (Icons.wifi_rounded, 'Wi-Fi', const Color(0xFF60A5FA)),
      LinkPath.remote => (Icons.public_rounded, 'Remote', const Color(0xFFFBBF24)),
      LinkPath.offline => (Icons.link_off_rounded, 'Offline', const Color(0xFFF87171)),
    };
    final backup = state.path == LinkPath.usb && state.wifiUp;
    return AnimatedContainer(
      duration: const Duration(milliseconds: 200),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(color: color.withValues(alpha: 0.12), borderRadius: BorderRadius.circular(99)),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(icon, size: 16, color: color),
          if (!compact) const SizedBox(width: 6),
          if (!compact)
            Flexible(
              child: Text(
                '$label${state.host != null ? ' · ${state.host}' : ''}',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(color: color, fontWeight: FontWeight.w600, fontSize: 12.5),
              ),
            ),
          if (backup) ...[
            const SizedBox(width: 6),
            Tooltip(
              message: 'Wi-Fi ready as backup',
              child: Icon(Icons.wifi_rounded, size: 14, color: color.withValues(alpha: 0.6)),
            ),
          ],
        ],
      ),
    );
  }
}

class _Grid extends StatelessWidget {
  const _Grid({required this.layout, required this.page, required this.state});
  final DeckLayout layout;
  final PageDef page;
  final DeckState state;
  static const gap = 10.0;

  /// Layouts are designed landscape. In portrait the grid is transposed
  /// (columns become rows), which keeps neighbours next to each other.
  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, c) {
      final portrait = c.maxHeight > c.maxWidth && layout.cols > layout.rows;
      final cols = portrait ? layout.rows : layout.cols;
      final rows = portrait ? layout.cols : layout.rows;
      final cw = (c.maxWidth - gap * (cols - 1)) / cols;
      final ch = (c.maxHeight - gap * (rows - 1)) / rows;
      return Stack(
        children: [
          for (final t in page.tiles)
            Builder(
              builder: (_) {
                final (x, y, w, h) = portrait ? (t.y, t.x, t.h, t.w) : (t.x, t.y, t.w, t.h);
                return Positioned(
                  left: x * (cw + gap),
                  top: y * (ch + gap),
                  width: w * cw + (w - 1) * gap,
                  height: h * ch + (h - 1) * gap,
                  child: buildTile(t, state),
                );
              },
            ),
        ],
      );
    },
  );
}

class _Waiting extends StatelessWidget {
  const _Waiting({required this.state});
  final DeckState state;
  @override
  Widget build(BuildContext context) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const SizedBox(width: 28, height: 28, child: CircularProgressIndicator(strokeWidth: 2.5, color: kAccent)),
        const SizedBox(height: 18),
        const Text(
          'Looking for your PC…',
          style: TextStyle(color: kText, fontSize: 17, fontWeight: FontWeight.w600),
        ),
        const SizedBox(height: 6),
        Text(
          state.lanUrls.isEmpty
              ? 'Connect over USB once (USB debugging on) and Mira\nremembers your PC for Wi-Fi.'
              : 'Trying USB and ${state.lanUrls.length} Wi-Fi address(es).',
          textAlign: TextAlign.center,
          style: const TextStyle(color: kMuted),
        ),
      ],
    ),
  );
}

class _Settings extends StatefulWidget {
  const _Settings({required this.state});
  final DeckState state;
  @override
  State<_Settings> createState() => _SettingsState();
}

class _SettingsState extends State<_Settings> {
  final addr = TextEditingController();

  @override
  Widget build(BuildContext context) {
    final s = widget.state;
    return Padding(
      padding: EdgeInsets.fromLTRB(20, 20, 20, 20 + MediaQuery.of(context).viewInsets.bottom),
      child: ListenableBuilder(
        listenable: s,
        builder: (context, _) => Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Connection',
              style: TextStyle(color: kText, fontSize: 18, fontWeight: FontWeight.w700),
            ),
            const SizedBox(height: 12),
            _kv('PC', s.host ?? '—'),
            _kv('USB', s.usbUp ? (s.path == LinkPath.usb ? 'connected · active' : 'connected') : 'not connected'),
            _kv(
              'Wi-Fi',
              s.wifiUp ? (s.path == LinkPath.wifi ? 'connected · active' : 'connected · standby') : 'not connected',
            ),
            const SizedBox(height: 12),
            const Text(
              'Known PC addresses',
              style: TextStyle(color: kMuted, fontWeight: FontWeight.w600),
            ),
            for (final u in s.lanUrls)
              Text(
                u,
                style: const TextStyle(color: kText, fontFamily: 'monospace', fontSize: 12.5),
              ),
            if (s.lanUrls.isEmpty)
              const Text('None yet: plug in USB once, or add one below.', style: TextStyle(color: kMuted)),
            const SizedBox(height: 12),
            Row(
              children: [
                Expanded(
                  child: TextField(
                    controller: addr,
                    style: const TextStyle(color: kText),
                    decoration: const InputDecoration(hintText: 'PC IP, e.g. 192.168.1.20', isDense: true),
                  ),
                ),
                const SizedBox(width: 10),
                FilledButton(
                  onPressed: () {
                    if (addr.text.trim().isNotEmpty) s.addPcAddress(addr.text.trim());
                    addr.clear();
                  },
                  child: const Text('Add'),
                ),
              ],
            ),
            TextButton(onPressed: s.forgetPcAddresses, child: const Text('Forget addresses')),
            const Divider(color: kLine),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              value: s.stayConnected,
              onChanged: s.setStayConnected,
              title: const Text('Stay connected with the screen off', style: TextStyle(color: kText)),
              subtitle: const Text(
                'Shows a quiet notification while Mira runs in the background.',
                style: TextStyle(color: kMuted),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _kv(String k, String v) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 3),
    child: Row(
      children: [
        SizedBox(
          width: 70,
          child: Text(k, style: const TextStyle(color: kMuted)),
        ),
        Expanded(
          child: Text(v, style: const TextStyle(color: kText)),
        ),
      ],
    ),
  );
}
