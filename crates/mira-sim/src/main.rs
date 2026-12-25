//! Fake phone. Opens a session to `mirad` over one or two WebSocket paths,
//! streams echo messages and checks that every reply arrives exactly once,
//! in order, while you unplug or hang paths from stdin.
//!
//!   mira-sim --usb ws://127.0.0.1:7701/link --lan ws://192.168.1.10:7701/link
//!
//! Commands: unplug <usb|lan>, plug <usb|lan>, hang <usb|lan>, unhang <usb|lan>, stats, quit,
//! `send <ClientMsg as JSON>`, `wait <ms>` (for scripts piped into stdin),
//! `mic on|off`, `speak <16 kHz mono wav>` (the PC writes it down), `camera <file.h264> [w h fps]` / `camera off`,
//! and for AI asks: `answer <id> <question>=<answer> || <question>=<answer>…` (the
//! phone's answers to a question card), `skip <id>`.
//!
//! File sharing like the app: `file <path>` sends a file to the PC, `text
//! <text>` a text or link, `files` lists transfers; files from the PC are
//! accepted into `--files` (prints `received: <path>`).
//!
//! Pairing works like the app's: the sim keeps a device key (and the PC's
//! key once paired) in `--identity`. Unknown to the PC, it prints the code
//! (`pair code: 123 456`); type it on the PC (`mirad pair 123456`, or the
//! admin panel) and the session carries on. `cancel` gives up.

use anyhow::{Context, bail};
use clap::Parser;
use mira_link::{
    Event, LinkConfig, LinkCutter, PathHandle, PathKind, connect, keep_path, memory_pair, secure,
    ws_client,
};
use mira_proto::{ClientMsg, ServerMsg, decode, encode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Parser)]
struct Args {
    /// URL for the "USB" path (in real life: 127.0.0.1 through adb reverse).
    #[arg(long)]
    usb: Option<String>,
    /// URL for the "Wi-Fi" path.
    #[arg(long)]
    lan: Option<String>,
    /// Only follow this PC, as the app does with the PCs that aren't on
    /// screen: no Hello.
    #[arg(long)]
    follow: bool,
    /// Echo messages per second.
    #[arg(long, default_value_t = 200)]
    rate: u64,
    /// This fake phone's key pair and its PC's key (created if missing).
    /// Default: mira-sim-identity.json in the temp dir.
    #[arg(long)]
    identity: Option<std::path::PathBuf>,
    /// Where files from the PC go (default: mira-sim-files in the temp dir).
    #[arg(long)]
    files: Option<std::path::PathBuf>,
}

/// Files from the PC go into a folder, like the app's Download/Mira.
struct SimFiles {
    dir: std::path::PathBuf,
}

impl SimFiles {
    fn temp(&self, id: u64) -> std::path::PathBuf {
        self.dir.join(format!(".mira-{id:x}.part"))
    }
}

impl mira_xfer::Host for SimFiles {
    fn offer(&self, o: &mira_xfer::Offered) -> mira_xfer::Decision {
        let _ = std::fs::create_dir_all(&self.dir);
        match std::fs::File::create(self.temp(o.id)) {
            Ok(file) => mira_xfer::Decision::Accept { file, path: self.dir.display().to_string() },
            Err(e) => mira_xfer::Decision::Decline(e.to_string()),
        }
    }
    fn received(&self, t: &mira_xfer::Transfer) -> Result<String, String> {
        let p = mira_xfer::name::place(&self.temp(t.id), &self.dir, &t.name).map_err(|e| e.to_string())?;
        println!("received: {}", p.display());
        Ok(p.display().to_string())
    }
    fn discard(&self, t: &mira_xfer::Transfer) {
        let _ = std::fs::remove_file(self.temp(t.id));
    }
    fn text(&self, _id: u64, text: &str) {
        println!("text from the PC: {text}");
    }
    fn sent(&self, t: &mira_xfer::Transfer, ok: bool) {
        if ok {
            println!("sent: {}", t.name);
        } else {
            println!("not sent: {} ({})", t.name, t.note);
        }
    }
}

