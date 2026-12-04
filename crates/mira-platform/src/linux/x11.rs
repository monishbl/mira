//! X11 desktops (XFCE, Cinnamon, MATE, LXQt, Openbox, Fluxbox…) through
//! EWMH, using the usual tools where they're installed (no X library is
//! linked): `wmctrl` lists and moves windows and switches desktops,
//! `xprop` follows focus and changes (`xprop -root -spy`, which blocks
//! between events: nothing is polled), `xdotool` minimizes, `xrandr` lists
//! and sets monitors, `xprintidle` reads input idle and `xset` the
//! display power. Each feature is offered only when its tool is there.

use crate::desktop::{Monitor, MonitorSetup, Snap, Space, Win, WinOp, which};
use crate::{PlatformError, Result};
use mira_proto::FocusInfo;
use std::process::{Command, Stdio};

fn out(argv: &[&str]) -> Option<String> {
    let o = Command::new(argv[0]).args(&argv[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn run(argv: &[&str]) -> Result<()> {
    let st = Command::new(argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if st.success() { Ok(()) } else { Err(PlatformError::Other(format!("{} failed", argv[0]))) }
}

/// A window id as wmctrl writes it ("0x03a00003"), from any hex form.
pub(crate) fn norm_id(id: &str) -> Option<String> {
    let hex = id.trim().strip_prefix("0x")?;
    let n = u64::from_str_radix(hex, 16).ok()?;
    (n > 0 && n <= u32::MAX as u64).then(|| format!("0x{n:08x}"))
}

/// Panels, docks and desktop windows some window managers list as
/// clients (on every desktop): not apps to switch to.
const SHELL_PARTS: &[&str] = &[
    "xfce4-panel",
    "xfdesktop",
    "plank",
    "nemo-desktop",
    "desktop_window",
    "polybar",
    "tint2",
    "docky",
    "cairo-dock",
    "lxqt-panel",
    "mate-panel",
    "caja",
    "pcmanfm-qt",
    "conky",
];

/// `wmctrl -lpGx`: `id desktop pid x y w h instance.Class host title…`.
pub(crate) fn parse_wmctrl(text: &str, active: Option<&str>) -> Vec<Win> {
    let mut v: Vec<Win> = text
        .lines()
        .filter_map(|l| {
            let mut rest = l.trim_start();
            let mut f: Vec<&str> = Vec::with_capacity(9);
            for _ in 0..9 {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                f.push(&rest[..end]);
                rest = rest[end..].trim_start();
            }
            if f.iter().any(|s| s.is_empty()) {
                return None;
            }
            let id = norm_id(f[0])?;
            let desk: i64 = f[1].parse().ok()?;
            let n = |s: &str| s.parse::<i32>().unwrap_or(0);
            let class = f[7];
            let app = class.rsplit_once('.').map_or(class, |(_, c)| c).to_lowercase();
            if app == "n/a" || app.is_empty() || (desk < 0 && SHELL_PARTS.contains(&app.as_str())) {
                return None;
            }
            Some(Win {
                focused: active == Some(id.as_str()),
                id,
                app,
                title: rest.to_string(),
                space: if desk >= 0 { desk.to_string() } else { String::new() },
                space_id: desk + 1,
                minimized: false,
                floating: true,
                pid: f[2].parse().unwrap_or(0),
                at: (n(f[3]), n(f[4])),
                size: (n(f[5]), n(f[6])),
                monitor: 0,
            })
        })
        .collect();
    v.sort_by(|a, b| a.space_id.cmp(&b.space_id).then_with(|| a.id.cmp(&b.id)));
    v
}

/// `xprop -root _NET_ACTIVE_WINDOW` (or a `-spy` line) → the window id.
pub(crate) fn parse_active(line: &str) -> Option<String> {
    let l = line.trim();
    if !l.starts_with("_NET_ACTIVE_WINDOW") {
        return None;
    }
    norm_id(l.rsplit(['#', ' ']).next()?.split(',').next()?.trim())
}

/// `xprop -id X WM_CLASS _NET_WM_NAME` → (class, title).
pub(crate) fn parse_window_props(text: &str) -> Option<FocusInfo> {
    let mut app = None;
    let mut title = String::new();
    let quoted = |s: &str| -> Vec<String> { s.split('"').skip(1).step_by(2).map(String::from).collect() };
    for l in text.lines() {
        if l.starts_with("WM_CLASS") {
            app = quoted(l).pop().map(|c| c.to_lowercase());
        } else if l.starts_with("_NET_WM_NAME") {
            title = l.split_once(" = ").map(|(_, t)| t.trim().trim_matches('"').replace("\\\"", "\"")).unwrap_or_default();
        }
    }
    app.filter(|a| !a.is_empty()).map(|app| FocusInfo { app, title })
}

/// `wmctrl -d`: `n  * DG: WxH  VP: x,y  WA: x,y WxH  name`.
pub(crate) fn parse_desktops(text: &str, wins: &[Win]) -> Vec<Space> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let n: i64 = it.next()?.parse().ok()?;
            let active = it.next()? == "*";
            // The name follows the work area ("WA: x,y WxH"); "N/A" when unnamed.
            let name = l.split_once("WA: ").and_then(|(_, r)| r.split_whitespace().skip(2).collect::<Vec<_>>().join(" ").into()).unwrap_or_default();
            let name = if name.is_empty() || name == "N/A" { (n + 1).to_string() } else { name };
            Some(Space { id: n.to_string(), name, active, windows: wins.iter().filter(|w| w.space == n.to_string()).count() as u32 })
        })
        .collect()
}

/// The work area of the current desktop from `wmctrl -d` ((x, y, w, h)),
/// for bars and panels.
pub(crate) fn work_area(text: &str) -> Option<(i32, i32, i32, i32)> {
    let l = text.lines().find(|l| l.split_whitespace().nth(1) == Some("*"))?;
    let wa = l.split_once("WA: ")?.1;
    let mut it = wa.split_whitespace();
    let (x, y) = it.next()?.split_once(',')?;
    let (w, h) = it.next()?.split_once('x')?;
    Some((x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?))
}

/// `xrandr --query`: connected outputs, their geometry, rotation and the
/// current mode's refresh rate.
pub(crate) fn parse_xrandr(text: &str) -> Vec<Monitor> {
    let mut out: Vec<Monitor> = Vec::new();
    for l in text.lines() {
        if !l.starts_with(char::is_whitespace) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 2 || f[1] != "connected" {
                if f.get(1) == Some(&"disconnected") {
                    out.push(Monitor { id: -1, ..Default::default() }); // a placeholder, dropped below
                }
                continue;
            }
            let primary = f.get(2) == Some(&"primary");
            let geo = f.iter().find(|s| s.contains('x') && s.contains('+'));
            let mut m = Monitor { id: out.len() as i64, name: f[0].to_string(), description: f[0].to_string(), scale: 1.0, focused: primary, refresh: 60.0, ..Default::default() };
            if let Some(g) = geo
                && let Some((size, pos)) = g.split_once('+')
                && let Some((w, h)) = size.split_once('x')
            {
                let (x, y) = pos.split_once('+').unwrap_or((pos, "0"));
                m.width = w.parse().unwrap_or(0);
                m.height = h.parse().unwrap_or(0);
                m.x = x.parse().unwrap_or(0);
                m.y = y.parse().unwrap_or(0);
                m.enabled = true;
                // The rotation comes right after the geometry ("left", "inverted"…).
                let after = f.iter().skip_while(|s| *s != g).nth(1).copied().unwrap_or("");
                m.transform = match after {
                    "left" => 1,
                    "inverted" => 2,
                    "right" => 3,
                    _ => 0,
                };
                // xrandr gives the rotated size; Monitor wants the mode's.
                if m.transform % 2 == 1 {
                    std::mem::swap(&mut m.width, &mut m.height);
                }
            }
            out.push(m);
        } else if let Some(m) = out.last_mut()
            && m.id >= 0
            && let Some(r) = l.split_whitespace().find(|s| s.contains('*'))
        {
            m.refresh = r.trim_end_matches(['*', '+']).parse().unwrap_or(60.0);
        }
    }
    out.retain(|m| m.id >= 0);
    for (i, m) in out.iter_mut().enumerate() {
        m.id = i as i64;
    }
    if !out.iter().any(|m| m.focused)
        && let Some(m) = out.iter_mut().find(|m| m.enabled)
    {
        m.focused = true;
    }
    out
}

