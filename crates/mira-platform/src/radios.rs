//! Wi-Fi and Bluetooth: what's there, on and off, joining a saved network,
//! connecting a paired device.
//!
//! Linux: NetworkManager (`nmcli`) and BlueZ over D-Bus. Windows: the radio
//! switches, the WLAN API, and which paired Bluetooth devices are connected
//! (Windows has no way to connect one from a program). macOS: not yet.
//! New networks are never joined: no password goes through here.

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Network {
    pub name: String,
    /// 0 to 100.
    pub signal: u8,
    pub active: bool,
    /// The system knows its password (or it needs none).
    pub saved: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Wifi {
    pub on: bool,
    /// The PC is on a cable too.
    pub wired: bool,
    /// Strongest first, the one in use before all; each name once.
    pub networks: Vec<Network>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct BtDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Bluetooth {
    pub on: bool,
    /// Paired ones, connected first.
    pub devices: Vec<BtDevice>,
    /// This system lets Mira connect and disconnect them.
    pub can_connect: bool,
}

#[cfg(not(any(target_os = "linux", windows)))]
const NO: &str = "Mira can't do that on this system yet";

/// None: no Wi-Fi here, or nothing Mira can ask about it. `scan`: look for
/// networks again first (a few seconds).
pub async fn wifi(scan: bool) -> Option<Wifi> {
    #[cfg(target_os = "linux")]
    return linux::wifi(scan).await;
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || win::wifi(scan)).await.ok().flatten();
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = scan;
        None
    }
}

pub async fn wifi_power(on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::nmcli(&["radio", "wifi", if on { "on" } else { "off" }]).await.map(|_| ());
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || win::power(win::RadioKind::WiFi, on)).await.map_err(|e| e.to_string())?;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = on;
        Err(NO.into())
    }
}

/// Joins a network the system already knows.
pub async fn wifi_join(name: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::join(name).await;
    #[cfg(windows)]
    {
        let name = name.to_string();
        return tokio::task::spawn_blocking(move || win::join(&name)).await.map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = name;
        Err(NO.into())
    }
}

/// None: no Bluetooth here.
pub async fn bluetooth() -> Option<Bluetooth> {
    #[cfg(target_os = "linux")]
    return linux::bluetooth().await.ok().flatten();
    #[cfg(windows)]
    return tokio::task::spawn_blocking(win::bluetooth).await.ok().flatten();
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

pub async fn bluetooth_power(on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::bt_power(on).await;
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || win::power(win::RadioKind::Bluetooth, on)).await.map_err(|e| e.to_string())?;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = on;
        Err(NO.into())
    }
}

pub async fn bluetooth_connect(id: &str, on: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return linux::bt_connect(id, on).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (id, on);
        Err("This system doesn't let Mira connect Bluetooth devices".into())
    }
}

