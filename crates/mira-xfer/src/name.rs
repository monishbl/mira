//! File names from the other device: made safe for every OS, never
//! overwriting anything, and never "opened" when opening would run them.

use std::io;
use std::path::{Path, PathBuf};

/// Longest name kept, in bytes (most file systems allow 255; room is left
/// for a " (12)" suffix and the temporary name).
pub const MAX_NAME_BYTES: usize = 200;

/// The name a received file is saved under: the same rules on every OS
/// (a phone's name must be safe on Windows even when the PC is Linux, so a
/// folder synced between them stays valid).
///
/// * only the last path component (`a/b\c.jpg` -> `c.jpg`); `..` and `.`
///   are gone with the path,
/// * control characters, `<>:"|?*` and the Unicode direction overrides
///   that disguise an extension (`photo\u{202e}gpj.exe`) become `_`,
/// * leading/trailing dots and spaces trimmed (hidden files, Windows),
/// * Windows device names (`CON`, `nul.txt`, `COM1`…) get a `_` prefix,
/// * at most [`MAX_NAME_BYTES`], keeping the extension,
/// * empty -> `file`.
pub fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| if bad_char(c) { '_' } else { c })
        .collect();
    let mut s = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if s.is_empty() {
        s = "file".into();
    }
    if reserved_on_windows(&s) {
        s.insert(0, '_');
    }
    truncate_keeping_ext(&s, MAX_NAME_BYTES)
}

