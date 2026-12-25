//! Stocks, funds, currencies and crypto by Yahoo Finance symbol. (Yahoo
//! doesn't document this address; it needs no key.)

use super::{cfg, feed, json, row};
use crate::hub::Hub;
use anyhow::{Result, bail};
use mira_proto::{Feed, FeedItem};
use serde_json::Value;
use std::sync::Arc;

fn money(v: f64) -> String {
    let digits = if v.abs() >= 1000.0 { 0 } else if v.abs() >= 1.0 { 2 } else { 4 };
    let s = format!("{:.digits$}", v.abs());
    let (whole, part) = s.split_once('.').map_or((s.as_str(), String::new()), |(w, p)| (w, format!(".{p}")));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}{out}{part}", if v < 0.0 { "-" } else { "" })
}

fn price(v: &Value) -> Option<FeedItem> {
    let m = &v["chart"]["result"][0]["meta"];
    let (sym, now) = (m["symbol"].as_str()?, m["regularMarketPrice"].as_f64()?);
    let was = m["chartPreviousClose"].as_f64().or(m["previousClose"].as_f64()).filter(|p| *p > 0.0);
    let change = was.map(|w| (now - w) / w * 100.0);
    let name = m["shortName"].as_str().or(m["longName"].as_str()).unwrap_or(sym);
    let accent = change.map_or("", |c| if c >= 0.0 { "green" } else { "red" });
    let trailing = change.map(|c| format!("{c:+.2} %")).unwrap_or_default();
    Some(row(name, format!("{} {}", money(now), m["currency"].as_str().unwrap_or("")).trim_end(), trailing, accent, Some(format!("open:https://finance.yahoo.com/quote/{sym}"))))
}

pub async fn prices(hub: Arc<Hub>) -> Result<Feed> {
    let symbols = cfg(&hub).markets;
    let ask = |s: String| {
        let mut url = reqwest::Url::parse("https://query1.finance.yahoo.com/v8/finance/chart/").expect("a fixed address");
        if let Ok(mut p) = url.path_segments_mut() {
            p.pop_if_empty().push(s.trim());
        }
        let r = hub.http.get(url).query(&[("range", "1d"), ("interval", "1d")]).header("User-Agent", "Mozilla/5.0");
        async move { json(r).await }
    };
    let got = futures::future::join_all(symbols.iter().take(20).cloned().map(ask)).await;
    if let (true, Some(Err(_))) = (got.iter().all(|r| r.is_err()), got.first()) {
        bail!("No prices right now");
    }
    let rows = symbols.iter().zip(&got).map(|(s, r)| r.as_ref().ok().and_then(price).unwrap_or_else(|| row(s, "Not found", "", "", None)));
    Ok(feed("Markets", "", rows.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price() {
        let v = serde_json::json!({ "chart": { "result": [{ "meta": { "symbol": "AAPL", "shortName": "Apple Inc.", "currency": "USD", "regularMarketPrice": 198.0, "chartPreviousClose": 200.0 } }] } });
        let r = price(&v).unwrap();
        assert_eq!((r.title.as_str(), r.sub.as_str(), r.trailing.as_str(), r.accent.as_str()), ("Apple Inc.", "198.00 USD", "-1.00 %", "red"));
        assert_eq!([money(1234567.8), money(0.01234), money(-1000.0)], ["1,234,568", "0.0123", "-1,000"]);
    }
}
