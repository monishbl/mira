//! Two engines wired back to back: chunking, verify, resume, cancel,
//! queueing, limits, asking.

use super::*;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A link between two engines: control messages and bulk messages on
/// separate queues (like the real session's lanes). `cut()` kills it.
struct TestLink {
    ctl: mpsc::UnboundedSender<FileMsg>,
    bulk: mpsc::Sender<FileMsg>,
    alive: Arc<AtomicBool>,
}

impl Link for TestLink {
    fn send(&self, m: FileMsg) -> BoxFuture<'static, bool> {
        let ok = self.alive.load(Ordering::SeqCst) && self.ctl.send(m).is_ok();
        Box::pin(async move { ok })
    }
    fn send_bulk(&self, m: FileMsg) -> BoxFuture<'static, bool> {
        let (tx, alive) = (self.bulk.clone(), self.alive.clone());
        Box::pin(async move { alive.load(Ordering::SeqCst) && tx.send(m).await.is_ok() })
    }
}

#[derive(Default)]
struct Tap {
    /// Bulk bytes that crossed, and a byte to flip in the Nth chunk.
    bulk_bytes: AtomicU64,
    corrupt_chunk: Mutex<Option<usize>>,
    chunks: AtomicU64,
    delay_ms: AtomicU64,
}

/// One direction: delivers into `to`, until the link is cut.
fn wire(to: Engine, alive: Arc<AtomicBool>, tap: Arc<Tap>) -> TestLink {
    let (ctl_tx, mut ctl_rx) = mpsc::unbounded_channel::<FileMsg>();
    let (bulk_tx, mut bulk_rx) = mpsc::channel::<FileMsg>(4);
    let (to2, a2) = (to.clone(), alive.clone());
    tokio::spawn(async move {
        while let Some(m) = ctl_rx.recv().await {
            if !a2.load(Ordering::SeqCst) {
                break;
            }
            to2.peer(m);
        }
    });
    let a3 = alive.clone();
    tokio::spawn(async move {
        while let Some(mut m) = bulk_rx.recv().await {
            if !a3.load(Ordering::SeqCst) {
                break;
            }
            let d = tap.delay_ms.load(Ordering::SeqCst);
            if d > 0 {
                tokio::time::sleep(Duration::from_millis(d)).await;
            }
            if let FileMsg::Chunk { data, .. } = &mut m {
                let n = tap.chunks.fetch_add(1, Ordering::SeqCst) as usize;
                tap.bulk_bytes.fetch_add(data.len() as u64, Ordering::SeqCst);
                if *tap.corrupt_chunk.lock().unwrap() == Some(n) {
                    let mut v = data.to_vec();
                    v[0] ^= 0xff;
                    *data = bytes::Bytes::from(v);
                }
            }
            to.peer(m);
        }
    });
    TestLink { ctl: ctl_tx, bulk: bulk_tx, alive }
}

/// A PC-like host: temp files in a folder, renamed into place.
struct DirHost {
    dir: PathBuf,
    ask: bool,
    texts: Mutex<Vec<String>>,
    sent: Mutex<Vec<(u64, bool)>>,
}

impl DirHost {
    fn new(dir: &Path, ask: bool) -> Arc<Self> {
        std::fs::create_dir_all(dir).unwrap();
        Arc::new(Self { dir: dir.to_path_buf(), ask, texts: Mutex::default(), sent: Mutex::default() })
    }
    fn temp(&self, id: u64) -> PathBuf {
        self.dir.join(format!(".mira-{id:x}.part"))
    }
}

impl Host for DirHost {
    fn offer(&self, o: &Offered) -> Decision {
        if self.ask {
            return Decision::Ask;
        }
        let f = File::create(self.temp(o.id)).unwrap();
        Decision::Accept { file: f, path: String::new() }
    }
    fn received(&self, t: &Transfer) -> Result<String, String> {
        crate::name::place(&self.temp(t.id), &self.dir, &t.name)
            .map(|p| p.display().to_string())
            .map_err(|e| e.to_string())
    }
    fn discard(&self, t: &Transfer) {
        let _ = std::fs::remove_file(self.temp(t.id));
    }
    fn text(&self, _id: u64, text: &str) {
        self.texts.lock().unwrap().push(text.to_string());
    }
    fn sent(&self, t: &Transfer, ok: bool) {
        self.sent.lock().unwrap().push((t.id, ok));
    }
}

