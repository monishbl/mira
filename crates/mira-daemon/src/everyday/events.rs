//! The calendars of signed-in accounts, for the Calendar card (next to the
//! private iCal links).

use super::accounts::{self, Account};
use super::json;
use crate::feeds::calendar::{Event, call_link};
use crate::hub::Hub;
use anyhow::Result;
use chrono::{DateTime, Local, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde_json::Value;

/// A day on its own starts at this PC's midnight.
fn day(d: &str) -> Option<DateTime<Utc>> {
    let d = NaiveDate::parse_from_str(d.get(..10)?, "%Y-%m-%d").ok()?;
    Some(Local.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest()?.with_timezone(&Utc))
}

fn event(title: &str, place: &str, call: &str, start: DateTime<Utc>, end: DateTime<Utc>, all_day: bool, who: &str) -> Event {
    let join = call_link(call).or_else(|| call_link(place));
    Event { title: if title.is_empty() { "(no title)".into() } else { title.into() }, location: place.into(), join, start, end, all_day, calendar: who.into() }
}

fn google(v: &Value, who: &str) -> Vec<Event> {
    let one = |e: &Value| {
        let all_day = e["start"]["date"].is_string();
        let at = |k: &str| match all_day {
            true => day(e[k]["date"].as_str()?),
            false => Some(DateTime::parse_from_rfc3339(e[k]["dateTime"].as_str()?).ok()?.with_timezone(&Utc)),
        };
        let s = |k: &str| e[k].as_str().unwrap_or("");
        let declined = e["attendees"].as_array().into_iter().flatten().any(|a| a["self"] == true && a["responseStatus"] == "declined");
        (s("status") != "cancelled" && !declined).then_some(())?;
        Some(event(s("summary"), s("location"), &format!("{} {}", s("hangoutLink"), s("description")), at("start")?, at("end")?, all_day, who))
    };
    v["items"].as_array().into_iter().flatten().filter_map(one).collect()
}

fn microsoft(v: &Value, who: &str) -> Vec<Event> {
    let one = |e: &Value| {
        let all_day = e["isAllDay"] == true;
        // Asked for in UTC: "2026-12-25T09:30:00.0000000".
        let at = |k: &str| {
            let t = e[k]["dateTime"].as_str()?;
            if all_day { day(t) } else { Some(DateTime::parse_from_rfc3339(&format!("{}Z", t.get(..19)?)).ok()?.with_timezone(&Utc)) }
        };
        (e["isCancelled"] != true && e["responseStatus"]["response"] != "declined").then_some(())?;
        let place = e["location"]["displayName"].as_str().unwrap_or("");
        Some(event(e["subject"].as_str().unwrap_or(""), place, &format!("{} {}", e["onlineMeeting"]["joinUrl"].as_str().unwrap_or(""), e["bodyPreview"].as_str().unwrap_or("")), at("start")?, at("end")?, all_day, who))
    };
    v["value"].as_array().into_iter().flatten().filter_map(one).collect()
}

pub async fn between(hub: &Hub, a: &Account, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Event>> {
    let token = accounts::token(hub, a).await?;
    let t = |d: DateTime<Utc>| d.to_rfc3339_opts(SecondsFormat::Secs, true);
    if a.provider == "google" {
        let r = hub.http.get("https://www.googleapis.com/calendar/v3/calendars/primary/events").query(&[("singleEvents", "true"), ("orderBy", "startTime"), ("maxResults", "100"), ("timeMin", &t(from)), ("timeMax", &t(to))]);
        return Ok(google(&json(r.bearer_auth(token)).await?, &a.name));
    }
    let r = hub.http.get("https://graph.microsoft.com/v1.0/me/calendarView").query(&[("startDateTime", t(from).as_str()), ("endDateTime", &t(to)), ("$top", "100"), ("$orderby", "start/dateTime"), ("$select", "subject,start,end,isAllDay,isCancelled,responseStatus,location,onlineMeeting,bodyPreview")]);
    Ok(microsoft(&json(r.header("Prefer", "outlook.timezone=\"UTC\"").bearer_auth(token)).await?, &a.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_of_both() {
        let g = google(
            &json!({ "items": [
                { "summary": "Call", "hangoutLink": "https://meet.google.com/abc-defg-hij", "start": { "dateTime": "2026-12-25T10:00:00+05:30" }, "end": { "dateTime": "2026-12-25T10:30:00+05:30" } },
                { "summary": "Holiday", "start": { "date": "2026-12-25" }, "end": { "date": "2026-12-26" } },
                { "summary": "No", "attendees": [{ "self": true, "responseStatus": "declined" }], "start": { "date": "2026-12-25" }, "end": { "date": "2026-12-26" } }] }),
            "g",
        );
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].start.timestamp(), g[0].join.as_deref()), (1798173000, Some("https://meet.google.com/abc-defg-hij")));
        assert!(g[1].all_day && g[1].start.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string() == "2026-12-25 00:00");
        let m = microsoft(&json!({ "value": [{ "subject": "", "isAllDay": false, "start": { "dateTime": "2026-12-25T04:30:00.0000000" }, "end": { "dateTime": "2026-12-25T05:00:00.0000000" }, "location": { "displayName": "Room 2" }, "onlineMeeting": null }] }), "m");
        assert_eq!((m[0].title.as_str(), m[0].location.as_str(), m[0].start.timestamp(), m[0].join.is_none()), ("(no title)", "Room 2", 1798173000, true));
    }
}
