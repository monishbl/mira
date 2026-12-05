/// "Sleep with the PC → Turn the screen off after": how long the dark screen
/// stays on before Android turns it off.
///
/// While Mira is dark for the PC, Android's own screen timeout is shortened
/// to the chosen one (never lengthened), with "Modify system settings". The
/// phone side (ScreenTimeout.kt) saves the user's value before changing it
/// and puts it back as soon as Mira lights again, leaves the front, stops,
/// or starts next time.
///
/// Pure logic, so it can be tested; DeckState asks the phone for the
/// user's timeout and applies what [darkTimeout] says.
library;

/// The choice meaning "leave Android's own timeout alone".
const androidTimeout = 0;

/// The default: five minutes.
const defaultScreenOff = 5 * 60 * 1000;

/// Settings → Screen & power → Turn the screen off after (ms → label).
const screenOffChoices = <int, String>{
  30 * 1000: '30 s',
  60 * 1000: '1 min',
  2 * 60 * 1000: '2 min',
  5 * 60 * 1000: '5 min',
  10 * 60 * 1000: '10 min',
  androidTimeout: 'Android’s',
};

/// A saved choice that isn't offered (any more): the default.
int screenOffChoice(int? saved) => saved != null && screenOffChoices.containsKey(saved) ? saved : defaultScreenOff;

/// The screen timeout to set while dark, in ms, or null to leave Android's
/// alone: the chosen one is Android's own, Mira may not change it
/// ([canWrite]), the user's is unknown, or already as short.
int? darkTimeout({required int chosenMs, required int? userMs, required bool canWrite}) {
  if (chosenMs <= androidTimeout || !canWrite || userMs == null) return null;
  // Some phones store "never" as a negative or huge number: longer either way.
  if (userMs > 0 && userMs <= chosenMs) return null;
  return chosenMs;
}

/// Settings → Screen & power: should it show the "allow Modify system
/// settings" hint? Only when it would make a difference.
bool needsWriteSettings({required bool sleepWithPc, required int chosenMs, required bool canWrite}) =>
    sleepWithPc && chosenMs != androidTimeout && !canWrite;
