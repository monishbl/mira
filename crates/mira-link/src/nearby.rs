//! The phone's own networks, and finding its PC on them without typing.
//!
//! * [`Medium`]: what an interface is. Only USB tethering, Wi-Fi and
//!   Ethernet are ever used; cellular, VPN and anything unknown never are
//!   (the phone never goes online, and a carrier's 10.x network is not the
//!   LAN even though the address looks private).
//! * [`route`]: whether (and over what) the phone may dial a LAN address,
//!   given its interfaces right now.
//! * [`tether_hosts`] + [`probe`]: on a USB tether link the PC's address is
//!   whatever the phone's DHCP server gave it, and apps can't read the
//!   leases or the neighbour table. So the phone tries the remembered
//!   address first, then every host of the link's subnet (a /24 at most),
//!   with a short TCP connect to the device port and nothing sent. A host
//!   that answers still has to complete Noise IK with the PC key the phone
//!   paired with before it gets anything (see `secure`): a stranger that
//!   happens to listen on the port learns nothing and is ignored.

use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::sync::mpsc;

/// What a network interface of the phone is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Medium {
    /// USB tethering (rndis0, ncm0, usb0): the PC is on the other end of the cable.
    Tether,
    Wifi,
    Ethernet,
    /// Mobile data: never dialled.
    Cellular,
    /// A VPN: never dialled.
    Vpn,
    /// Anything else (Wi-Fi Direct, Bluetooth, unknown): not used.
    Other,
}

impl Medium {
    /// From Android's transport for the interface's network (`"wifi"`,
    /// `"ethernet"`, `"cellular"`, `"vpn"`, `"usb"`, `"bluetooth"`; empty
    /// when the interface isn't a network of its own, as tethering's
    /// downstream interface isn't) and, failing that, its name.
    pub fn of(name: &str, transport: &str) -> Medium {
        let n = name.to_ascii_lowercase();
        // A name that is mobile data or a VPN wins over anything else said
        // about it: never dial those.
        if is_cellular_name(&n) {
            return Medium::Cellular;
        }
        if is_vpn_name(&n) {
            return Medium::Vpn;
        }
        match transport {
            "cellular" => return Medium::Cellular,
            "vpn" => return Medium::Vpn,
            "wifi" => return Medium::Wifi,
            "ethernet" => return Medium::Ethernet,
            // The phone using a USB network as its own uplink: the PC is
            // the other end of that cable as well.
            "usb" => return Medium::Tether,
            "" => {}
            _ => return Medium::Other,
        }
        if is_tether_name(&n) {
            Medium::Tether
        } else if n.starts_with("wlan") || n.starts_with("swlan") {
            Medium::Wifi
        } else if n.starts_with("eth") {
            Medium::Ethernet
        } else {
            Medium::Other
        }
    }

    /// A network the phone may reach its PC on.
    pub fn is_local(self) -> bool {
        matches!(self, Medium::Tether | Medium::Wifi | Medium::Ethernet)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Medium::Tether => "tether",
            Medium::Wifi => "wifi",
            Medium::Ethernet => "ethernet",
            Medium::Cellular => "cellular",
            Medium::Vpn => "vpn",
            Medium::Other => "other",
        }
    }
}