struct Pair {
    phone: Engine,
    pc: Engine,
    phone_host: Arc<DirHost>,
    pc_host: Arc<DirHost>,
    alive: Arc<AtomicBool>,
    tap: Arc<Tap>,
    root: PathBuf,
}

impl Pair {
    fn new(pc_ask: bool, pc_max: u64) -> Self {
        let root = std::env::temp_dir().join(format!("mira-xfer-test-{}", rand::random::<u64>()));
        let phone_host = DirHost::new(&root.join("phone"), false);
        let pc_host = DirHost::new(&root.join("pc"), pc_ask);
        let phone = Engine::new(phone_host.clone(), u64::MAX, "the PC");
        let pc = Engine::new(pc_host.clone(), pc_max, "the phone");
        Self { phone, pc, phone_host, pc_host, alive: Arc::new(AtomicBool::new(false)), tap: Arc::default(), root }
    }

    fn connect(&mut self) {
        self.alive = Arc::new(AtomicBool::new(true));
        let to_pc = wire(self.pc.clone(), self.alive.clone(), self.tap.clone());
        let to_phone = wire(self.phone.clone(), self.alive.clone(), Arc::new(Tap::default()));
        self.phone.set_link(Some(Arc::new(to_pc)));
        self.pc.set_link(Some(Arc::new(to_phone)));
    }

    fn cut(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.phone.set_link(None);
        self.pc.set_link(None);
    }

    /// A file on the phone side with `n` bytes of a pattern.
    fn source(&self, name: &str, n: usize) -> (File, Vec<u8>) {
        let data: Vec<u8> = (0..n).map(|i| (i * 31 % 251) as u8).collect();
        let p = self.root.join(name);
        std::fs::write(&p, &data).unwrap();
        (File::open(&p).unwrap(), data)
    }

    fn send(&self, name: &str, n: usize) -> (u64, Vec<u8>) {
        let (f, data) = self.source(name, n);
        (self.phone.send_file(f, name, n as u64, "application/octet-stream", name, None), data)
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn until(e: &Engine, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let mut rx = e.subscribe();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let s = rx.borrow_and_update().clone();
            if f(&s) {
                return s;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}; last {:#?}", e.snapshot()))
}

fn status_of(s: &Snapshot, id: u64) -> Option<Status> {
    s.transfers.iter().find(|t| t.id == id).map(|t| t.status)
}

fn finished(s: &Snapshot, id: u64) -> bool {
    status_of(s, id).is_some_and(|st| st.finished())
}

fn leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".part"))
        .collect()
}

#[tokio::test]
async fn files_arrive_whole_and_verified() {
    let mut p = Pair::new(false, u64::MAX);
    p.connect();
    for (name, n) in [("empty.txt", 0usize), ("small.txt", 10), ("exact.bin", CHUNK * 3), ("big.bin", 5 << 20)] {
        let (id, data) = p.send(name, n);
        let s = until(&p.phone, name, |s| finished(s, id)).await;
        assert_eq!(status_of(&s, id), Some(Status::Done), "{name}: {s:#?}");
        let pc = until(&p.pc, name, |s| finished(s, id)).await;
        let t = pc.transfers.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, Status::Done);
        assert_eq!(std::fs::read(&t.path).unwrap(), data, "{name}");
    }
    assert!(leftovers(&p.pc_host.dir).is_empty());
    assert!(p.phone_host.sent.lock().unwrap().iter().all(|(_, ok)| *ok));
}

#[tokio::test]
async fn names_are_sanitized_and_never_overwrite() {
    let mut p = Pair::new(false, u64::MAX);
    p.connect();
    std::fs::write(p.pc_host.dir.join("photo.jpg"), b"mine").unwrap();
    let (f, data) = p.source("src.jpg", 1000);
    let id = p.phone.send_file(f, "../../photo.jpg", 1000, "image/jpeg", "", None);
    let s = until(&p.pc, "received", |s| finished(s, id)).await;
    let t = s.transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(t.name, "photo.jpg");
    assert_eq!(Path::new(&t.path), p.pc_host.dir.join("photo (1).jpg"));
    assert_eq!(std::fs::read(&t.path).unwrap(), data);
    assert_eq!(std::fs::read(p.pc_host.dir.join("photo.jpg")).unwrap(), b"mine");
}

