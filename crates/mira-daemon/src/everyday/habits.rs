//! Habits to tick off each day, with how many days in a row. Kept in
//! `habits.json` next to the config.

use super::{feed, row};
use crate::hub::Hub;
use anyhow::{Context, Result};
use chrono::{Local, NaiveDate};
use mira_proto::Feed;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Days = BTreeMap<String, BTreeSet<NaiveDate>>;

static FILE: Mutex<()> = Mutex::new(());

fn file(hub: &Hub) -> PathBuf {
    hub.config_path.with_file_name("habits.json")
}

/// Nothing yet is no habits; a file that can't be read is an error, so it's
/// never written over.
fn read(path: &Path) -> Result<Days> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).context("habits.json can't be read"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Days::new()),
        Err(e) => Err(e.into()),
    }
}

/// Days in a row up to today; today still open doesn't break it.
fn streak(days: &BTreeSet<NaiveDate>, today: NaiveDate) -> usize {
    let from = if days.contains(&today) { Some(today) } else { today.pred_opt() };
    std::iter::successors(from, |d| d.pred_opt()).take_while(|d| days.contains(d)).count()
}

fn show(names: &[String], days: &Days, today: NaiveDate) -> Feed {
    let none = BTreeSet::new();
    let mut done = 0;
    let rows = names.iter().map(|n| {
        let d = days.get(n).unwrap_or(&none);
        let ticked = d.contains(&today);
        done += usize::from(ticked);
        let run = match streak(d, today) {
            0 => String::new(),
            1 => "1 day".into(),
            k => format!("{k} days"),
        };
        row(n, if ticked { "done today" } else { "tap when done" }, run, if ticked { "green" } else { "" }, Some(format!("habit:{n}")))
    });
    let rows = rows.collect();
    feed("Habits", format!("{done} of {} today", names.len()), rows)
}

pub async fn today(hub: Arc<Hub>) -> Result<Feed> {
    Ok(show(&super::cfg(&hub).habits, &read(&file(&hub))?, Local::now().date_naive()))
}

fn toggle(path: &Path, name: &str, today: NaiveDate) -> Result<()> {
    let _one = FILE.lock().unwrap();
    let mut all = read(path)?;
    let d = all.entry(name.into()).or_default();
    if !d.remove(&today) {
        d.insert(today);
    }
    let new = path.with_extension("json.new");
    crate::config::write_private(&new, &serde_json::to_vec(&all)?)?;
    Ok(std::fs::rename(new, path)?)
}

pub async fn tap(hub: Arc<Hub>, tap: String) -> Result<()> {
    toggle(&file(&hub), tap.strip_prefix("habit:").context("bad tap")?, Local::now().date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_and_streaks() {
        let dir = std::env::temp_dir().join(format!("mira-habits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("habits.json");
        let _ = std::fs::remove_file(&f);
        let d = |n| NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
        for n in [1, 3, 4, 5] {
            toggle(&f, "Read", d(n)).unwrap();
        }
        let all = read(&f).unwrap();
        assert_eq!([streak(&all["Read"], d(5)), streak(&all["Read"], d(6)), streak(&all["Read"], d(7))], [3, 3, 0]);
        let s = show(&["Read".into(), "Walk".into()], &all, d(5));
        assert_eq!((s.status.as_str(), s.items[0].trailing.as_str(), s.items[1].sub.as_str()), ("1 of 2 today", "3 days", "tap when done"));
        toggle(&f, "Read", d(5)).unwrap();
        assert!(!read(&f).unwrap()["Read"].contains(&d(5)), "a second tap takes it back");
        std::fs::write(&f, "broken").unwrap();
        assert!(toggle(&f, "Read", d(6)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "broken", "never written over");
        let _ = std::fs::remove_dir_all(dir);
    }
}
