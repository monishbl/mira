//! LAN discovery: this PC advertises itself over mDNS / DNS-SD as
//! `_mira._tcp` on the device port, so phones on the same network list it
//! (like Moonlight lists Sunshine hosts).
//!
//! * Finding a PC grants nothing. A phone that taps an unpaired PC still
//!   runs the pairing handshake (`mira_link::secure`, SAS code typed on the
//!   PC); a paired one connects with Noise IK, which fails unless the PC
//!   holds the private key the phone remembered.
//! * The TXT record holds only public values ([`txt`]): host name, OS,
//!   protocol version and a fingerprint of the PC's *public* key, so a phone
//!   can tell PCs apart and notice when one's key changed.
//! * Only on LAN interfaces (private IPv4, not loopback, not VPN/container
//!   bridges): the same networks the device port is offered on and the
//!   Windows installer opens the firewall for. On by default; Admin → Devices
//!   turns it off (`discovery: false` in config.json). Off with `--no-lan`.

use crate::hub::Hub;
use mdns_sd::{IfKind, IfPredicate, ServiceDaemon, ServiceInfo};
use std::sync::Arc;
use tracing::{info, warn};

pub const SERVICE: &str = "_mira._tcp.local.";
/// Bumped if the TXT keys change meaning.
const TXT_VERSION: &str = "1";

/// Interface names that are never "the LAN" (containers, VMs, VPNs).
const SKIP: &[&str] = &["docker", "veth", "br-", "virbr", "vEthernet", "tailscale", "utun", "wg", "tun", "zt"];

/// Is this an interface the device port is offered on (a private IPv4
/// address on a real network, not loopback)?
pub fn is_lan(name: &str, ip: std::net::IpAddr, loopback: bool) -> bool {
    !loopback
        && !SKIP.iter().any(|p| name.starts_with(p))
        && matches!(ip, std::net::IpAddr::V4(v4) if v4.is_private())
}

/// The TXT record: public values only.
pub fn txt(host: &str, os: &str, pc_key: &mira_link::secure::Key) -> Vec<(String, String)> {
    vec![
        ("v".into(), TXT_VERSION.into()),
        ("proto".into(), mira_link::PROTOCOL_VERSION.to_string()),
        ("host".into(), host.chars().take(63).collect()),
        ("os".into(), os.into()),
        ("fp".into(), mira_link::secure::fingerprint(pc_key)),
    ]
}

/// A DNS-safe host label from the PC's name.
fn label(host: &str) -> String {
    let l: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let l = l.trim_matches('-').to_string();
    if l.is_empty() { "mira-pc".into() } else { l }
}

struct Advert {
    daemon: ServiceDaemon,
    fullname: String,
}

fn start(port: u16, pc_key: &mira_link::secure::Key) -> mdns_sd::Result<Advert> {
    let daemon = ServiceDaemon::new()?;
    // Nothing (loopback included, which mdns-sd enables by default), then
    // the LAN interfaces only. Re-evaluated as interfaces come and go.
    daemon.disable_interface(IfKind::All)?;
    daemon.enable_interface(IfKind::Predicate(IfPredicate::new(|i| is_lan(&i.name, i.ip(), i.is_loopback()))))?;
    let host = crate::hostname();
    let props = txt(&host, std::env::consts::OS, pc_key);
    let info = ServiceInfo::new(SERVICE, &host, &format!("{}.local.", label(&host)), "", port, &props[..])?
        .enable_addr_auto();
    let fullname = info.get_fullname().to_string();
    daemon.register(info)?;
    Ok(Advert { daemon, fullname })
}