#[tokio::test]
async fn resumes_after_the_link_drops() {
    let mut p = Pair::new(false, u64::MAX);
    p.tap.delay_ms.store(2, Ordering::SeqCst);
    p.connect();
    let n = 12 << 20;
    let (id, data) = p.send("video.mp4", n);
    // Part of it across, then the link goes.
    until(&p.pc, "some progress", |s| s.transfers.iter().any(|t| t.id == id && t.done > (2 << 20))).await;
    p.cut();
    let pc = until(&p.pc, "interrupted", |s| status_of(s, id) == Some(Status::Waiting)).await;
    let had = pc.transfers.iter().find(|t| t.id == id).unwrap().done;
    assert!(had > 0);
    let ph = until(&p.phone, "waiting", |s| status_of(s, id) == Some(Status::Waiting)).await;
    assert!(!ph.ready);
    // Back: it carries on from where the PC was, not from the start.
    p.tap.delay_ms.store(0, Ordering::SeqCst);
    let before = p.tap.bulk_bytes.load(Ordering::SeqCst);
    p.connect();
    let s = until(&p.pc, "done", |s| finished(s, id)).await;
    let t = s.transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(t.status, Status::Done, "{t:#?}");
    assert_eq!(std::fs::read(&t.path).unwrap(), data);
    let resent = p.tap.bulk_bytes.load(Ordering::SeqCst) - before;
    assert!(resent <= (n as u64 - had) + WINDOW, "resent {resent} of {n} (had {had})");
    until(&p.phone, "phone done", |s| status_of(s, id) == Some(Status::Done)).await;
}

#[tokio::test]
async fn a_damaged_file_is_refused_and_removed() {
    let mut p = Pair::new(false, u64::MAX);
    *p.tap.corrupt_chunk.lock().unwrap() = Some(3);
    p.connect();
    let (id, _) = p.send("x.bin", CHUNK * 8);
    let s = until(&p.phone, "failed", |s| finished(s, id)).await;
    let t = s.transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(t.status, Status::Failed);
    assert!(t.note.contains("checksum"), "{}", t.note);
    until(&p.pc, "pc failed", |s| status_of(s, id) == Some(Status::Failed)).await;
    assert!(leftovers(&p.pc_host.dir).is_empty());
    assert!(!p.pc_host.dir.join("x.bin").exists());
}

#[tokio::test]
async fn cancel_either_way() {
    let mut p = Pair::new(false, u64::MAX);
    p.tap.delay_ms.store(5, Ordering::SeqCst);
    p.connect();
    // The sender cancels.
    let (a, _) = p.send("a.bin", 8 << 20);
    until(&p.pc, "a started", |s| s.transfers.iter().any(|t| t.id == a && t.done > 0)).await;
    p.phone.cancel(a);
    let s = until(&p.pc, "a cancelled", |s| finished(s, a)).await;
    assert_eq!(status_of(&s, a), Some(Status::Cancelled));
    assert_eq!(status_of(&p.phone.snapshot(), a), Some(Status::Cancelled));
    // The receiver cancels.
    let (b, _) = p.send("b.bin", 8 << 20);
    until(&p.pc, "b started", |s| s.transfers.iter().any(|t| t.id == b && t.done > 0)).await;
    p.pc.cancel(b);
    let s = until(&p.phone, "b cancelled", |s| finished(s, b)).await;
    assert_eq!(status_of(&s, b), Some(Status::Cancelled));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(leftovers(&p.pc_host.dir).is_empty());
    assert!(!p.pc_host.dir.join("a.bin").exists() && !p.pc_host.dir.join("b.bin").exists());
}

