//! A native PulseAudio client (libpulse; PipeWire's pipewire-pulse speaks
//! the same protocol). One connection on one thread replaces the `pactl`
//! processes the audio module used to start for every list, volume change
//! and event burst. Objects come back in `pactl -f json`'s shape, so the
//! code reading them doesn't care which one answered; when the connection
//! is down, callers fall back to `pactl`.
//!
//! libpulse objects aren't thread safe: they all live on the "mira-pulse"
//! thread, which sleeps in the mainloop's poll. Work reaches it as boxed
//! jobs plus an eventfd write that wakes the poll; answers come back on
//! oneshot channels.

use crate::{PlatformError, Result};
use libpulse_binding as pa;
use pa::callbacks::ListResult;
use pa::context::subscribe::{Facility, InterestMaskSet, Operation as SubOp};
use pa::context::{Context, FlagSet, State};
use pa::mainloop::api::Mainloop as _;
use pa::mainloop::events::io::FlagSet as IoFlags;
use pa::mainloop::standard::{IterateResult, Mainloop};
use pa::proplist::Proplist;
use pa::volume::{ChannelVolumes, Volume};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, mpsc as std_mpsc};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
use tracing::{debug, info};

/// What changed, as bits (see [Pulse::changes]).
pub const SINKS: u8 = 1;
pub const SOURCES: u8 = 2;
pub const SINK_INPUTS: u8 = 4;
pub const SERVER: u8 = 8;
pub const SOURCE_OUTPUTS: u8 = 16;
pub const ALL: u8 = 31;

type Ctx = Rc<RefCell<Context>>;
type Job = Box<dyn FnOnce(&Ctx) + Send>;

/// How long one request may take before the caller gives up (and uses pactl).
const ANSWER: Duration = Duration::from_secs(3);

struct Shared {
    connected: AtomicBool,
    /// Pending change bits, drained by [Pulse::take_changes].
    dirty: AtomicU8,
    changed: Notify,
}

pub struct Pulse {
    jobs: std::sync::Mutex<std_mpsc::Sender<Job>>,
    /// eventfd: a write wakes the mainloop to run queued jobs.
    wake: i32,
    shared: Arc<Shared>,
}

impl Pulse {
    /// Connects (waiting up to 2 s). None when there's no Pulse server to
    /// talk to; the caller then uses `pactl`. Blocking.
    pub fn start() -> Option<Pulse> {
        // SAFETY: a plain syscall; the descriptor lives as long as the process.
        let wake = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if wake < 0 {
            return None;
        }
        let shared = Arc::new(Shared { connected: AtomicBool::new(false), dirty: AtomicU8::new(0), changed: Notify::new() });
        let (tx, rx) = std_mpsc::channel::<Job>();
        let (first_tx, first_rx) = std_mpsc::channel::<bool>();
        let sh = shared.clone();
        std::thread::Builder::new().name("mira-pulse".into()).spawn(move || run(rx, wake, sh, first_tx)).ok()?;
        if first_rx.recv_timeout(Duration::from_secs(2)) != Ok(true) {
            info!("no native PulseAudio connection; using pactl");
            // The thread keeps trying; jobs are refused while it's down.
            return None;
        }
        Some(Pulse { jobs: std::sync::Mutex::new(tx), wake, shared })
    }

    pub fn connected(&self) -> bool {
        self.shared.connected.load(Ordering::Relaxed)
    }

    /// Waits for the next change, then returns everything that changed
    /// since the last call (bits above).
    pub async fn changes(&self) -> u8 {
        loop {
            let n = self.shared.changed.notified();
            let bits = self.shared.dirty.swap(0, Ordering::AcqRel);
            if bits != 0 {
                return bits;
            }
            n.await;
        }
    }

    /// Bits collected since the last [changes] without waiting.
    pub fn take_changes(&self) -> u8 {
        self.shared.dirty.swap(0, Ordering::AcqRel)
    }

