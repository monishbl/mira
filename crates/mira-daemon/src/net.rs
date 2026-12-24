//! The one HTTP client mirad uses. Every outbound request goes through
//! [`Net`] so there is a single place to tune timeouts, redirects and
//! logging. The PC always has full internet: it does the online work (weather,
//! feeds, AI usage, lyrics, Spotify) on the phone's behalf, and the phone
//! itself never goes online. (Stage C had an "Offline (no internet)" switch
//! here that blocked the PC; that was the wrong side, so it's gone and nothing
//! in this file refuses a request.)

use reqwest::{Client, ClientBuilder, Method, RequestBuilder};

#[cfg(test)]
use reqwest::Url;

/// An error as text for a phone, a feed or the log. HTTP errors carry the
/// whole URL, which may hold a key (`?key=…`) or be a secret itself (a
/// private calendar link): only the host is kept.
pub fn explain(e: &anyhow::Error) -> String {
    hide_urls(&format!("{e:#}"))
}

/// Cuts every http(s) URL in `s` down to its scheme and host.
pub fn hide_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = ["https://", "http://"].iter().filter_map(|p| rest.find(p).map(|i| (i, p.len()))).min() {
        let (i, scheme) = at;
        let url = &rest[i..];
        let end = url.find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '`' | '>')).unwrap_or(url.len());
        let after = &url[scheme..end];
        let host = after.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        out.push_str(&rest[..i + scheme]);
        out.push_str(host);
        rest = &url[end..];
    }
    out.push_str(rest);
    out
}

#[derive(Clone)]
pub struct Net {
    client: Client,
}

impl Net {
    pub fn new(b: ClientBuilder) -> anyhow::Result<Self> {
        // Capped so a redirect loop on some feed can't spin forever.
        let client = b.redirect(reqwest::redirect::Policy::limited(10)).build()?;
        Ok(Self { client })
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

    pub fn request(&self, m: Method, url: impl AsRef<str>) -> RequestBuilder {
        self.client.request(m, url.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_in_errors_keep_only_the_host() {
        assert_eq!(
            hide_urls("HTTP status client error (403 Forbidden) for url (https://www.googleapis.com/youtube/v3/videos?id=a&key=SECRET)"),
            "HTTP status client error (403 Forbidden) for url (https://www.googleapis.com)"
        );
        assert_eq!(hide_urls("a http://u:pw@nas.local:8080/x b https://h/secret.ics"), "a http://nas.local:8080 b https://h");
        assert_eq!(hide_urls("no link"), "no link");
    }

    /// Nothing is refused any more: an internet URL builds a real request.
    #[test]
    fn internet_requests_go_out() {
        let net = Net::new(Client::builder()).unwrap();
        for url in ["https://lrclib.net/api/get", "https://api.open-meteo.com/v1/forecast", "http://1.1.1.1/"] {
            let req = net.get(url).build().unwrap();
            assert_eq!(req.url().as_str(), Url::parse(url).unwrap().as_str());
        }
    }
}
