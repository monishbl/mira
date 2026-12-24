//! "Connect" for AI apps (panel → Apps & services → AI): adds Mira to an
//! app's own settings, and takes exactly that out again. Coding agents get
//! hooks (see agents.rs); apps without a question tool of their own get
//! Mira's (`mirad mcp`, see mcp.rs). Nothing is written unless the user
//! presses Connect, and an existing file is backed up next to it first.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Where apps keep their settings.
pub struct Dirs {
    pub home: PathBuf,
    /// ~/.config, ~/Library/Application Support, %APPDATA%.
    pub config: PathBuf,
    pub codex: PathBuf,
    pub copilot: PathBuf,
}

impl Dirs {
    pub fn here() -> Option<Dirs> {
        let b = directories::BaseDirs::new()?;
        let home = b.home_dir().to_path_buf();
        let env = |k: &str, d: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map_or_else(|| home.join(d), PathBuf::from);
        Some(Dirs { config: b.config_dir().to_path_buf(), codex: env("CODEX_HOME", ".codex"), copilot: env("COPILOT_HOME", ".copilot"), home })
    }
}

/// (id, name)
pub const APPS: [(&str, &str); 9] = [
    ("codex", "Codex"),
    ("opencode", "OpenCode"),
    ("gemini", "Gemini CLI"),
    ("copilot", "GitHub Copilot CLI"),
    ("claude-desktop", "Claude (desktop app)"),
    ("cursor", "Cursor"),
    ("vscode", "VS Code"),
    ("windsurf", "Windsurf"),
    ("lmstudio", "LM Studio"),
];

fn note(id: &str) -> &'static str {
    match id {
        "codex" => "Questions and approvals. The next time Codex starts it asks about new hooks: choose to trust them, or nothing reaches the phone. In the VS Code extension, that's under Settings, Hooks.",
        "opencode" => "Questions and approvals, in OpenCode and on the phone at the same time. Restart OpenCode after connecting.",
        "gemini" | "copilot" => "Questions. When it wants permission to run something, the phone tells you; you answer on the PC.",
        "claude-desktop" => "Adds a question tool Claude can use in chats. Restart the app after connecting. Its Code tab uses the Claude Code settings above.",
        _ => "Adds a question tool the app's assistant can use. Restart the app after connecting.",
    }
}

/// The folder that shows the app is there, and the file Mira writes to.
fn place(d: &Dirs, id: &str) -> Option<(PathBuf, PathBuf)> {
    let at = |dir: PathBuf, f: &str| (dir.clone(), dir.join(f));
    Some(match id {
        "codex" => at(d.codex.clone(), "hooks.json"),
        // OpenCode uses ~/.config on every system.
        "opencode" => at(d.home.join(".config/opencode"), "plugins/mira.js"),
        "gemini" => at(d.home.join(".gemini"), "settings.json"),
        "copilot" => at(d.copilot.clone(), "hooks/mira.json"),
        "claude-desktop" => at(d.config.join("Claude"), "claude_desktop_config.json"),
        "cursor" => at(d.home.join(".cursor"), "mcp.json"),
        "vscode" => at(d.config.join("Code/User"), "mcp.json"),
        "windsurf" => at(d.home.join(".codeium/windsurf"), "mcp_config.json"),
        "lmstudio" => at(d.home.join(".lmstudio"), "mcp.json"),
        _ => return None,
    })
}

fn is_mira(h: &Value) -> bool {
    h["command"].as_str().is_some_and(|c| c.contains("mirad") && c.contains(" agent "))
}

/// Takes Mira's handlers out of a `hooks` object, and what that empties.
fn strip(v: &mut Value) {
    let Some(hooks) = v.get_mut("hooks").and_then(Value::as_object_mut) else { return };
    for groups in hooks.values_mut() {
        let Some(gs) = groups.as_array_mut() else { continue };
        gs.retain_mut(|g| match g.get_mut("hooks").and_then(Value::as_array_mut) {
            Some(hs) if hs.iter().any(is_mira) => {
                hs.retain(|h| !is_mira(h));
                !hs.is_empty()
            }
            _ => true,
        });
    }
    hooks.retain(|_, g| g.as_array().is_none_or(|a| !a.is_empty()));
    if hooks.is_empty()
        && let Some(o) = v.as_object_mut()
    {
        o.remove("hooks");
    }
}