/// Which monitor a window is on: the one holding its centre.
pub(crate) fn assign_monitors(wins: &mut [Win], mons: &[Monitor]) {
    for w in wins {
        let (cx, cy) = (w.at.0 + w.size.0 / 2, w.at.1 + w.size.1 / 2);
        if let Some(m) = mons.iter().find(|m| {
            let (_, _, mw, mh) = Monitor { reserved: [0; 4], ..(*m).clone() }.usable();
            m.enabled && cx >= m.x && cy >= m.y && cx < m.x + mw && cy < m.y + mh
        }) {
            w.monitor = m.id;
        }
    }
}

fn active_id() -> Option<String> {
    parse_active(&out(&["xprop", "-root", "_NET_ACTIVE_WINDOW"])?)
}

pub fn windows() -> Vec<Win> {
    let Some(list) = out(&["wmctrl", "-lpGx"]) else { return Vec::new() };
    let mut w = parse_wmctrl(&list, active_id().as_deref());
    assign_monitors(&mut w, &monitors());
    w
}

pub fn monitors() -> Vec<Monitor> {
    let mut m = out(&["xrandr", "--query"]).map(|t| parse_xrandr(&t)).unwrap_or_default();
    // One monitor: the work area tells where the panels are.
    if let [only] = m.as_mut_slice()
        && let Some((x, y, w, h)) = out(&["wmctrl", "-d"]).as_deref().and_then(work_area)
    {
        let (mw, mh) = (only.usable().2, only.usable().3);
        only.reserved = [(x - only.x).max(0), (y - only.y).max(0), ((only.x + mw) - (x + w)).max(0), ((only.y + mh) - (y + h)).max(0)];
    }
    m
}

