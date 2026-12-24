//! The PC's side of file sharing: the admin endpoints (behind the same
//! guard as the rest), staging, and a phone (a `mira_xfer` engine on a real
//! link session) sending files and texts in. Temp folders and ports only;
//! no notifications or clipboard (see `DESKTOP`).

use super::*;
use mira_link::{Event, LinkConfig, PathKind, Server, connect, memory_pair};
use mira_proto::{ClientMsg, decode};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

struct Rig {
    files: Arc<Files>,
    cfg: watch::Sender<Arc<Config>>,
    root: PathBuf,
    key: Key,
    addr: SocketAddr,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn rig() -> Rig {
    let root = std::env::temp_dir().join(format!("mira-files-test-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&root).unwrap();
    let security = Arc::new(Security::load(&root.join("cfg")).unwrap());
    let key: Key = [7u8; 32];
    security.trust(&key, "Test Phone");
    let mut c = Config::starter();
    c.files.folder = Some(root.join("Downloads").display().to_string());
    c.files.clipboard = false;
    let cfg = watch::Sender::new(Arc::new(c));
    let files = Files::new(cfg.subscribe(), security, root.join("cfg/outbox"));
    let tx = cfg.clone();
    files.set_saver(move |c| {
        tx.send_modify(|cfg| Arc::make_mut(cfg).files = c);
        Ok(())
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = crate::admin::protect(routes(files.clone()), addr, Arc::new(TOKEN.into())).with_state(());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Rig { files, cfg, root, key, addr }
}

const TOKEN: &str = "test-token";

/// A raw HTTP request (blocking, on its own thread): (status, JSON body).
/// Signed in (the admin token) unless `headers` set Authorization or Cookie.
async fn req(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, serde_json::Value) {
    let (method, path, body) = (method.to_string(), path.to_string(), body.to_vec());
    let mut extra = String::new();
    let mut host = addr.to_string();
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization") || k.eq_ignore_ascii_case("cookie")) {
        extra.push_str(&format!("Authorization: Bearer {TOKEN}\r\n"));
    }
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("host") {
            host = v.to_string();
        } else {
            extra.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        s.write_all(&body).unwrap();
        let mut reply = Vec::new();
        let _ = s.read_to_end(&mut reply);
        let reply = String::from_utf8_lossy(&reply).into_owned();
        let status = reply.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let text = reply.split("\r\n\r\n").nth(1).unwrap_or_default();
        let json = text.find(['{', '[']).map(|i| &text[i..]).unwrap_or("");
        let json = json.rfind(['}', ']']).map(|j| &json[..=j]).unwrap_or("");
        (status, serde_json::from_str(json).unwrap_or(serde_json::Value::Null))
    })
    .await
    .unwrap()
}

fn json_body(v: serde_json::Value) -> Vec<u8> {
    v.to_string().into_bytes()
}

const JSON: (&str, &str) = ("content-type", "application/json");

#[tokio::test]
async fn lists_paired_devices_and_settings() {
    let r = rig().await;
    let (st, v) = req(r.addr, "GET", "/api/files", &[], b"").await;
    assert_eq!(st, 200);
    assert_eq!(v["devices"][0]["name"], "Test Phone");
    assert_eq!(v["devices"][0]["connected"], false);
    assert_eq!(v["settings"]["ask"], false);
    assert_eq!(v["settings"]["max_mb"], 4096);
    assert!(v["folder"].as_str().unwrap().ends_with("Downloads"));
    assert!(v["default_folder"].as_str().unwrap().ends_with("Mira"));
}

#[tokio::test]
async fn the_admin_guard_covers_files() {
    let r = rig().await;
    let body = json_body(json!({ "text": "hi", "device": "Test Phone" }));
    // A website: refused, whatever it posts.
    let (st, _) = req(r.addr, "POST", "/api/files/text", &[JSON, ("origin", "https://evil.example")], &body).await;
    assert_eq!(st, 403);
    let (st, _) = req(r.addr, "POST", "/api/files/upload?name=x&device=Test%20Phone", &[("sec-fetch-site", "cross-site")], b"data").await;
    assert_eq!(st, 403);
    let (st, _) = req(r.addr, "GET", "/api/files", &[("host", "evil.example:7700")], b"").await;
    assert_eq!(st, 403);
    assert!(r.files.engine(r.key).snapshot().transfers.is_empty(), "nothing was queued");
    // The panel itself (same origin) and local programs: fine.
    let origin = format!("http://{}", r.addr);
    let (st, v) = req(r.addr, "POST", "/api/files/text", &[JSON, ("origin", &origin)], &body).await;
    assert_eq!(st, 200, "{v}");
    let (st, _) = req(r.addr, "POST", "/api/files/text", &[JSON], &body).await;
    assert_eq!(st, 200);
}

#[tokio::test]
async fn uploads_are_staged_privately_and_cleaned_up() {
    let r = rig().await;
    // No phone connected and none named: refused.
    let (st, v) = req(r.addr, "POST", "/api/files/upload?name=a.jpg", &[], b"x").await;
    assert_eq!(st, 400);
    assert!(v["error"].as_str().unwrap().contains("No phone is connected"), "{v}");
    // Named: queued while it's away.
    let (st, v) = req(r.addr, "POST", "/api/files/upload?name=..%2F..%2Fa.jpg&device=Test%20Phone", &[], &[1u8; 5000]).await;
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_u64().unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let staged: Vec<_> = std::fs::read_dir(r.root.join("cfg/outbox")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].file_name().unwrap().to_string_lossy().ends_with("-a.jpg"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&staged[0]).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let (_, v) = req(r.addr, "GET", "/api/files", &[], b"").await;
    let t = &v["devices"][0]["transfers"][0];
    assert_eq!(t["id"].as_u64(), Some(id));
    assert_eq!(t["status"], "waiting");
    assert_eq!(t["size"], 5000);
    // Cancelled: the staged copy goes.
    let (st, _) = req(r.addr, "POST", &format!("/api/files/{id}/cancel"), &[], b"").await;
    assert_eq!(st, 200);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!staged[0].exists());
    let (st, _) = req(r.addr, "POST", "/api/files/999/cancel", &[], b"").await;
    assert_eq!(st, 404);
}

#[tokio::test]
async fn settings_are_saved_and_checked() {
    let r = rig().await;
    let (st, _) = req(r.addr, "PUT", "/api/files/settings", &[JSON], &json_body(json!({ "folder": "relative/dir" }))).await;
    assert_eq!(st, 400);
    let (st, _) = req(r.addr, "PUT", "/api/files/settings", &[JSON], &json_body(json!({ "ask": true, "max_mb": 10 }))).await;
    assert_eq!(st, 200);
    let c = r.cfg.borrow().files.clone();
    assert!(c.ask);
    assert_eq!(c.max_mb, 10);
    assert!(!c.clipboard);
}

/// A phone on a real (in-memory) link session: its `mira_xfer` engine on
/// one end, `Files` attached to the PC's end like `session.rs` does.
struct Phone {
    engine: Engine,
}

struct NullHost;
impl Host for NullHost {
    fn offer(&self, _: &Offered) -> Decision {
        Decision::Decline("no".into())
    }
    fn received(&self, _: &Transfer) -> Result<String, String> {
        Err("no".into())
    }
    fn discard(&self, _: &Transfer) {}
    fn text(&self, _: u64, _: &str) {}
}

async fn phone(r: &Rig) -> Phone {
    let cfg = LinkConfig::fast();
    let (server, mut incoming) = Server::new(cfg.clone());
    let (c_end, s_end, _cut) = memory_pair(cfg.path_queue);
    tokio::spawn(async move { server.accept(s_end, mira_link::secure::Peer::Device([7u8; 32])).await });
    let (client, mut cev, _w) = connect(c_end, PathKind::Usb, cfg).await.unwrap();
    let acc = incoming.recv().await.unwrap();
    r.files.attach(r.key, &acc.session);
    let engine = Engine::new(Arc::new(NullHost), u64::MAX, "the PC");
    let wrap: fn(FileMsg) -> Vec<u8> = |m| encode(&ClientMsg::File(m));
    engine.set_link(Some(Arc::new(SessionLink { session: client, wrap })));
    let e2 = engine.clone();
    tokio::spawn(async move {
        while let Some(ev) = cev.recv().await {
            if let Event::Message(b) = ev
                && let Ok(ServerMsg::File(m)) = decode::<ServerMsg>(&b)
            {
                e2.peer(m);
            }
        }
    });
    let (files, key, mut sev) = (r.files.clone(), r.key, acc.events);
    tokio::spawn(async move {
        while let Some(ev) = sev.recv().await {
            if let Event::Message(b) = ev
                && let Ok(ClientMsg::File(m)) = decode::<ClientMsg>(&b)
            {
                files.on_phone_msg(key, m);
            }
        }
    });
    Phone { engine }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

#[tokio::test]
async fn a_phone_sends_files_into_the_folder() {
    let r = rig().await;
    let p = phone(&r).await;
    let dl = r.root.join("Downloads");
    std::fs::create_dir_all(&dl).unwrap();
    std::fs::write(dl.join("IMG_1.jpg"), b"already here").unwrap();
    let src = r.root.join("src.jpg");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let id = p.engine.send_file(File::open(&src).unwrap(), "IMG_1.jpg", data.len() as u64, "image/jpeg", "", None);
    until("sent", || p.engine.snapshot().transfers.iter().any(|t| t.id == id && t.status == Status::Done)).await;
    let saved = dl.join("IMG_1 (1).jpg");
    assert_eq!(std::fs::read(&saved).unwrap(), data);
    assert_eq!(std::fs::read(dl.join("IMG_1.jpg")).unwrap(), b"already here");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777, 0o644);
    }
    // No temporary files left; the PC lists it as received.
    let left: Vec<_> = std::fs::read_dir(&dl).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".part")).collect();
    assert!(left.is_empty());
    let (_, v) = req(r.addr, "GET", "/api/files", &[], b"").await;
    let t = &v["devices"][0]["transfers"][0];
    assert_eq!(t["outgoing"], false);
    assert_eq!(t["status"], "done");
    assert_eq!(t["path"].as_str().unwrap(), saved.display().to_string());
    // A text shows up in the list.
    p.engine.send_text("https://example.com");
    until("text", || r.files.engine(r.key).snapshot().transfers.iter().any(|t| t.text.as_deref() == Some("https://example.com"))).await;
    // Too big for the PC's limit: refused before anything is sent.
    let (st, _) = req(r.addr, "PUT", "/api/files/settings", &[JSON], &json_body(json!({ "max_mb": 1 }))).await;
    assert_eq!(st, 200);
    until("new limit", || p.engine.snapshot().peer_max == 1 << 20).await;
    let big = r.root.join("big.bin");
    std::fs::write(&big, vec![0u8; (1 << 20) + 1]).unwrap();
    let id = p.engine.send_file(File::open(&big).unwrap(), "big.bin", (1 << 20) + 1, "", "", None);
    until("refused", || p.engine.snapshot().transfers.iter().any(|t| t.id == id && t.status == Status::Failed)).await;
}

