/// "Sleep with the PC": when should the phone's screen go off?
///
/// While nobody is at the PC (it's locked, its displays are off, it's going
/// to sleep, or its keyboard and mouse have been idle; the PC says which in
/// a `Presence` message) or no PC has been connected for [grace]. The grace
/// keeps a USB↔Wi-Fi hop or a daemon restart from blanking the screen.
///
/// Pure logic (the clock is passed in) so it can be tested; DeckState owns
/// one and applies what [dark] says.
library;

class PcSleep {
  PcSleep({this.grace = const Duration(seconds: 20)});

  /// How long the link may be down before it counts as "no PC".
  final Duration grace;

  /// The setting ("Sleep with the PC", default on).
  bool enabled = true;

  /// The PC's last word: 'Active', 'Locked', 'DisplayOff', 'Sleeping' or 'Idle'.
  String pcState = 'Active';

  /// When the link went down (null: it's up).
  DateTime? offlineSince;

  /// A `Presence` came in on the current session (see [welcomed]).
  bool _heardThisSession = false;

  /// You woke the phone by hand while the PC was still away: it stays on
  /// until the PC comes back (and goes away again).
  bool overridden = false;

  /// A PC has been connected since the app started. Before that, no PC
  /// isn't a reason to sleep (you may be setting it up, or it's off).
  bool _everOnline = false;

  /// The link is up or down.
  void link(bool online, DateTime now) {
    if (online) {
      _everOnline = true;
      offlineSince = null;
    } else if (_everOnline) {
      offlineSince ??= now;
    }
  }

  /// Another PC, or none: nothing known about it yet (see [_everOnline]).
  void forget() {
    pcState = 'Active';
    offlineSince = null;
    _heardThisSession = _everOnline = overridden = false;
  }

  /// A new session started: whatever the PC said before is old news until
  /// its next Presence.
  void newSession() => _heardThisSession = false;

  /// The PC's `Presence` message.
  void presence(String state) {
    pcState = state;
    _heardThisSession = true;
  }

  /// The PC's `Welcome` (each session; a PC that knows sends its Presence
  /// just before). None first: an older PC that can't tell, so count it
  /// as someone being there.
  void welcomed() {
    if (!_heardThisSession) pcState = 'Active';
    _heardThisSession = false;
  }

  /// Why the phone should sleep now (null: it shouldn't).
  String? reason(DateTime now) {
    final since = offlineSince;
    if (since != null && now.difference(since) >= grace) return 'offline';
    // Within the grace the PC's last word stands (locked and then gone
    // doesn't light the screen for those seconds).
    return pcState == 'Active' ? null : pcState;
  }

  /// When [reason] next changes by the clock alone (the grace running
  /// out), or null if only an event can change it.
  DateTime? nextCheck(DateTime now) {
    final since = offlineSince;
    if (since == null) return null;
    final at = since.add(grace);
    return at.isAfter(now) ? at : null;
  }

  /// Screen off now? Also forgets a hand-wake once the PC is back.
  bool dark(DateTime now) {
    final r = reason(now);
    if (r == null) overridden = false;
    return enabled && !overridden && r != null;
  }

  /// You touched the dark screen: stay on until the PC is back.
  void wakeByHand() => overridden = true;
}
