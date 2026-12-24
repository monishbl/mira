//! Wake-on-LAN: the PC's network card addresses. A paired phone keeps them
//! and can then wake the PC (a "magic packet" on the local network). The
//! PC only has to be asleep with waking allowed in its firmware and OS.

use std::sync::OnceLock;

/// This PC's hardware addresses, cable first (Wi-Fi cards rarely wake).
/// At most four.
pub fn macs() -> &'static [String] {
    static M: OnceLock<Vec<String>> = OnceLock::new();
    M.get_or_init(|| {
        let mut v = find();
        v.dedup();
        v.truncate(4);
        v
    })
}

/// "AA-BB-CC-DD-EE-FF" or "aa:bb:…" as lower case with colons.
fn norm(s: &str) -> Option<String> {
    let parts: Vec<&str> = s.trim().split([':', '-']).collect();
    let ok = parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
    let mac = parts.join(":").to_lowercase();
    (ok && mac != "00:00:00:00:00:00").then_some(mac)
}

#[cfg(target_os = "linux")]
fn find() -> Vec<String> {
    let mut v: Vec<(bool, String, String)> = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| {
            let (p, name) = (d.path(), d.file_name().to_string_lossy().into_owned());
            // Only real cards (virtual ones have no device), only Ethernet framing.
            let real = p.join("device").exists() && !name.starts_with("ww");
            let ethernet = std::fs::read_to_string(p.join("type")).is_ok_and(|t| t.trim() == "1");
            let mac = norm(&std::fs::read_to_string(p.join("address")).ok()?)?;
            (real && ethernet).then(|| (p.join("wireless").exists(), name, mac))
        })
        .collect();
    v.sort();
    v.into_iter().map(|x| x.2).collect()
}

#[cfg(windows)]
fn find() -> Vec<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("getmac")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output();
    out.map(|o| pick(&String::from_utf8_lossy(&o.stdout), '"')).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn find() -> Vec<String> {
    let out = std::process::Command::new("networksetup").arg("-listallhardwareports").output();
    out.map(|o| pick(&String::from_utf8_lossy(&o.stdout), ' ')).unwrap_or_default()
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn find() -> Vec<String> {
    vec![]
}

/// Every address in a command's output.
#[cfg(any(windows, target_os = "macos", test))]
fn pick(out: &str, sep: char) -> Vec<String> {
    out.lines().flat_map(|l| l.split(sep)).filter_map(norm).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_windows_and_macs_print() {
        let win = "\"AA-BB-CC-00-11-22\",\"\\Device\\Tcpip_{1}\"\r\n\"N/A\",\"Hardware not present\"\r\n";
        assert_eq!(pick(win, '"'), ["aa:bb:cc:00:11:22"]);
        let mac = "Hardware Port: Ethernet\nDevice: en0\nEthernet Address: f0:18:98:01:02:03\n";
        assert_eq!(pick(mac, ' '), ["f0:18:98:01:02:03"]);
        assert_eq!(norm("00:00:00:00:00:00"), None);
    }
}
