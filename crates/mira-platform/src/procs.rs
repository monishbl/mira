//! What runs on this PC: the busiest apps, and which program listens on
//! which port.

use std::collections::HashMap;
use std::path::PathBuf;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};

/// A program and all its processes together.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct App {
    pub name: String,
    pub count: usize,
    /// Percent of the whole PC.
    pub cpu: f32,
    pub memory: u64,
}

/// Follows the processes: each [`Apps::sample`] measures since the last.
pub struct Apps {
    sys: Option<System>,
    cpus: f32,
}

impl Default for Apps {
    fn default() -> Self {
        Self { sys: System::new().ok(), cpus: std::thread::available_parallelism().map_or(1, |n| n.get()) as f32 }
    }
}

/// "firefox" from "/usr/lib/firefox/firefox", "Code" from "Code.exe".
fn short(name: &str, exe: Option<&std::path::Path>) -> String {
    // (an updated program's file reads "… (deleted)" until it's started again)
    let n = exe.and_then(|e| e.file_name()).map(|n| n.to_string_lossy().trim_end_matches(" (deleted)").to_string())
        // (some programs' files are named by version: "2.1.357")
        .filter(|n| !n.is_empty() && !n.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .unwrap_or_else(|| name.to_string());
    n.strip_suffix(".exe").or_else(|| n.strip_suffix(".EXE")).unwrap_or(&n).trim_start_matches('.').trim_end_matches("-wrapped").to_string()
}

fn group(list: impl Iterator<Item = (String, f32, u64)>, cpus: f32) -> Vec<App> {
    let mut by: HashMap<String, App> = HashMap::new();
    for (name, cpu, memory) in list {
        let a = by.entry(name.clone()).or_insert_with(|| App { name, ..Default::default() });
        a.count += 1;
        a.cpu += cpu / cpus;
        a.memory += memory;
    }
    let mut v: Vec<App> = by.into_values().collect();
    v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory)).then_with(|| a.name.cmp(&b.name)));
    v
}

impl Apps {
    /// Busiest first. The first call only starts measuring (all at 0 %).
    pub fn sample(&mut self) -> Vec<App> {
        let what = ProcessRefreshKind::nothing().with_cpu().with_memory().with_exe(UpdateKind::OnlyIfNotSet).without_tasks();
        let Some(sys) = &mut self.sys else { return Vec::new() };
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
        let mine = sys.processes().values().map(|p| (short(&p.name().to_string_lossy(), p.exe()), p.cpu_usage(), p.memory()));
        // (Windows counts what's left as a process)
        group(mine.filter(|(n, ..)| n != "System Idle Process" && !n.is_empty()), self.cpus)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    /// Seconds since 1970: with the pid, this process and no other.
    pub started: u64,
    /// The program's file name.
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmd: Vec<String>,
    /// None: another user's.
    pub cwd: Option<PathBuf>,
    pub memory: u64,
}

/// Every process now.
pub fn all() -> HashMap<u32, Proc> {
    let Ok(mut sys) = System::new() else { return HashMap::new() };
    let what = ProcessRefreshKind::nothing().with_memory().with_exe(UpdateKind::Always).with_cmd(UpdateKind::Always).with_cwd(UpdateKind::Always).without_tasks();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    sys.processes()
        .values()
        .map(|p| {
            let q = Proc {
                pid: p.pid().as_u32(),
                parent: p.parent().map(Pid::as_u32),
                started: p.start_time(),
                name: short(&p.name().to_string_lossy(), p.exe()),
                exe: p.exe().map(Into::into),
                cmd: p.cmd().iter().map(|s| s.to_string_lossy().into_owned()).collect(),
                cwd: p.cwd().filter(|c| !c.as_os_str().is_empty()).map(Into::into),
                memory: p.memory(),
            };
            (q.pid, q)
        })
        .collect()
}

/// Asks (or with `force`, makes) these processes to end, each only if it
/// is still the one that started then. How many were there.
pub fn end(list: &[(u32, u64)], force: bool) -> usize {
    let Ok(mut sys) = System::new() else { return 0 };
    let ids: Vec<Pid> = list.iter().map(|(p, _)| Pid::from_u32(*p)).collect();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&ids), true, ProcessRefreshKind::nothing().without_tasks());
    list.iter()
        .filter(|(pid, started)| {
            let Some(p) = sys.process(Pid::from_u32(*pid)).filter(|p| p.start_time() == *started) else { return false };
            // Windows has no asking: it ends at once.
            if force || p.kill_with(Signal::Term).is_none() {
                p.kill();
            }
            true
        })
        .count()
}

/// (process, port) of every TCP port a program of this user listens on.
pub fn listening() -> Vec<(u32, u16)> {
    let mut v = sockets();
    v.sort_unstable();
    v.dedup();
    v
}