    /// Runs `job` on the pulse thread and waits for what it sends back.
    async fn ask<T: Send + 'static>(&self, job: impl FnOnce(&Ctx, oneshot::Sender<Result<T>>) + Send + 'static) -> Result<T> {
        if !self.connected() {
            return Err(PlatformError::Other("PulseAudio connection is down".into()));
        }
        let (tx, rx) = oneshot::channel();
        let boxed: Job = Box::new(move |ctx: &Ctx| job(ctx, tx));
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).send(boxed).map_err(|_| PlatformError::Other("pulse thread gone".into()))?;
        let one: u64 = 1;
        // SAFETY: writes 8 bytes from a valid u64 to our eventfd.
        unsafe { libc::write(self.wake, (&one as *const u64).cast(), 8) };
        match tokio::time::timeout(ANSWER, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(PlatformError::Other("PulseAudio request dropped".into())),
            Err(_) => Err(PlatformError::Other("PulseAudio didn't answer".into())),
        }
    }

    /// Like `pactl -f json list <what>`: sinks, sources, sink-inputs or
    /// source-outputs.
    pub async fn list(&self, what: &str) -> Result<Vec<Value>> {
        let what = what.to_string();
        self.ask(move |ctx, tx| {
            let intro = ctx.borrow().introspect();
            let mut out = Vec::new();
            let mut tx = Some(tx);
            macro_rules! collect {
                ($call:ident, $conv:expr) => {{
                    intro.$call(move |r| match r {
                        ListResult::Item(i) => out.push($conv(i)),
                        ListResult::End => {
                            if let Some(t) = tx.take() {
                                let _ = t.send(Ok(std::mem::take(&mut out)));
                            }
                        }
                        ListResult::Error => {
                            if let Some(t) = tx.take() {
                                let _ = t.send(Err(PlatformError::Other("PulseAudio list failed".into())));
                            }
                        }
                    });
                }};
            }
            match what.as_str() {
                "sinks" => collect!(get_sink_info_list, |i: &pa::context::introspect::SinkInfo| {
                    let mut o = device(i.index, i.name.as_deref(), i.description.as_deref(), i.mute, &i.volume, &i.proplist);
                    if let Some(p) = i.active_port.as_ref().and_then(|p| p.name.as_deref()) {
                        o["active_port"] = p.into();
                    }
                    o
                }),
                "sources" => collect!(get_source_info_list, |i: &pa::context::introspect::SourceInfo| {
                    let mut o = device(i.index, i.name.as_deref(), i.description.as_deref(), i.mute, &i.volume, &i.proplist);
                    if let Some(p) = i.active_port.as_ref().and_then(|p| p.name.as_deref()) {
                        o["active_port"] = p.into();
                    }
                    o
                }),
                "sink-inputs" => collect!(get_sink_input_info_list, |i: &pa::context::introspect::SinkInputInfo| {
                    // Which output it plays on (pactl's "sink"), for routing.
                    let mut o = device(i.index, i.name.as_deref(), None, i.mute, &i.volume, &i.proplist);
                    o["sink"] = i.sink.into();
                    o
                }),
                "modules" => collect!(get_module_info_list, |i: &pa::context::introspect::ModuleInfo| {
                    json!({ "index": i.index, "name": i.name.as_deref().unwrap_or_default(), "argument": i.argument.as_deref().unwrap_or_default() })
                }),
                "source-outputs" => collect!(get_source_output_info_list, |i: &pa::context::introspect::SourceOutputInfo| {
                    // Which input it records from (pactl's "source").
                    let mut o = device(i.index, i.name.as_deref(), None, i.mute, &i.volume, &i.proplist);
                    o["source"] = i.source.into();
                    o
                }),
                other => {
                    if let Some(t) = tx.take() {
                        let _ = t.send(Err(PlatformError::Other(format!("can't list `{other}`"))));
                    }
                }
            }
        })
        .await
    }

    /// The default sink and source names.
    pub async fn defaults(&self) -> Result<(String, String)> {
        self.ask(|ctx, tx| {
            let mut tx = Some(tx);
            ctx.borrow().introspect().get_server_info(move |i| {
                if let Some(t) = tx.take() {
                    let s = |v: &Option<std::borrow::Cow<str>>| v.as_deref().unwrap_or_default().to_string();
                    let _ = t.send(Ok((s(&i.default_sink_name), s(&i.default_source_name))));
                }
            });
        })
        .await
    }

    /// `pactl set-<kind>-volume <obj> <pct>%`: every channel to `pct`.
    pub async fn set_volume(&self, kind: &str, obj: &str, pct: i32) -> Result<()> {
        let v = Volume(((pct.max(0) as f64) * Volume::NORMAL.0 as f64 / 100.0).round() as u32);
        let (kind, obj) = (kind.to_string(), obj.to_string());
        self.ask(move |ctx, tx| {
            // The channel count must match the object's: read it first.
            // (An info callback runs with the Item, then with End.)
            let tx = Rc::new(RefCell::new(Some(tx)));
            let done = move |tx: &Rc<RefCell<Option<oneshot::Sender<Result<()>>>>>, ok: bool| {
                if let Some(t) = tx.borrow_mut().take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused the volume".into())) });
                }
            };
            let scaled = move |cv: &ChannelVolumes| {
                let mut cv = *cv;
                let n = cv.len().max(1);
                cv.set(n, v);
                cv
            };
            let intro = ctx.borrow().introspect();
            let c = ctx.clone();
            match kind.as_str() {
                "sink" => {
                    let name = obj.clone();
                    let mut found = false;
                    intro.get_sink_info_by_name(&obj, move |r| match r {
                        ListResult::Item(i) => {
                            found = true;
                            let t = tx.clone();
                            c.borrow().introspect().set_sink_volume_by_name(&name, &scaled(&i.volume), Some(Box::new(move |ok| done(&t, ok))));
                        }
                        ListResult::End if found => {}
                        _ => done(&tx, false),
                    });
                }
                "source" => {
                    let name = obj.clone();
                    let mut found = false;
                    intro.get_source_info_by_name(&obj, move |r| match r {
                        ListResult::Item(i) => {
                            found = true;
                            let t = tx.clone();
                            c.borrow().introspect().set_source_volume_by_name(&name, &scaled(&i.volume), Some(Box::new(move |ok| done(&t, ok))));
                        }
                        ListResult::End if found => {}
                        _ => done(&tx, false),
                    });
                }
                "sink-input" => {
                    let Ok(idx) = obj.parse::<u32>() else { return done(&tx, false) };
                    let mut found = false;
                    intro.get_sink_input_info(idx, move |r| match r {
                        ListResult::Item(i) => {
                            found = true;
                            let t = tx.clone();
                            c.borrow().introspect().set_sink_input_volume(idx, &scaled(&i.volume), Some(Box::new(move |ok| done(&t, ok))));
                        }
                        ListResult::End if found => {}
                        _ => done(&tx, false),
                    });
                }
                _ => done(&tx, false),
            }
        })
        .await
    }

    /// `pactl set-<kind>-mute <obj> 0|1`.
    pub async fn set_mute(&self, kind: &str, obj: &str, mute: bool) -> Result<()> {
        let (kind, obj) = (kind.to_string(), obj.to_string());
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            let mut cb: Box<dyn FnMut(bool)> = Box::new(move |ok: bool| {
                if let Some(t) = tx.take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused the mute".into())) });
                }
            });
            let mut intro = ctx.borrow().introspect();
            match kind.as_str() {
                "sink" => drop(intro.set_sink_mute_by_name(&obj, mute, Some(cb))),
                "source" => drop(intro.set_source_mute_by_name(&obj, mute, Some(cb))),
                "sink-input" => match obj.parse::<u32>() {
                    Ok(i) => drop(intro.set_sink_input_mute(i, mute, Some(cb))),
                    Err(_) => cb(false),
                },
                _ => cb(false),
            }
        })
        .await
    }

    /// `pactl load-module <name> <argument>`: the new module's index.
    pub async fn load_module(&self, name: &str, argument: &str) -> Result<u32> {
        let (name, argument) = (name.to_string(), argument.to_string());
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            let what = name.clone();
            ctx.borrow().introspect().load_module(&name, &argument, move |idx| {
                if let Some(t) = tx.take() {
                    // PA_INVALID_INDEX: the server refused it.
                    let _ = t.send(if idx == u32::MAX { Err(PlatformError::Other(format!("PulseAudio couldn't load {what}"))) } else { Ok(idx) });
                }
            });
        })
        .await
    }

    /// `pactl unload-module <index>`.
    pub async fn unload_module(&self, index: u32) -> Result<()> {
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            ctx.borrow().introspect().unload_module(index, move |ok| {
                if let Some(t) = tx.take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused to unload the module".into())) });
                }
            });
        })
        .await
    }

    /// `pactl move-sink-input <index> <sink>`.
    pub async fn move_sink_input(&self, index: u32, sink: &str) -> Result<()> {
        let sink = sink.to_string();
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            let cb = move |ok: bool| {
                if let Some(t) = tx.take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused to move the stream".into())) });
                }
            };
            ctx.borrow().introspect().move_sink_input_by_name(index, &sink, Some(Box::new(cb)));
        })
        .await
    }

    /// `pactl move-source-output <index> <source>`.
    pub async fn move_source_output(&self, index: u32, source: &str) -> Result<()> {
        let source = source.to_string();
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            let cb = move |ok: bool| {
                if let Some(t) = tx.take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused to move the recording".into())) });
                }
            };
            ctx.borrow().introspect().move_source_output_by_name(index, &source, Some(Box::new(cb)));
        })
        .await
    }

    /// `pactl set-default-sink|source <name>`.
    pub async fn set_default(&self, sink: bool, name: &str) -> Result<()> {
        let name = name.to_string();
        self.ask(move |ctx, tx| {
            let mut tx = Some(tx);
            let cb = move |ok: bool| {
                if let Some(t) = tx.take() {
                    let _ = t.send(if ok { Ok(()) } else { Err(PlatformError::Other("PulseAudio refused the default device".into())) });
                }
            };
            let mut c = ctx.borrow_mut();
            if sink {
                c.set_default_sink(&name, cb);
            } else {
                c.set_default_source(&name, cb);
            }
        })
        .await
    }
}