/// The file's content with Mira in it (`exe` given) or without.
fn wanted(id: &str, mut v: Value, exe: Option<&str>) -> Value {
    if !v.is_object() {
        v = json!({});
    }
    let mut hooks = |events: &[(&str, &str)], timeout: u64, extra: Value| {
        strip(&mut v);
        let Some(exe) = exe else { return };
        for (ev, matcher) in events {
            // Codex allows its last event 3 s, and warns about more.
            let timeout = if id == "codex" && *ev == "SessionEnd" { 3 } else { timeout };
            let mut h = json!({ "type": "command", "command": format!("\"{exe}\" agent {id}"), "timeout": timeout });
            if let (Some(h), Some(e)) = (h.as_object_mut(), extra.as_object()) {
                h.extend(e.clone());
            }
            let list = &mut v["hooks"][*ev];
            if !list.is_array() {
                *list = json!([]);
            }
            // Shown while the hook runs: only where it may wait for you.
            if id == "codex" && matches!(*ev, "PreToolUse" | "PermissionRequest") {
                h["statusMessage"] = json!("On your phone (Mira)");
            }
            if let Some(l) = list.as_array_mut() {
                l.push(json!({ "matcher": matcher, "hooks": [h] }));
            }
        }
    };
    let secs = crate::asks::HOOK_TIMEOUT;
    match id {
        "codex" => hooks(
            &[("PreToolUse", "request_user_input"), ("PostToolUse", ""), ("PermissionRequest", ""), ("UserPromptSubmit", ""), ("Stop", ""), ("SessionEnd", "")],
            secs,
            json!({}),
        ),
        "gemini" => hooks(
            &[("BeforeTool", "ask_user"), ("AfterTool", ".*"), ("Notification", ""), ("BeforeAgent", ""), ("AfterAgent", ""), ("SessionEnd", "")],
            secs * 1000,
            json!({ "name": "mira" }),
        ),
        "copilot" => {
            let Some(exe) = exe else { return Value::Null };
            // A failing preToolUse hook would refuse the question, so a
            // missing mirad must still end well.
            let h = |matcher: Option<&str>| {
                let mut h = json!({
                    "type": "command", "timeoutSec": secs,
                    "bash": format!("\"{exe}\" agent copilot || true"),
                    "powershell": format!("try {{ $input | & \"{exe}\" agent copilot }} catch {{}}; exit 0"),
                });
                if let Some(m) = matcher {
                    h["matcher"] = json!(m);
                }
                json!([h])
            };
            v = json!({ "version": 1, "hooks": {
                "preToolUse": h(Some("ask_user")), "postToolUse": h(None), "notification": h(Some("permission_prompt")),
                "userPromptSubmitted": h(None), "agentStop": h(None),
            } });
        }
        _ => {
            let key = if id == "vscode" { "servers" } else { "mcpServers" };
            match exe {
                Some(exe) => {
                    if !v[key].is_object() {
                        v[key] = json!({});
                    }
                    v[key]["mira"] = json!({ "command": exe, "args": ["mcp"] });
                    if id == "vscode" {
                        v[key]["mira"]["type"] = json!("stdio");
                    }
                }
                None => {
                    if let Some(o) = v.get_mut(key).and_then(Value::as_object_mut) {
                        o.remove("mira");
                    }
                }
            }
        }
    }
    v
}

/// Codex keeps MCP servers in config.toml. This comment says the table below
/// it is Mira's; one without it is the user's own. Codex writes to the file
/// too, so nothing goes by position.
const MARK: &str = "# Mira (Disconnect in Mira's panel removes this)";
const TABLE: &str = "[mcp_servers.mira]";