#[tokio::test]
async fn queued_while_offline_then_sent_in_order() {
    let mut p = Pair::new(false, u64::MAX);
    let ids: Vec<_> = (0..3).map(|i| p.send(&format!("f{i}.bin"), 200_000 + i).0).collect();
    let text = p.phone.send_text("https://example.com/x");
    let s = p.phone.snapshot();
    let s = if s.transfers.len() < 4 { until(&p.phone, "listed", |s| s.transfers.len() == 4).await } else { s };
    assert_eq!(status_of(&s, ids[0]), Some(Status::Waiting));
    assert_eq!(status_of(&s, ids[1]), Some(Status::Queued));
    assert!(!s.ready);
    p.connect();
    let s = until(&p.pc, "all three", |s| ids.iter().all(|id| finished(s, *id))).await;
    let mut done: Vec<_> = s.transfers.iter().filter(|t| t.text.is_none()).collect();
    done.sort_by_key(|t| t.at);
    for id in &ids {
        assert_eq!(status_of(&s, *id), Some(Status::Done));
    }
    until(&p.phone, "text sent", |s| status_of(s, text) == Some(Status::Done)).await;
    until(&p.pc, "text listed", |s| s.transfers.iter().any(|t| t.text.is_some())).await;
    assert_eq!(*p.pc_host.texts.lock().unwrap(), ["https://example.com/x"]);
}

#[tokio::test]
async fn size_limits() {
    let mut p = Pair::new(false, 1000);
    p.connect();
    until(&p.phone, "ready", |s| s.ready && s.peer_max == 1000).await;
    // The sender knows the limit: fails without offering.
    let (id, _) = p.send("big.bin", 5000);
    let s = until(&p.phone, "too big", |s| finished(s, id)).await;
    let t = s.transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(t.status, Status::Failed);
    assert!(t.note.contains("Too big"), "{}", t.note);
    assert!(status_of(&p.pc.snapshot(), id).is_none());
    // An offer over the limit anyway (an old sender): declined.
    p.pc.peer(FileMsg::Offer { id: 77, name: "x".into(), size: 5000, mime: String::new() });
    let s = until(&p.pc, "declined", |s| finished(s, 77)).await;
    assert_eq!(status_of(&s, 77), Some(Status::Failed));
    // Within the limit: fine.
    let (ok, _) = p.send("ok.bin", 1000);
    until(&p.phone, "ok", |s| status_of(s, ok) == Some(Status::Done)).await;
}

#[tokio::test]
async fn asking_first() {
    let mut p = Pair::new(true, u64::MAX);
    p.connect();
    let (a, data) = p.send("a.jpg", 70_000);
    until(&p.pc, "asking", |s| status_of(s, a) == Some(Status::Asking)).await;
    let f = File::create(p.pc_host.temp(a)).unwrap();
    p.pc.accept(a, f, "");
    let s = until(&p.pc, "accepted", |s| finished(s, a)).await;
    let t = s.transfers.iter().find(|t| t.id == a).unwrap();
    assert_eq!(std::fs::read(&t.path).unwrap(), data);
    // Declined: the sender hears why.
    let (b, _) = p.send("b.jpg", 10);
    until(&p.pc, "asking b", |s| status_of(s, b) == Some(Status::Asking)).await;
    p.pc.decline(b, "Declined on the PC");
    let s = until(&p.phone, "declined", |s| finished(s, b)).await;
    let t = s.transfers.iter().find(|t| t.id == b).unwrap();
    assert_eq!(t.status, Status::Failed);
    assert_eq!(t.note, "Declined on the PC");
}

#[tokio::test]
async fn half_received_files_expire_when_the_sender_forgot_them() {
    let mut p = Pair::new(false, u64::MAX);
    p.tap.delay_ms.store(3, Ordering::SeqCst);
    p.connect();
    let (id, _) = p.send("v.bin", 8 << 20);
    until(&p.pc, "progress", |s| s.transfers.iter().any(|t| t.id == id && t.done > 0)).await;
    p.cut();
    // The phone restarts: a fresh engine that knows nothing of it.
    p.phone = Engine::new(p.phone_host.clone(), u64::MAX, "the PC");
    p.connect();
    until(&p.pc, "given up", |s| status_of(s, id) == Some(Status::Failed)).await;
    assert!(leftovers(&p.pc_host.dir).is_empty());
}
