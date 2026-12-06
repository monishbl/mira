//! Windows: is the network set to Public? The installer opens Mira's port
//! (TCP 7701) on Private networks only and blocks it on Public ones, and
//! Windows makes a newly joined Wi-Fi Public. Then phones find the PC
//! (mDNS) but can't connect over Wi-Fi, only over USB. Mira says so (log,
//! Admin, the phone) and offers to make the network Private.
//!
//! Elsewhere there's nothing to check: [public] is always empty.

use std::sync::Mutex;

/// A connected network Windows treats as Public.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Network {
    pub index: u32,
    pub name: String,
}

/// The last check's Public networks.
static PUBLIC: Mutex<Vec<Network>> = Mutex::new(Vec::new());

/// The connected networks set to Public (as of the last check).
pub fn public() -> Vec<Network> {
    PUBLIC.lock().unwrap().clone()
}

/// The sentence for the phone and the log, if Wi-Fi is blocked.
pub fn warning() -> Option<String> {
    let p = public();
    let names: Vec<_> = p.iter().map(|n| n.name.as_str()).collect();
    (!p.is_empty()).then(|| {
        format!(
            "Wi-Fi to this PC is blocked: Windows has \"{}\" set as a Public network. Make it Private in Mira's admin panel (Devices) or Windows Settings.",
            names.join("\", \"")
        )
    })
}

/// `Get-NetConnectionProfile` lines: "index<TAB>category<TAB>name".
#[cfg_attr(not(windows), allow(dead_code))]
fn parse(out: &str) -> Vec<Network> {
    out.lines()
        .filter_map(|l| {
            let mut c = l.trim_end_matches('\r').splitn(3, '\t');
            let index = c.next()?.trim().parse().ok()?;
            let cat = c.next()?.trim();
            let name = c.next().unwrap_or("").trim().to_string();
            cat.eq_ignore_ascii_case("Public").then_some(Network { index, name })
        })
        .collect()
}

/// Checks now; returns the Public networks.
pub async fn check() -> Vec<Network> {
    #[cfg(windows)]
    {
        let script = "Get-NetConnectionProfile | ForEach-Object { \"$($_.InterfaceIndex)`t$($_.NetworkCategory)`t$($_.Name)\" }";
        let mut c = tokio::process::Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(0x0800_0000);
        if let Ok(o) = c.output().await {
            let found = parse(&String::from_utf8_lossy(&o.stdout));
            *PUBLIC.lock().unwrap() = found.clone();
            return found;
        }
    }
    Vec::new()
}

/// Checks now and every few minutes (networks change), logging when Wi-Fi
/// becomes blocked.
pub fn spawn() {
    if !cfg!(windows) {
        return;
    }
    tokio::spawn(async {
        let mut was = Vec::new();
        loop {
            let now = check().await;
            if now != was && !now.is_empty() {
                tracing::warn!("{}", warning().unwrap_or_default());
            }
            was = now;
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });
}

/// Makes these networks Private (Windows asks for admin rights).
pub fn make_private(indexes: &[u32]) -> anyhow::Result<()> {
    if indexes.is_empty() {
        anyhow::bail!("no Public network to change");
    }
    #[cfg(windows)]
    {
        let list = indexes.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let inner = format!("Set-NetConnectionProfile -InterfaceIndex {list} -NetworkCategory Private");
        let cmd = format!(
            "Start-Process powershell -Verb RunAs -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','{inner}'"
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &cmd])
            .spawn()?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        anyhow::bail!("only on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_public_networks() {
        let out = "12\tPublic\tHomeWiFi 5G\r\n7\tPrivate\tEthernet\r\n3\tDomainAuthenticated\tcorp\r\nbad line\n";
        assert_eq!(parse(out), vec![Network { index: 12, name: "HomeWiFi 5G".into() }]);
        assert!(parse("").is_empty());
    }
}
