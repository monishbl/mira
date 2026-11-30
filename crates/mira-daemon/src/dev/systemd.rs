//! systemd units over D-Bus (zbus): status, start/stop/restart, and live
//! updates from `PropertiesChanged` signals on just the chosen units.
//!
//! User units (`systemctl --user`) need no permission. System units go
//! through polkit: starting/stopping one may show a password prompt on the
//! PC (or be refused when nobody can answer it). Prefer user units.

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServiceRef {
    /// e.g. `syncthing.service`.
    pub unit: String,
    /// A system unit (else a user unit).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

impl ServiceRef {
    /// `service:user:<unit>` / `service:system:<unit>`.
    pub fn source(&self) -> String {
        format!(
            "service:{}:{}",
            if self.system { "system" } else { "user" },
            self.unit
        )
    }

    pub fn parse(source: &str) -> Option<Self> {
        let rest = source.strip_prefix("service:")?;
        let (scope, unit) = rest.split_once(':')?;
        let system = match scope {
            "system" => true,
            "user" => false,
            _ => return None,
        };
        valid_unit(unit).then(|| Self {
            unit: unit.into(),
            system,
        })
    }
}

/// Unit names as systemd allows them (and nothing a shell could misread).
pub fn valid_unit(u: &str) -> bool {
    !u.is_empty()
        && u.len() < 256
        && u.contains('.')
        && !u.starts_with(['-', '.'])
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || ":-_.\\@".contains(c))
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct UnitStatus {
    pub unit: String,
    pub system: bool,
    pub description: String,
    /// active, inactive, failed, activating, deactivating, reloading
    pub active: String,
    /// running, exited, dead, …
    pub sub: String,
}

/// Last lines of a unit's journal.
pub async fn logs(s: &ServiceRef, lines: usize) -> Result<Vec<String>> {
    let mut cmd = tokio::process::Command::new("journalctl");
    if !s.system {
        cmd.arg("--user");
    }
    let out = cmd
        .args([
            "-u",
            &s.unit,
            "-n",
            &lines.to_string(),
            "--no-pager",
            "-o",
            "short",
        ])
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("journalctl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .map(|l| super::tasks::clean_line(l.as_bytes()))
        .collect())
}

#[cfg(target_os = "linux")]
pub use imp::*;

#[cfg(target_os = "linux")]
mod imp {
    use super::{ServiceRef, UnitStatus};
    use anyhow::{Result, anyhow, bail};
    use futures::StreamExt;
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};
    use zbus::{Connection, MatchRule, MessageStream, Proxy};

    const DEST: &str = "org.freedesktop.systemd1";
    const PATH: &str = "/org/freedesktop/systemd1";
    const MGR: &str = "org.freedesktop.systemd1.Manager";
    const PROPS: &str = "org.freedesktop.DBus.Properties";

    static USER: tokio::sync::OnceCell<Connection> = tokio::sync::OnceCell::const_new();
    static SYSTEM: tokio::sync::OnceCell<Connection> = tokio::sync::OnceCell::const_new();

    pub async fn conn(system: bool) -> Result<Connection> {
        let cell = if system { &SYSTEM } else { &USER };
        let c = cell
            .get_or_try_init(|| async {
                if system {
                    Connection::system().await
                } else {
                    Connection::session().await
                }
            })
            .await
            .map_err(|e| anyhow!("no {} bus: {e}", if system { "system" } else { "session" }))?;
        Ok(c.clone())
    }

    async fn manager(c: &Connection) -> Result<Proxy<'static>> {
        Ok(Proxy::new(c, DEST, PATH, MGR).await?)
    }

    async fn unit_path(c: &Connection, unit: &str) -> Result<OwnedObjectPath> {
        let m = manager(c).await?;
        Ok(m.call("LoadUnit", &(unit,)).await?)
    }

    pub async fn status(s: &ServiceRef) -> Result<UnitStatus> {
        let c = conn(s.system).await?;
        let path = unit_path(&c, &s.unit).await?;
        let reply = c
            .call_method(
                Some(DEST),
                &path,
                Some(PROPS),
                "GetAll",
                &("org.freedesktop.systemd1.Unit",),
            )
            .await?;
        let props: HashMap<String, OwnedValue> = reply.body().deserialize()?;
        let get = |k: &str| {
            props
                .get(k)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .unwrap_or_default()
        };
        let load = get("LoadState");
        let mut st = UnitStatus {
            unit: s.unit.clone(),
            system: s.system,
            description: get("Description"),
            active: get("ActiveState"),
            sub: get("SubState"),
        };
        if load == "not-found" {
            st.active = "not-found".into();
        }
        Ok(st)
    }

    /// start / stop / restart. System units may ask polkit (interactive).
    pub async fn op(s: &ServiceRef, op: &str) -> Result<()> {
        let method = match op {
            "start" => "StartUnit",
            "stop" => "StopUnit",
            "restart" => "RestartUnit",
            _ => bail!("unknown unit operation `{op}`"),
        };
        let c = conn(s.system).await?;
        let m = manager(&c).await?;
        m.call_with_flags::<_, _, OwnedObjectPath>(
            method,
            zbus::proxy::MethodFlags::AllowInteractiveAuth.into(),
            &(s.unit.as_str(), "replace"),
        )
        .await
        .map_err(|e| match e {
            zbus::Error::MethodError(name, msg, _)
                if name.contains("AccessDenied") || name.contains("InteractiveAuthorization") =>
            {
                anyhow!(
                    "not allowed to {op} {} (polkit): {}",
                    s.unit,
                    msg.unwrap_or_default()
                )
            }
            e => anyhow!("{op} {}: {e}", s.unit),
        })?;
        Ok(())
    }

    type UnitRow = (
        String,
        String,
        String,
        String,
        String,
        String,
        OwnedObjectPath,
        u32,
        String,
        OwnedObjectPath,
    );

    /// Services this bus knows (loaded ones plus installed unit files).
    pub async fn list(system: bool) -> Result<Vec<UnitStatus>> {
        let c = conn(system).await?;
        let m = manager(&c).await?;
        let rows: Vec<UnitRow> = m.call("ListUnits", &()).await?;
        let mut out: Vec<UnitStatus> = rows
            .into_iter()
            .filter(|r| r.0.ends_with(".service"))
            .map(|r| UnitStatus {
                unit: r.0,
                system,
                description: r.1,
                active: r.3,
                sub: r.4,
            })
            .collect();
        let files: Vec<(String, String)> = m.call("ListUnitFiles", &()).await.unwrap_or_default();
        for (path, state) in files {
            let name = path.rsplit('/').next().unwrap_or("").to_string();
            if !name.ends_with(".service")
                || name.ends_with("@.service")
                || state == "masked"
                || state == "static"
            {
                continue;
            }
            if !out.iter().any(|u| u.unit == name) {
                out.push(UnitStatus {
                    unit: name,
                    system,
                    description: String::new(),
                    active: "inactive".into(),
                    sub: "dead".into(),
                });
            }
        }
        out.sort_by(|a, b| a.unit.cmp(&b.unit));
        Ok(out)
    }

    /// A stream that yields whenever one of these units changes.
    pub async fn changes(
        units: &[ServiceRef],
    ) -> Result<futures::stream::SelectAll<MessageStream>> {
        let mut all = futures::stream::SelectAll::new();
        let mut subscribed = [false, false];
        for s in units {
            let c = conn(s.system).await?;
            if !subscribed[s.system as usize] {
                subscribed[s.system as usize] = true;
                // Signals for unit properties are only sent to subscribers.
                let _ = manager(&c).await?.call::<_, _, ()>("Subscribe", &()).await;
            }
            let path = unit_path(&c, &s.unit).await?;
            let rule = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender(DEST)?
                .interface(PROPS)?
                .member("PropertiesChanged")?
                .path(path)?
                .build();
            all.push(MessageStream::for_match_rule(rule, &c, Some(16)).await?);
        }
        Ok(all)
    }

    /// Waits for the next change (forever if there's nothing to watch).
    pub async fn next(s: &mut futures::stream::SelectAll<MessageStream>) {
        if s.is_empty() {
            std::future::pending::<()>().await;
        }
        let _ = s.next().await;
    }
}