impl Drop for Advert {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// Advertises while `config.discovery` is on; follows the admin toggle.
pub fn spawn(hub: Arc<Hub>, port: u16) {
    let mut cfg = hub.config.subscribe();
    tokio::spawn(async move {
        let mut advert: Option<Advert> = None;
        loop {
            let on = cfg.borrow_and_update().discovery;
            if on && advert.is_none() {
                let key = hub.security.identity.public;
                match tokio::task::spawn_blocking(move || start(port, &key)).await {
                    Ok(Ok(a)) => {
                        info!(service = SERVICE, "LAN discovery on");
                        advert = Some(a);
                    }
                    Ok(Err(e)) => warn!(%e, "LAN discovery unavailable"),
                    Err(_) => {}
                }
            } else if !on && let Some(a) = advert.take() {
                let _ = tokio::task::spawn_blocking(move || drop(a)).await;
                info!("LAN discovery off");
            }
            if cfg.changed().await.is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advert carries public values only: never the private key, never
    /// even the full public key, nor anything about paired devices.
    #[test]
    fn txt_holds_no_secrets() {
        let id = mira_link::secure::Identity::generate();
        let t = txt("desk", "linux", &id.public);
        let keys: Vec<&str> = t.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["v", "proto", "host", "os", "fp"]);
        let priv_hex = crate::security::hex(&id.private);
        let pub_hex = crate::security::hex(&id.public);
        for (k, v) in &t {
            assert!(!v.contains(&priv_hex) && !v.contains(&pub_hex), "{k}");
            assert!(v.len() <= 63, "{k}");
        }
        let fp = &t.iter().find(|(k, _)| k == "fp").unwrap().1;
        assert_eq!(fp, &mira_link::secure::fingerprint(&id.public));
        assert_eq!(fp.len(), 16);
    }

    #[test]
    fn only_lan_interfaces() {
        use std::net::IpAddr;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(is_lan("wlan0", ip("192.168.1.4"), false));
        assert!(is_lan("enp3s0", ip("10.0.0.2"), false));
        assert!(!is_lan("lo", ip("127.0.0.1"), true));
        assert!(!is_lan("docker0", ip("172.17.0.1"), false));
        assert!(!is_lan("tailscale0", ip("100.100.1.1"), false));
        assert!(!is_lan("eth0", ip("8.8.8.8"), false), "public address");
        assert!(!is_lan("eth0", ip("fe80::1"), false));
    }

    /// A phone's USB tethering shows up on the PC as a USB network
    /// adapter (rndis_host / cdc_ncm / cdc_ether) with an address from the
    /// phone's DHCP server, often a random private /24 on Android 11+. It
    /// is a LAN interface: advertised on, and the device port answers there.
    #[test]
    fn usb_tethering_interfaces_are_lan() {
        use std::net::IpAddr;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for (name, addr) in [
            ("enp0s20f0u3", "10.91.85.23"),      // Linux predictable name (USB path)
            ("enp5s0f3u1u4", "192.168.42.77"),   // through a hub
            ("usb0", "192.168.42.10"),           // Linux, older naming
            ("enx2ae5c1f04b1a", "172.20.10.3"),  // Linux, MAC-based name
            ("rndis0", "192.168.42.150"),
            ("Ethernet 3", "10.42.0.5"),         // Windows: "Remote NDIS based Internet Sharing Device"
            ("en7", "172.20.10.2"),              // macOS (HoRNDIS / NCM)
        ] {
            assert!(is_lan(name, ip(addr), false), "{name} {addr}");
        }
        // Still not a container, VPN or virtual bridge, whatever the address.
        for name in ["veth1a2b", "virbr0", "vEthernet (WSL)", "wg0", "tun0", "utun3"] {
            assert!(!is_lan(name, ip("10.91.85.1"), false), "{name}");
        }
    }

    #[test]
    fn host_labels_are_dns_safe() {
        assert_eq!(label("Sam's PC"), "Sam-s-PC");
        assert_eq!(label("!!!"), "mira-pc");
    }

    /// The toggle is part of the config: on unless turned off, and only
    /// written when off.
    #[test]
    fn discovery_toggle_defaults_on() {
        let c: crate::config::Config = serde_json::from_str(r#"{"layouts":{}}"#).unwrap();
        assert!(c.discovery);
        assert!(serde_json::to_value(&c).unwrap().get("discovery").is_none());
        let mut off = c.clone();
        off.discovery = false;
        let j = serde_json::to_value(&off).unwrap();
        assert_eq!(j["discovery"], false);
        let back: crate::config::Config = serde_json::from_value(j).unwrap();
        assert!(!back.discovery);
    }
}
