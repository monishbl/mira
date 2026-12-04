//! See `crate::hotkeys`: Sway runtime binds, KDE kglobalaccel, GNOME
//! custom shortcuts.

use crate::desktop::Compositor;
use crate::hotkeys::Bind;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tracing::{debug, info, warn};

/// What Mira bound, by bind id: (normalised combo, how to undo it).
static BOUND: LazyLock<Mutex<HashMap<String, (String, String)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// KDE: the command to run per action id.
static KDE_CMDS: LazyLock<Mutex<HashMap<String, Vec<String>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub async fn set(binds: Vec<Bind>, allow_gnome: bool, reloaded: bool) -> HashMap<String, String> {
    match super::session::compositor() {
        Compositor::Sway => tokio::task::spawn_blocking(move || sway_set(&binds, reloaded)).await.unwrap_or_default(),
        Compositor::Kde => kde::set(&binds).await,
        Compositor::Gnome => {
            let b = binds.clone();
            tokio::task::spawn_blocking(move || gnome::set(if allow_gnome { &b } else { &[] })).await.unwrap_or_default()
        }
        _ => HashMap::new(),
    }
}

pub async fn clear() {
    match super::session::compositor() {
        Compositor::Sway => {
            let _ = tokio::task::spawn_blocking(|| sway_set(&[], false)).await;
        }
        Compositor::Kde => {
            let _ = kde::set(&[]).await;
        }
        _ => {}
    }
}

// ---- Sway ------------------------------------------------------------------------

fn sway_set(binds: &[Bind], reloaded: bool) -> HashMap<String, String> {
    use super::sway;
    let mut bound = BOUND.lock().unwrap();
    if reloaded {
        bound.clear(); // the reload dropped them
    }
    let mut errors = HashMap::new();
    let want: HashMap<&str, (String, String)> = binds.iter().filter_map(|b| Some((b.id.as_str(), (b.combo.norm(), b.combo.sway()?)))).collect();
    for (id, (norm, unbind)) in bound.clone() {
        if want.get(id.as_str()).map(|w| &w.0) != Some(&norm) || binds.iter().all(|b| b.id != id) {
            let _ = sway::command(&unbind);
            bound.remove(&id);
        }
    }
    if binds.is_empty() {
        return errors;
    }
    // The user's own binds (main config file; includes aren't read).
    let config = sway::request(sway::GET_CONFIG, "").and_then(|v| v["config"].as_str().map(String::from)).unwrap_or_default();
    let taken = sway::config_binds(&config);
    for b in binds {
        if bound.contains_key(&b.id) {
            continue;
        }
        let Some(combo) = b.combo.sway() else {
            errors.insert(b.id.clone(), "Sway can't bind that key".into());
            continue;
        };
        let norm = sway::norm_combo(&combo, &[]);
        if let Some((_, what)) = taken.iter().find(|(c, _)| *c == norm) {
            let what: String = what.chars().take(80).collect();
            errors.insert(b.id.clone(), format!("already used in your Sway config ({what})"));
            continue;
        }
        let Some((bind, unbind)) = sway::bind_commands(&combo, &b.argv) else {
            errors.insert(b.id.clone(), "the command can't be bound".into());
            continue;
        };
        match sway::command(&bind) {
            Ok(()) => {
                bound.insert(b.id.clone(), (b.combo.norm(), unbind));
            }
            Err(e) => {
                warn!(%e, "Sway refused a hotkey");
                errors.insert(b.id.clone(), format!("Sway refused it: {e}"));
            }
        }
    }
    errors
}

// ---- KDE: kglobalaccel ---------------------------------------------------------------

mod kde {
    use super::*;
    use futures::StreamExt;

    const SERVICE: &str = "org.kde.kglobalaccel";
    const PATH: &str = "/kglobalaccel";
    const IFACE: &str = "org.kde.KGlobalAccel";
    const COMPONENT: &str = "mira";
    /// setShortcut flags: SetPresent (2) | NoAutoloading (4): use these
    /// keys, not what an earlier run saved.
    const FLAGS: u32 = 6;

    fn action_id(b: &Bind) -> Vec<String> {
        vec![COMPONENT.into(), b.id.clone(), "Mira".into(), b.name.clone()]
    }

