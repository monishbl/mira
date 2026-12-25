// "Find my phone": the PC asks, the phone rings out loud (FindPhone.kt),
// and this says so over everything until the user has it in hand.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'theme.dart';

class PhoneRing {
  static const _ch = MethodChannel('mira/ring');

  /// The PC that's looking, while it rings.
  static final from = ValueNotifier<String?>(null);

  /// Tells the PC it's over ([DeckState] sets it).
  static VoidCallback? _ended;

  static void start(String pc, VoidCallback ended) {
    _ended = ended;
    from.value = pc;
    _ch.setMethodCallHandler((call) async {
      if (call.method == 'ended') _over();
    });
    _ch.invokeMethod<void>('start', {'from': pc}).catchError((_) => _over());
  }

  static void stop() {
    _ch.invokeMethod<void>('stop').catchError((_) {});
    _over();
  }

  static void _over() {
    if (from.value == null) return;
    from.value = null;
    _ended?.call();
    _ended = null;
  }
}

class FindPhoneLayer extends StatelessWidget {
  const FindPhoneLayer({super.key});

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<String?>(
    valueListenable: PhoneRing.from,
    builder: (context, pc, _) => pc == null
        ? const SizedBox.shrink()
        : Material(
            color: const Color(0xF2000000),
            child: InkWell(
              onTap: PhoneRing.stop,
              child: Center(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.all(24),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      const Icon(Icons.notifications_active_rounded, size: 64, color: W.orange),
                      const SizedBox(height: 16),
                      Text('Here I am', style: W.title(28, weight: FontWeight.w700)),
                      const SizedBox(height: 6),
                      Text('$pc is looking for this phone', textAlign: TextAlign.center, style: W.body(16, color: W.ink2)),
                      const SizedBox(height: 24),
                      FilledButton(
                        onPressed: PhoneRing.stop,
                        style: FilledButton.styleFrom(backgroundColor: Colors.white, foregroundColor: Colors.black, minimumSize: const Size(180, 56)),
                        child: const Text('Found it'),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
  );
}