/// Android's USB tethering interfaces (TetheringConfiguration's defaults:
/// `usb\d`, `rndis\d`, and `ncm\d` for NCM on Android 11+).
fn is_tether_name(n: &str) -> bool {
    ["rndis", "ncm", "usb"].iter().any(|p| {
        n.strip_prefix(p)
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Mobile data on Qualcomm (rmnet, rmnet_data, v4-rmnet for 464xlat),
/// MediaTek (ccmni), Unisoc (seth, sipa), Exynos (rmnet, pdp), and clat.
fn is_cellular_name(n: &str) -> bool {
    [
        "rmnet", "v4-rmnet", "ccmni", "v4-ccmni", "pdp", "seth", "sipa", "clat", "v4-", "wwan",
        "radio", "r_rmnet",
    ]
    .iter()
    .any(|p| n.starts_with(p))
}

fn is_vpn_name(n: &str) -> bool {
    ["tun", "ppp", "ipsec", "wg", "tailscale", "utun", "nordlynx"]
        .iter()
        .any(|p| n.starts_with(p))
}

/// One IPv4 address of one of the phone's interfaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub addr: Ipv4Addr,
    pub prefix: u8,
    pub medium: Medium,
}

impl Iface {
    /// From what Android reports. Only private or link-local IPv4
    /// addresses: a public one is never a link to the PC.
    pub fn parse(name: &str, addr: &str, prefix: u8, transport: &str) -> Option<Iface> {
        let addr: Ipv4Addr = addr.trim().parse().ok()?;
        if !(addr.is_private() || addr.is_link_local()) || prefix > 32 {
            return None;
        }
        Some(Iface {
            name: name.into(),
            addr,
            prefix,
            medium: Medium::of(name, transport),
        })
    }

    fn mask(&self) -> u32 {
        if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(self.prefix))
        }
    }

    /// The link's broadcast address.
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) | !self.mask())
    }

    /// Is `ip` on this interface's link (same subnet)?
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let m = self.mask();
        u32::from(ip) & m == u32::from(self.addr) & m
    }
}

/// Where the phone would reach the LAN address `ip`, if anywhere it may:
/// the link it is on (USB tethering, Wi-Fi or Ethernet), or, for a
/// routed address on no link of the phone (another subnet of the home
/// network), Wi-Fi or Ethernet when one is up. `None`: only mobile data or
/// a VPN would carry it, or no local network is up: don't dial.
pub fn route(ifaces: &[Iface], ip: Ipv4Addr) -> Option<Medium> {
    if let Some(i) = ifaces.iter().find(|i| i.contains(ip)) {
        return i.medium.is_local().then_some(i.medium);
    }
    any_lan(ifaces)
}

/// Wi-Fi or Ethernet, if either is up (Wi-Fi first).
pub fn any_lan(ifaces: &[Iface]) -> Option<Medium> {
    [Medium::Wifi, Medium::Ethernet]
        .into_iter()
        .find(|m| ifaces.iter().any(|i| i.medium == *m))
}

/// The USB tethering links.
pub fn tethers(ifaces: &[Iface]) -> impl Iterator<Item = &Iface> {
    ifaces.iter().filter(|i| i.medium == Medium::Tether)
}

/// Hosts are probed in a /24 at most.
pub const MAX_PREFIX_HOSTS: u8 = 24;

/// The addresses to try for the PC on tether link `iface`: `preferred`
/// ones on that link first (remembered, or found with mDNS), then every
/// other host of the subnet. A subnet wider than a /24 is cut to the /24
/// around the phone's own address. Never the phone itself, the network or
/// the broadcast address.
pub fn tether_hosts(iface: &Iface, preferred: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let me = u32::from(iface.addr);
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for p in preferred {
        if iface.contains(*p) && *p != iface.addr && !out.contains(p) {
            out.push(*p);
        }
    }
    match iface.prefix {
        32 => {}
        31 => {
            let other = Ipv4Addr::from(me ^ 1);
            if !out.contains(&other) {
                out.push(other);
            }
        }
        p => {
            let p = p.max(MAX_PREFIX_HOSTS);
            let mask = u32::MAX << (32 - u32::from(p));
            let net = me & mask;
            let last = net | !mask;
            for h in (net + 1)..last {
                let ip = Ipv4Addr::from(h);
                if h != me && !out.contains(&ip) {
                    out.push(ip);
                }
            }
        }
    }
    out
}

