//! The one door to the network. Every outbound HTTP request mirad makes goes
//! through [`Net`], so the "Offline (no internet)" switch is enforced here and
//! nowhere else: while it's on, only loopback and LAN hosts are reached.
//!
//! Three locks, so no path slips past: the URL is checked before a request is
//! built (a public IP literal never leaves the process), redirects are checked
//! hop by hop (a LAN box can't bounce us to the internet), and DNS answers are
//! filtered (any name that resolves only to public addresses is refused).
//! Names themselves aren't judged: split-horizon and router names
//! (`*.fritz.box`, `ha.mydomain.com` → 192.168.x) are only knowable by their
//! answers. That relies on reqwest dialling what our resolver returns, which
//! holds because the client is built with `.no_proxy()` (a proxy would
//! resolve the name itself).
//!
//! Raw sockets (MQTT, OBS, Twitch IRC, MPD) don't go through reqwest, so
//! they ask [`socket_host_ok`] before dialling and race their session
//! against [`offline_cut`].

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, ClientBuilder, Method, RequestBuilder, Url};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tracing::info;

#[derive(Clone)]
pub struct Net {
    client: Client,
    offline: Arc<AtomicBool>,
}

impl Net {
    /// Wraps a client built from `b`, adding the redirect and DNS locks.
    pub fn new(b: ClientBuilder) -> anyhow::Result<Self> {
        let offline: Arc<AtomicBool> = Arc::default();
        let o = offline.clone();
        let client = b
            .redirect(reqwest::redirect::Policy::custom(move |a| {
                if o.load(Relaxed) && !offline_url_ok(a.url()) {
                    log_refusal(a.url().host_str().unwrap_or(""));
                    a.error(REFUSED)
                } else if a.previous().len() >= 10 {
                    a.stop()
                } else {
                    a.follow()
                }
            }))
            .dns_resolver(Arc::new(LanOnly(offline.clone())))
            .build()?;
        Ok(Self { client, offline })
    }

    pub fn offline(&self) -> bool {
        self.offline.load(Relaxed)
    }

    pub fn set_offline(&self, on: bool) {
        self.offline.store(on, Relaxed);
    }

    pub fn get(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::GET, url)
    }
    pub fn post(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::POST, url)
    }
    pub fn put(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::PUT, url)
    }
    pub fn delete(&self, url: impl AsRef<str>) -> RequestBuilder {
        self.request(Method::DELETE, url)
    }

    /// A request, or (offline, internet host) one that fails on `send()`
    /// without touching the network.
    pub fn request(&self, m: Method, url: impl AsRef<str>) -> RequestBuilder {
        let s = url.as_ref();
        let Ok(u) = Url::parse(s) else {
            return self.client.request(m, s); // reqwest reports the bad URL
        };
        if !self.offline() || offline_url_ok(&u) {
            return self.client.request(m, u);
        }
        log_refusal(u.host_str().unwrap_or(""));
        // Sent to a reserved name our resolver always refuses, so it fails
        // before any socket opens, with REFUSED as the reason (an
        // `offline://` URL used to read "builder error … URL scheme is not
        // allowed", which said nothing to the user).
        self.client.request(m, Url::parse(REFUSED_URL).unwrap())
    }
}

/// Why an offline request failed, as the user reads it.
pub const REFUSED: &str = "Offline: internet requests are turned off";
/// `.invalid` never resolves anywhere (RFC 6761), so even a resolver bug
/// can't send this one out.
const REFUSED_HOST: &str = "offline.invalid";
const REFUSED_URL: &str = "http://offline.invalid/";

/// Notes a refusal at info level, once per host per minute: a feed polling
/// every few seconds would otherwise fill the log.
fn log_refusal(host: &str) {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    static SEEN: std::sync::Mutex<Option<HashMap<String, Instant>>> = std::sync::Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = g.get_or_insert_default();
    let now = Instant::now();
    seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
    if !seen.contains_key(host) {
        seen.insert(host.to_string(), now);
        info!(host, "offline: internet request refused");
    }
}

