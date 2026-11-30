//! App icons and names for the phone's app dock: the window class →
//! its `.desktop` entry → `Icon=` → a PNG from the icon theme (SVGs are
//! rendered with `rsvg-convert`, if installed). Looked up once per app.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Default)]
struct Entry {
    name: String,
    icon: String,
}

/// Desktop entries by lowercase key: file stem, its last dotted part
/// ("org.kde.dolphin" → "dolphin") and StartupWMClass.
fn entries() -> &'static HashMap<String, Entry> {
    static E: OnceLock<HashMap<String, Entry>> = OnceLock::new();
    E.get_or_init(|| {
        let mut map = HashMap::new();
        // Later dirs lose: the user's own entries come first.
        for dir in app_dirs() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for f in rd.flatten() {
                let p = f.path();
                if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                let e = parse_entry(&text);
                if e.icon.is_empty() && e.name.is_empty() {
                    continue;
                }
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_lowercase();
                let mut keys = vec![stem.clone()];
                if let Some(last) = stem.rsplit('.').next() {
                    keys.push(last.to_string());
                }
                if let Some(wm) = text.lines().find_map(|l| l.strip_prefix("StartupWMClass=")) {
                    keys.insert(0, wm.trim().to_lowercase());
                }
                for k in keys {
                    map.entry(k).or_insert_with(|| e.clone());
                }
            }
        }
        map
    })
}

/// Name= and Icon= of the [Desktop Entry] group.
fn parse_entry(text: &str) -> Entry {
    let mut e = Entry::default();
    let mut main = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
            continue;
        }
        if !main {
            continue;
        }
        if let Some(v) = l.strip_prefix("Name=") {
            e.name = v.to_string();
        } else if let Some(v) = l.strip_prefix("Icon=") {
            e.icon = v.to_string();
        }
    }
    e
}

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut v = Vec::new();
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => v.push(PathBuf::from(d)),
        None => v.extend(home.as_ref().map(|h| h.join(".local/share"))),
    }
    v.extend(home.as_ref().map(|h| h.join(".local/share/flatpak/exports/share")));
    v.push("/var/lib/flatpak/exports/share".into());
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v
}

fn app_dirs() -> Vec<PathBuf> {
    data_dirs().into_iter().map(|d| d.join("applications")).collect()
}

fn lookup(app: &str) -> Option<Entry> {
    let app = app.to_lowercase();
    let e = entries();
    e.get(&app).or_else(|| e.get(app.rsplit('.').next().unwrap_or(&app))).cloned()
}

pub fn name(app: &str) -> Option<String> {
    lookup(app).map(|e| e.name).filter(|n| !n.is_empty())
}

/// Icon themes to look in: the user's (KDE, then GTK), then the fallbacks.
fn themes() -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut v = Vec::new();
    if let Ok(t) = std::fs::read_to_string(format!("{home}/.config/kdeglobals")) {
        let mut icons = false;
        for l in t.lines() {
            if l.starts_with('[') {
                icons = l.trim() == "[Icons]";
            } else if icons && let Some(x) = l.strip_prefix("Theme=") {
                v.push(x.trim().to_string());
            }
        }
    }
    if let Ok(t) = std::fs::read_to_string(format!("{home}/.config/gtk-3.0/settings.ini")) {
        v.extend(t.lines().find_map(|l| l.strip_prefix("gtk-icon-theme-name=")).map(|x| x.trim().to_string()));
    }
    for t in ["hicolor", "breeze", "Adwaita", "Papirus"] {
        if !v.iter().any(|x| x == t) {
            v.push(t.into());
        }
    }
    v
}

/// The best file for icon `name`: a big PNG first, else an SVG.
fn icon_file(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let mut bases: Vec<PathBuf> = data_dirs().into_iter().map(|d| d.join("icons")).collect();
    if let Some(h) = std::env::var_os("HOME") {
        bases.insert(0, PathBuf::from(h).join(".icons"));
    }
    const SIZES: [&str; 7] = ["128x128", "96x96", "256x256", "64x64", "512x512", "48x48", "scalable"];
    let mut svg = None;
    for theme in themes() {
        for base in &bases {
            let t = base.join(&theme);
            if !t.is_dir() {
                continue;
            }
            for size in SIZES {
                // hicolor's layout, then breeze's ("apps/48").
                for dir in [t.join(size).join("apps"), t.join("apps").join(size.split('x').next().unwrap_or(size))] {
                    let png = dir.join(format!("{name}.png"));
                    if png.is_file() {
                        return Some(png);
                    }
                    let s = dir.join(format!("{name}.svg"));
                    if svg.is_none() && s.is_file() {
                        svg = Some(s);
                    }
                }
            }
        }
    }
    for ext in ["png", "svg"] {
        let p = PathBuf::from(format!("/usr/share/pixmaps/{name}.{ext}"));
        if p.is_file() {
            return if ext == "png" { Some(p) } else { svg.or(Some(p)) };
        }
    }
    svg
}

fn render(path: &Path) -> Option<Vec<u8>> {
    match path.extension().and_then(|e| e.to_str()) {
        Some("png") => std::fs::read(path).ok().filter(|b| b.len() < 1024 * 1024),
        Some("svg") | Some("svgz") => {
            let o = std::process::Command::new("rsvg-convert").args(["-w", "96", "-h", "96", "-f", "png"]).arg(path).output().ok()?;
            (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
        }
        _ => None,
    }
}

pub fn png(app: &str) -> Option<Vec<u8>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = app.to_lowercase();
    if let Some(v) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return v.clone();
    }
    let icon = lookup(&key).map(|e| e.icon).filter(|i| !i.is_empty()).unwrap_or_else(|| key.clone());
    let bytes = icon_file(&icon).and_then(|p| render(&p));
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 200 {
        c.clear();
    }
    c.insert(key, bytes.clone());
    bytes
}

#[cfg(test)]
mod tests {
    #[test]
    fn entry_reads_the_main_group_only() {
        let e = super::parse_entry("[Desktop Entry]\nName=Files\nIcon=org.gnome.Nautilus\n[Desktop Action new]\nName=New Window\nIcon=x\n");
        assert_eq!((e.name.as_str(), e.icon.as_str()), ("Files", "org.gnome.Nautilus"));
    }
}
