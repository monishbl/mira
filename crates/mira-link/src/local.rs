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
    /// 100.64.0.0/10. Tailscale uses it, but so does carrier-grade NAT on
    /// mobile data, where it is the operator's network, not the PC. Only
    /// dialled when the user allowed that exact address.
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
            } else if (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80 {
                Some(Peer::Lan)
            } else {
                None
            }
        }
    }
}

fn peer_of_v4(v: Ipv4Addr) -> Option<Peer> {
    let o = v.octets();
    if v.is_loopback() {
        Some(Peer::Device)
    } else if v.is_private() || v.is_link_local() {
        Some(Peer::Lan)
    } else if o[0] == 100 && (o[1] & 0xc0) == 64 {
        Some(Peer::Tailnet)
    } else {
        None
    }
}

/// Whether the phone may dial `url`. `tailnet_allowed`: the user added this
/// exact 100.64/10 address themselves (settings or pairing), so it is their
/// PC on their tailnet rather than whatever the carrier put there.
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
}
