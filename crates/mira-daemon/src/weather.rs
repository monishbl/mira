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
pub async fn geocode(http: &crate::net::Net, name: &str) -> Result<(String, f64, f64)> {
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

pub async fn fetch(http: &crate::net::Net, cfg: &WeatherCfg) -> Result<(WeatherInfo, mira_proto::Forecast)> {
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
            ("hourly", "temperature_2m,weather_code,precipitation_probability,is_day".into()),
            ("daily", "temperature_2m_max,temperature_2m_min,sunrise,sunset,weather_code,precipitation_probability_max".into()),
            ("forecast_days", "7".into()),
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
    // The next 24 hours and the week, for the forecast widgets.
    let arr = |k: &str| v["hourly"][k].as_array().cloned().unwrap_or_default();
    let (rain, day) = (arr("precipitation_probability"), arr("is_day"));
    let forecast_hours = (1..=24)
        .filter_map(|i| {
            let idx = now_hour + i;
            Some(mira_proto::HourForecast {
                hour: ((now_hour + i) % 24) as u8,
                temp: f(temps.get(idx)?),
                code: codes.get(idx)?.as_u64()? as u8,
                rain_pct: rain.get(idx).and_then(|x| x.as_u64()).unwrap_or(0) as u8,
                is_day: day.get(idx).and_then(|x| x.as_u64()) == Some(1),
            })
        })
        .collect();
    let d = &v["daily"];
    let days = d["time"].as_array().cloned().unwrap_or_default();
    let forecast_days = days
        .iter()
        .enumerate()
        .map(|(i, t)| mira_proto::DayForecast {
            day: t.as_str().and_then(weekday).unwrap_or_default(),
            high: f(&d["temperature_2m_max"][i]),
            low: f(&d["temperature_2m_min"][i]),
            code: d["weather_code"][i].as_u64().unwrap_or(0) as u8,
            rain_pct: d["precipitation_probability_max"][i].as_u64().unwrap_or(0) as u8,
            sunrise: clock(&d["sunrise"][i]),
            sunset: clock(&d["sunset"][i]),
        })
        .collect();
    let forecast = mira_proto::Forecast { hourly: forecast_hours, daily: forecast_days };
    Ok((WeatherInfo {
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
    }, forecast))
}

/// "2026-11-28" → "Sat".
fn weekday(date: &str) -> Option<String> {
    let mut p = date.split('-').map(|x| x.parse::<i32>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    // Zeller-style day of week (Sakamoto).
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let w = (y + y / 4 - y / 100 + y / 400 + t[(m - 1) as usize] + d) % 7;
    Some(["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][w as usize].to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn weekdays() {
        assert_eq!(super::weekday("2026-11-28").as_deref(), Some("Sat"));
        assert_eq!(super::weekday("2026-12-01").as_deref(), Some("Tue"));
    }
}

/// "2026-11-28T06:42" → "06:42" (empty if missing).
fn clock(v: &Value) -> String {
    v.as_str().and_then(|t| t.get(11..16)).unwrap_or_default().to_string()
}

/// Keeps `hub.weather` fresh; refetches right away when the place changes.
/// Offline it fetches nothing: the last reading stays (phones grey it),
/// after a restart the one saved beside the config.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let cache = hub.config_path.with_file_name("weather-cache.json");
        loop {
            let (cfg, offline) = {
                let c = cfg_rx.borrow_and_update();
                (c.integrations.weather.clone(), c.offline)
            };
            match &cfg {
                None => {
                    hub.weather.send_replace(None);
                }
                Some(w) if offline => {
                    if hub.weather.borrow().is_none()
                        && let Some((info, forecast)) = load_cache(&cache, w)
                    {
                        hub.forecast.send_replace(Some(forecast));
                        hub.weather.send_replace(Some(info));
                    }
                }
                Some(w) => match fetch(&hub.http, w).await {
                    Ok((info, forecast)) => {
                        save_cache(&cache, w, &info, &forecast);
                        hub.forecast.send_replace(Some(forecast));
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
                        let c = cfg_rx.borrow();
                        if c.integrations.weather != cfg || c.offline != offline { break; }
                    }
                }
            }
        }
    });
}

fn load_cache(path: &std::path::Path, w: &WeatherCfg) -> Option<(WeatherInfo, mira_proto::Forecast)> {
    let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    // Only a reading for this place.
    if v["place"].as_str()? != w.place || v["fahrenheit"].as_bool() != Some(w.fahrenheit) {
        return None;
    }
    Some((serde_json::from_value(v["info"].clone()).ok()?, serde_json::from_value(v["forecast"].clone()).ok()?))
}

fn save_cache(path: &std::path::Path, w: &WeatherCfg, info: &WeatherInfo, forecast: &mira_proto::Forecast) {
    let v = serde_json::json!({ "place": w.place, "fahrenheit": w.fahrenheit, "info": info, "forecast": forecast });
    if let Err(e) = std::fs::write(path, v.to_string()) {
        warn!("weather cache: {e}");
    }
}
