//! Calendars (D4) from private iCal links: Google ("Secret address in iCal
//! format"), Apple iCloud (public calendar link), Outlook ("Publish
//! calendar" ICS link) or any .ics URL. Read-only, no sign-in.

use crate::hub::Hub;
use anyhow::{Context, Result};
use chrono::{DateTime, Duration as CDuration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use mira_proto::{Feed, FeedItem};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CalendarCfg {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub title: String,
    pub location: String,
    /// The video call's link, if the event has one.
    pub join: Option<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub calendar: String,
}

/// Unfolds continuation lines and splits into (name, params, value).
fn lines(ics: &str) -> Vec<(String, String, String)> {
    let mut unfolded: Vec<String> = Vec::new();
    for l in ics.lines() {
        let l = l.trim_end_matches('\r');
        if (l.starts_with(' ') || l.starts_with('\t')) && !unfolded.is_empty() {
            unfolded.last_mut().unwrap().push_str(&l[1..]);
        } else {
            unfolded.push(l.to_string());
        }
    }
    unfolded
        .into_iter()
        .filter_map(|l| {
            let colon = find_value_colon(&l)?;
            let (head, value) = (&l[..colon], &l[colon + 1..]);
            let (name, params) = head.split_once(';').unwrap_or((head, ""));
            Some((
                name.to_ascii_uppercase(),
                params.to_string(),
                value.to_string(),
            ))
        })
        .collect()
}

/// The first ':' that isn't inside a quoted parameter value.
fn find_value_colon(l: &str) -> Option<usize> {
    let mut quoted = false;
    for (i, c) in l.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(i),
            _ => {}
        }
    }
    None
}

fn unescape(v: &str) -> String {
    v.replace("\\n", " ")
        .replace("\\N", " ")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

fn param<'a>(params: &'a str, key: &str) -> Option<&'a str> {
    params.split(';').find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.eq_ignore_ascii_case(key).then(|| v.trim_matches('"'))
    })
}

/// Parses a DATE or DATE-TIME value into UTC. Unknown TZIDs (e.g. Windows
/// zone names from Outlook) are treated as local time.
fn parse_dt(params: &str, v: &str) -> Option<(DateTime<Utc>, bool)> {
    let v = v.trim();
    if param(params, "VALUE") == Some("DATE") || v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        let local = Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()?;
        return Some((local.with_timezone(&Utc), true));
    }
    if let Some(z) = v.strip_suffix('Z') {
        let n = NaiveDateTime::parse_from_str(z, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&n), false));
    }
    let n = NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?;
    if let Some(tz) = param(params, "TZID").and_then(|t| t.parse::<chrono_tz::Tz>().ok()) {
        return Some((
            tz.from_local_datetime(&n).earliest()?.with_timezone(&Utc),
            false,
        ));
    }
    Some((
        Local
            .from_local_datetime(&n)
            .earliest()?
            .with_timezone(&Utc),
        false,
    ))
}

#[derive(Default)]
struct Raw {
    uid: String,
    title: String,
    location: String,
    /// Fields a call link may be in, best first.
    links: [String; 4],
    start: Option<(DateTime<Utc>, bool)>,
    start_line: String,
    end: Option<DateTime<Utc>>,
    duration: Option<CDuration>,
    rrule: Option<String>,
    exdates: Vec<String>,
    recurrence_id: Option<DateTime<Utc>>,
    cancelled: bool,
}