/// One object in `pactl -f json`'s shape: what the readers look at.
fn device(index: u32, name: Option<&str>, description: Option<&str>, mute: bool, volume: &ChannelVolumes, props: &Proplist) -> Value {
    let mut vol = Map::new();
    for (n, v) in volume.get().iter().enumerate() {
        vol.insert(format!("ch{n}"), json!({ "value": v.0 }));
    }
    let mut p = Map::new();
    for k in props.iter() {
        if let Some(v) = props.get_str(&k) {
            p.insert(k, Value::String(v));
        }
    }
    let mut o = json!({ "index": index, "mute": mute, "volume": vol, "properties": p });
    if let Some(n) = name {
        o["name"] = n.into();
    }
    if let Some(d) = description {
        o["description"] = d.into();
    }
    o
}

/// The pulse thread: connect, serve jobs and events, reconnect when the
/// server goes away (PipeWire restarts).
fn run(jobs: std_mpsc::Receiver<Job>, wake: i32, shared: Arc<Shared>, first: std_mpsc::Sender<bool>) {
    let mut first = Some(first);
    loop {
        let ok = serve(&jobs, wake, &shared, &mut first);
        shared.connected.store(false, Ordering::Relaxed);
        if let Some(f) = first.take() {
            let _ = f.send(false);
        }
        // Refuse what was queued meanwhile: dropping a job drops its
        // answer channel, so the caller falls back at once.
        while jobs.try_recv().is_ok() {}
        if !ok {
            debug!("PulseAudio connection lost; retrying");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// One connection's life. False if it failed or dropped.
fn serve(jobs: &std_mpsc::Receiver<Job>, wake: i32, shared: &Arc<Shared>, first: &mut Option<std_mpsc::Sender<bool>>) -> bool {
    let Some(mut ml) = Mainloop::new() else { return false };
    let Some(mut props) = Proplist::new() else { return false };
    let _ = props.set_str(pa::proplist::properties::APPLICATION_NAME, "Mira");
    let Some(ctx) = Context::new_with_proplist(&ml, "Mira", &props) else { return false };
    let ctx: Ctx = Rc::new(RefCell::new(ctx));
    if ctx.borrow_mut().connect(None, FlagSet::NOAUTOSPAWN, None).is_err() {
        return false;
    }
    loop {
        match ml.iterate(true) {
            IterateResult::Success(_) => {}
            _ => return false,
        }
        match ctx.borrow().get_state() {
            State::Ready => break,
            State::Failed | State::Terminated => return false,
            _ => {}
        }
    }
    {
        let sh = shared.clone();
        ctx.borrow_mut().set_subscribe_callback(Some(Box::new(move |fac, op, _| {
            let bits = match fac {
                Some(Facility::Sink) => SINKS,
                Some(Facility::Source) => SOURCES,
                Some(Facility::SinkInput) => SINK_INPUTS,
                Some(Facility::SourceOutput) => SOURCE_OUTPUTS,
                Some(Facility::Server) => SERVER,
                _ => 0,
            };
            // A device coming or going can move the default with it.
            let moved = matches!(op, Some(SubOp::New | SubOp::Removed)) && bits & (SINKS | SOURCES) != 0;
            let bits = bits | if moved { SERVER } else { 0 };
            if bits != 0 {
                sh.dirty.fetch_or(bits, Ordering::AcqRel);
                sh.changed.notify_one();
            }
        })));
    }
    let mask = InterestMaskSet::SINK | InterestMaskSet::SOURCE | InterestMaskSet::SINK_INPUT | InterestMaskSet::SOURCE_OUTPUT | InterestMaskSet::SERVER;
    ctx.borrow_mut().subscribe(mask, |_| {});
    // The eventfd: its callback just empties it; jobs run after iterate.
    let _io = ml.new_io_event(
        wake,
        IoFlags::INPUT,
        Box::new(move |_, fd, _| {
            let mut n = 0u64;
            // SAFETY: reads 8 bytes into a valid u64 from our eventfd.
            unsafe { libc::read(fd, (&mut n as *mut u64).cast(), 8) };
        }),
    );
    shared.connected.store(true, Ordering::Relaxed);
    // (Re)connected: everything may have changed.
    shared.dirty.fetch_or(ALL, Ordering::AcqRel);
    shared.changed.notify_one();
    if let Some(f) = first.take() {
        let _ = f.send(true);
    }
    info!("audio: native PulseAudio connection");
    loop {
        while let Ok(job) = jobs.try_recv() {
            job(&ctx);
        }
        match ml.iterate(true) {
            IterateResult::Success(_) => {}
            _ => return false,
        }
        if matches!(ctx.borrow().get_state(), State::Failed | State::Terminated) {
            return false;
        }
    }
}
