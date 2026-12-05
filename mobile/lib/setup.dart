// The first-launch setup: what Mira needs from Android to work as a desk
// panel, one card each (Allow / Skip, with what Android says right now).
// Shown once over everything (pairing and the link carry on behind it),
// and again from Settings → Permissions. The camera and the microphone
// aren't here: they're asked when first used.
import 'package:material_ui/material_ui.dart';

import 'ask_layer.dart' show askHost;
import 'deck_state.dart';
import 'feedback.dart';
import 'theme.dart';

/// One permission: its id on the phone (see Perms.kt), and why Mira wants it.
typedef SetupPerm = ({String id, IconData icon, Color color, String title, String why});

const setupPerms = <SetupPerm>[
  (
    id: 'notifications',
    icon: Icons.notifications_rounded,
    color: W.red,
    title: 'Notifications',
    why: 'The quiet “connected to your PC” notice, and AI questions while Mira isn’t in front.',
  ),
  (
    id: 'battery',
    icon: Icons.battery_charging_full_rounded,
    color: W.green,
    title: 'No battery restrictions',
    why: 'Keeps the link to your PC alive while the screen is off.',
  ),
  (
    id: 'overlay',
    icon: Icons.open_in_new_rounded,
    color: W.blue,
    title: 'Display over other apps',
    why: 'Mira comes back by itself after an update, and wakes with your PC.',
  ),
  (
    id: 'writeSettings',
    icon: Icons.timer_rounded,
    color: W.indigo,
    title: 'Modify system settings',
    why: 'Turns the screen off on time while your PC is away. Your own screen timeout comes back after.',
  ),
];

/// ColorOS (realme, OPPO), Xiaomi and Samsung have a battery manager of their own.
const oemBackgroundNote = 'On realme / OPPO (ColorOS), Xiaomi and Samsung, also allow background activity in Mira’s app settings → Battery.';

/// Shows the setup over everything while [DeckState.setupShowing].
class SetupLayer extends StatelessWidget {
  const SetupLayer({super.key});

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<DeckState?>(
    valueListenable: askHost,
    builder: (context, s, _) => s == null
        ? const SizedBox.shrink()
        : ValueListenableBuilder<bool>(
            valueListenable: s.setupShowing,
            builder: (context, on, _) => AnimatedSwitcher(
              duration: W.medium,
              child: on ? SetupScreen(key: const ValueKey('setup'), state: s) : const SizedBox.shrink(),
            ),
          ),
  );
}

class SetupScreen extends StatefulWidget {
  const SetupScreen({super.key, required this.state});
  final DeckState state;
  @override
  State<SetupScreen> createState() => _SetupScreenState();
}

class _SetupScreenState extends State<SetupScreen> {
  final skipped = <String>{};
  late final AppLifecycleListener _life;

  @override
  void initState() {
    super.initState();
    widget.state.checkPerms();
    // Most are granted on a system page: read them again on the way back.
    _life = AppLifecycleListener(onResume: widget.state.checkPerms);
  }

  @override
  void dispose() {
    _life.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Material(
    color: W.canvas,
    child: SafeArea(
      child: ValueListenableBuilder<Map<String, bool>>(
        valueListenable: widget.state.perms,
        builder: (context, perms, _) {
          final settled = setupPerms.every((p) => perms[p.id] == true || skipped.contains(p.id));
          return LayoutBuilder(
            builder: (context, c) {
              final cols = c.maxWidth >= 720 ? 2 : 1;
              final cardW = (c.maxWidth - 48 - 14 * (cols - 1)) / cols;
              // The header (and Done) stays put; the cards scroll under it.
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Padding(
                    padding: const EdgeInsets.fromLTRB(24, 20, 24, 14),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text('Set up Mira', style: W.title(28, weight: FontWeight.w700)),
                              const SizedBox(height: 4),
                              Text(
                                'A few things Android needs to let Mira be a desk panel. Change them any time in Settings → Permissions.',
                                style: W.body(14, color: W.ink3),
                              ),
                            ],
                          ),
                        ),
                        const SizedBox(width: 16),
                        FilledButton(
                          key: const ValueKey('setup-done'),
                          onPressed: () {
                            Fb.tick();
                            widget.state.finishSetup();
                          },
                          style: FilledButton.styleFrom(backgroundColor: settled ? Colors.white : W.raised, foregroundColor: settled ? Colors.black : W.ink),
                          child: Text(settled ? 'Done' : 'Skip setup'),
                        ),
                      ],
                    ),
                  ),
                  Expanded(
                    child: SingleChildScrollView(
                      padding: const EdgeInsets.fromLTRB(24, 4, 24, 24),
                      child: Wrap(
                        spacing: 14,
                        runSpacing: 14,
                        children: [
                          for (final p in setupPerms)
                            SizedBox(
                              width: cardW,
                              child: PermCard(
                                perm: p,
                                granted: perms[p.id],
                                skipped: skipped.contains(p.id),
                                onAllow: () => widget.state.askPerm(p.id),
                                onSkip: () => setState(() => skipped.add(p.id)),
                                onAppDetails: p.id == 'battery' ? widget.state.openAppDetails : null,
                              ),
                            ),
                        ],
                      ),
                    ),
                  ),
                ],
              );
            },
          );
        },
      ),
    ),
  );
}