/// Whether a reqwest error is an offline refusal (the reason sits deep in
/// its source chain).
#[cfg(test)]
fn is_refused(e: &reqwest::Error) -> bool {
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        if s.to_string().contains(REFUSED) {
            return true;
        }
        src = s.source();
    }
    false
}

/// What the URL gate lets through while offline: local IP literals, and any
/// name (the DNS filter then keeps only LAN answers). A public IP literal is
/// refused here because reqwest never asks the resolver about it.
fn offline_url_ok(u: &Url) -> bool {
    let Some(h) = u.host_str() else { return false };
    match h.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(ip) => local_ip(ip),
        Err(_) => !h.is_empty(),
    }
}

/// Loopback, private, link-local and CGNAT (Tailscale) addresses, and names
/// that only resolve on the LAN (`localhost`, `nas`, `*.local`, `*.lan`…).
/// Judged by the name alone, for callers that can't filter DNS answers
/// (mpv's radio streams, plugin allowlists).
pub fn is_local(u: &Url) -> bool {
    u.host_str().is_some_and(local_name)
}

pub fn local_name(d: &str) -> bool {
    let d = d.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = d.trim_matches(['[', ']']).parse::<IpAddr>() {
        return local_ip(ip);
    }
    !d.is_empty()
        && (!d.contains('.')
            || [".localhost", ".local", ".lan", ".home", ".home.arpa", ".internal"]
                .iter()
                .any(|s| d.ends_with(s)))
}

pub fn local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => local_v4(v),
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return local_v4(v4);
            }
            let seg = v.segments()[0];
            v == Ipv6Addr::LOCALHOST || (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80
        }
    }
}

fn local_v4(v: Ipv4Addr) -> bool {
    let o = v.octets();
    v.is_loopback() || v.is_private() || v.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
}

/// Offline, only the LAN answers; none left means the name is on the
/// internet.
fn lan_answers(host: &str, addrs: Vec<SocketAddr>, offline: bool) -> Result<Vec<SocketAddr>, String> {
    let addrs: Vec<SocketAddr> = if offline { addrs.into_iter().filter(|a| local_ip(a.ip())).collect() } else { addrs };
    if addrs.is_empty() {
        if offline {
            log_refusal(host);
        }
        return Err(format!("{REFUSED} ({host} has no LAN address)"));
    }
    Ok(addrs)
}

/// The system resolver, keeping only LAN answers while offline.
struct LanOnly(Arc<AtomicBool>);

impl Resolve for LanOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let offline = self.0.load(Relaxed);
        let host = name.as_str().to_string();
        Box::pin(async move {
            if host.eq_ignore_ascii_case(REFUSED_HOST) {
                return Err(REFUSED.into());
            }
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            Ok(Box::new(lan_answers(&host, addrs, offline)?.into_iter()) as Addrs)
        })
    }
}

/// `host` (a name, or an IP with or without brackets) for a raw socket while
/// offline: a local IP, or a name whose every answer is local. Every, not
/// any, because the socket library picks the address itself.
pub async fn socket_host_ok(host: &str) -> bool {
    let h = host.trim().trim_matches(['[', ']']);
    if let Ok(ip) = h.parse::<IpAddr>() {
        return local_ip(ip);
    }
    if h.is_empty() {
        return false;
    }
    match tokio::net::lookup_host((h, 0)).await {
        Ok(a) => {
            let a: Vec<SocketAddr> = a.collect();
            !a.is_empty() && a.iter().all(|a| local_ip(a.ip()))
        }
        Err(_) => false,
    }
}

/// The host part of a `host:port` / `[v6]:port` address.
pub fn addr_host(addr: &str) -> &str {
    let a = addr.trim();
    if let Some(rest) = a.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match a.rsplit_once(':') {
        // A bare IPv6 address has more than one colon and no port.
        Some((h, _)) if !h.contains(':') => h,
        _ => a,
    }
}

