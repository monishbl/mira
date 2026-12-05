// How the phone reaches its PC: USB (accessory / adb), USB tethering,
// Wi-Fi or Ethernet. The phone tells them apart and shows which one is
// carrying the link; mobile data and VPNs are never used.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mira/deck_state.dart';
import 'package:mira/side_menu.dart';
import 'package:mira/src/rust/api/client.dart' as link;

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    for (final c in ['mira/native', 'mira/discovery', 'mira/net']) {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(MethodChannel(c), (_) async => null);
    }
  });

  link.LinkEvent status(String? active, {bool usb = false, bool tether = false, bool lan = false, String via = ''}) =>
      link.LinkEvent.status(active: active, usb: usb, lan: lan, host: 'desk', tether: tether, lanVia: via);

  test('tethering and mobile-data interface names', () {
    for (final n in ['rndis0', 'ncm0', 'usb0', 'rndis1']) {
      expect(isTetherIface(n), isTrue, reason: n);
    }
    for (final n in ['wlan0', 'eth0', 'usb', 'usbnet0x', 'rmnet_data0']) {
      expect(isTetherIface(n), isFalse, reason: n);
    }
    for (final n in ['rmnet_data0', 'ccmni1', 'v4-rmnet_data0', 'tun0', 'wg0']) {
      expect(isCellularOrVpnIface(n, ''), isTrue, reason: n);
    }
    expect(isCellularOrVpnIface('wlan0', 'wifi'), isFalse);
    expect(isCellularOrVpnIface('eth0', 'ethernet'), isFalse);
    expect(isCellularOrVpnIface('eth0', 'cellular'), isTrue);
    expect(isCellularOrVpnIface('wlan0', 'vpn'), isTrue);
  });

  test('interfaces: tethering is noticed, mobile data is not a way to the PC', () {
    final s = DeckState()..pressSink = (_) {};
    var changes = 0;
    s.addListener(() => changes++);
    s.onInterfaces([
      {'name': 'wlan0', 'address': '192.168.1.20', 'prefix': 24, 'transport': 'wifi'},
      {'name': 'rmnet_data0', 'address': '10.45.7.9', 'prefix': 30, 'transport': 'cellular'},
    ]);
    expect(s.tetherOn, isFalse);
    s.onInterfaces([
      {'name': 'wlan0', 'address': '192.168.1.20', 'prefix': 24, 'transport': 'wifi'},
      {'name': 'rndis0', 'address': '10.91.85.129', 'prefix': 24, 'transport': ''},
      {'name': 'rmnet_data0', 'address': '10.45.7.9', 'prefix': 30, 'transport': 'cellular'},
    ]);
    expect(s.tetherOn, isTrue);
    final n = changes;
    // Only mobile data changed: nothing the phone uses for the PC did.
    s.onInterfaces([
      {'name': 'wlan0', 'address': '192.168.1.20', 'prefix': 24, 'transport': 'wifi'},
      {'name': 'rndis0', 'address': '10.91.85.129', 'prefix': 24, 'transport': ''},
      {'name': 'rmnet_data0', 'address': '10.45.9.1', 'prefix': 30, 'transport': 'cellular'},
    ]);
    expect(changes, n);
    s.onInterfaces(null);
    expect(s.tetherOn, isFalse);
  });

  test('the path the link reports, and what it is called', () {
    final s = DeckState()..pressSink = (_) {};
    s.applyEvent(status('tether', tether: true, lan: true, via: 'wifi'));
    expect(s.path, LinkPath.tether);
    expect(s.tetherUp, isTrue);
    expect(s.statusText, 'Connected to desk over USB tethering · Wi-Fi ready');
    expect(linkChipText(s.path, wifiUp: s.wifiUp, tetherUp: s.tetherUp, lanVia: s.lanVia), 'USB tethering · Wi‑Fi ready');
    expect(s.wantedLocks.wifi, isFalse, reason: 'the cable carries it');

    s.applyEvent(status('lan', lan: true, via: 'ethernet'));
    expect(s.path, LinkPath.ethernet);
    expect(s.statusText, 'Connected to desk over Ethernet');
    expect(linkChipText(s.path, wifiUp: true, lanVia: 'ethernet'), 'Ethernet');
    expect(s.wantedLocks.wifi, isFalse, reason: 'no Wi-Fi lock for Ethernet');

    s.applyEvent(status('lan', lan: true, via: 'wifi'));
    expect(s.path, LinkPath.wifi);
    expect(s.statusText, 'Connected to desk over Wi-Fi');
    expect(s.wantedLocks.wifi, isTrue);

    s.applyEvent(status('usb', usb: true, tether: true, lan: true, via: 'wifi'));
    expect(s.path, LinkPath.usb);
    expect(s.statusText, 'Connected to desk over USB · tethering ready');
    expect(linkChipText(LinkPath.usb, wifiUp: true, tetherUp: true), 'USB · tethering ready');

    s.applyEvent(status(null));
    expect(s.path, LinkPath.offline);
    expect(s.statusText, 'Looking for your PC…');
  });

  test('side menu chip for each path', () {
    expect(linkChipText(LinkPath.tether, wifiUp: false), 'USB tethering');
    expect(linkChipText(LinkPath.usb, wifiUp: true, lanVia: 'ethernet'), 'USB · Ethernet ready');
    expect(linkChipText(LinkPath.ethernet, wifiUp: true), 'Ethernet');
  });
}
