import 'package:flutter/material.dart';

import 'ask_layer.dart' show askHost;
import 'deck_state.dart';

/// "Sleep with the PC": black over everything while nobody is at the PC
/// (the backlight is at 0 meanwhile, and Android turns the screen off). A
/// tap lights Mira again until the PC is back.
class PcDarkLayer extends StatelessWidget {
  const PcDarkLayer({super.key});

  static String why(String? reason) => switch (reason) {
    'Locked' => 'Your PC is locked',
    'DisplayOff' => 'Your PC’s screens are off',
    'Sleeping' => 'Your PC is asleep',
    'Idle' => 'Nobody at your PC',
    'offline' => 'No PC connected',
    _ => '',
  };

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<DeckState?>(
    valueListenable: askHost,
    builder: (context, s, _) => s == null
        ? const SizedBox.shrink()
        : ValueListenableBuilder<bool>(
            valueListenable: s.pcDark,
            builder: (context, dark, _) => !dark
                ? const SizedBox.shrink()
                : GestureDetector(
                    key: const ValueKey('pc-dark'),
                    behavior: HitTestBehavior.opaque,
                    onTap: s.wakeByHand,
                    child: ColoredBox(
                      color: Colors.black,
                      child: Center(
                        child: Text(
                          '${why(s.pcAway)}\nTap to use Mira',
                          textAlign: TextAlign.center,
                          style: const TextStyle(color: Color(0x47FFFFFF), fontSize: 14, height: 1.5, decoration: TextDecoration.none),
                        ),
                      ),
                    ),
                  ),
          ),
  );
}