/// Tries a TCP connect to `port` on every host at once, each for at most
/// `wait`, and sends nothing. Yields the hosts that accepted, in the order
/// they answered; the channel ends when every attempt has finished.
/// Dropping the receiver stops the remaining attempts.
///
/// All at once on purpose: on a cable an absent host never answers (no ARP
/// reply), so the whole subnet costs one `wait`, not one per host.
pub fn probe(hosts: Vec<Ipv4Addr>, port: u16, wait: Duration) -> mpsc::Receiver<Ipv4Addr> {
    let (tx, rx) = mpsc::channel(hosts.len().max(1));
    tokio::spawn(async move {
        let mut set = tokio::task::JoinSet::new();
        for h in hosts {
            set.spawn(async move {
                match tokio::time::timeout(wait, tokio::net::TcpStream::connect((h, port))).await {
                    Ok(Ok(_)) => Some(h), // closed again at once
                    _ => None,
                }
            });
        }
        loop {
            tokio::select! {
                _ = tx.closed() => return, // the JoinSet's drop aborts the rest
                r = set.join_next() => match r {
                    None => return,
                    Some(Ok(Some(h))) => {
                        if tx.send(h).await.is_err() {
                            return;
                        }
                    }
                    Some(_) => {}
                },
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn interfaces_are_classified() {
        // USB tethering's downstream interface is not a network of its own:
        // no transport, known by its name.
        for n in ["rndis0", "ncm0", "usb0", "rndis1"] {
            assert_eq!(Medium::of(n, ""), Medium::Tether, "{n}");
        }
        assert_eq!(Medium::of("usb", ""), Medium::Other, "no digits");
        assert_eq!(Medium::of("usbnet", ""), Medium::Other);
        assert_eq!(Medium::of("wlan0", "wifi"), Medium::Wifi);
        assert_eq!(Medium::of("wlan0", ""), Medium::Wifi);
        assert_eq!(Medium::of("eth0", "ethernet"), Medium::Ethernet);
        assert_eq!(Medium::of("eth1", ""), Medium::Ethernet);
        assert_eq!(
            Medium::of("enx00e04c680001", "ethernet"),
            Medium::Ethernet,
            "USB-C Ethernet adapter"
        );
        // Never dialled, whatever Android says the transport is.
        for n in [
            "rmnet_data0",
            "rmnet0",
            "ccmni1",
            "v4-rmnet_data0",
            "clat4",
            "seth_lte0",
            "r_rmnet_data0",
        ] {
            assert_eq!(Medium::of(n, ""), Medium::Cellular, "{n}");
            assert_eq!(Medium::of(n, "wifi"), Medium::Cellular, "{n}");
            assert!(!Medium::of(n, "").is_local());
        }
        for n in ["tun0", "ppp0", "ipsec0", "wg0", "tailscale0"] {
            assert_eq!(Medium::of(n, ""), Medium::Vpn, "{n}");
            assert!(!Medium::of(n, "ethernet").is_local(), "{n}");
        }
        assert_eq!(Medium::of("eth0", "cellular"), Medium::Cellular);
        assert_eq!(Medium::of("wlan0", "vpn"), Medium::Vpn);
        assert_eq!(Medium::of("p2p0", ""), Medium::Other);
        assert_eq!(Medium::of("bt-pan", "bluetooth"), Medium::Other);
        assert_eq!(Medium::of("anything", "usb"), Medium::Tether);
    }

    #[test]
    fn only_private_ipv4_interfaces() {
        assert!(Iface::parse("rndis0", "10.91.85.129", 24, "").is_some());
        assert!(Iface::parse("wlan0", "192.168.1.20", 24, "wifi").is_some());
        assert!(
            Iface::parse("rmnet0", "8.8.4.4", 24, "cellular").is_none(),
            "public"
        );
        assert!(
            Iface::parse("wlan0", "fe80::1", 64, "wifi").is_none(),
            "IPv6"
        );
        assert!(Iface::parse("wlan0", "nonsense", 24, "wifi").is_none());
        assert!(Iface::parse("wlan0", "10.0.0.1", 33, "wifi").is_none());
    }

    #[test]
    fn lan_addresses_go_over_local_networks_only() {
        let wifi = Iface::parse("wlan0", "192.168.1.20", 24, "wifi").unwrap();
        let tether = Iface::parse("rndis0", "10.91.85.129", 24, "").unwrap();
        let cell = Iface::parse("rmnet_data0", "10.45.7.9", 30, "cellular").unwrap();
        let eth = Iface::parse("eth0", "172.16.4.2", 16, "ethernet").unwrap();
        let all = [wifi.clone(), tether.clone(), cell.clone()];
        assert_eq!(route(&all, ip("192.168.1.5")), Some(Medium::Wifi));
        assert_eq!(route(&all, ip("10.91.85.40")), Some(Medium::Tether));
        // On the carrier's link: never, even with Wi-Fi up.
        assert_eq!(route(&all, ip("10.45.7.10")), None);
        // Routed (another subnet of the home network): through Wi-Fi.
        assert_eq!(route(&all, ip("192.168.7.5")), Some(Medium::Wifi));
        // Mobile data only: nothing is dialled, saved addresses included.
        assert_eq!(route(std::slice::from_ref(&cell), ip("192.168.1.5")), None);
        assert_eq!(route(&[], ip("192.168.1.5")), None);
        // Only a tether link: its own subnet, nothing routed.
        assert_eq!(
            route(std::slice::from_ref(&tether), ip("192.168.1.5")),
            None
        );
        // A USB-C Ethernet adapter works like Wi-Fi.
        assert_eq!(
            route(&[eth.clone(), cell], ip("172.16.9.9")),
            Some(Medium::Ethernet)
        );
        assert_eq!(route(&[eth], ip("10.0.0.9")), Some(Medium::Ethernet));
        assert_eq!(tethers(&all).count(), 1);
    }

    #[test]
    fn tether_candidates() {
        let t = Iface::parse("rndis0", "10.91.85.129", 24, "").unwrap();
        let hosts = tether_hosts(
            &t,
            &[ip("10.91.85.40"), ip("192.168.1.5"), ip("10.91.85.129")],
        );
        // The remembered address first; off-link and own addresses dropped.
        assert_eq!(hosts[0], ip("10.91.85.40"));
        assert_eq!(hosts.len(), 253, ".1-.254 minus the phone");
        assert!(!hosts.contains(&ip("10.91.85.129")));
        assert!(!hosts.contains(&ip("10.91.85.0")) && !hosts.contains(&ip("10.91.85.255")));
        assert!(!hosts.contains(&ip("192.168.1.5")));
        assert_eq!(
            hosts.iter().filter(|h| **h == ip("10.91.85.40")).count(),
            1,
            "no duplicates"
        );
        // Wider than a /24: only the /24 around the phone.
        let wide = Iface::parse("ncm0", "172.20.3.7", 16, "").unwrap();
        let h = tether_hosts(&wide, &[]);
        assert_eq!(h.len(), 253);
        assert!(h.iter().all(|a| a.octets()[..3] == [172, 20, 3]));
        // Narrow subnets.
        let p30 = Iface::parse("usb0", "192.168.42.1", 30, "").unwrap();
        assert_eq!(tether_hosts(&p30, &[]), [ip("192.168.42.2")]);
        let p31 = Iface::parse("usb0", "192.168.42.1", 31, "").unwrap();
        assert_eq!(tether_hosts(&p31, &[]), [ip("192.168.42.0")]);
        let p32 = Iface::parse("usb0", "192.168.42.1", 32, "").unwrap();
        assert!(tether_hosts(&p32, &[]).is_empty());
    }

    /// The probe finds the one host listening, quickly, and the others
    /// (refused or silent) only cost the timeout once.
    #[tokio::test]
    async fn probe_finds_the_listening_host() {
        // 127.0.0.0/8 is all loopback on Linux: a listener on .7 and nothing
        // on the other hosts of the "subnet".
        let l = match tokio::net::TcpListener::bind("127.0.0.7:0").await {
            Ok(l) => l,
            Err(_) => return, // no 127/8 aliasing on this OS
        };
        let port = l.local_addr().unwrap().port();
        let hosts: Vec<Ipv4Addr> = (1..=20)
            .map(|i| Ipv4Addr::new(127, 0, 0, i))
            .filter(|h| *h != ip("127.0.0.7"))
            .chain([ip("127.0.0.7")])
            .collect();
        let t = std::time::Instant::now();
        let mut rx = probe(hosts, port, Duration::from_millis(300));
        let mut got = vec![];
        while let Some(h) = rx.recv().await {
            got.push(h);
        }
        assert_eq!(got, [ip("127.0.0.7")]);
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        // Nothing was sent: the listener sees a connection and an EOF.
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = [0u8; 8];
        let n = tokio::io::AsyncReadExt::read(&mut s, &mut buf)
            .await
            .unwrap_or(0);
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn probe_of_nothing_ends() {
        let mut rx = probe(vec![], 7701, Duration::from_millis(50));
        assert_eq!(rx.recv().await, None);
    }
}
