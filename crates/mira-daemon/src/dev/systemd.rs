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
        // Windows service names ("Spooler") have no unit suffix.
        && (cfg!(windows) || u.contains('.'))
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

/// Windows: the Service Control Manager's events about the service from
/// the System event log (start/stop/crash), newest last. Services' own
/// logs live wherever each one writes them.
#[cfg(windows)]
pub async fn logs(s: &ServiceRef, lines: usize) -> Result<Vec<String>> {
    let st = status(s).await?;
    let name = if st.description.is_empty() { s.unit.clone() } else { st.description };
    if name.contains(['\'', '"', '<', '>', '&']) {
        return Ok(vec![format!("(no log query for a name like {name})")]);
    }
    let q = format!("*[System[Provider[@Name='Service Control Manager']] and EventData[Data[@Name='param1']='{name}']]");
    let out = tokio::process::Command::new("wevtutil")
        .args(["qe", "System", &format!("/q:{q}"), &format!("/c:{lines}"), "/rd:true", "/f:text"])
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("wevtutil: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Text events are blocks of "Key: value" lines; keep date + description.
    let mut v: Vec<String> = Vec::new();
    let mut date = String::new();
    for l in text.lines().map(str::trim) {
        if let Some(d) = l.strip_prefix("Date:") {
            date = d.trim().to_string();
        } else if let Some(d) = l.strip_prefix("Description:") {
            v.push(format!("{date} {}", d.trim()));
        } else if !l.is_empty()
            && !l.contains(':')
            && !l.starts_with("Event[")
            && let Some(last) = v.last_mut()
        {
            last.push(' ');
            last.push_str(l);
        }
    }
    v.reverse();
    if v.is_empty() {
        v.push("No Service Control Manager events for this service.".into());
    }
    Ok(v)
}

/// Last lines of a unit's journal.
#[cfg(not(windows))]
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

/// Windows services through the Service Control Manager. Every service is
/// a system one (the `system` flag is ignored). Reading status needs no
/// rights; start/stop mostly need an elevated Mira or rights granted on
/// the service (`sc sdset`). No change events: the status is re-read
/// every 5 s while services are on the phone.
#[cfg(windows)]
mod imp_win {
    use super::{ServiceRef, UnitStatus};
    use anyhow::{Result, anyhow, bail};
    use std::time::Duration;
    use windows::Win32::System::Services::*;
    use windows::core::{HSTRING, PCWSTR};

    struct H(SC_HANDLE);
    impl Drop for H {
        fn drop(&mut self) {
            // SAFETY: a handle we opened.
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }

    fn manager(access: u32) -> Result<H> {
        // SAFETY: plain call; closed by H.
        Ok(H(unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }?))
    }

    fn open(m: &H, name: &str, access: u32) -> Result<H> {
        // SAFETY: the name lives through the call; closed by H.
        unsafe { OpenServiceW(m.0, &HSTRING::from(name), access) }
            .map(H)
            .map_err(|e| anyhow!("service {name}: {}", e.message()))
    }

    fn states(s: SERVICE_STATUS_CURRENT_STATE) -> (&'static str, &'static str) {
        match s {
            SERVICE_RUNNING => ("active", "running"),
            SERVICE_START_PENDING | SERVICE_CONTINUE_PENDING => ("activating", "start-pending"),
            SERVICE_STOP_PENDING | SERVICE_PAUSE_PENDING => ("deactivating", "stop-pending"),
            SERVICE_PAUSED => ("inactive", "paused"),
            _ => ("inactive", "dead"),
        }
    }

    fn query(svc: &H) -> Result<SERVICE_STATUS_PROCESS> {
        let mut buf = [0u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
        let mut need = 0u32;
        // SAFETY: the buffer is exactly one SERVICE_STATUS_PROCESS.
        unsafe {
            QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, Some(&mut buf), &mut need)?;
            Ok(std::ptr::read_unaligned(buf.as_ptr() as *const SERVICE_STATUS_PROCESS))
        }
    }

    fn display_name(m: &H, name: &str) -> String {
        let mut buf = [0u16; 256];
        let mut n = buf.len() as u32;
        // SAFETY: buffer and its length on the stack.
        match unsafe { GetServiceDisplayNameW(m.0, &HSTRING::from(name), Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut n) } {
            Ok(()) => String::from_utf16_lossy(&buf[..n as usize]),
            Err(_) => String::new(),
        }
    }

    fn status_now(s: &ServiceRef) -> Result<UnitStatus> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let svc = open(&m, &s.unit, SERVICE_QUERY_STATUS)?;
        let st = query(&svc)?;
        let (active, sub) = states(st.dwCurrentState);
        Ok(UnitStatus { unit: s.unit.clone(), system: true, description: display_name(&m, &s.unit), active: active.into(), sub: sub.into() })
    }

    pub async fn status(s: &ServiceRef) -> Result<UnitStatus> {
        let s = s.clone();
        tokio::task::spawn_blocking(move || status_now(&s)).await?
    }

    fn wait_for(svc: &H, want: SERVICE_STATUS_CURRENT_STATE, secs: u64) -> Result<()> {
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < end {
            if query(svc)?.dwCurrentState == want {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        bail!("the service didn't get there in {secs} s")
    }

    fn op_now(s: &ServiceRef, op: &str) -> Result<()> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let svc = open(&m, &s.unit, SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP)
            .map_err(|e| anyhow!("{e} (starting and stopping services needs Mira to run as administrator)"))?;
        let stop = || -> Result<()> {
            if query(&svc)?.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            let mut st = SERVICE_STATUS::default();
            // SAFETY: our handle; status out-param on the stack.
            unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) }?;
            wait_for(&svc, SERVICE_STOPPED, 30)
        };
        let start = || -> Result<()> {
            if query(&svc)?.dwCurrentState == SERVICE_RUNNING {
                return Ok(());
            }
            // SAFETY: our handle, no arguments.
            unsafe { StartServiceW(svc.0, None) }?;
            Ok(())
        };
        match op {
            "start" => start(),
            "stop" => stop(),
            "restart" => {
                stop()?;
                start()
            }
            _ => bail!("unknown service operation `{op}`"),
        }
    }

    pub async fn op(s: &ServiceRef, op: &str) -> Result<()> {
        let (s, op) = (s.clone(), op.to_string());
        tokio::task::spawn_blocking(move || op_now(&s, &op)).await?
    }

    fn list_now() -> Result<Vec<UnitStatus>> {
        let m = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
        let (mut need, mut count, mut resume) = (0u32, 0u32, 0u32);
        // SAFETY: first call sizes the buffer; the second fills it. The
        // entries' strings point into `buf`, read before it's dropped.
        unsafe {
            let _ = EnumServicesStatusExW(m.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, None, &mut need, &mut count, Some(&mut resume), PCWSTR::null());
            let mut buf = vec![0u8; need as usize + 4096];
            resume = 0;
            EnumServicesStatusExW(m.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, Some(&mut buf), &mut need, &mut count, Some(&mut resume), PCWSTR::null())?;
            let items = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize);
            let mut out: Vec<UnitStatus> = items
                .iter()
                .map(|e| {
                    let (active, sub) = states(e.ServiceStatusProcess.dwCurrentState);
                    UnitStatus {
                        unit: e.lpServiceName.to_string().unwrap_or_default(),
                        system: true,
                        description: e.lpDisplayName.to_string().unwrap_or_default(),
                        active: active.into(),
                        sub: sub.into(),
                    }
                })
                .collect();
            out.sort_by_key(|a| a.unit.to_lowercase());
            Ok(out)
        }
    }

    /// Every service (the `system` flag doesn't apply here).
    pub async fn list(_system: bool) -> Result<Vec<UnitStatus>> {
        tokio::task::spawn_blocking(list_now).await?
    }

    pub struct Poll;
    pub async fn changes(_u: &[ServiceRef]) -> Result<Poll> {
        Ok(Poll)
    }
    pub async fn next(_s: &mut Poll) {
        tokio::time::sleep(Duration::from_secs(5)).await
    }
}
#[cfg(windows)]
pub use imp_win::*;

#[cfg(not(any(target_os = "linux", windows)))]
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
#[cfg(not(any(target_os = "linux", windows)))]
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