/// One permission's card: what it's for, whether Android has granted it,
/// and Allow / Skip.
class PermCard extends StatelessWidget {
  const PermCard({super.key, required this.perm, required this.granted, required this.skipped, required this.onAllow, required this.onSkip, this.onAppDetails});
  final SetupPerm perm;

  /// null: not known yet.
  final bool? granted;
  final bool skipped;
  final VoidCallback onAllow, onSkip;

  /// The battery card: also open the app's own settings page (OEM battery managers).
  final VoidCallback? onAppDetails;

  @override
  Widget build(BuildContext context) {
    final ok = granted == true;
    final (status, statusColor, statusIcon) = ok
        ? ('Allowed', W.green, Icons.check_circle_rounded)
        : skipped
        ? ('Skipped', W.ink3, Icons.remove_circle_outline_rounded)
        : ('Not allowed yet', W.orange, Icons.error_outline_rounded);
    return AnimatedOpacity(
      duration: W.quick,
      opacity: skipped && !ok ? 0.6 : 1,
      child: DecoratedBox(
        key: ValueKey('perm-${perm.id}'),
        decoration: ShapeDecoration(
          color: const Color(0xFF222225),
          shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(18)),
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 14, 14, 12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Container(
                    width: 30,
                    height: 30,
                    decoration: ShapeDecoration(
                      color: perm.color,
                      shape: RoundedSuperellipseBorder(borderRadius: BorderRadius.circular(8)),
                    ),
                    child: Icon(perm.icon, size: 18, color: Colors.white),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Text(
                      perm.title,
                      style: W.body(15.5, color: W.ink, weight: FontWeight.w600),
                    ),
                  ),
                  Icon(statusIcon, size: 16, color: statusColor),
                  const SizedBox(width: 4),
                  Text(
                    status,
                    key: ValueKey('perm-${perm.id}-status'),
                    style: W.body(12.5, color: statusColor, weight: FontWeight.w500),
                  ),
                ],
              ),
              const SizedBox(height: 8),
              Text(perm.why, style: W.body(13, color: W.ink2)),
              if (onAppDetails != null) ...[const SizedBox(height: 6), Text(oemBackgroundNote, style: W.body(12, color: W.ink3))],
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 4,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  if (!ok)
                    FilledButton(
                      key: ValueKey('perm-${perm.id}-allow'),
                      onPressed: () {
                        Fb.tick();
                        onAllow();
                      },
                      style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, visualDensity: VisualDensity.compact),
                      child: const Text('Allow'),
                    ),
                  if (!ok && !skipped)
                    TextButton(
                      key: ValueKey('perm-${perm.id}-skip'),
                      onPressed: () {
                        Fb.tick();
                        onSkip();
                      },
                      style: TextButton.styleFrom(foregroundColor: W.ink3, visualDensity: VisualDensity.compact),
                      child: const Text('Skip'),
                    ),
                  if (onAppDetails != null)
                    TextButton(
                      key: const ValueKey('perm-app-details'),
                      onPressed: () {
                        Fb.tick();
                        onAppDetails!();
                      },
                      style: TextButton.styleFrom(foregroundColor: W.blue, visualDensity: VisualDensity.compact),
                      child: const Text('App settings'),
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