/// The first video-call link in `text`. Only known services: a tap must not
/// open whatever link somebody put in an invitation.
pub fn call_link(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest.find("https://") {
        let url = &rest[i..];
        let end = url.find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | ')' | ']' | '\\')).unwrap_or(url.len());
        let (url, after) = url.split_at(end);
        rest = after;
        let url = url.trim_end_matches(['.', ',', ';']);
        let Ok(u) = reqwest::Url::parse(url) else { continue };
        let (host, path) = (u.host_str().unwrap_or(""), u.path());
        let on = |d: &str| host == d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.'));
        let call = (host == "meet.google.com" && path.len() > 1)
            || (on("zoom.us") && ["/j/", "/my/", "/w/", "/s/"].iter().any(|p| path.starts_with(p)))
            || (host == "teams.microsoft.com" && (path.starts_with("/l/meetup-join") || path.starts_with("/meet/")))
            || (host == "teams.live.com" && path.starts_with("/meet/"))
            || (on("webex.com") && path.len() > 1)
            || (matches!(host, "meet.jit.si" | "whereby.com") && path.len() > 1);
        if call {
            return Some(url.to_string());
        }
    }
    None
}

/// ISO-8601 duration like "PT1H30M" or "P1D".
fn parse_duration(v: &str) -> Option<CDuration> {
    let mut total = 0i64;
    let mut num = String::new();
    for c in v.trim_start_matches(['+', 'P']).chars() {
        match c {
            '0'..='9' => num.push(c),
            'T' => {}
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match c {
                    'W' => 604_800,
                    'D' => 86_400,
                    'H' => 3600,
                    'M' => 60,
                    _ => 1,
                };
            }
            _ => return None,
        }
    }
    Some(CDuration::seconds(total))
}