pub fn spaces() -> Vec<Space> {
    let Some(d) = out(&["wmctrl", "-d"]) else { return Vec::new() };
    parse_desktops(&d, &windows())
}

pub fn switch_space(target: &str) -> Result<()> {
    let d = out(&["wmctrl", "-d"]).ok_or(PlatformError::Unsupported("desktops without wmctrl"))?;
    let list = parse_desktops(&d, &[]);
    let n = list.len() as i64;
    let cur = list.iter().position(|s| s.active).unwrap_or(0) as i64;
    let i = match target {
        "+1" => (cur + 1).rem_euclid(n.max(1)),
        "-1" => (cur - 1).rem_euclid(n.max(1)),
        t => t.parse::<i64>().ok().filter(|i| (0..n).contains(i)).ok_or_else(|| PlatformError::Other(format!("no desktop `{t}`")))?,
    };
    run(&["wmctrl", "-s", &i.to_string()])
}

/// The commands for `op` on window `id` (already checked).
pub(crate) fn plan(id: &str, op: &WinOp, mon: Option<&Monitor>, xdotool: bool) -> Result<Vec<Vec<String>>> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let place = |x: f32, y: f32, fw: f32, fh: f32| -> Result<Vec<Vec<String>>> {
        let m = mon.ok_or_else(|| PlatformError::Other("no monitor for that window".into()))?;
        let (ux, uy, uw, uh) = m.usable();
        let px = |f: f32, len: i32| (f.clamp(0.0, 1.0) * len as f32).round() as i32;
        let (nx, ny, nw, nh) = (ux + px(x, uw), uy + px(y, uh), px(fw, uw).max(50), px(fh, uh).max(50));
        Ok(vec![
            s(&["wmctrl", "-i", "-r", id, "-b", "remove,maximized_vert,maximized_horz,fullscreen"]),
            s(&["wmctrl", "-i", "-r", id, "-e", &format!("0,{nx},{ny},{nw},{nh}")]),
            s(&["wmctrl", "-i", "-a", id]),
        ])
    };
    Ok(match op {
        WinOp::Focus => vec![s(&["wmctrl", "-i", "-a", id])],
        WinOp::Close => vec![s(&["wmctrl", "-i", "-c", id])],
        WinOp::Minimize if xdotool => vec![s(&["xdotool", "windowminimize", id])],
        WinOp::Minimize => return Err(PlatformError::Unsupported("minimizing without xdotool")),
        WinOp::ToSpace(ws) => {
            let n: u32 = ws.parse().map_err(|_| PlatformError::Other(format!("bad desktop `{ws}`")))?;
            vec![s(&["wmctrl", "-i", "-r", id, "-t", &n.to_string()])]
        }
        WinOp::Place { x, y, w, h } => place(*x, *y, *w, *h)?,
        WinOp::Snap(sn) => match sn {
            Snap::Maximize => vec![s(&["wmctrl", "-i", "-r", id, "-b", "toggle,maximized_vert,maximized_horz"])],
            Snap::Fullscreen => vec![s(&["wmctrl", "-i", "-r", id, "-b", "toggle,fullscreen"])],
            Snap::Float | Snap::Tile => return Err(PlatformError::Unsupported("tiling on this desktop")),
            other => {
                let (x, y, fw, fh) = other.area().expect("halves have an area");
                place(x, y, fw, fh)?
            }
        },
    })
}