    static LISTENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub async fn set(binds: &[Bind]) -> HashMap<String, String> {
        let mut errors = HashMap::new();
        let Ok(c) = zbus::Connection::session().await else { return errors };
        // Ours from before (this run or a crashed one) that aren't wanted.
        let comp_path = c
            .call_method(Some(SERVICE), PATH, Some(IFACE), "getComponent", &(COMPONENT,))
            .await
            .ok()
            .and_then(|r| r.body().deserialize::<zbus::zvariant::OwnedObjectPath>().ok());
        let mut existing: Vec<String> = Vec::new();
        if let Some(p) = &comp_path
            && let Ok(r) = c.call_method(Some(SERVICE), p.as_str(), Some("org.kde.kglobalaccel.Component"), "shortcutNames", &()).await
        {
            existing = r.body().deserialize().unwrap_or_default();
        }
        let wanted: Vec<&str> = binds.iter().map(|b| b.id.as_str()).collect();
        {
            let bound = BOUND.lock().unwrap().clone();
            for name in existing.iter().map(String::as_str).chain(bound.keys().map(String::as_str)) {
                let changed = binds.iter().find(|b| b.id == name).is_some_and(|b| bound.get(name).is_some_and(|(n, _)| *n != b.combo.norm()));
                if !wanted.contains(&name) || changed {
                    let _ = c.call_method(Some(SERVICE), PATH, Some(IFACE), "unregister", &(COMPONENT, name)).await;
                    BOUND.lock().unwrap().remove(name);
                }
            }
        }
        for b in binds {
            KDE_CMDS.lock().unwrap().insert(b.id.clone(), b.argv.clone());
            if BOUND.lock().unwrap().contains_key(&b.id) {
                continue;
            }
            let Some(key) = b.combo.qt() else {
                errors.insert(b.id.clone(), "KDE can't bind that key".into());
                continue;
            };
            let id = action_id(b);
            if let Err(e) = c.call_method(Some(SERVICE), PATH, Some(IFACE), "doRegister", &(id.clone(),)).await {
                debug!(%e, "kglobalaccel doRegister");
                errors.insert(b.id.clone(), "KDE's shortcut service didn't answer".into());
                continue;
            }
            let got: Option<Vec<i32>> = match c.call_method(Some(SERVICE), PATH, Some(IFACE), "setShortcut", &(id.clone(), vec![key], FLAGS)).await {
                Ok(r) => r.body().deserialize().ok(),
                // KF6-only services: the QKeySequence form.
                Err(_) => c
                    .call_method(Some(SERVICE), PATH, Some(IFACE), "setShortcutKeys", &(id.clone(), vec![(vec![key, 0, 0, 0],)], FLAGS))
                    .await
                    .ok()
                    .and_then(|r| r.body().deserialize::<Vec<(Vec<i32>,)>>().ok())
                    .map(|v| v.into_iter().filter_map(|(k,)| k.first().copied()).collect()),
            };
            if got.as_deref().is_some_and(|g| g.contains(&key)) {
                BOUND.lock().unwrap().insert(b.id.clone(), (b.combo.norm(), String::new()));
            } else {
                // Someone else owns the combo: don't leave a keyless entry.
                let _ = c.call_method(Some(SERVICE), PATH, Some(IFACE), "unregister", &(COMPONENT, b.id.as_str())).await;
                errors.insert(b.id.clone(), "already used by another KDE shortcut".into());
            }
        }
        KDE_CMDS.lock().unwrap().retain(|k, _| wanted.contains(&k.as_str()));
        if !binds.is_empty() && !LISTENING.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tokio::spawn(listen(c));
        }
        errors
    }

    /// Runs the command of each pressed shortcut of ours.
    async fn listen(c: zbus::Connection) {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.kde.kglobalaccel.Component")
            .and_then(|b| b.member("globalShortcutPressed"))
            .map(|b| b.build());
        let Ok(rule) = rule else { return };
        let Ok(mut s) = zbus::MessageStream::for_match_rule(rule, &c, Some(8)).await else { return };
        info!("KDE: listening for Mira's global shortcuts");
        while let Some(Ok(m)) = s.next().await {
            let Ok((comp, action, _ts)) = m.body().deserialize::<(String, String, i64)>() else { continue };
            if comp != COMPONENT {
                continue;
            }
            let argv = KDE_CMDS.lock().unwrap().get(&action).cloned();
            if let Some(argv) = argv.filter(|a| !a.is_empty()) {
                let _ = tokio::process::Command::new(&argv[0]).args(&argv[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn();
            }
        }
        LISTENING.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---- GNOME: custom keyboard shortcuts --------------------------------------------------

pub(crate) mod gnome {
    use super::*;
    use std::process::{Command, Stdio};

    const SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
    const ONE: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
    const BASE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";
    /// Schemas whose shortcuts a new one would clash with.
    const OTHERS: &[&str] = &["org.gnome.desktop.wm.keybindings", "org.gnome.shell.keybindings", "org.gnome.mutter.keybindings", "org.gnome.mutter.wayland.keybindings", SCHEMA];

    fn gsettings(args: &[&str]) -> Option<String> {
        let o = Command::new("gsettings").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    /// The quoted strings in a GVariant text (`['a', 'b']`, `@as []`).
    pub(crate) fn strings(v: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur: Option<String> = None;
        let mut esc = false;
        let mut quote = '\'';
        for ch in v.chars() {
            match &mut cur {
                None if ch == '\'' || ch == '"' => {
                    quote = ch;
                    cur = Some(String::new());
                }
                None => {}
                Some(s) if esc => {
                    s.push(ch);
                    esc = false;
                }
                Some(_) if ch == '\\' => esc = true,
                Some(_) if ch == quote => out.push(cur.take().unwrap_or_default()),
                Some(s) => s.push(ch),
            }
        }
        out
    }

    /// A GVariant string literal.
    pub(crate) fn quote(s: &str) -> String {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }

    pub(crate) fn list(items: &[String]) -> String {
        if items.is_empty() { "@as []".into() } else { format!("[{}]", items.iter().map(|i| quote(i)).collect::<Vec<_>>().join(", ")) }
    }

    /// A GTK accelerator ("<Primary><Alt>1") normalised like `Combo::norm`.
    pub(crate) fn norm_accel(a: &str) -> Option<String> {
        let mut mods = Vec::new();
        let mut rest = a.trim();
        while let Some(r) = rest.strip_prefix('<') {
            let (m, after) = r.split_once('>')?;
            mods.push(match m.to_lowercase().as_str() {
                "control" | "ctrl" | "primary" => "ctrl",
                "alt" | "mod1" => "alt",
                "shift" => "shift",
                "super" | "mod4" | "meta" => "super",
                _ => "other",
            });
            rest = after;
        }
        if rest.is_empty() {
            return None;
        }
        mods.sort();
        mods.dedup();
        let key = rest.to_lowercase();
        mods.push(&key);
        Some(mods.join("+"))
    }

    /// `gsettings list-recursively` output → (normalised combo, setting).
    pub(crate) fn taken_in(listing: &str) -> Vec<(String, String)> {
        listing
            .lines()
            .flat_map(|l| {
                let mut it = l.splitn(3, ' ');
                let (_, key, value) = (it.next(), it.next().unwrap_or_default().to_string(), it.next().unwrap_or_default());
                strings(value).into_iter().filter(|s| s.starts_with('<') || s.len() > 1).filter_map(move |s| norm_accel(&s).map(|n| (n, key.clone())))
            })
            .collect()
    }

    /// A shell command line for `argv` (GNOME splits it like a shell).
    pub(crate) fn command_line(argv: &[String]) -> String {
        argv.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect::<Vec<_>>().join(" ")
    }

    fn path_of(id: &str) -> String {
        format!("{BASE}mira-{id}/")
    }

    fn get(path: &str, key: &str) -> Option<String> {
        gsettings(&["get", &format!("{ONE}:{path}"), key]).map(|v| strings(&v).into_iter().next().unwrap_or_default())
    }

    fn put(path: &str, key: &str, value: &str) -> bool {
        // Only write what differs: every write is a dconf change.
        if get(path, key).as_deref() == Some(value) {
            return true;
        }
        gsettings(&["set", &format!("{ONE}:{path}"), key, &quote(value)]).is_some()
    }

    pub fn set(binds: &[Bind]) -> HashMap<String, String> {
        let mut errors = HashMap::new();
        if !crate::desktop::which("gsettings") {
            for b in binds {
                errors.insert(b.id.clone(), "gsettings isn't installed".into());
            }
            return errors;
        }
        let Some(cur) = gsettings(&["get", SCHEMA, "custom-keybindings"]) else { return errors };
        let current = strings(&cur);
        let ours = |p: &str| p.starts_with(&format!("{BASE}mira-"));
        // What other shortcuts use (GNOME's own and the user's custom ones).
        let mut taken: Vec<(String, String)> = Vec::new();
        if !binds.is_empty() {
            for s in OTHERS {
                if let Some(l) = gsettings(&["list-recursively", s]) {
                    taken.extend(taken_in(&l));
                }
            }
            for p in current.iter().filter(|p| !ours(p)) {
                if let (Some(b), name) = (get(p, "binding"), get(p, "name").unwrap_or_default())
                    && let Some(n) = norm_accel(&b)
                {
                    taken.push((n, name));
                }
            }
        }
        let mut keep: Vec<String> = current.iter().filter(|p| !ours(p)).cloned().collect();
        for b in binds {
            let Some(accel) = b.combo.gtk() else {
                errors.insert(b.id.clone(), "GNOME can't bind that key".into());
                continue;
            };
            if let Some((_, what)) = taken.iter().find(|(n, _)| *n == b.combo.norm()) {
                errors.insert(b.id.clone(), format!("already used in GNOME's shortcuts ({what})"));
                continue;
            }
            let p = path_of(&b.id);
            let ok = put(&p, "name", &format!("Mira: {}", b.name)) && put(&p, "command", &command_line(&b.argv)) && put(&p, "binding", &accel);
            if ok {
                keep.push(p);
            } else {
                errors.insert(b.id.clone(), "gsettings refused it".into());
            }
        }
        // Ours that are no longer wanted: their keys reset, then off the list.
        for p in current.iter().filter(|p| ours(p) && !keep.contains(p)) {
            let _ = gsettings(&["reset-recursively", &format!("{ONE}:{p}")]);
        }
        if keep != current {
            let _ = gsettings(&["set", SCHEMA, "custom-keybindings", &list(&keep)]);
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::gnome::*;

    #[test]
    fn gvariant_text() {
        assert_eq!(strings("['/a/custom0/', '/a/mira-horn/']"), ["/a/custom0/", "/a/mira-horn/"]);
        assert!(strings("@as []").is_empty());
        assert_eq!(strings(r"'it\'s'"), ["it's"]);
        assert_eq!(quote("it's \\"), r"'it\'s \\'");
        assert_eq!(list(&[]), "@as []");
        assert_eq!(list(&["/x/".into()]), "['/x/']");
    }

    #[test]
    fn accelerators() {
        assert_eq!(norm_accel("<Primary><Alt>1").as_deref(), Some("alt+ctrl+1"));
        assert_eq!(norm_accel("<Super><Shift>F5").as_deref(), Some("shift+super+f5"));
        assert_eq!(norm_accel("<Control>"), None);
        assert_eq!(crate::hotkeys::Combo::from_mask(4 | 8, "1").norm(), "alt+ctrl+1");
    }

    #[test]
    fn shortcuts_already_taken() {
        let listing = "org.gnome.desktop.wm.keybindings close ['<Alt>F4']\norg.gnome.desktop.wm.keybindings switch-to-workspace-1 ['<Super>Home', '<Primary><Alt>1']\norg.gnome.desktop.wm.keybindings maximize @as []\n";
        let t = taken_in(listing);
        assert!(t.contains(&("alt+f4".into(), "close".into())));
        assert!(t.contains(&("alt+ctrl+1".into(), "switch-to-workspace-1".into())));
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn command_lines() {
        assert_eq!(command_line(&["/opt/my apps/mirad".into(), "sound".into(), "it's".into()]), r"'/opt/my apps/mirad' 'sound' 'it'\''s'");
    }
}