/// Events overlapping [from, to), recurring ones expanded.
pub fn parse(ics: &str, calendar: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Event> {
    let mut raws: Vec<Raw> = Vec::new();
    let mut cur: Option<Raw> = None;
    for (name, params, value) in lines(ics) {
        match name.as_str() {
            "BEGIN" if value.eq_ignore_ascii_case("VEVENT") => cur = Some(Raw::default()),
            "END" if value.eq_ignore_ascii_case("VEVENT") => raws.extend(cur.take()),
            _ => {
                let Some(r) = cur.as_mut() else { continue };
                match name.as_str() {
                    "UID" => r.uid = value,
                    "SUMMARY" => r.title = unescape(&value),
                    "LOCATION" => {
                        r.location = unescape(&value);
                        r.links[2] = r.location.clone();
                    }
                    "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL" | "CONFERENCE" => r.links[0] = value,
                    "URL" => r.links[1] = value,
                    "DESCRIPTION" => r.links[3] = unescape(&value),
                    "DTSTART" => {
                        r.start = parse_dt(&params, &value);
                        r.start_line = format!(
                            "DTSTART{}:{}",
                            if params.is_empty() {
                                String::new()
                            } else {
                                format!(";{params}")
                            },
                            value.trim()
                        );
                    }
                    "DTEND" => r.end = parse_dt(&params, &value).map(|d| d.0),
                    "DURATION" => r.duration = parse_duration(&value),
                    "RRULE" => r.rrule = Some(value),
                    "EXDATE" => r.exdates.push(format!(
                        "EXDATE{}:{}",
                        if params.is_empty() {
                            String::new()
                        } else {
                            format!(";{params}")
                        },
                        value.trim()
                    )),
                    "RECURRENCE-ID" => r.recurrence_id = parse_dt(&params, &value).map(|d| d.0),
                    "STATUS" => r.cancelled = value.eq_ignore_ascii_case("CANCELLED"),
                    _ => {}
                }
            }
        }
    }
    // Moved/cancelled single instances replace their slot in the series.
    let overridden: Vec<(String, DateTime<Utc>)> = raws
        .iter()
        .filter_map(|r| Some((r.uid.clone(), r.recurrence_id?)))
        .collect();

    let mut out = Vec::new();
    for r in &raws {
        let Some((start, all_day)) = r.start else {
            continue;
        };
        let len = r
            .end
            .map(|e| e - start)
            .or(r.duration)
            .unwrap_or(if all_day {
                CDuration::days(1)
            } else {
                CDuration::zero()
            });
        let starts: Vec<DateTime<Utc>> = match (&r.rrule, r.recurrence_id) {
            (Some(rule), None) => expand(r, rule, from - len, to).unwrap_or_else(|| vec![start]),
            _ => vec![start],
        };
        for s in starts {
            if r.recurrence_id.is_none() && overridden.iter().any(|(u, d)| *u == r.uid && *d == s) {
                continue;
            }
            let e = s + len;
            if r.cancelled || e <= from || s >= to || (e == s && s < from) {
                continue;
            }
            out.push(Event {
                title: if r.title.is_empty() {
                    "(busy)".into()
                } else {
                    r.title.clone()
                },
                location: r.location.clone(),
                join: r.links.iter().find_map(|t| call_link(t)),
                start: s,
                end: e,
                all_day,
                calendar: calendar.to_string(),
            });
        }
    }
    out.sort_by_key(|e| (e.start, !e.all_day));
    out
}

fn expand(
    r: &Raw,
    rule: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Option<Vec<DateTime<Utc>>> {
    // rrule only understands IANA zones; anything else becomes floating (local).
    let fix = |line: &str| -> String {
        match line
            .split_once(';')
            .and_then(|(_, rest)| param(rest.split(':').next()?, "TZID"))
        {
            Some(tz) if tz.parse::<chrono_tz::Tz>().is_err() => {
                let (head, value) = line.split_once(':').unwrap();
                format!("{}:{}", head.split(';').next().unwrap(), value)
            }
            _ => line.to_string(),
        }
    };
    let mut text = format!("{}\nRRULE:{rule}", fix(&r.start_line));
    for ex in &r.exdates {
        text.push('\n');
        text.push_str(&fix(ex));
    }
    let set: rrule::RRuleSet = text.parse().ok()?;
    let tz = rrule::Tz::Tz(chrono_tz::UTC);
    let res = set
        .after(from.with_timezone(&tz))
        .before(to.with_timezone(&tz))
        .all(200);
    Some(
        res.dates
            .into_iter()
            .map(|d| d.with_timezone(&Utc))
            .collect(),
    )
}

/// "Today 14:00–15:00" / "Tomorrow · all day" / "Fri 28 · 09:30".
fn when(e: &Event, now: DateTime<Local>) -> String {
    let s = e.start.with_timezone(&Local);
    let day = match (s.date_naive() - now.date_naive()).num_days() {
        d if d <= 0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        _ => s.format("%a %-d").to_string(),
    };
    if e.all_day {
        format!("{day} · all day")
    } else {
        format!(
            "{day} {}–{}",
            s.format("%H:%M"),
            e.end.with_timezone(&Local).format("%H:%M")
        )
    }
}

pub fn to_feed(events: &[Event], now: DateTime<Utc>, status: String) -> Feed {
    let local_now = now.with_timezone(&Local);
    let items = events
        .iter()
        .filter(|e| e.end > now)
        .take(30)
        .map(|e| {
            let mins = (e.start - now).num_minutes();
            let (trailing, accent) = if e.start <= now {
                ("now".to_string(), "green")
            } else if e.all_day {
                (String::new(), "purple")
            } else if mins < 60 {
                (
                    format!("in {}m", mins.max(1)),
                    if mins <= 15 { "orange" } else { "blue" },
                )
            } else if mins < 24 * 60 {
                (format!("in {}h", mins / 60), "blue")
            } else {
                (String::new(), "blue")
            };
            let mut sub = when(e, local_now);
            // A tap joins, from 15 minutes before.
            let join = e.join.clone().filter(|_| !e.all_day && mins <= 15);
            if join.is_some() {
                sub.push_str(" · tap to join");
            } else if !e.location.is_empty() && !e.location.starts_with("https://") {
                sub.push_str(" · ");
                sub.push_str(&e.location);
            }
            FeedItem {
                title: e.title.clone(),
                sub,
                trailing,
                accent: accent.into(),
                tap: join.map(|u| format!("open:{u}")),
                image: None,
            }
        })
        .collect();
    Feed {
        title: "Calendar".into(),
        status,
        items,
    }
}

async fn fetch_all(hub: &Hub, cals: &[CalendarCfg]) -> (Vec<Event>, Vec<String>) {
    let now = Utc::now();
    let (from, to) = (now - CDuration::days(1), now + CDuration::days(8));
    let mut events = Vec::new();
    let mut errors = Vec::new();
    for c in cals {
        let url = c.url.replacen("webcal://", "https://", 1);
        let res: Result<String> = async {
            Ok(hub
                .http
                .get(&url)
                .timeout(Duration::from_secs(30))
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?)
        }
        .await;
        match res.context(c.name.clone()) {
            Ok(text) => events.extend(parse(&text, &c.name, from, to)),
            Err(e) => {
                warn!("calendar {}: {}", c.name, crate::net::hide_urls(&format!("{e:#}")));
                errors.push(c.name.clone());
            }
        }
    }
    let accounts = crate::everyday::cfg(hub).accounts;
    for a in &accounts {
        match crate::everyday::events::between(hub, a, from, to).await {
            Ok(v) => events.extend(v),
            Err(e) => {
                warn!("calendar {}: {}", a.provider, crate::net::explain(&e));
                errors.push(a.name.clone());
            }
        }
    }
    events.sort_by_key(|e| (e.start, !e.all_day));
    (events, errors)
}

/// The moments automations wait for: (minutes before, its end?).
fn moments(cfg: &crate::config::Config) -> std::collections::BTreeSet<(u32, bool)> {
    cfg.rules
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|r| match r.trigger {
            crate::config::Trigger::Calendar { before, ends, .. } => Some((before, ends)),
            _ => None,
        })
        .collect()
}

fn moment(e: &Event, before: u32, ends: bool) -> DateTime<Utc> {
    (if ends { e.end } else { e.start }) - CDuration::minutes(before.into())
}

/// What was reached since `last`: each event's moment once, because time
/// only moves on. One the PC slept through still counts while it's fresh,
/// or as long as the start (end) it announces is ahead.
fn reached(events: &[Event], moments: &std::collections::BTreeSet<(u32, bool)>, last: DateTime<Utc>, now: DateTime<Utc>) -> Vec<crate::rules::Happening> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in events.iter().filter(|e| !e.all_day) {
        for &(before, ends) in moments {
            let at = moment(e, before, ends);
            let fresh = now - at <= CDuration::minutes(2) || moment(e, 0, ends) > now;
            // The same meeting in two calendars is one meeting.
            if last < at && at <= now && fresh && seen.insert((&e.title, e.start, before, ends)) {
                out.push(crate::rules::Happening::Calendar { title: e.title.clone(), before, ends, call: e.join.is_some() });
            }
        }
    }
    out
}