#[tokio::test]
async fn asking_first_waits_for_the_pc_user() {
    let r = rig().await;
    let (st, _) = req(r.addr, "PUT", "/api/files/settings", &[JSON], &json_body(json!({ "ask": true }))).await;
    assert_eq!(st, 200);
    let p = phone(&r).await;
    let src = r.root.join("doc.pdf");
    std::fs::write(&src, b"%PDF-1.4 hello").unwrap();
    let id = p.engine.send_file(File::open(&src).unwrap(), "doc.pdf", 14, "application/pdf", "", None);
    let pc = r.files.engine(r.key);
    until("asking", || pc.snapshot().transfers.iter().any(|t| t.id == id && t.status == Status::Asking)).await;
    assert!(!r.root.join("Downloads/doc.pdf").exists());
    let (st, v) = req(r.addr, "POST", &format!("/api/files/{id}/accept"), &[], b"").await;
    assert_eq!(st, 200, "{v}");
    until("saved", || r.root.join("Downloads/doc.pdf").exists()).await;
    until("phone done", || p.engine.snapshot().transfers.iter().any(|t| t.id == id && t.status == Status::Done)).await;
    // Declined: the phone hears it.
    let id = p.engine.send_file(File::open(&src).unwrap(), "again.pdf", 14, "application/pdf", "", None);
    until("asking again", || pc.snapshot().transfers.iter().any(|t| t.id == id && t.status == Status::Asking)).await;
    let (st, _) = req(r.addr, "POST", &format!("/api/files/{id}/decline"), &[], b"").await;
    assert_eq!(st, 200);
    until("declined", || p.engine.snapshot().transfers.iter().any(|t| t.id == id && t.note == "Declined on the PC")).await;
}