fn bad_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\')
        // Bidirectional overrides / isolates and marks: they can make
        // "evil\u{202e}gpj.exe" look like "evilexe.jpg".
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{061c}')
        || c == '\u{feff}'
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM0-9`, `LPT0-9` (also with any
/// extension, any case, and the superscript digits Windows treats alike).
fn reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let mut cs = stem.chars();
    let head: String = cs.by_ref().take(3).collect();
    let rest: String = cs.collect();
    (head == "COM" || head == "LPT")
        && rest.chars().count() == 1
        && rest.chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
}

fn truncate_keeping_ext(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let (stem, ext) = split_ext(s);
    let ext = if ext.len() <= 16 { ext } else { "" };
    let mut keep = max - ext.len();
    while !stem.is_char_boundary(keep) {
        keep -= 1;
    }
    format!("{}{ext}", stem[..keep].trim_end())
}

/// ("photo", ".jpg"); no extension: (name, "").
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// The `n`th alternative to `name`: `photo (1).jpg`, `photo (2).jpg`…
pub fn numbered(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    format!("{stem} ({n}){ext}")
}

/// Moves the finished `temp` file into `dir` as `name` (already
/// [`sanitize`]d), or `name (1)`, `name (2)`… whichever doesn't exist yet:
/// never replaces a file. Returns where it went, marked as from another
/// device (see [`mark_from_elsewhere`]).
///
/// A hard link refuses an existing target atomically, so two files with
/// the same name arriving at once can't overwrite each other; on file
/// systems without hard links (FAT, exFAT) it falls back to rename after a
/// check.
pub fn place(temp: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    for n in 0..10_000 {
        let target = dir.join(numbered(name, n));
        match std::fs::hard_link(temp, &target) {
            Ok(()) => {
                let _ = std::fs::remove_file(temp);
                mark_from_elsewhere(&target);
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                if target.symlink_metadata().is_ok() {
                    continue;
                }
                std::fs::rename(temp, &target)?;
                mark_from_elsewhere(&target);
                return Ok(target);
            }
        }
    }
    Err(io::Error::other("too many files with that name"))
}

/// Marks a received file as downloaded, so the OS treats it like one:
/// on Windows a `Zone.Identifier` stream (zone 3, Internet) makes
/// SmartScreen and Office's Protected View check it; on macOS the
/// quarantine attribute makes Gatekeeper ask. Best effort, and nothing
/// elsewhere.
pub fn mark_from_elsewhere(path: &Path) {
    #[cfg(windows)]
    {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        let _ = std::fs::write(ads, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(target_os = "macos")]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = std::process::Command::new("xattr")
            .arg("-w")
            .arg("com.apple.quarantine")
            .arg(format!("0081;{secs:x};Mira;"))
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
}

/// Would "opening" this file run it (or something it names)? Such files
/// are only ever shown in their folder, never opened.
pub fn risky(name: &str) -> bool {
    let ext = split_ext(name).1.trim_start_matches('.').to_ascii_lowercase();
    matches!(
        ext.as_str(),
        // Windows
        "exe" | "com" | "bat" | "cmd" | "msi" | "msp" | "msix" | "appx" | "appxbundle" | "ps1" | "psm1" | "vbs" | "vbe" | "js"
            | "jse" | "wsf" | "wsh" | "hta" | "scr" | "pif" | "cpl" | "msc" | "lnk" | "url" | "reg" | "inf" | "jar"
            | "application" | "gadget" | "scf" | "chm" | "library-ms" | "settingcontent-ms" | "diagcab" | "iso" | "img"
            | "vhd" | "vhdx" | "appref-ms" | "xll" | "rdp" | "theme" | "themepack" | "msu" | "appinstaller" | "website"
            | "psc1" | "jnlp" | "searchconnector-ms"
            // Office documents with macros
            | "docm" | "xlsm" | "pptm"
            // Linux / macOS
            | "desktop" | "sh" | "bash" | "zsh" | "fish" | "csh" | "run" | "bin" | "appimage" | "deb" | "rpm" | "flatpakref"
            | "command" | "tool" | "app" | "pkg" | "dmg" | "terminal" | "workflow" | "scpt" | "applescript"
            | "fileloc" | "inetloc" | "mobileconfig"
            // interpreters
            | "py" | "pyw" | "pyz" | "pyzw" | "pyc" | "pl" | "rb" | "php" | "lua"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_traversal_are_gone() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("..\\..\\Windows\\system32\\evil.dll"), "evil.dll");
        assert_eq!(sanitize("/abs/path/photo.jpg"), "photo.jpg");
        assert_eq!(sanitize(".."), "file");
        assert_eq!(sanitize("."), "file");
        assert_eq!(sanitize("dir/"), "file");
        assert_eq!(sanitize(""), "file");
        assert_eq!(sanitize("C:\\Users\\x\\a.txt"), "a.txt");
        assert_eq!(sanitize("C:a.txt"), "C_a.txt");
    }

    #[test]
    fn bad_characters_become_underscores() {
        assert_eq!(sanitize("a<b>c:d\"e|f?g*h.txt"), "a_b_c_d_e_f_g_h.txt");
        assert_eq!(sanitize("line\nbreak\t\u{7f}.txt"), "line_break__.txt");
        assert_eq!(sanitize("nul\0byte"), "nul_byte");
        // Direction override disguising an .exe as a .jpg.
        assert_eq!(sanitize("photo\u{202e}gpj.exe"), "photo_gpj.exe");
        assert_eq!(sanitize("\u{2066}x\u{2069}.png"), "_x_.png");
        // Ordinary Unicode stays.
        assert_eq!(sanitize("Café – été 🌞.jpg"), "Café – été 🌞.jpg");
    }

    #[test]
    fn dots_and_spaces_are_trimmed() {
        assert_eq!(sanitize(".bashrc"), "bashrc");
        assert_eq!(sanitize("  photo.jpg  "), "photo.jpg");
        assert_eq!(sanitize("photo.jpg..."), "photo.jpg");
        assert_eq!(sanitize(" . "), "file");
    }

    #[test]
    fn windows_device_names_are_prefixed() {
        for n in ["CON", "con", "Con.txt", "PRN.jpg", "aux", "NUL.tar.gz", "COM1", "com9.log", "LPT1", "lpt³.txt", "COM¹"] {
            let s = sanitize(n);
            assert!(s.starts_with('_'), "{n} -> {s}");
        }
        for n in ["CONSOLE.txt", "COM10", "lpt", "nullable.txt", "auxiliary"] {
            assert_eq!(sanitize(n), n);
        }
    }

    #[test]
    fn long_names_keep_their_extension() {
        let long = format!("{}.jpeg", "a".repeat(400));
        let s = sanitize(&long);
        assert_eq!(s.len(), MAX_NAME_BYTES);
        assert!(s.ends_with(".jpeg"));
        // Multi-byte characters are never cut in half.
        let s = sanitize(&format!("{}.png", "é".repeat(300)));
        assert!(s.len() <= MAX_NAME_BYTES && s.ends_with(".png"));
        // A silly extension isn't kept whole.
        let s = sanitize(&format!("x.{}", "b".repeat(300)));
        assert!(s.len() <= MAX_NAME_BYTES);
    }

    #[test]
    fn numbering() {
        assert_eq!(numbered("photo.jpg", 0), "photo.jpg");
        assert_eq!(numbered("photo.jpg", 1), "photo (1).jpg");
        assert_eq!(numbered("archive.tar.gz", 2), "archive.tar (2).gz");
        assert_eq!(numbered("README", 3), "README (3)");
    }

    #[test]
    fn place_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mira-xfer-place-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "old").unwrap();
        std::fs::write(dir.join("a (1).txt"), "old1").unwrap();
        let t = dir.join(".tmp1");
        std::fs::write(&t, "new").unwrap();
        let got = place(&t, &dir, "a.txt").unwrap();
        assert_eq!(got, dir.join("a (2).txt"));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(&got).unwrap(), "new");
        assert!(!t.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn executables_are_risky() {
        for n in [
            "setup.exe", "x.BAT", "a.desktop", "run.sh", "y.AppImage", "z.lnk", "s.ps1", "app.dmg", "a.appref-ms", "b.pyz",
            "c.xll", "d.docm", "e.XLSM", "f.rdp", "g.settingcontent-ms", "h.mobileconfig", "i.inetloc", "j.jnlp",
            "k.searchconnector-ms", "l.appinstaller", "m.website", "n.theme",
        ] {
            assert!(risky(n), "{n}");
        }
        for n in ["photo.jpg", "clip.mp4", "doc.pdf", "notes.txt", "README", "archive.zip", "report.docx", "sheet.xlsx"] {
            assert!(!risky(n), "{n}");
        }
    }
}
