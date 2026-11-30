//! Which addresses a phone may dial. The phone never uses the internet: it
//! reaches the PC over USB (the accessory bridge, or adb reverse on
//! loopback) or the PC's address on the same LAN, and the PC does every
//! online thing for it. This is the one place that decides, so a relay, a
//! public address or a name that needs DNS can't slip in from settings, an
//! old saved address or a PC's Welcome.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Why a URL was refused, as the phone shows it.
pub const NOT_LOCAL: &str = "not a USB or LAN address (the phone never goes online)";

/// What kind of local peer an address is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Peer {
    /// This device: loopback or an abstract socket (USB paths).
    Device,
    /// Private, link-local or unique-local: the same network.
    Lan,
    /// Tailscale: 100.64.0.0/10 and fd7a:115c:a1e0::/48. The v4 range is
    /// also carrier-grade NAT on mobile data, where it is the operator's
    /// network, not the PC. Only dialled when the user turned on "Remote
    /// over Tailscale" *and* the exact address came from them or their PC
    /// (see [`may_dial`]); never the general internet.
    Tailnet,
}

/// Classifies a link URL; `None` means it isn't local and must not be
/// dialled. Only IP literals (and `localhost`) count: any other name would
/// need a DNS lookup, which on a phone goes to the operator's or a public
/// resolver, i.e. the internet.
pub fn peer_of(url: &str) -> Option<Peer> {
    if url.starts_with("unix:@") {
        return Some(Peer::Device);
    }
    let rest = url.strip_prefix("ws://").or_else(|| url.strip_prefix("wss://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // No credentials in a link URL: `user@host` could hide the real host.
    if authority.contains('@') {
        return None;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next()?
    } else {
        authority.rsplit_once(':').map_or(authority, |(h, _)| h)
    };
    if host.eq_ignore_ascii_case("localhost") {
        return Some(Peer::Device);
    }
    peer_of_ip(host.parse().ok()?)
}

pub fn peer_of_ip(ip: IpAddr) -> Option<Peer> {
    match ip {
        IpAddr::V4(v) => peer_of_v4(v),
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return peer_of_v4(v4);
            }
            let seg = v.segments()[0];
            if v == Ipv6Addr::LOCALHOST {
                Some(Peer::Device)
            } else if is_tailscale_v6(v) {
                // Inside fc00::/7, but not the LAN: Tailscale's ULA prefix.
                Some(Peer::Tailnet)
            } else if (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80 {
                Some(Peer::Lan)
            } else {
                None
            }
        }
    }
}

/// Tailscale's IPv6 prefix, fd7a:115c:a1e0::/48.
pub fn is_tailscale_v6(v: Ipv6Addr) -> bool {
    let s = v.segments();
    s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
}

/// 100.64.0.0/10: Tailscale's addresses (also carrier-grade NAT).
pub fn is_cgnat_v4(v: Ipv4Addr) -> bool {
    let o = v.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

fn peer_of_v4(v: Ipv4Addr) -> Option<Peer> {
    if v.is_loopback() {
        Some(Peer::Device)
    } else if v.is_private() || v.is_link_local() {
        Some(Peer::Lan)
    } else if is_cgnat_v4(v) {
        Some(Peer::Tailnet)
    } else {
        None
    }
}

/// Whether the phone may dial `url`. `tailnet_allowed`: the user turned on
/// "Remote over Tailscale" (off by default) and this exact tailnet address
/// was added by them or advertised by their PC over USB, so it is their PC
/// on their tailnet rather than whatever the carrier put there. With it
/// false, only this device and the LAN.
pub fn may_dial(url: &str, tailnet_allowed: bool) -> bool {
    match peer_of(url) {
        Some(Peer::Device | Peer::Lan) => true,
        Some(Peer::Tailnet) => tailnet_allowed,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_and_lan_are_local() {
        for u in [
            "unix:@mira-usb",
            "ws://127.0.0.1:7701/link",
            "ws://localhost:7701/link",
            "ws://[::1]:7701/link",
            "ws://192.168.1.5:7701/link",
            "ws://10.0.0.2:7701/link",
            "ws://172.20.1.1:7701/link",
            "ws://169.254.3.4:7701/link",
            "ws://[fd00::1]:7701/link",
            "ws://[fe80::1]:7701/link",
            "ws://[::ffff:192.168.1.5]:7701/link",
            "wss://192.168.1.5/link",
        ] {
            assert!(may_dial(u, false), "{u} is local");
        }
    }

    #[test]
    fn internet_and_names_are_refused() {
        for u in [
            "ws://8.8.8.8:7701/link",
            "wss://203.0.113.7/link",
            "ws://172.32.0.1:7701/link",
            "ws://[2606:4700::1111]:7701/link",
            "ws://[::ffff:8.8.8.8]:7701/link",
            "ws://relay.example.com/link",
            "wss://mira.example.ts.net/link",
            "ws://desk.local:7701/link", // a name: needs DNS
            "ws://localhost.evil.com/link",
            "ws://192.168.1.5@8.8.8.8/link",
            "http://192.168.1.5:7701/link", // not a link scheme
            "ws://0x08080808/link",
            "",
        ] {
            assert!(!may_dial(u, true), "{u} must be refused");
        }
    }

    #[test]
    fn tailnet_only_when_allowed() {
        let u = "ws://100.101.1.2:7701/link";
        assert_eq!(peer_of(u), Some(Peer::Tailnet));
        assert!(!may_dial(u, false));
        assert!(may_dial(u, true));
        // Just outside 100.64/10 is the internet.
        assert!(!may_dial("ws://100.128.0.1:7701/link", true));
        assert!(!may_dial("ws://100.63.255.255:7701/link", true));
    }

    #[test]
    fn tailscale_ranges() {
        // Both of Tailscale's ranges are tailnet: refused with the switch
        // off, allowed with it on (and the address trusted).
        for u in [
            "ws://100.64.0.1:7701/link",
            "ws://100.78.140.29:7701/link",
            "ws://100.127.255.254:7701/link",
            "ws://[fd7a:115c:a1e0::1]:7701/link",
            "ws://[fd7a:115c:a1e0:ab12:4843:cd96:626b:430b]:7701/link",
            "ws://[::ffff:100.100.1.1]:7701/link",
        ] {
            assert_eq!(peer_of(u), Some(Peer::Tailnet), "{u}");
            assert!(!may_dial(u, false), "{u} needs the switch");
            assert!(may_dial(u, true), "{u} with the switch");
        }
        // Next to them: other ULAs stay LAN; the rest is the internet.
        assert_eq!(peer_of("ws://[fd7a:115c:a1e1::1]:7701/link"), Some(Peer::Lan));
        assert_eq!(peer_of("ws://[fd7b:115c:a1e0::1]:7701/link"), Some(Peer::Lan));
        for u in [
            "ws://100.128.0.1:7701/link",
            "ws://101.64.0.1:7701/link",
            "ws://[2001:db8::1]:7701/link",
            "wss://desk.tail1234.ts.net/link", // MagicDNS: a name
        ] {
            assert!(!may_dial(u, true), "{u} is never dialled");
        }
    }
}