pub fn window_op(id: Option<&str>, op: WinOp) -> Result<()> {
    let wins = windows();
    let id = match id {
        Some(i) => norm_id(i).ok_or_else(|| PlatformError::Other("bad window id".into()))?,
        None => wins.iter().find(|w| w.focused).map(|w| w.id.clone()).ok_or_else(|| PlatformError::Other("no window is focused".into()))?,
    };
    let win = wins.iter().find(|w| w.id == id).ok_or_else(|| PlatformError::Other("that window is gone".into()))?;
    let mons = monitors();
    let mon = mons.iter().find(|m| m.id == win.monitor).or_else(|| mons.iter().find(|m| m.focused));
    for argv in plan(&id, &op, mon, which("xdotool"))? {
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        run(&a)?;
    }
    Ok(())
}

pub fn focus_id(id: &str) -> bool {
    norm_id(id).is_some_and(|i| run(&["wmctrl", "-i", "-a", &i]).is_ok())
}

/// `xrandr` arguments for a setup (no scaling on X11).
pub(crate) fn xrandr_args(setup: &[MonitorSetup]) -> Result<Vec<String>> {
    let safe = |s: &str| !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let mut a = Vec::new();
    for m in setup {
        if !safe(&m.output) {
            return Err(PlatformError::Other(format!("odd output name `{}`", m.output)));
        }
        a.extend(["--output".to_string(), m.output.clone()]);
        if m.disabled {
            a.push("--off".into());
            continue;
        }
        match m.mode.split_once('@') {
            _ if m.mode == "preferred" => a.push("--auto".into()),
            Some((res, rate)) if safe(res) && rate.parse::<f32>().is_ok() => a.extend(["--mode".into(), res.into(), "--rate".into(), rate.into()]),
            None if safe(&m.mode) => a.extend(["--mode".into(), m.mode.clone()]),
            _ => a.push("--auto".into()),
        }
        if let Some((x, y)) = m.position.split_once('x')
            && let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>())
        {
            a.extend(["--pos".into(), format!("{x}x{y}")]);
        }
        a.extend(["--rotate".into(), ["normal", "left", "inverted", "right"][(m.transform % 4) as usize].into()]);
    }
    Ok(a)
}

pub fn apply_monitors(setup: &[MonitorSetup]) -> Result<()> {
    let args = xrandr_args(setup)?;
    let mut argv = vec!["xrandr"];
    argv.extend(args.iter().map(String::as_str));
    run(&argv)
}

/// Input idle in ms (`xprintidle`, the XScreenSaver extension).
pub fn idle_ms() -> Option<u64> {
    out(&["xprintidle"])?.trim().parse().ok()
}

/// Displays off, from `xset q` ("Monitor is Off" / "in Standby").
pub(crate) fn parse_xset(text: &str) -> Option<bool> {
    let l = text.lines().find(|l| l.trim_start().starts_with("Monitor is"))?;
    Some(!l.contains("Monitor is On"))
}

pub fn displays_off() -> Option<bool> {
    parse_xset(&out(&["xset", "q"])?)
}