/// Fetches every 10 minutes, re-renders every 30 s ("in 5m"), and toasts
/// phones 5 minutes before an event starts.
pub fn spawn(hub: Arc<Hub>) {
    tokio::spawn(async move {
        let mut cfg_rx = hub.config.subscribe();
        let mut events: Vec<Event> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut fetched_at: Option<std::time::Instant> = None;
        let mut announced: std::collections::HashSet<(String, i64)> = Default::default();
        let mut last = Utc::now();
        loop {
            let cals = hub.config.borrow().integrations.calendars.clone();
            if cals.is_empty() && hub.config.borrow().integrations.everyday.accounts.is_empty() {
                hub.feeds
                    .send_if_modified(|m| m.remove("calendar").is_some());
                let _ = cfg_rx.changed().await;
                fetched_at = None;
                continue;
            }
            if fetched_at.is_none_or(|t| t.elapsed() > Duration::from_secs(600)) {
                (events, errors) = fetch_all(&hub, &cals).await;
                fetched_at = Some(std::time::Instant::now());
            }
            let now = Utc::now();
            for e in &events {
                let mins = (e.start - now).num_minutes();
                if !e.all_day
                    && (0..5).contains(&mins)
                    && announced.insert((e.title.clone(), e.start.timestamp()))
                {
                    hub.toast(format!("{} in {} min{}", e.title, mins + 1, if e.join.is_some() { ". Join from the calendar" } else { "" }));
                }
            }
            let wanted = moments(&hub.config.borrow());
            for h in reached(&events, &wanted, last, now) {
                crate::rules::happen(h);
            }
            last = now;
            let status = if errors.is_empty() {
                let today = events
                    .iter()
                    .filter(|e| {
                        e.end > now
                            && e.start.with_timezone(&Local).date_naive()
                                == now.with_timezone(&Local).date_naive()
                    })
                    .count();
                format!("{today} today")
            } else {
                format!("can't load {}", errors.join(", "))
            };
            hub.set_feed("calendar", to_feed(&events, now, status));
            // On time for the next automation, not up to 30 s late.
            let next = events
                .iter()
                .flat_map(|e| wanted.iter().map(move |&(b, end)| moment(e, b, end)))
                .filter(|at| *at > now)
                .min()
                .and_then(|at| (at - now).to_std().ok())
                .map_or(Duration::from_secs(30), |d| (d + Duration::from_millis(50)).min(Duration::from_secs(30)));
            tokio::select! {
                _ = tokio::time::sleep(next) => {}
                Ok(()) = cfg_rx.changed() => fetched_at = None,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Standup\r\nDTSTART:20261123T040000Z\r\nDTEND:20261123T041500Z\r\nRRULE:FREQ=DAILY;COUNT=10\r\nEXDATE:20261125T040000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20261126T040000Z\r\nSUMMARY:Standup (moved)\r\nDTSTART:20261126T060000Z\r\nDTEND:20261126T061500Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b\r\nSUMMARY:Launch\\, party\r\nLOCATION:Office\r\nDTSTART;VALUE=DATE:20261127\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:c\r\nSUMMARY:Review\r\nDTSTART;TZID=India Standard Time:20261124T100000\r\nDURATION:PT1H\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:d\r\nSUMMARY:Lon\r\n ger title\r\nDTSTART;TZID=Europe/London:20261124T090000\r\nDTEND;TZID=Europe/London:20261124T093000\r\nSTATUS:CONFIRMED\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn finds_call_links() {
        let l = |s: &str| call_link(s);
        assert_eq!(l("Join: https://meet.google.com/abc-defg-hij.").as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(l("see https://example.com/x <https://acme.zoom.us/j/99?pwd=a>").as_deref(), Some("https://acme.zoom.us/j/99?pwd=a"));
        assert_eq!(l("https://teams.microsoft.com/l/meetup-join/19%3ameeting/0?context=x").as_deref(), Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting/0?context=x"));
        // Look-alikes and other links aren't calls.
        assert_eq!(l("https://evilzoom.us/j/1 https://meet.google.com.evil.example/a https://zoom.us/pricing"), None);
        assert_eq!(l("Office"), None);
    }

    #[test]
    fn parses_and_expands() {
        let ev = parse(
            ICS,
            "Work",
            utc("2026-11-23T00:00:00Z"),
            utc("2026-11-28T00:00:00Z"),
        );
        let standups: Vec<_> = ev
            .iter()
            .filter(|e| e.title.starts_with("Standup"))
            .map(|e| (e.title.as_str(), e.start))
            .collect();
        assert_eq!(
            standups,
            vec![
                ("Standup", utc("2026-11-23T04:00:00Z")),
                ("Standup", utc("2026-11-24T04:00:00Z")),
                ("Standup (moved)", utc("2026-11-26T06:00:00Z")),
                ("Standup", utc("2026-11-27T04:00:00Z")),
            ],
            "EXDATE skips the 25th; the 26th is moved"
        );
        let launch = ev.iter().find(|e| e.title == "Launch, party").unwrap();
        assert!(launch.all_day && launch.location == "Office");
        assert_eq!(launch.end - launch.start, CDuration::days(1));
        let review = ev.iter().find(|e| e.title == "Review").unwrap();
        assert_eq!(
            review.end - review.start,
            CDuration::hours(1),
            "DURATION + unknown TZID"
        );
        let london = ev.iter().find(|e| e.title == "Longer title").unwrap();
        assert_eq!(
            london.start,
            utc("2026-11-24T09:00:00Z"),
            "folded line + IANA zone"
        );
    }

    #[test]
    fn automations_run_once_at_their_moment() {
        use crate::rules::Happening;
        let ev = |title: &str, start: &str, end: &str, join: bool| Event {
            title: title.into(),
            location: String::new(),
            join: join.then(|| "https://meet.google.com/a".to_string()),
            start: utc(start),
            end: utc(end),
            all_day: false,
            calendar: "Work".into(),
        };
        let call = ev("Standup", "2026-11-24T10:00:00Z", "2026-11-24T10:15:00Z", true);
        let events = [call.clone(), call, ev("Lunch", "2026-11-24T10:00:00Z", "2026-11-24T11:00:00Z", false)];
        let want = [(2, false), (0, true)].into();
        let at = |last: &str, now: &str| -> Vec<String> {
            reached(&events, &want, utc(last), utc(now))
                .into_iter()
                .map(|h| match h {
                    Happening::Calendar { title, before, ends, call } => format!("{title} {before} {ends} {call}"),
                    _ => unreachable!(),
                })
                .collect()
        };
        assert!(at("2026-11-24T09:57:00Z", "2026-11-24T09:57:59Z").is_empty());
        assert_eq!(at("2026-11-24T09:57:59Z", "2026-11-24T09:58:00Z"), ["Standup 2 false true", "Lunch 2 false false"], "in two calendars: once");
        assert!(at("2026-11-24T09:58:00Z", "2026-11-24T09:58:30Z").is_empty(), "not again");
        assert_eq!(at("2026-11-24T10:14:40Z", "2026-11-24T10:15:10Z"), ["Standup 0 true true"]);
        // Asleep meanwhile: fine while the start is ahead, not hours later.
        assert_eq!(at("2026-11-24T08:00:00Z", "2026-11-24T09:59:30Z").len(), 2);
        assert!(at("2026-11-24T08:00:00Z", "2026-11-24T13:00:00Z").is_empty());
    }

    #[test]
    fn feed_marks_current_and_soon() {
        let ev = parse(
            ICS,
            "Work",
            utc("2026-11-24T00:00:00Z"),
            utc("2026-11-25T00:00:00Z"),
        );
        let f = to_feed(&ev, utc("2026-11-24T04:05:00Z"), String::new());
        assert_eq!(f.items[0].title, "Standup");
        assert_eq!(
            (f.items[0].trailing.as_str(), f.items[0].accent.as_str()),
            ("now", "green")
        );
        let lon = f.items.iter().find(|i| i.title == "Longer title").unwrap();
        assert_eq!(lon.trailing, "in 4h");
    }
}

#[cfg(test)]
mod real_file {
    /// `MIRA_ICS=/path/file.ics cargo test -p mira-daemon real_ics -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_ics() {
        let path = std::env::var("MIRA_ICS").expect("set MIRA_ICS");
        let text = std::fs::read_to_string(path).unwrap();
        let now = chrono::Utc::now();
        let ev = super::parse(&text, "test", now, now + chrono::Duration::days(60));
        for e in ev.iter().take(8) {
            println!(
                "{} | {} | all_day={}",
                e.start.with_timezone(&chrono::Local).format("%Y-%m-%d"),
                e.title,
                e.all_day
            );
        }
        println!("{} events in the next 60 days", ev.len());
        assert!(!ev.is_empty());
    }
}