/// Ports and socket numbers of the listening lines of `/proc/net/tcp`.
#[cfg(any(target_os = "linux", test))]
fn proc_net(text: &str) -> Vec<(u64, u16)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // 0A: listening.
            (f.get(3) == Some(&"0A")).then_some(())?;
            let port = u16::from_str_radix(f.get(1)?.rsplit(':').next()?, 16).ok()?;
            Some((f.get(9)?.parse().ok()?, port))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn sockets() -> Vec<(u32, u16)> {
    let ports: HashMap<u64, u16> = ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|p| std::fs::read_to_string(p).ok()).flat_map(|t| proc_net(&t)).collect();
    let mut out = Vec::new();
    if ports.is_empty() {
        return out;
    }
    for d in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = d.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        // Other users' aren't readable: skipped.
        for f in std::fs::read_dir(d.path().join("fd")).into_iter().flatten().flatten() {
            let Ok(to) = std::fs::read_link(f.path()) else { continue };
            let id = to.to_str().and_then(|t| t.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok());
            if let Some(port) = id.and_then(|i| ports.get(&i)) {
                out.push((pid, *port));
            }
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn sockets() -> Vec<(u32, u16)> {
    let out = std::process::Command::new("/usr/sbin/lsof").args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]).stdin(std::process::Stdio::null()).output();
    out.map(|o| lsof(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

/// `p<pid>` lines, each followed by its `n<address>:<port>` lines.
#[cfg(any(target_os = "macos", test))]
fn lsof(text: &str) -> Vec<(u32, u16)> {
    let mut pid = None;
    text.lines()
        .filter_map(|l| {
            if let Some(p) = l.strip_prefix('p') {
                pid = p.parse().ok();
                return None;
            }
            Some((pid?, l.strip_prefix('n')?.rsplit(':').next()?.parse().ok()?))
        })
        .collect()
}

#[cfg(windows)]
fn sockets() -> Vec<(u32, u16)> {
    use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER};
    // The table is a count, then that many rows of `T`.
    fn table<T: Copy>(family: u32) -> Vec<T> {
        let mut size = 0u32;
        // SAFETY: the first call only asks for the size; the second writes
        // at most `size` bytes into a buffer that long. Rows are read
        // unaligned and only as many as fit.
        unsafe {
            GetExtendedTcpTable(None, &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0);
            size += 4096;
            let mut buf = vec![0u8; size as usize];
            if GetExtendedTcpTable(Some(buf.as_mut_ptr() as _), &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
                return Vec::new();
            }
            let n = buf.as_ptr().cast::<u32>().read_unaligned() as usize;
            let fit = (buf.len() - 4) / size_of::<T>();
            (0..n.min(fit)).map(|i| buf.as_ptr().add(4 + i * size_of::<T>()).cast::<T>().read_unaligned()).collect()
        }
    }
    let port = |p: u32| u16::from_be(p as u16);
    // AF_INET, AF_INET6
    let mut v: Vec<(u32, u16)> = table::<MIB_TCPROW_OWNER_PID>(2).iter().map(|r| (r.dwOwningPid, port(r.dwLocalPort))).collect();
    v.extend(table::<MIB_TCP6ROW_OWNER_PID>(23).iter().map(|r| (r.dwOwningPid, port(r.dwLocalPort))));
    v
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn sockets() -> Vec<(u32, u16)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_by_name() {
        let l = [("code", 80.0, 5), ("mpv", 40.0, 9), ("code", 40.0, 5)].map(|(n, c, m)| (n.to_string(), c, m));
        let a = group(l.into_iter(), 4.0);
        assert_eq!(a[0], App { name: "code".into(), count: 2, cpu: 30.0, memory: 10 });
        assert_eq!(a[1].name, "mpv");
        let p = |s: &str| short("x", Some(std::path::Path::new(s)));
        assert_eq!([p("/usr/lib/firefox/firefox"), p("/opt/a/Code.exe"), p("/usr/bin/mpv (deleted)")], ["firefox", "Code", "mpv"]);
        assert_eq!(short("kworker/0:1", None), "kworker/0:1");
        assert_eq!(short("claude", Some(std::path::Path::new("/opt/claude/versions/2.1.357"))), "claude");
    }

    #[test]
    fn listening_lines() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1\n   1: 0100007F:1436 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 556 1\n";
        assert_eq!(proc_net(t), [(555, 5173)]);
        assert_eq!(lsof("p12\nf3\nn127.0.0.1:5173\nn[::1]:5173\np13\nn*:80\n"), [(12, 5173), (12, 5173), (13, 80)]);
    }

    #[test]
    fn this_process_and_its_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let me = std::process::id();
        assert!(listening().contains(&(me, l.local_addr().unwrap().port())));
        let p = &all()[&me];
        assert_eq!(p.cwd.as_deref(), Some(std::env::current_dir().unwrap().as_path()));
        assert!(!p.cmd.is_empty() && p.memory > 0 && p.started > 0);
        assert_eq!(end(&[(me, p.started + 7)], true), 0, "another process with that number");
    }

    #[test]
    fn ends_a_process() {
        let (prog, args): (&str, &[&str]) = if cfg!(windows) { ("ping", &["-n", "60", "127.0.0.1"]) } else { ("sleep", &["60"]) };
        let mut c = std::process::Command::new(prog).args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
        let p = all()[&c.id()].clone();
        assert_eq!(end(&[(p.pid, p.started)], false), 1);
        assert!(!c.wait().unwrap().success());
    }
}