#[test]
fn links_and_mime_types() {
    assert_eq!(as_link(" https://example.com/a?b=c "), Some("https://example.com/a?b=c".into()));
    assert_eq!(as_link("http://x"), Some("http://x".into()));
    assert_eq!(as_link("file:///etc/passwd"), None);
    assert_eq!(as_link("javascript:alert(1)"), None);
    assert_eq!(as_link("https://a.com and more"), None);
    assert_eq!(mime_of("IMG.JPG"), "image/jpeg");
    assert_eq!(mime_of("clip.mov"), "video/quicktime");
    assert_eq!(mime_of("noext"), "application/octet-stream");
    assert_eq!(percent_decode("/a%20b/%C3%A9.jpg"), "/a b/é.jpg");
    assert_eq!(file_uri(Path::new("/a b/é.jpg")), "file:///a%20b/%C3%A9.jpg");
}

/// The admin API needs the token (header or the panel's cookie); /login
/// sets the cookie; signed-in answers prove they come from this mirad.
#[tokio::test]
async fn admin_api_needs_the_token() {
    let r = rig().await;
    let (st, _) = req(r.addr, "GET", "/api/files", &[("Authorization", "Bearer nope")], b"").await;
    assert_eq!(st, 401);
    let (st, _) = req(r.addr, "GET", "/api/files", &[("Cookie", "x=1")], b"").await;
    assert_eq!(st, 401);
    let (st, _) = req(r.addr, "GET", "/api/files", &[("Cookie", &format!("a=b; {}={TOKEN}", crate::auth::COOKIE))], b"").await;
    assert_eq!(st, 200);
    let (st, _) = req(r.addr, "GET", "/login?c=wrong", &[("Cookie", "x=1")], b"").await;
    assert_eq!(st, 403);
    // The token itself is no sign-in link any more (it would end up in the
    // browser history and the process list).
    let (st, _) = req(r.addr, "GET", &format!("/login?t={TOKEN}"), &[("Cookie", "x=1")], b"").await;
    assert_eq!(st, 403);
    let code = crate::auth::login_code();
    // Raw: the cookie, the redirect (to a panel page only), the proof.
    let raw = |path: String, extra: String| {
        let addr = r.addr;
        tokio::task::spawn_blocking(move || {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{extra}Connection: close\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        })
    };
    let out = raw(format!("/login?c={code}&to=/devices"), String::new()).await.unwrap();
    assert!(out.contains("HttpOnly") && out.contains("SameSite=Strict"), "{out}");
    assert!(out.to_ascii_lowercase().contains("location: /devices\r\n"), "{out}");
    // Once only.
    let out = raw(format!("/login?c={code}&to=/devices"), String::new()).await.unwrap();
    assert!(out.starts_with("HTTP/1.1 403"), "{out}");
    let code = crate::auth::login_code();
    let out = raw(format!("/login?c={code}&to=//evil.example"), String::new()).await.unwrap();
    assert!(out.to_ascii_lowercase().contains("location: /\r\n"), "{out}");
    let n = crate::auth::nonce();
    let out = raw("/api/files".into(), format!("Authorization: Bearer {TOKEN}\r\nX-Mira-Nonce: {n}\r\n")).await.unwrap();
    let head = out.split("\r\n\r\n").next().unwrap();
    assert!(crate::auth::proven(head, TOKEN, &n), "{head}");
}
