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
