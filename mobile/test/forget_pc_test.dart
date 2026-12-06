import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  test('an old single-PC setting moves into the list once', () async {
    SharedPreferences.setMockInitialValues({'pc_key': 'AAAA', 'lan_urls': ['ws://192.168.0.5:7701/link']});
    final s = DeckState();
    await s.loadPcsForTest();
    expect(s.pcs.map((p) => p.key), ['AAAA']);
    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getString('pc_key'), isNull);
    expect(prefs.getString('pcs'), isNotNull);
  });

  test('a forgotten PC does not come back from the old setting', () async {
    // Every PC forgotten (an empty list was saved), an old pc_key still there.
    SharedPreferences.setMockInitialValues({'pcs': '[]', 'pc_key': 'AAAA'});
    final s = DeckState();
    await s.loadPcsForTest();
    expect(s.pcs, isEmpty);
    expect(s.activePc, isNull);
    expect((await SharedPreferences.getInstance()).getString('pc_key'), isNull);
  });
}