/// The sim's device key and what it knows of the PC.
struct Keys {
    file: std::path::PathBuf,
    me: secure::Identity,
    /// The PC's key, once paired.
    pc: Mutex<Option<secure::Key>>,
    /// The PC key the last handshake saw (remembered once pairing succeeds).
    seen: Mutex<Option<secure::Key>>,
    /// The code of the last pairing handshake.
    sas: Mutex<Option<u32>>,
}

fn hex(k: &[u8]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<secure::Key> {
    let b: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect::<Option<_>>()?;
    b.try_into().ok()
}

impl Keys {
    fn load(file: std::path::PathBuf) -> anyhow::Result<Arc<Self>> {
        let j: serde_json::Value = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let part = |k: &str| j[k].as_str().and_then(unhex);
        let (me, fresh) = match (part("private"), part("public")) {
            (Some(a), Some(b)) => (secure::Identity::from_parts(a, b), false),
            _ => (secure::Identity::generate(), true),
        };
        let keys = Arc::new(Self {
            file,
            me,
            pc: Mutex::new(part("pc")),
            seen: Mutex::new(None),
            sas: Mutex::new(None),
        });
        if fresh {
            keys.save()?;
        }
        Ok(keys)
    }

    fn save(&self) -> anyhow::Result<()> {
        let pc = self.pc.lock().unwrap().map(|k| hex(&k));
        let text = serde_json::json!({ "private": hex(&self.me.private), "public": hex(&self.me.public), "pc": pc }).to_string();
        std::fs::write(&self.file, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.file, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Paired: remember the PC this handshake reached.
    fn paired(&self) {
        let seen = *self.seen.lock().unwrap();
        if seen.is_some() {
            *self.pc.lock().unwrap() = seen;
            let _ = self.save();
        }
    }

    /// Secures a fresh transport: Noise IK with a known PC, else pairing
    /// (Noise XX + code). A PC that no longer knows us gets a pairing too.
    async fn secure(&self, url: &str) -> anyhow::Result<PathHandle> {
        let pc = *self.pc.lock().unwrap();
        if let Some(server) = pc {
            let raw = ws_client::dial(url, 8192).await?;
            let mode = secure::ClientMode::Known { identity: self.me.clone(), server };
            match secure::client(raw, mode, 8192).await {
                Ok(s) => return Ok(s.path),
                Err(mira_link::LinkError::Rejected(m)) if m == secure::UNKNOWN_DEVICE_MSG => {
                    println!(">> the PC doesn't know this device: pairing");
                }
                Err(e) => return Err(e.into()),
            }
        }
        let raw = ws_client::dial(url, 8192).await?;
        let s = secure::client(raw, secure::ClientMode::Sas { identity: self.me.clone() }, 8192).await?;
        *self.seen.lock().unwrap() = s.server;
        *self.sas.lock().unwrap() = s.sas;
        Ok(s.path)
    }
}

struct Ctl {
    url: String,
    plugged: AtomicBool,
    cutter: Mutex<Option<LinkCutter>>,
    keys: Arc<Keys>,
}

impl Ctl {
    fn new(url: String, keys: Arc<Keys>) -> Arc<Self> {
        Arc::new(Self {
            url,
            plugged: AtomicBool::new(true),
            cutter: Mutex::new(None),
            keys,
        })
    }

    /// Dials the daemon through an in-memory relay so the path can be cut.
    async fn dial(self: Arc<Self>) -> anyhow::Result<PathHandle> {
        if !self.plugged.load(Ordering::SeqCst) {
            bail!("unplugged");
        }
        let ws = self.keys.secure(&self.url).await?;
        let (inner, outer, cut) = memory_pair(8192);
        bridge(outer, ws);
        *self.cutter.lock().unwrap() = Some(cut);
        Ok(inner)
    }

    fn cut(&self) -> Option<LinkCutter> {
        self.cutter.lock().unwrap().clone()
    }
}

fn bridge(a: PathHandle, b: PathHandle) {
    let PathHandle {
        tx: a_tx,
        rx: mut a_rx,
    } = a;
    let PathHandle {
        tx: b_tx,
        rx: mut b_rx,
    } = b;
    tokio::spawn(async move {
        while let Some(f) = a_rx.recv().await {
            if b_tx.send(f).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(f) = b_rx.recv().await {
            if a_tx.send(f).await.is_err() {
                break;
            }
        }
    });
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();
    let args = Args::parse();
    let keys = Keys::load(
        args.identity
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("mira-sim-identity.json")),
    )?;
    let mut ctls: Vec<(PathKind, Arc<Ctl>)> = Vec::new();
    if let Some(u) = args.usb {
        ctls.push((PathKind::Usb, Ctl::new(u, keys.clone())));
    }
    if let Some(u) = args.lan {
        ctls.push((PathKind::Lan, Ctl::new(u, keys.clone())));
    }
    if ctls.is_empty() {
        bail!("give at least one of --usb / --lan");
    }

    let files_dir = args.files.clone().unwrap_or_else(|| std::env::temp_dir().join("mira-sim-files"));
    let files = mira_xfer::Engine::new(Arc::new(SimFiles { dir: files_dir }), u64::MAX, "the PC");

    let (first_kind, first_ctl) = ctls[0].clone();
    let path = first_ctl.clone().dial().await.context("first dial")?;
    let (session, mut events, watch) = connect(path, first_kind, LinkConfig::default()).await?;
    println!("session {} open over {first_kind}", session.id());

    let mut initial = Some(watch);
    for (kind, ctl) in &ctls {
        let ctl = ctl.clone();
        let w = if *kind == first_kind {
            initial.take()
        } else {
            None
        };
        keep_path(
            session.clone(),
            *kind,
            Duration::from_millis(300),
            w,
            move || ctl.clone().dial(),
        );
    }

    let hello = ClientMsg::Hello {
        device_name: "mira-sim".into(),
        platform: "sim".into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        screen: (1080, 2400),
        form: "phone".into(),
    };
    if args.follow {
        session.send(encode(&ClientMsg::WatchStats { on: false })).await?;
    } else {
        session.send(encode(&hello)).await?;
    }

    // Echo producer, once the PC has welcomed us (an unpaired session gets
    // nothing until the code is typed on the PC).
    let welcomed = Arc::new(tokio::sync::Notify::new());
    let t0 = Instant::now();
    let tx = session.clone();
    let period = Duration::from_micros(1_000_000 / args.rate.max(1));
    let go = welcomed.clone();
    tokio::spawn(async move {
        go.notified().await;
        let mut tick = tokio::time::interval(period);
        for n in 0.. {
            tick.tick().await;
            let sent_us = t0.elapsed().as_micros() as u64;
            if tx
                .send(encode(&ClientMsg::Echo { n, sent_us }))
                .await
                .is_err()
            {
                return;
            }
        }
    });

    // Stdin commands.
    let ctl_list = ctls.clone();
    let mic_stop = Arc::new(AtomicBool::new(true));
    let cam_stop = Arc::new(AtomicBool::new(true));
    let cmd_session = session.clone();
    let cmd_files = files.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let parts: Vec<_> = line.split_whitespace().collect();
            let find = |name: &str| {
                ctl_list
                    .iter()
                    .find(|(k, _)| k.to_string() == name)
                    .map(|(_, c)| c.clone())
            };
            match parts.as_slice() {
                // The questions hold spaces: split the rest of the line.
                ["answer", id, ..] => {
                    let rest = line.trim_start().strip_prefix("answer").unwrap_or_default().trim_start();
                    let rest = rest.strip_prefix(*id).unwrap_or_default();
                    let answers: Vec<(String, String)> = rest
                        .split(" || ")
                        .filter_map(|p| p.split_once('='))
                        .map(|(q, a)| (q.trim().to_string(), a.trim().to_string()))
                        .collect();
                    println!(">> answering {id}: {answers:?}");
                    let answer = mira_proto::AgentAnswer::Answers(answers);
                    let _ = cmd_session.send(encode(&ClientMsg::AgentAnswer { id: id.to_string(), answer })).await;
                }
                ["skip", id] => {
                    let _ = cmd_session
                        .send(encode(&ClientMsg::AgentAnswer { id: id.to_string(), answer: mira_proto::AgentAnswer::Deny }))
                        .await;
                    println!(">> skipped {id}");
                }
                ["unplug", p] => match find(p) {
                    Some(c) => {
                        c.plugged.store(false, Ordering::SeqCst);
                        if let Some(cut) = c.cut() {
                            cut.close();
                        }
                        println!(">> {p} unplugged");
                    }
                    None => println!("no such path"),
                },
                ["plug", p] => match find(p) {
                    Some(c) => {
                        c.plugged.store(true, Ordering::SeqCst);
                        println!(">> {p} plugged in");
                    }
                    None => println!("no such path"),
                },
                ["hang", p] | ["unhang", p] => match find(p).and_then(|c| c.cut()) {
                    Some(cut) => {
                        let on = parts[0] == "hang";
                        cut.blackhole(on);
                        println!(
                            ">> {p} {}",
                            if on {
                                "silently dropping frames"
                            } else {
                                "flowing again"
                            }
                        );
                    }
                    None => println!("no such path"),
                },
                ["mic", mode @ ("on" | "clicks")] => {
                    let clicks = *mode == "clicks";
                    let _ = cmd_session
                        .send(encode(&ClientMsg::MediaOpen {
                            stream: mira_proto::STREAM_MIC,
                            kind: mira_proto::MediaKind::Mic {
                                rate: 48000,
                                channels: 1,
                            },
                        }))
                        .await;
                    let s = cmd_session.clone();
                    let stop = mic_stop.clone();
                    stop.store(false, Ordering::SeqCst);
                    tokio::spawn(async move {
                        // 440 Hz sine, 20 ms packets, real time. `clicks`:
                        // silence with a 20 ms burst every second, its send
                        // time printed (to measure the delay to the PC's mic).
                        let mut phase = 0f32;
                        let mut tick = tokio::time::interval(Duration::from_millis(20));
                        let mut n = 0u64;
                        while !stop.load(Ordering::SeqCst) {
                            tick.tick().await;
                            n += 1;
                            let loud = !clicks || n % 50 == 0;
                            if clicks && loud {
                                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
                                println!("click sent {ms}");
                            }
                            let mut pkt = Vec::with_capacity(960 * 2);
                            for _ in 0..960 {
                                let v = if loud { (phase.sin() * 16000.0) as i16 } else { 0 };
                                pkt.extend_from_slice(&v.to_le_bytes());
                                phase += 2.0 * std::f32::consts::PI * 440.0 / 48000.0;
                            }
                            s.send_datagram(mira_proto::STREAM_MIC, pkt);
                        }
                    });
                    println!(">> mic streaming a 440 Hz tone");
                }
                ["mic", "off"] => {
                    mic_stop.store(true, Ordering::SeqCst);
                    let _ = cmd_session
                        .send(encode(&ClientMsg::MediaClose {
                            stream: mira_proto::STREAM_MIC,
                        }))
                        .await;
                    println!(">> mic stopped");
                }
                // Phone camera from an Annex-B H.264 file (one slice per
                // frame, e.g. `ffmpeg -i in -c:v libx264 -bf 0
                // -x264-params repeat-headers=1 -f h264 cam.h264`), looped.
                ["camera", "off"] => {
                    cam_stop.store(true, Ordering::SeqCst);
                    let _ = cmd_session.send(encode(&ClientMsg::MediaClose { stream: mira_proto::STREAM_CAMERA })).await;
                    println!(">> camera stopped");
                }
                ["camera", file, rest @ ..] => {
                    let (w, h, fps) = match rest {
                        [w, h, fps] => (w.parse().unwrap_or(1280), h.parse().unwrap_or(720), fps.parse().unwrap_or(30)),
                        _ => (1280, 720, 30),
                    };
                    let units = match std::fs::read(file) {
                        Ok(b) => access_units(&b),
                        Err(e) => {
                            println!("!! {file}: {e}");
                            continue;
                        }
                    };
                    let kind = mira_proto::MediaKind::Camera { width: w, height: h, fps };
                    let _ = cmd_session.send(encode(&ClientMsg::MediaOpen { stream: mira_proto::STREAM_CAMERA, kind })).await;
                    let (s, stop) = (cmd_session.clone(), cam_stop.clone());
                    stop.store(false, Ordering::SeqCst);
                    println!(">> camera streaming {} frames of {file}, looped", units.len());
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_micros(1_000_000 / u64::from(fps.max(1))));
                        for au in units.iter().cycle() {
                            if stop.load(Ordering::SeqCst) {
                                return;
                            }
                            tick.tick().await;
                            s.send_datagram(mira_proto::STREAM_CAMERA, au.clone());
                        }
                    });
                }
                ["pcaudio", on] => {
                    let _ = cmd_session
                        .send(encode(&ClientMsg::PcAudio { on: *on == "on" }))
                        .await;
                    println!(">> PC audio {on}");
                }
                // Dictation: a 16 kHz mono 16-bit wav, written down by the PC.
                ["speak", file] => match std::fs::read(file) {
                    Ok(wav) if wav.len() > 44 => {
                        let say = |op: &str| encode(&ClientMsg::Dictate { id: 1, op: op.into(), rate: 16000 });
                        let _ = cmd_session.send(say("start")).await;
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        for b in wav[44..].chunks(640) {
                            cmd_session.send_datagram(mira_proto::STREAM_DICTATION, b.to_vec());
                            tokio::time::sleep(Duration::from_millis(2)).await;
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        let _ = cmd_session.send(say("stop")).await;
                    }
                    _ => println!("can't read {file}"),
                },
                ["stats"] => match cmd_session.stats().await {
                    Ok(s) => println!("{s:#?}"),
                    Err(e) => println!("{e}"),
                },
                // Any message the phone could send, as JSON, e.g.
                // send {"System":{"cmd":"Lock"}}
                ["send", ..] => {
                    let json = line.trim_start().strip_prefix("send").unwrap_or_default().trim();
                    match serde_json::from_str::<ClientMsg>(json) {
                        Ok(m) => {
                            let _ = cmd_session.send(encode(&m)).await;
                            println!(">> sent {m:?}");
                        }
                        Err(e) => println!("!! not a ClientMsg: {e}"),
                    }
                }
                // Scripts (stdin from a file): pause between commands.
                ["wait", ms] => tokio::time::sleep(Duration::from_millis(ms.parse().unwrap_or(1000))).await,
                ["cancel"] => {
                    let _ = cmd_session.send(encode(&ClientMsg::PairCancel)).await;
                    println!(">> pairing cancelled");
                }
                ["file", ..] => {
                    let path = line.trim_start().strip_prefix("file").unwrap_or_default().trim();
                    match std::fs::File::open(path).and_then(|f| f.metadata().map(|m| (f, m.len()))) {
                        Ok((f, size)) => {
                            let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let id = cmd_files.send_file(f, &name, size, "application/octet-stream", path, None);
                            println!(">> sending {name} ({size} bytes), id {id}");
                        }
                        Err(e) => println!("!! {path}: {e}"),
                    }
                }
                ["text", ..] => {
                    let text = line.trim_start().strip_prefix("text").unwrap_or_default().trim();
                    cmd_files.send_text(text);
                    println!(">> text queued");
                }
                ["files"] => {
                    for t in cmd_files.snapshot().transfers {
                        println!("{} {} {:?} {}/{} {}", if t.outgoing { "->" } else { "<-" }, t.name, t.status, t.done, t.size, t.note);
                    }
                }
                ["quit"] => {
                    cmd_session.close().await;
                    std::process::exit(0);
                }
                [] => {}
                _ => println!("commands: unplug|plug|hang|unhang <usb|lan>, send <ClientMsg JSON>, file <path>, text <text>, files, wait <ms>, stats, quit"),
            }
        }
    });

    // Verify echoes and print one line per second.
    let mut expect = 0u64;
    let (mut errors, mut win_n, mut win_sum, mut win_max) = (0u64, 0u64, 0u64, 0u64);
    let mut report = tokio::time::interval(Duration::from_secs(1));
    let mut active = Some(first_kind);
    let mut pc_bytes = 0usize;
    loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Some(Event::Message(b)) => match decode::<ServerMsg>(&b) {
                    Ok(ServerMsg::Echo { n, sent_us }) => {
                        if n != expect {
                            errors += 1;
                            eprintln!("!! expected echo {expect}, got {n}");
                        }
                        expect = n + 1;
                        let rtt = t0.elapsed().as_micros() as u64 - sent_us;
                        win_n += 1;
                        win_sum += rtt;
                        win_max = win_max.max(rtt);
                    }
                    Ok(ServerMsg::File(m)) => files.peer(m),
                    Ok(ServerMsg::Welcome { host, os, daemon_version, .. }) => {
                        println!("connected to {host} ({os}), mirad {daemon_version}");
                        let wrap: fn(mira_proto::FileMsg) -> Vec<u8> = |m| encode(&ClientMsg::File(m));
                        files.set_link(Some(Arc::new(mira_xfer::SessionLink { session: session.clone(), wrap })));
                        welcomed.notify_one();
                    }
                    Ok(ServerMsg::PairPending { host, fingerprint, path, expires_in, .. }) => {
                        let code = keys.sas.lock().unwrap().map(secure::format_sas).unwrap_or_else(|| "?".into());
                        println!("pair code: {code}  (type it on {host}: `mirad pair {}`; PC key {fingerprint}, over {path}, {expires_in} s)", code.replace(' ', ""));
                    }
                    Ok(ServerMsg::PairResult { ok: true, .. }) => {
                        println!("paired");
                        keys.paired();
                        let _ = session.send(encode(&hello)).await;
                    }
                    Ok(ServerMsg::PairResult { ok: false, reason }) => println!("pairing failed: {reason}"),
                    // One line each, for scripts that answer asks.
                    Ok(ServerMsg::AgentQueue { asks, ended }) => {
                        for a in &asks {
                            println!("ask: {} {} {:?}", a.ask.id, a.ask.kind, a.ask.questions.iter().map(|q| &q.question).collect::<Vec<_>>());
                        }
                        for e in &ended {
                            println!("ended: {} {} {:?}", e.id, e.how, e.result);
                        }
                    }
                    Ok(ServerMsg::AgentNotices(n)) => {
                        for x in &n {
                            println!("notice: {} {:?}", x.id, x.text);
                        }
                    }
                    Ok(ServerMsg::AgentInTerminal(ids)) => {
                        if !ids.is_empty() {
                            println!("in terminal: {}", ids.join(" "));
                        }
                    }
                    Ok(ServerMsg::AgentAsks(_) | ServerMsg::AgentSteps(_) | ServerMsg::AgentProfiles { .. }) => {}
                    Ok(other) => println!("server: {other:?}"),
                    Err(e) => eprintln!("bad message: {e}"),
                },
                Some(Event::ActivePath(k)) => {
                    println!(">> active path: {}", k.map_or("NONE (lingering)".into(), |k| k.to_string()));
                    active = k;
                }
                Some(Event::PathUp(k)) => println!(">> {k} up"),
                Some(Event::PathDown(k)) => println!(">> {k} down"),
                Some(Event::Closed(r)) => { println!("session closed: {r:?}"); return Ok(()); }
                Some(Event::Datagram { stream, payload }) => {
                    if stream == mira_proto::STREAM_PC_AUDIO {
                        pc_bytes += payload.len();
                    }
                }
                None => return Ok(()),
            },
            _ = report.tick() => {
                if win_n > 0 {
                    println!(
                        "echo ok={expect:<7} errors={errors} rtt avg={:.1}ms max={:.1}ms via {}",
                        win_sum as f64 / win_n as f64 / 1000.0,
                        win_max as f64 / 1000.0,
                        active.map_or("-".into(), |k| k.to_string()),
                    );
                } else {
                    println!("echo ok={expect:<7} errors={errors} (no replies this second)");
                }
                (win_n, win_sum, win_max) = (0, 0, 0);
                if pc_bytes > 0 {
                    println!("pc audio: {} KB/s", pc_bytes / 1024);
                    pc_bytes = 0;
                }
            }
        }
    }
}

/// Splits Annex-B H.264 into access units: the parameter sets and SEI
/// before a picture go with it, and every coded slice (NAL type 1 or 5)
/// ends one (so the file must have one slice per frame).
fn access_units(data: &[u8]) -> Vec<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            // A 4-byte start code's leading zero goes with it.
            starts.push(if i > 0 && data[i - 1] == 0 { i - 1 } else { i });
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    let mut from = None;
    for (n, &s) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(data.len());
        let head = if data[s..].starts_with(&[0, 0, 0, 1]) { s + 4 } else { s + 3 };
        let kind = data.get(head).map_or(0, |b| b & 0x1f);
        let first = *from.get_or_insert(s);
        if kind == 1 || kind == 5 {
            out.push(data[first..end].to_vec());
            from = None;
        }
    }
    out
}
