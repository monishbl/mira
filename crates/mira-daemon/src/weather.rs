//! Weather (D1) from Open-Meteo: free, no API key. Nothing is sent until a
//! place is set in the admin panel.

use crate::config::WeatherCfg;
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow};
use mira_proto::WeatherInfo;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

const REFRESH: Duration = Duration::from_secs(15 * 60);

/// City name -> (display name, lat, lon).
pub async fn geocode(http: &reqwest::Client, name: &str) -> Result<(String, f64, f64)> {
    let v: Value = http
        .get("https://geocoding-api.open-meteo.com/v1/search")
        .query(&[("name", name), ("count", "1"), ("language", "en")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let r = v["results"]
        .get(0)
        .ok_or_else(|| anyhow!("no place called “{name}”"))?;
    let label = [
        r["name"].as_str(),
        r["admin1"].as_str(),
        r["country_code"].as_str(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    Ok((
        label,
        r["latitude"].as_f64().context("lat")?,
        r["longitude"].as_f64().context("lon")?,
    ))
}

pub async fn fetch(http: &reqwest::Client, cfg: &WeatherCfg) -> Result<WeatherInfo> {
    let unit = if cfg.fahrenheit {
        "fahrenheit"
    } else {
        "celsius"
    };
    let v: Value = http
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[
            ("latitude", cfg.lat.to_string()),
            ("longitude", cfg.lon.to_string()),
            ("current", "temperature_2m,apparent_temperature,weather_code,is_day,relative_humidity_2m,wind_speed_10m".into()),
            ("hourly", "temperature_2m,weather_code".into()),
            ("daily", "temperature_2m_max,temperature_2m_min,sunrise,sunset".into()),
            ("forecast_days", "2".into()),
            ("timezone", "auto".into()),
            ("temperature_unit", unit.into()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let c = &v["current"];
    let f = |x: &Value| x.as_f64().unwrap_or(0.0) as f32;
    // Hourly series starts at 00:00 today (local); pick the next 6 hours.
    let now_hour = c["time"]
        .as_str()
        .and_then(|t| t.get(11..13))
        .and_then(|h| h.parse::<usize>().ok())
        .unwrap_or(0);
    let temps = v["hourly"]["temperature_2m"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let codes = v["hourly"]["weather_code"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let hourly = (1..=6)
        .filter_map(|i| {
            let idx = now_hour + i;
            Some((
                ((now_hour + i) % 24) as u8,
                f(temps.get(idx)?),
                codes.get(idx)?.as_u64()? as u8,
            ))
        })
        .collect();
    Ok(WeatherInfo {
        place: cfg.place.clone(),
        unit: if cfg.fahrenheit { "°F" } else { "°C" }.into(),
        temp: f(&c["temperature_2m"]),
        feels: f(&c["apparent_temperature"]),
        code: c["weather_code"].as_u64().unwrap_or(0) as u8,
        is_day: c["is_day"].as_u64() == Some(1),
        humidity: c["relative_humidity_2m"].as_u64().unwrap_or(0) as u8,
        wind_kmh: f(&c["wind_speed_10m"]),
        high: f(&v["daily"]["temperature_2m_max"][0]),
        low: f(&v["daily"]["temperature_2m_min"][0]),
        hourly,
        sunrise: clock(&v["daily"]["sunrise"][0]),
        sunset: clock(&v["daily"]["sunset"][0]),
    })
}

/// "2026-11-28T06:42" → "06:42" (empty if missing).
fn clock(v: &Value) -> String {
    v.as_str().and_then(|t| t.get(11..16)).unwrap_or_default().to_string()
}

/// Keeps `hub.weather` fresh; refetches right away when the place changes.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        loop {
            let cfg = cfg_rx.borrow_and_update().integrations.weather.clone();
            match &cfg {
                None => {
                    hub.weather.send_replace(None);
                }
                Some(w) => match fetch(&hub.http, w).await {
                    Ok(info) => {
                        hub.weather.send_replace(Some(info));
                    }
                    Err(e) => warn!("weather: {e:#}"),
                },
            }
            // Wait for the refresh interval or a config change to the place.
            let deadline = tokio::time::sleep(REFRESH);
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    _ = &mut deadline => break,
                    r = cfg_rx.changed() => {
                        if r.is_err() { return; }
                        if cfg_rx.borrow().integrations.weather != cfg { break; }
                    }
                }
            }
        }
    });
}
