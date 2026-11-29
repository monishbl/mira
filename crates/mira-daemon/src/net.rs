//! The one door to the network. Every outbound HTTP request mirad makes goes
//! through [`Net`], so the "Offline (no internet)" switch is enforced here and
//! nowhere else: while it's on, only loopback and LAN hosts are reached.
//!
//! Three locks, so no path slips past: the URL is checked before a request is
//! built (refused ones never leave the process), redirects are checked hop by
//! hop (a LAN box can't bounce us to the internet), and DNS answers are
//! filtered (a "local" name that resolves to a public address is refused).

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, ClientBuilder, Method, RequestBuilder, Url};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tracing::debug;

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
                if o.load(Relaxed) && !is_local(a.url()) {
                    a.error("offline: redirect to the internet refused")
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
        if !self.offline() || is_local(&u) {
            return self.client.request(m, u);
        }
        debug!(host = u.host_str().unwrap_or(""), "offline: request refused");
        // reqwest only sends http(s); any other scheme fails before a socket
        // opens, and the URL in the error names who was refused.
        let refused = Url::parse(&format!("offline://{}/", u.host_str().unwrap_or("internet")))
            .unwrap_or_else(|_| Url::parse("offline://internet/").unwrap());
        self.client.request(m, refused)
    }
}

/// Loopback, private, link-local and CGNAT (Tailscale) addresses, and names
/// that only resolve on the LAN (`localhost`, `nas`, `*.local`, `*.lan`…).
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

/// The system resolver, keeping only LAN answers while offline.
struct LanOnly(Arc<AtomicBool>);

impl Resolve for LanOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let offline = self.0.load(Relaxed);
        let host = name.as_str().to_string();
        Box::pin(async move {
            if offline && !local_name(&host) {
                return Err(format!("offline: {host} is on the internet").into());
            }
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let addrs: Vec<SocketAddr> = if offline { addrs.into_iter().filter(|a| local_ip(a.ip())).collect() } else { addrs };
            if addrs.is_empty() {
                return Err(format!("offline: {host} has no LAN address").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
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
        for url in ["https://lrclib.net/api/get", "https://api.anthropic.com/api/oauth/usage", "http://1.1.1.1/"] {
            let e = net.get(url).send().await.unwrap_err();
            assert!(e.is_builder() && !e.is_connect(), "{url}: {e}");
            assert_eq!(e.url().map(|u| u.scheme()), Some("offline"));
        }
        for m in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            assert!(net.request(m, "https://api.spotify.com/v1/me/tracks").send().await.unwrap_err().is_builder());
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
                let resp = if req.starts_with("GET /away") {
                    "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\ncontent-length: 0\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let r = net.get(format!("http://127.0.0.1:{port}/")).send().await.unwrap();
        assert_eq!(r.text().await.unwrap(), "ok");
        let e = net.get(format!("http://127.0.0.1:{port}/away")).send().await.unwrap_err();
        assert!(e.is_redirect(), "{e}");

        // Back online, the same URL builds a real request.
        net.set_offline(false);
        let req = net.get("https://lrclib.net/api/get").build().unwrap();
        assert_eq!(req.url().scheme(), "https");
    }

    #[tokio::test]
    async fn offline_dns_drops_public_answers() {
        let r = LanOnly(Arc::new(AtomicBool::new(true)));
        assert!(r.resolve("example.com".parse().unwrap()).await.is_err());
        let a: Vec<_> = r.resolve("localhost".parse().unwrap()).await.unwrap().collect();
        assert!(a.iter().all(|a| a.ip().is_loopback()));
    }
}