/// One row per name: the strongest, and whether any of them is in use.
#[cfg_attr(not(any(target_os = "linux", windows, test)), allow(dead_code))]
fn tidy(list: Vec<Network>) -> Vec<Network> {
    let mut out: Vec<Network> = Vec::new();
    for n in list.into_iter().filter(|n| !n.name.is_empty()) {
        match out.iter_mut().find(|o| o.name == n.name) {
            Some(o) => {
                o.signal = o.signal.max(n.signal);
                o.active |= n.active;
                o.saved |= n.saved;
            }
            None => out.push(n),
        }
    }
    out.sort_by(|a, b| (b.active, b.saved, b.signal).cmp(&(a.active, a.saved, a.signal)).then_with(|| a.name.cmp(&b.name)));
    out
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::collections::HashMap;
    use std::process::Stdio;
    use std::time::Duration;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    pub async fn nmcli(args: &[&str]) -> Result<String, String> {
        let run = tokio::process::Command::new("nmcli").args(args).env("LC_ALL", "C").stdin(Stdio::null()).kill_on_drop(true).output();
        let out = tokio::time::timeout(Duration::from_secs(40), run).await.map_err(|_| "NetworkManager didn't answer")?.map_err(|_| "NetworkManager isn't installed")?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let e = String::from_utf8_lossy(&out.stderr);
        Err(e.lines().next().unwrap_or("NetworkManager refused").trim_start_matches("Error: ").to_string())
    }

    /// One `-t` line: fields split at `:`, with `\:` and `\\` inside them.
    pub fn fields(line: &str) -> Vec<String> {
        let mut out = vec![String::new()];
        let mut it = line.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => out.last_mut().unwrap().extend(it.next()),
                ':' => out.push(String::new()),
                c => out.last_mut().unwrap().push(c),
            }
        }
        out
    }

    /// (network name, connection id) of every saved Wi-Fi connection.
    async fn saved() -> Vec<(String, String)> {
        let Ok(list) = nmcli(&["-t", "-f", "UUID,TYPE", "connection", "show"]).await else { return Vec::new() };
        let ids: Vec<String> = list.lines().map(fields).filter(|f| f.get(1).is_some_and(|t| t.contains("wireless"))).map(|f| f[0].clone()).collect();
        if ids.is_empty() {
            return Vec::new();
        }
        let mut args = vec!["-t", "-f", "connection.uuid,802-11-wireless.ssid", "connection", "show"];
        args.extend(ids.iter().map(String::as_str));
        let out = nmcli(&args).await.unwrap_or_default();
        let (mut v, mut id) = (Vec::new(), String::new());
        for l in out.lines() {
            // "name:value", the value as it is (nothing escaped).
            match l.split_once(':') {
                Some(("connection.uuid", u)) => id = u.to_string(),
                Some(("802-11-wireless.ssid", s)) if !id.is_empty() => v.push((s.to_string(), std::mem::take(&mut id))),
                _ => {}
            }
        }
        v
    }

    pub async fn wifi(scan: bool) -> Option<Wifi> {
        let devs = nmcli(&["-t", "-f", "TYPE,STATE", "device"]).await.ok()?;
        let devs: Vec<Vec<String>> = devs.lines().map(fields).collect();
        devs.iter().find(|d| d[0] == "wifi")?;
        let wired = devs.iter().any(|d| d[0] == "ethernet" && d.get(1).is_some_and(|s| s == "connected"));
        let on = nmcli(&["-t", "-f", "WIFI", "general"]).await.ok()?.trim() == "enabled";
        if !on {
            return Some(Wifi { on, wired, networks: Vec::new() });
        }
        let known = saved().await;
        let list = nmcli(&["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", if scan { "yes" } else { "no" }]).await.unwrap_or_default();
        let networks = list
            .lines()
            .map(fields)
            .filter(|f| f.len() == 4)
            .map(|f| Network { active: f[0] == "*", signal: f[2].parse().unwrap_or(0), saved: known.iter().any(|(n, _)| *n == f[1]), name: f[1].clone() })
            .collect();
        Some(Wifi { on, wired, networks: tidy(networks) })
    }

    pub async fn join(name: &str) -> Result<(), String> {
        let id = saved().await.into_iter().find(|(n, _)| n == name).map(|(_, id)| id).ok_or("This PC doesn't know that network's password")?;
        nmcli(&["connection", "up", "uuid", &id]).await.map(|_| ())
    }

    const BLUEZ: &str = "org.bluez";
    type Props = HashMap<String, OwnedValue>;
    type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

    async fn objects() -> zbus::Result<(zbus::Connection, Objects)> {
        let c = zbus::Connection::system().await?;
        // Never starts BlueZ by asking.
        let there: bool = c.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &(BLUEZ,)).await?.body().deserialize()?;
        if !there {
            return Ok((c, Objects::new()));
        }
        let m = c.call_method(Some(BLUEZ), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &()).await?;
        let o = m.body().deserialize()?;
        Ok((c, o))
    }

    fn yes(p: &Props, k: &str) -> bool {
        p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
    }
    fn text(p: &Props, k: &str) -> String {
        p.get(k).and_then(|v| <&str>::try_from(v).ok()).unwrap_or_default().to_string()
    }

    pub fn from_objects(o: &Objects) -> Option<Bluetooth> {
        let mut adapters = o.values().filter_map(|i| i.get("org.bluez.Adapter1")).peekable();
        adapters.peek()?;
        let on = adapters.any(|a| yes(a, "Powered"));
        let mut devices: Vec<BtDevice> = o
            .values()
            .filter_map(|i| Some((i.get("org.bluez.Device1")?, i.get("org.bluez.Battery1"))))
            .filter(|(d, _)| yes(d, "Paired"))
            .map(|(d, b)| BtDevice {
                id: text(d, "Address"),
                name: text(d, "Alias"),
                connected: yes(d, "Connected"),
                battery: b.and_then(|b| b.get("Percentage")).and_then(|v| u8::try_from(v).ok()),
            })
            .collect();
        devices.sort_by(|a, b| b.connected.cmp(&a.connected).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.id.cmp(&b.id)));
        devices.dedup_by(|a, b| a.id == b.id);
        Some(Bluetooth { on, devices, can_connect: true })
    }

    pub async fn bluetooth() -> zbus::Result<Option<Bluetooth>> {
        Ok(from_objects(&objects().await?.1))
    }

    /// What BlueZ says, in words.
    fn said(e: zbus::Error) -> String {
        match &e {
            zbus::Error::MethodError(_, Some(m), _) if m.contains("page-timeout") || m.contains("Host is down") => "It didn't answer. Is it on and near the PC?".into(),
            zbus::Error::MethodError(_, Some(m), _) => m.clone(),
            _ => e.to_string(),
        }
    }

    pub async fn bt_power(on: bool) -> Result<(), String> {
        let (c, o) = objects().await.map_err(said)?;
        let paths: Vec<_> = o.iter().filter(|(_, i)| i.contains_key("org.bluez.Adapter1")).map(|(p, _)| p.clone()).collect();
        if paths.is_empty() {
            return Err("No Bluetooth on this PC".into());
        }
        for p in paths {
            c.call_method(Some(BLUEZ), &p, Some("org.freedesktop.DBus.Properties"), "Set", &("org.bluez.Adapter1", "Powered", zbus::zvariant::Value::from(on))).await.map_err(said)?;
        }
        Ok(())
    }

    pub async fn bt_connect(id: &str, on: bool) -> Result<(), String> {
        let (c, o) = objects().await.map_err(said)?;
        let path = o
            .iter()
            .find(|(_, i)| i.get("org.bluez.Device1").is_some_and(|d| yes(d, "Paired") && text(d, "Address") == id))
            .map(|(p, _)| p.clone())
            .ok_or("That device isn't paired any more")?;
        let call = c.call_method(Some(BLUEZ), &path, Some("org.bluez.Device1"), if on { "Connect" } else { "Disconnect" }, &());
        tokio::time::timeout(Duration::from_secs(30), call).await.map_err(|_| "It didn't answer. Is it on and near the PC?")?.map_err(said)?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use zbus::zvariant::Value;

        #[test]
        fn nmcli_lines() {
            assert_eq!(fields(r"*:Cafe\: up\\down:72:WPA2"), ["*", r"Cafe: up\down", "72", "WPA2"]);
            assert_eq!(fields(" ::0:"), [" ", "", "0", ""]);
        }

        #[test]
        fn bluez_objects() {
            let v = |v: Value<'static>| OwnedValue::try_from(v).unwrap();
            let dev = |addr: &'static str, name: &'static str, paired: bool, on: bool| {
                HashMap::from([("org.bluez.Device1".to_string(), Props::from([("Address".into(), v(addr.into())), ("Alias".into(), v(name.into())), ("Paired".into(), v(paired.into())), ("Connected".into(), v(on.into()))]))])
            };
            let path = |p: &str| OwnedObjectPath::try_from(p).unwrap();
            assert_eq!(from_objects(&Objects::new()), None);
            let mut buds = dev("B", "Buds", true, true);
            buds.insert("org.bluez.Battery1".into(), Props::from([("Percentage".into(), v(80u8.into()))]));
            let o = Objects::from([
                (path("/a"), HashMap::from([("org.bluez.Adapter1".to_string(), Props::from([("Powered".into(), v(true.into()))]))])),
                (path("/a/1"), dev("A", "Amp", true, false)),
                (path("/a/2"), buds),
                (path("/a/3"), dev("C", "A stranger's phone", false, false)),
            ]);
            let b = from_objects(&o).unwrap();
            assert!(b.on);
            assert_eq!(b.devices.iter().map(|d| (d.name.as_str(), d.connected, d.battery)).collect::<Vec<_>>(), [("Buds", true, Some(80)), ("Amp", false, None)]);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    pub use windows::Devices::Radios::RadioKind;
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};
    use windows::Win32::Devices::Bluetooth::{BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::NetworkManagement::WiFi::*;
    use windows::core::{GUID, HSTRING, PCWSTR};

    fn radio(kind: RadioKind) -> windows::core::Result<Option<Radio>> {
        for r in Radio::GetRadiosAsync()?.join()? {
            if r.Kind()? == kind {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    pub fn power(kind: RadioKind, on: bool) -> Result<(), String> {
        let go = || -> windows::core::Result<Option<RadioAccessStatus>> {
            Radio::RequestAccessAsync()?.join()?;
            let Some(r) = radio(kind)? else { return Ok(None) };
            Ok(Some(r.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()?))
        };
        match go() {
            Ok(Some(RadioAccessStatus::Allowed)) => Ok(()),
            Ok(None) => Err("This PC doesn't have that".into()),
            Ok(_) => Err("Windows doesn't let Mira switch it (Settings, Privacy, Radios)".into()),
            Err(e) => Err(e.message()),
        }
    }

    struct Wlan(HANDLE);
    impl Drop for Wlan {
        fn drop(&mut self) {
            // SAFETY: opened by `open`, closed once.
            unsafe { WlanCloseHandle(self.0, None) };
        }
    }

    fn open() -> Option<(Wlan, GUID)> {
        let (mut v, mut h) = (0, HANDLE::default());
        // SAFETY: out-pointers to locals; the list is freed after copying.
        unsafe {
            if WlanOpenHandle(2, None, &mut v, &mut h) != 0 {
                return None;
            }
            let w = Wlan(h);
            let mut list = std::ptr::null_mut();
            if WlanEnumInterfaces(w.0, None, &mut list) != 0 || list.is_null() {
                return None;
            }
            let id = ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0].InterfaceGuid);
            WlanFreeMemory(list as _);
            Some((w, id?))
        }
    }

    fn wide(s: &[u16]) -> String {
        String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
    }

    /// Every network in range, with the profile it's saved under.
    fn list(w: &Wlan, id: &GUID) -> Vec<(Network, String)> {
        let mut p = std::ptr::null_mut();
        let mut out = Vec::new();
        // SAFETY: the list says how many entries follow; copied, then freed.
        unsafe {
            if WlanGetAvailableNetworkList(w.0, id, 0, None, &mut p) != 0 || p.is_null() {
                return out;
            }
            let all = std::slice::from_raw_parts((&raw const (*p).Network).cast::<WLAN_AVAILABLE_NETWORK>(), (*p).dwNumberOfItems as usize);
            for n in all {
                let ssid = &n.dot11Ssid.ucSSID[..(n.dot11Ssid.uSSIDLength as usize).min(32)];
                out.push((
                    Network {
                        name: String::from_utf8_lossy(ssid).into_owned(),
                        signal: n.wlanSignalQuality.min(100) as u8,
                        active: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                        saved: n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0,
                    },
                    wide(&n.strProfileName),
                ));
            }
            WlanFreeMemory(p as _);
        }
        out
    }

    pub fn wifi(scan: bool) -> Option<Wifi> {
        let (w, id) = open()?;
        let on = !matches!(radio(RadioKind::WiFi), Ok(Some(r)) if r.State().is_ok_and(|s| s != RadioState::On));
        if scan && on {
            // SAFETY: valid handle and interface; it answers at once and scans on.
            unsafe { WlanScan(w.0, &id, None, None, None) };
            std::thread::sleep(std::time::Duration::from_secs(4));
        }
        let networks = if on { tidy(list(&w, &id).into_iter().map(|(n, _)| n).collect()) } else { Vec::new() };
        Some(Wifi { on, wired: wired(), networks })
    }

    /// An internet connection that isn't Wi-Fi.
    fn wired() -> bool {
        use windows::Networking::Connectivity::NetworkInformation;
        // 6: Ethernet.
        NetworkInformation::GetConnectionProfiles().is_ok_and(|l| l.into_iter().any(|p| p.NetworkAdapter().and_then(|a| a.IanaInterfaceType()).is_ok_and(|t| t == 6)))
    }

    pub fn join(name: &str) -> Result<(), String> {
        let (w, id) = open().ok_or("No Wi-Fi on this PC")?;
        let profile = list(&w, &id).into_iter().find(|(n, p)| n.name == name && n.saved && !p.is_empty()).map(|(_, p)| p).ok_or("This PC doesn't know that network's password")?;
        let profile = HSTRING::from(profile);
        let p = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_any,
            ..Default::default()
        };
        // SAFETY: `p` and `profile` live through the call.
        match unsafe { WlanConnect(w.0, &id, &p, None) } {
            0 => Ok(()),
            e => Err(format!("Windows refused (error {e})")),
        }
    }

    pub fn bluetooth() -> Option<Bluetooth> {
        let on = radio(RadioKind::Bluetooth).ok()??.State().is_ok_and(|s| s == RadioState::On);
        let ask = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: true.into(),
            fReturnConnected: true.into(),
            ..Default::default()
        };
        let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
        let mut devices = Vec::new();
        // SAFETY: sizes are set; the search is closed when it ends.
        unsafe {
            if let Ok(f) = BluetoothFindFirstDevice(&ask, &mut info) {
                loop {
                    if info.fAuthenticated.as_bool() {
                        devices.push(BtDevice { id: format!("{:012X}", info.Address.Anonymous.ullLong), name: wide(&info.szName), connected: info.fConnected.as_bool(), battery: None });
                    }
                    if BluetoothFindNextDevice(f, &mut info).is_err() {
                        break;
                    }
                }
                let _ = BluetoothFindDeviceClose(f);
            }
        }
        devices.sort_by(|a, b| b.connected.cmp(&a.connected).then_with(|| a.name.cmp(&b.name)));
        Some(Bluetooth { on, devices, can_connect: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_per_network() {
        let n = |name: &str, signal, active, saved| Network { name: name.into(), signal, active, saved };
        let t = tidy(vec![n("Cafe", 90, false, false), n("Home", 40, true, true), n("", 99, false, false), n("Home", 70, false, true), n("Office", 20, false, true)]);
        assert_eq!(t, [n("Home", 70, true, true), n("Office", 20, false, true), n("Cafe", 90, false, false)]);
    }
}
