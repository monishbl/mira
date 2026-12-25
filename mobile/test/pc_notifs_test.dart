// Settings → PC notifications: which of the PC's notifications show here.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    for (final c in ['mira/native', 'mira/discovery', 'mira/net', 'mira/continuity']) {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(MethodChannel(c), (_) async => null);
    }
  });
  var t = 0;
  void note(DeckState s, String app, String title, [String body = '']) => s.applyMessage({'Notification': {'app': app, 'title': title, 'body': body, 'time': ++t}});
  void playing(DeckState s) => s.applyMessage({'NowPlaying': {'player': 'AppleInc.AppleMusicWin', 'title': 'Low Tide', 'artist': 'Arden Vale', 'album': '', 'playing': true, 'position_ms': 1, 'length_ms': 9, 'can_seek': true, 'art_key': null}});

  test('song changes stay away unless asked for; a chat about a song comes', () {
    final s = DeckState()..pressSink = (_) {};
    playing(s);
    note(s, 'Apple Music', 'Low Tide', 'Arden Vale');
    note(s, 'Some Player', 'Now playing', 'Low Tide by Arden Vale');
    note(s, 'Spotify', 'Another one', 'Someone');
    expect(s.bannerSeq, 0);
    expect(s.notifications, isEmpty);
    note(s, 'Chat', 'Alex', 'have you heard Low Tide?');
    note(s, 'Tidal Wave Alerts', 'Storm', 'soon');
    expect(s.bannerSeq, 2);
    s.setPcNotifs(songs: true);
    final before = s.bannerSeq;
    note(s, 'Apple Music', 'Low Tide', 'Arden Vale');
    expect(s.bannerSeq, before + 1);
  });

  test('one app off: gone from the list too, others still come', () {
    final s = DeckState()..pressSink = (_) {};
    note(s, 'Mail', 'New', 'x');
    note(s, 'Chat', 'Alex', 'hi');
    s.setPcNotifApp('Mail', false);
    expect(s.notifications.map((n) => n['app']), ['Chat']);
    note(s, 'Mail', 'Newer', 'x');
    expect(s.notifications.length, 1);
    s.setPcNotifApp('Mail', true);
    note(s, 'Mail', 'Newest', 'x');
    expect(s.notifications.length, 2);
    expect(s.pcNotifApps, ['Chat', 'Mail']);
  });

  test('widget only: listed, no banner; off: nothing', () {
    final s = DeckState()..pressSink = (_) {};
    s.setPcNotifs(show: 'list');
    note(s, 'Chat', 'Alex', 'hi');
    expect((s.bannerSeq, s.notifications.length), (0, 1));
    s.setPcNotifs(show: 'off');
    expect(s.notifications, isEmpty);
    note(s, 'Chat', 'Alex', 'hi again');
    expect((s.bannerSeq, s.notifications.length), (0, 0));
  });

  test('the choice is kept', () async {
    final s = DeckState()..pressSink = (_) {};
    await s.loadPrefs();
    note(s, 'Mail', 'New', 'x');
    s.setPcNotifs(show: 'list', songs: true);
    s.setPcNotifApp('Mail', false);
    await Future<void>.delayed(Duration.zero);
    final again = DeckState()..pressSink = (_) {};
    await again.loadPrefs();
    expect([again.pcNotifs, again.pcNotifSongs, again.pcNotifMuted, again.pcNotifApps], ['list', true, {'Mail'}, ['Mail']]);
  });
}