#[cfg(not(target_os = "linux"))]
mod imp_stub {
    use super::{ServiceRef, UnitStatus};
    use anyhow::{Result, bail};
    pub async fn status(_s: &ServiceRef) -> Result<UnitStatus> {
        bail!("systemd is Linux only")
    }
    pub async fn op(_s: &ServiceRef, _op: &str) -> Result<()> {
        bail!("systemd is Linux only")
    }
    pub async fn list(_system: bool) -> Result<Vec<UnitStatus>> {
        Ok(vec![])
    }
    pub struct Never;
    pub async fn changes(_u: &[ServiceRef]) -> Result<Never> {
        Ok(Never)
    }
    pub async fn next(_s: &mut Never) {
        std::future::pending::<()>().await
    }
}
#[cfg(not(target_os = "linux"))]
pub use imp_stub::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_round_trip() {
        let s = ServiceRef {
            unit: "syncthing.service".into(),
            system: false,
        };
        assert_eq!(s.source(), "service:user:syncthing.service");
        assert_eq!(ServiceRef::parse(&s.source()), Some(s));
        assert!(
            ServiceRef::parse("service:system:sshd.service")
                .unwrap()
                .system
        );
        assert_eq!(ServiceRef::parse("service:root:x.service"), None);
        assert_eq!(ServiceRef::parse("service:user:$(rm).service"), None);
        assert!(valid_unit("getty@tty1.service"));
        assert!(!valid_unit("-x.service"));
    }

    /// Drives a throwaway user unit (created and removed here; no real
    /// service is touched). Skipped without a user systemd.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn controls_a_dummy_user_unit() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && std::env::var_os("XDG_RUNTIME_DIR").is_none()
        {
            return;
        }
        let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        // Transient-ish: a unit file in the runtime dir (gone on reboot).
        let dir = rt.join("systemd/user");
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let name = format!("mira-test-{}.service", std::process::id());
        let file = dir.join(&name);
        std::fs::write(
            &file,
            "[Unit]\nDescription=Mira test unit\n[Service]\nExecStart=/bin/sleep 300\n",
        )
        .unwrap();
        let reload = || {
            std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status()
        };
        if !reload().is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_file(&file);
            return;
        }
        let s = ServiceRef {
            unit: name.clone(),
            system: false,
        };
        let result = async {
            let mut watch = changes(std::slice::from_ref(&s)).await?;
            assert_eq!(status(&s).await?.active, "inactive");
            op(&s, "start").await?;
            tokio::time::timeout(std::time::Duration::from_secs(5), next(&mut watch)).await?;
            let mut st = status(&s).await?;
            for _ in 0..20 {
                if st.active == "active" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                st = status(&s).await?;
            }
            assert_eq!(st.active, "active");
            assert_eq!(st.description, "Mira test unit");
            assert!(list(false).await?.iter().any(|u| u.unit == name));
            op(&s, "stop").await?;
            anyhow::Ok(())
        }
        .await;
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "stop", &name])
            .status();
        let _ = std::fs::remove_file(&file);
        let _ = reload();
        result.unwrap();
    }
}