/// Without Mira's table. `all`: also the tables Codex adds below it
/// ("always allow" for the tool), which are broken without it.
fn toml_without(t: &str, all: bool) -> String {
    if !t.lines().any(|l| l.trim() == MARK) {
        return t.to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    let mut ours = false;
    for l in t.lines() {
        let x = l.trim();
        if x.starts_with('[') {
            ours = x == TABLE || (all && x.starts_with("[mcp_servers.mira."));
        } else if x.is_empty() || x.starts_with('#') {
            ours = false;
        }
        if ours || x == MARK {
            // The blank line that was put before it.
            if x == MARK && out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            continue;
        }
        out.push(l);
    }
    let text = out.join("\n");
    if text.trim().is_empty() { String::new() } else { format!("{text}\n") }
}

fn toml_lines(exe: &str) -> [String; 3] {
    // A JSON string is a valid TOML basic string.
    [format!("command = {}", json!(exe)), "args = [\"mcp\"]".into(), "tool_timeout_sec = 1900".into()]
}

fn toml_with(t: &str, exe: &str) -> String {
    let t = toml_without(t, false);
    let lead = if t.trim().is_empty() { String::new() } else { format!("{}\n\n", t.trim_end_matches('\n')) };
    format!("{lead}{MARK}\n{TABLE}\n{}\n", toml_lines(exe).join("\n"))
}

/// Is Mira's table there, as this Mira writes it?
fn toml_current(t: &str, exe: &str) -> bool {
    let table: Vec<&str> = t.lines().map(str::trim).skip_while(|l| *l != TABLE).skip(1).take_while(|l| !l.starts_with('[')).collect();
    toml_lines(exe).iter().all(|l| table.contains(&l.as_str()))
}

fn read(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Writes `text` over `old`. `backup`: Mira isn't in it yet, so it's kept
/// as `<file>.mira-backup` (a later update must not replace that copy).
fn write(p: &Path, old: Option<&str>, text: &str, backup: bool) -> Result<(), String> {
    if old == Some(text) {
        return Ok(());
    }
    let fail = |e: std::io::Error| format!("{}: {e}", p.display());
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    // The file behind a link (dotfiles repos), not the link itself.
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let near = |ext: &str| PathBuf::from(format!("{}{ext}", real.display()));
    let tmp = near(".mira-tmp");
    if old.is_some() {
        // Copies keep the file's permissions: these may hold keys.
        if backup {
            std::fs::copy(&real, near(".mira-backup")).map_err(fail)?;
        }
        std::fs::copy(&real, &tmp).map_err(fail)?;
    }
    // Whole or not at all: these are other programs' settings.
    std::fs::write(&tmp, text).map_err(fail)?;
    std::fs::rename(&tmp, &real).map_err(fail)
}

fn parse(p: &Path, t: Option<&str>) -> Result<Value, String> {
    match t.filter(|t| !t.trim().is_empty()) {
        None => Ok(json!({})),
        Some(t) => serde_json::from_str(t)
            .map_err(|_| format!("Mira can't change {} safely: it has comments or isn't plain JSON. Nothing was changed.", p.display())),
    }
}

fn plugin(exe: &str) -> String {
    include_str!("opencode-plugin.js").replace("\"__MIRAD__\"", &json!(exe).to_string())
}

/// What in the file is Mira's, wherever it stands.
fn parts(id: &str, v: &Value) -> Vec<Value> {
    match id {
        "codex" | "gemini" => {
            let mut out = Vec::new();
            for (ev, groups) in v["hooks"].as_object().into_iter().flatten() {
                for g in groups.as_array().into_iter().flatten() {
                    for h in g["hooks"].as_array().into_iter().flatten().filter(|h| is_mira(h)) {
                        out.push(json!([ev, g["matcher"], h]));
                    }
                }
            }
            out
        }
        "copilot" => vec![v.clone()],
        "vscode" => vec![v["servers"]["mira"].clone()],
        _ => vec![v["mcpServers"]["mira"].clone()],
    }
}

/// The snippet older panels said to paste into Codex's config.toml.
fn pasted(toml: &str) -> bool {
    toml_without(toml, true).lines().any(|l| !l.trim_start().starts_with('#') && l.contains("mirad") && l.contains("agent codex"))
}

/// "connected", "outdated" (another mirad path, or an older Mira's), "not
/// connected" or "not found" (the app isn't on this PC).
fn state(d: &Dirs, id: &str, exe: &str) -> &'static str {
    let Some((dir, file)) = place(d, id) else { return "not found" };
    if !dir.is_dir() {
        return "not found";
    }
    let Ok(Some(text)) = read(&file) else { return "not connected" };
    if id == "opencode" {
        return if text == plugin(exe) { "connected" } else { "outdated" };
    }
    let Ok(v) = parse(&file, Some(&text)) else { return "not connected" };
    if id != "copilot" && wanted(id, v.clone(), None) == v {
        return "not connected";
    }
    let toml = || read(&d.codex.join("config.toml")).ok().flatten().unwrap_or_default();
    if parts(id, &wanted(id, v.clone(), Some(exe))) != parts(id, &v) || (id == "codex" && (!toml_current(&toml(), exe) || pasted(&toml()))) {
        return "outdated";
    }
    "connected"
}

pub fn list(d: &Dirs, exe: &str) -> Value {
    json!(
        APPS.iter()
            .map(|(id, name)| {
                let path = place(d, id).map(|(_, f)| f.display().to_string());
                json!({ "id": id, "name": name, "state": state(d, id, exe), "path": path, "note": note(id) })
            })
            .collect::<Vec<_>>()
    )
}

/// Connects (`exe` given) or disconnects one app.
pub fn set(d: &Dirs, id: &str, exe: Option<&str>) -> Result<(), String> {
    let (dir, file) = place(d, id).ok_or("unknown app")?;
    if exe.is_some() && !dir.is_dir() {
        return Err("That app isn't on this PC (open it once first).".into());
    }
    let old = read(&file)?;
    let own = matches!(id, "opencode" | "copilot");
    if own && exe.is_none() {
        return if old.is_some() { std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display())) } else { Ok(()) };
    }
    // Everything is read and checked before the first write.
    let toml = d.codex.join("config.toml");
    let old_toml = if id == "codex" { read(&toml)? } else { None };
    if let (Some(_), Some(t)) = (exe, &old_toml) {
        if pasted(t) {
            return Err(format!("{} still has the lines an older Mira asked you to paste ([[hooks…]] with “mirad agent codex”). Delete those first, or Codex would ask twice.", toml.display()));
        }
        if toml_without(t, true).lines().any(|l| l.trim().starts_with("[mcp_servers.mira")) {
            return Err(format!("{} already has an [mcp_servers.mira] of its own. Remove it first.", toml.display()));
        }
    }
    let text = match (id, exe) {
        ("opencode", Some(exe)) => plugin(exe),
        _ => format!("{}\n", serde_json::to_string_pretty(&wanted(id, parse(&file, old.as_deref())?, exe)).unwrap_or_default()),
    };
    if exe.is_some() || old.is_some() {
        let fresh = !old.as_deref().unwrap_or_default().contains("mirad");
        write(&file, old.as_deref(), &text, fresh)?;
    }
    if id == "codex" {
        let t = old_toml.as_deref().unwrap_or_default();
        let new = exe.map_or_else(|| toml_without(t, true), |exe| toml_with(t, exe));
        if exe.is_some() || old_toml.is_some() {
            write(&toml, old_toml.as_deref(), &new, !t.contains(MARK))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(name: &str) -> (PathBuf, Dirs) {
        let root = std::env::temp_dir().join(format!("mira-connect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d = Dirs { home: root.clone(), config: root.join(".config"), codex: root.join(".codex"), copilot: root.join(".copilot") };
        (root, d)
    }

    #[test]
    fn connect_and_disconnect_leave_everything_else_alone() {
        let (root, d) = pc("all");
        let (a, b) = ("/opt/a/mirad", "/opt/b/mirad");
        for (id, _) in APPS {
            assert_eq!(state(&d, id, a), "not found", "{id}");
            assert!(set(&d, id, Some(a)).is_err(), "{id}: nothing is made up for an app that isn't there");
            let (dir, file) = place(&d, id).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            let own = matches!(id, "opencode" | "copilot");
            let mine = json!({ "keep": { "x": 1 }, "mcpServers": { "other": { "command": "x" } }, "servers": { "other": {} },
                "hooks": { "Stop": [{ "matcher": "", "hooks": [{ "type": "command", "command": "mine" }] }] } });
            if !own {
                std::fs::write(&file, serde_json::to_string(&mine).unwrap()).unwrap();
            }
            assert_eq!(state(&d, id, a), "not connected", "{id}");
            set(&d, id, Some(a)).unwrap();
            assert_eq!(state(&d, id, a), "connected", "{id}");
            assert_eq!(state(&d, id, b), "outdated", "{id}: another mirad");
            if matches!(id, "codex" | "gemini") {
                let ev = if id == "codex" { "PostToolUse" } else { "AfterTool" };
                // A hook of the user's own, added after Mira's.
                let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
                if let Some(l) = v["hooks"][ev].as_array_mut() {
                    l.push(json!({ "hooks": [{ "type": "command", "command": "later" }] }));
                }
                std::fs::write(&file, v.to_string()).unwrap();
                assert_eq!(state(&d, id, a), "connected", "{id}");
                if let Some(l) = v["hooks"][ev].as_array_mut() {
                    l.pop();
                }
                std::fs::write(&file, v.to_string()).unwrap();
            }
            set(&d, id, Some(b)).unwrap();
            assert_eq!(state(&d, id, b), "connected", "{id}");
            assert!(!std::fs::read_to_string(&file).unwrap().contains("/opt/a/"), "{id}: replaced, not added twice");
            set(&d, id, None).unwrap();
            assert_eq!(state(&d, id, b), "not connected", "{id}");
            if own {
                assert!(!file.exists());
            } else {
                assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap(), mine, "{id}");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn codex_toml_keeps_the_users_lines() {
        let (root, d) = pc("toml");
        std::fs::create_dir_all(&d.codex).unwrap();
        let f = d.codex.join("config.toml");
        let mine = "# my notes\nmodel = \"x\"\n\n[projects.\"/a\"]\ntrust_level = \"trusted\"\n";
        std::fs::write(&f, mine).unwrap();
        set(&d, "codex", Some("C:\\Mira\\mirad.exe")).unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.starts_with(mine) && t.contains("command = \"C:\\\\Mira\\\\mirad.exe\""), "{t}");
        set(&d, "codex", Some("/x/mirad")).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap().matches("[mcp_servers.mira]").count(), 1);
        set(&d, "codex", None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), mine);
        // Codex writes to the file as well: before, after and below ours.
        set(&d, "codex", Some("/x/mirad")).unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        let theirs = format!("{t}\n[mcp_servers.mira.tools.ask]\napproval_mode = \"approve\"\n\n[tui]\nseen = true\n");
        std::fs::write(&f, theirs).unwrap();
        assert_eq!(state(&d, "codex", "/x/mirad"), "connected");
        set(&d, "codex", Some("/y/mirad")).unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.contains("approval_mode") && t.contains("/y/mirad") && !t.contains("/x/mirad"), "{t}");
        set(&d, "codex", None).unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.starts_with(mine) && t.contains("[tui]\nseen = true") && !t.contains("mira"), "{t}");
        assert_eq!(std::fs::read_to_string(d.codex.join("config.toml.mira-backup")).unwrap(), mine);
        // The old pasted snippet would run Mira twice.
        std::fs::write(&f, "[[hooks.Stop]]\n[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"mirad agent codex\"\n").unwrap();
        assert!(set(&d, "codex", Some("/x/mirad")).unwrap_err().contains("Delete those first"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_with_comments_is_not_touched() {
        let (root, d) = pc("jsonc");
        let (dir, f) = place(&d, "gemini").unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let t = "{ // mine\n \"a\": 1 }";
        std::fs::write(&f, t).unwrap();
        assert!(set(&d, "gemini", Some("/x/mirad")).unwrap_err().contains("Nothing was changed"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), t);
        let _ = std::fs::remove_dir_all(root);
    }
}