/// Resolves once the offline switch is on and `host` isn't local, so a
/// long-lived socket session raced against it ends when Offline turns on
/// (the HTTP guard can't reach a socket that's already open). Never resolves
/// for a local host, or while online.
pub async fn offline_cut(mut cfg: tokio::sync::watch::Receiver<Arc<crate::config::Config>>, host: &str) {
    loop {
        let on = cfg.borrow_and_update().offline;
        if on && !socket_host_ok(host).await {
            return;
        }
        if cfg.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(s: &str) -> bool {
        is_local(&Url::parse(s).unwrap())
    }

    #[test]
    fn tells_lan_from_internet() {
        for s in [
            "http://127.0.0.1:10767/api",
            "http://localhost:7700",
            "http://[::1]:1/",
            "http://192.168.1.5:8123",
            "http://10.0.0.2",
            "http://172.20.1.1",
            "http://100.101.1.2", // Tailscale
            "http://homeassistant.local:8123",
            "http://nas:6600",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
        ] {
            assert!(local(s), "{s} is local");
        }
        for s in [
            "https://lrclib.net/api/get",
            "https://api.spotify.com/v1/me",
            "https://api.open-meteo.com/v1/forecast",
            "http://8.8.8.8/",
            "http://172.32.0.1/",
            "http://[2606:4700::1111]/",
            "https://localhost.evil.com/",
        ] {
            assert!(!local(s), "{s} is the internet");
        }
    }

    /// The guard: offline, an internet request fails before any socket
    /// opens (a builder error, not a connect/timeout one), while LAN ones
    /// still go out.
    #[tokio::test]
    async fn offline_refuses_internet_requests() {
        let net = Net::new(Client::builder().timeout(std::time::Duration::from_secs(2))).unwrap();
        net.set_offline(true);
        // Public IP literals never reach a socket.
        for url in ["http://1.1.1.1/", "https://8.8.8.8/dns-query", "http://[2606:4700::1111]/"] {
            let e = net.get(url).send().await.unwrap_err();
            assert_eq!(e.url().and_then(|u| u.host_str()), Some(REFUSED_HOST), "{url}: {e}");
            // Says why, in words.
            assert!(is_refused(&e), "{url}: {e:?}");
            assert!(format!("{:#}", anyhow::Error::from(e)).contains("Offline: internet requests are turned off"));
        }
        for m in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            assert!(is_refused(&net.request(m, "http://1.1.1.1/v1/me/tracks").send().await.unwrap_err()));
        }
        // Internet names get as far as the resolver, which keeps no answer
        // (or, without a network, has none): they still fail.
        for url in ["https://lrclib.net/api/get", "https://api.anthropic.com/api/oauth/usage", "https://api.spotify.com/v1/me"] {
            assert!(net.get(url).send().await.is_err(), "{url} went out offline");
        }

        // A local server is still reached offline, and a redirect from it to
        // the internet is refused.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut s, _)) = l.accept().await {
                let mut b = [0u8; 1024];
                let n = s.read(&mut b).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).to_string();
                let resp = if req.starts_with("GET /away-ip") {
                    "HTTP/1.1 302 Found\r\nLocation: http://93.184.216.34/\r\ncontent-length: 0\r\n\r\n"
                } else if req.starts_with("GET /away") {
                    "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\ncontent-length: 0\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let r = net.get(format!("http://127.0.0.1:{port}/")).send().await.unwrap();
        assert_eq!(r.text().await.unwrap(), "ok");
        // To a public IP: the redirect lock. To a name: the DNS filter.
        let e = net.get(format!("http://127.0.0.1:{port}/away-ip")).send().await.unwrap_err();
        assert!(e.is_redirect(), "{e}");
        assert!(net.get(format!("http://127.0.0.1:{port}/away")).send().await.is_err());

        // Back online, the same URL builds a real request.
        net.set_offline(false);
        let req = net.get("https://lrclib.net/api/get").build().unwrap();
        assert_eq!(req.url().scheme(), "https");
    }

    #[test]
    fn offline_gate_passes_names_and_lan_literals() {
        let ok = |s: &str| offline_url_ok(&Url::parse(s).unwrap());
        // Split-horizon and router names: only their DNS answers can tell.
        for s in [
            "http://fritz.box/",
            "http://nas.fritz.box/",
            "http://pi.localdomain/",
            "http://printer.lan/",
            "http://hass.home.arpa:8123/",
            "http://desk.tail1234.ts.net/",
            "https://ha.mydomain.com/",
            "http://192.168.1.10/",
            "http://[fd12:3456::1]/", // ULA
            "http://[fe80::1]/",      // link-local
        ] {
            assert!(ok(s), "{s} should reach the DNS filter");
        }
        for s in ["http://8.8.8.8/", "http://[2606:4700::1111]/", "http://172.32.0.1/", "http://0x08080808/"] {
            assert!(!ok(s), "{s} is a public literal");
        }
    }

    #[test]
    fn dns_filter_keeps_only_lan_answers() {
        let a = |s: &str| -> SocketAddr { s.parse().unwrap() };
        // A name that resolves only to public IPs fails offline.
        assert!(lan_answers("ha.example.com", vec![a("93.184.216.34:0"), a("[2606:2800::1]:0")], true).is_err());
        // Split horizon: the LAN answer is kept, the public one dropped.
        let kept = lan_answers("ha.mydomain.com", vec![a("203.0.113.5:0"), a("192.168.1.20:0"), a("[fd00::20]:0")], true).unwrap();
        assert_eq!(kept, vec![a("192.168.1.20:0"), a("[fd00::20]:0")]);
        // Online, nothing is filtered.
        assert_eq!(lan_answers("x", vec![a("8.8.8.8:0")], false).unwrap().len(), 1);
    }

    #[test]
    fn addr_hosts() {
        assert_eq!(addr_host("127.0.0.1:6600"), "127.0.0.1");
        assert_eq!(addr_host("nas.lan:6600"), "nas.lan");
        assert_eq!(addr_host("[fd00::1]:6600"), "fd00::1");
        assert_eq!(addr_host("fd00::1"), "fd00::1");
        assert_eq!(addr_host("nas"), "nas");
    }

    #[tokio::test]
    async fn socket_hosts_offline() {
        for h in ["127.0.0.1", "192.168.1.5", "[fd00::1]", "fe80::1", "localhost"] {
            assert!(socket_host_ok(h).await, "{h} is local");
        }
        for h in ["8.8.8.8", "[2606:4700::1111]", "", "no-such-host.invalid"] {
            assert!(!socket_host_ok(h).await, "{h} isn't local");
        }
    }

    /// An open socket session to an internet host ends when Offline turns
    /// on; one to a LAN host keeps going.
    #[tokio::test]
    async fn offline_cut_ends_internet_sessions() {
        use crate::config::Config;
        let tx = tokio::sync::watch::Sender::new(Arc::new(Config::starter()));
        let session = |host: &'static str| {
            let rx = tx.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    _ = offline_cut(rx, host) => "cut",
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => "kept",
                }
            })
        };
        let (public, lan) = (session("8.8.8.8"), session("192.168.1.5"));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        tx.send_modify(|c| Arc::make_mut(c).offline = true);
        assert_eq!(public.await.unwrap(), "cut");
        assert_eq!(lan.await.unwrap(), "kept");
        // Already offline: a new session to the internet is cut at once.
        let t = std::time::Instant::now();
        assert_eq!(session("1.1.1.1").await.unwrap(), "cut");
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
    }

    #[tokio::test]
    async fn offline_dns_drops_public_answers() {
        let r = LanOnly(Arc::new(AtomicBool::new(true)));
        assert!(r.resolve("example.com".parse().unwrap()).await.is_err());
        let a: Vec<_> = r.resolve("localhost".parse().unwrap()).await.unwrap().collect();
        assert!(a.iter().all(|a| a.ip().is_loopback()));
    }
}