/// Focus and change events from `xprop -root -spy` (blocks between
/// events). Returns when xprop exits (the X server went away).
pub async fn follow(tx: &tokio::sync::watch::Sender<Option<FocusInfo>>) -> bool {
    use tokio::io::AsyncBufReadExt;
    let child = tokio::process::Command::new("xprop")
        .args(["-root", "-spy", "_NET_ACTIVE_WINDOW", "_NET_CLIENT_LIST", "_NET_CURRENT_DESKTOP", "_NET_NUMBER_OF_DESKTOPS", "_NET_DESKTOP_NAMES"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let Ok(mut child) = child else { return false };
    let Some(stdout) = child.stdout.take() else { return false };
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    super::focus::windows_changed();
    super::focus::desktop_changed();
    while let Ok(Some(l)) = lines.next_line().await {
        if l.starts_with("_NET_CLIENT_LIST") {
            super::focus::windows_changed();
        }
        super::focus::desktop_changed();
        if let Some(id) = parse_active(&l) {
            let info = tokio::task::spawn_blocking(move || out(&["xprop", "-id", &id, "WM_CLASS", "_NET_WM_NAME"]).and_then(|t| parse_window_props(&t))).await.ok().flatten();
            tx.send_if_modified(|cur| {
                let c = *cur != info;
                *cur = info;
                c
            });
        } else if l.starts_with("_NET_ACTIVE_WINDOW") {
            tx.send_if_modified(|cur| cur.take().is_some());
        }
        if tx.is_closed() {
            break;
        }
    }
    let _ = child.kill().await;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `wmctrl -lpGx` on XFCE (a panel on every desktop, a nameless window).
    const WMCTRL: &str = "\
0x00e00003 -1 1520   0    0    1920 28   xfce4-panel.Xfce4-panel  box xfce4-panel
0x03a00003  0 2210   10   60   1200 800  Navigator.firefox     box Mozilla Firefox — Private  Browsing
0x04000006  1 2301   0    28   960  1052 xfce4-terminal.Xfce4-terminal  box Terminal - ~
0x05000001  0 2400   5    5    300  200  N/A                   N/A
";

    #[test]
    fn wmctrl_windows() {
        let w = parse_wmctrl(WMCTRL, Some("0x04000006"));
        let ids: Vec<&str> = w.iter().map(|w| w.id.as_str()).collect();
        // The panel and the nameless window are left out.
        assert_eq!(ids, ["0x03a00003", "0x04000006"]);
        assert_eq!(w[0].title, "Mozilla Firefox — Private  Browsing");
        assert_eq!((w[0].app.as_str(), w[0].pid, w[0].at, w[0].size, w[0].space.as_str()), ("firefox", 2210, (10, 60), (1200, 800), "0"));
        assert!(w[1].focused && !w[0].focused);
        // A sticky app window stays (on every desktop: no workspace).
        let sticky = parse_wmctrl("0x00e00009 -1 1 0 0 10 10 keepassxc.KeePassXC box Vault\n", None);
        assert_eq!((sticky[0].space.as_str(), sticky[0].app.as_str()), ("", "keepassxc"));
    }

    #[test]
    fn active_window_lines() {
        assert_eq!(parse_active("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x3a00003"), Some("0x03a00003".into()));
        assert_eq!(parse_active("_NET_ACTIVE_WINDOW(WINDOW): window id # 0x0"), None);
        assert_eq!(parse_active("_NET_CLIENT_LIST(WINDOW): window id # 0x1, 0x2"), None);
        assert_eq!(norm_id("0x1; rm -rf"), None);
    }

    #[test]
    fn window_props() {
        let t = "WM_CLASS(STRING) = \"Navigator\", \"firefox\"\n_NET_WM_NAME(UTF8_STRING) = \"Say \\\"hi\\\" — Mozilla Firefox\"\n";
        assert_eq!(parse_window_props(t), Some(FocusInfo { app: "firefox".into(), title: "Say \"hi\" — Mozilla Firefox".into() }));
        assert_eq!(parse_window_props("WM_CLASS:  not found.\n"), None);
    }

    #[test]
    fn desktops_and_work_area() {
        let d = "0  - DG: 1920x1080  VP: N/A  WA: 0,28 1920x1052  Workspace 1\n1  * DG: 1920x1080  VP: 0,0  WA: 0,28 1920x1052  Mail\n2  - DG: 1920x1080  VP: N/A  WA: 0,28 1920x1052  N/A\n";
        let w = parse_wmctrl(WMCTRL, None);
        let s = parse_desktops(d, &w);
        let v: Vec<(&str, &str, bool, u32)> = s.iter().map(|s| (s.id.as_str(), s.name.as_str(), s.active, s.windows)).collect();
        assert_eq!(v, [("0", "Workspace 1", false, 1), ("1", "Mail", true, 1), ("2", "3", false, 0)]);
        assert_eq!(work_area(d), Some((0, 28, 1920, 1052)));
    }

    #[test]
    fn xrandr_outputs() {
        let t = "\
Screen 0: minimum 8 x 8, current 3000 x 1920, maximum 32767 x 32767
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 194mm
   1920x1080     60.02*+  59.97
   1600x900      60.00
HDMI-1 connected 1080x1920+1920+0 left (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00 +  74.97*
DP-1 disconnected (normal left inverted right x axis y axis)
DP-2 connected (normal left inverted right x axis y axis)
   2560x1440     59.95 +
";
        let m = parse_xrandr(t);
        assert_eq!(m.len(), 3);
        assert_eq!((m[0].name.as_str(), m[0].width, m[0].focused, m[0].enabled), ("eDP-1", 1920, true, true));
        assert!((m[0].refresh - 60.02).abs() < 0.001);
        assert_eq!((m[1].x, m[1].transform, m[1].width, m[1].height, m[1].id), (1920, 1, 1920, 1080, 1));
        assert_eq!(m[1].usable(), (1920, 0, 1080, 1920));
        assert!((m[1].refresh - 74.97).abs() < 0.001);
        assert!(!m[2].enabled);
    }

    #[test]
    fn windows_land_on_monitors() {
        let mons = parse_xrandr("eDP-1 connected primary 1920x1080+0+0 (x)\nHDMI-1 connected 1920x1080+1920+0 (x)\n");
        let mut w = vec![Win { at: (2000, 100), size: (800, 600), ..Default::default() }, Win { at: (10, 10), size: (100, 100), ..Default::default() }];
        assign_monitors(&mut w, &mons);
        assert_eq!((w[0].monitor, w[1].monitor), (1, 0));
    }

    #[test]
    fn window_commands() {
        let m = Monitor { width: 1920, height: 1080, scale: 1.0, enabled: true, reserved: [0, 28, 0, 0], ..Default::default() };
        let p = plan("0x03a00003", &WinOp::Snap(Snap::Right), Some(&m), true).unwrap();
        assert_eq!(p[1], ["wmctrl", "-i", "-r", "0x03a00003", "-e", "0,960,28,960,1052"]);
        assert_eq!(plan("0x03a00003", &WinOp::Minimize, None, true).unwrap()[0], ["xdotool", "windowminimize", "0x03a00003"]);
        assert!(plan("0x03a00003", &WinOp::Minimize, None, false).is_err());
        assert!(plan("0x03a00003", &WinOp::ToSpace("1 -c".into()), None, true).is_err());
        assert_eq!(plan("0x1", &WinOp::Snap(Snap::Maximize), None, true).unwrap()[0][5], "toggle,maximized_vert,maximized_horz");
    }

    #[test]
    fn xrandr_setups() {
        let s = [
            MonitorSetup { output: "HDMI-1".into(), mode: "1920x1080@60".into(), position: "1920x0".into(), scale: 1.0, transform: 1, disabled: false },
            MonitorSetup { output: "DP-1".into(), disabled: true, ..Default::default() },
        ];
        assert_eq!(xrandr_args(&s).unwrap().join(" "), "--output HDMI-1 --mode 1920x1080 --rate 60 --pos 1920x0 --rotate left --output DP-1 --off");
        assert!(xrandr_args(&[MonitorSetup { output: "x --off; y".into(), ..Default::default() }]).is_err());
    }

    #[test]
    fn display_power() {
        assert_eq!(parse_xset("DPMS (Energy Star):\n  Standby: 600\n  DPMS is Enabled\n  Monitor is On\n"), Some(false));
        assert_eq!(parse_xset("  Monitor is Off\n"), Some(true));
        assert_eq!(parse_xset("  Monitor is in Standby\n"), Some(true));
        assert_eq!(parse_xset("no dpms"), None);
    }
}
