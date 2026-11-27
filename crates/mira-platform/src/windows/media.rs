//! Global System Media Transport Controls (the Windows media overlay).

use crate::{PlatformError, Result};
use ::windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use ::windows::Storage::Streams::DataReader;
use mira_proto::{MediaCmd, NowPlaying};
use std::collections::HashMap;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, watch};

type Reply = oneshot::Sender<Result<()>>;

pub struct Gsmtc {
    state: watch::Receiver<Option<NowPlaying>>,
    cmd: std_mpsc::Sender<(MediaCmd, Reply)>,
    art: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Gsmtc {
    pub async fn start() -> Result<Self> {
        let (tx, rx) = watch::channel(None);
        let (cmd_tx, cmd_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let art = Arc::new(Mutex::new(HashMap::new()));
        let art2 = art.clone();
        super::com_thread("mira-media", move || run(tx, cmd_rx, ready_tx, art2));
        ready_rx
            .await
            .map_err(|_| PlatformError::Other("media thread died".into()))??;
        Ok(Self {
            state: rx,
            cmd: cmd_tx,
            art,
        })
    }

    pub fn now_playing(&self) -> watch::Receiver<Option<NowPlaying>> {
        self.state.clone()
    }

    pub async fn control(&self, cmd: MediaCmd) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send((cmd, tx));
        rx.await
            .map_err(|_| PlatformError::Other("media thread died".into()))?
    }

    /// Player switching isn't wired on Windows yet: the system picks.
    pub fn players(&self) -> (Vec<mira_proto::PlayerInfo>, String) {
        (Vec::new(), String::new())
    }

    pub fn select(&self, _id: &str) {}

    pub fn art(&self, key: &str) -> Option<Vec<u8>> {
        self.art.lock().unwrap().get(key).cloned()
    }
}

fn run(
    tx: watch::Sender<Option<NowPlaying>>,
    cmds: std_mpsc::Receiver<(MediaCmd, Reply)>,
    ready: oneshot::Sender<Result<()>>,
    art: Arc<Mutex<HashMap<String, Vec<u8>>>>,
) {
    let mgr = match Manager::RequestAsync().and_then(|op| op.join()) {
        Ok(m) => m,
        Err(e) => {
            let _ = ready.send(Err(e.into()));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    loop {
        let np = mgr
            .GetCurrentSession()
            .ok()
            .and_then(|s| read(&s, &art).ok());
        tx.send_if_modified(|cur| {
            let changed = *cur != np;
            *cur = np;
            changed
        });
        match cmds.recv_timeout(Duration::from_millis(700)) {
            Ok((cmd, reply)) => {
                let res = match mgr.GetCurrentSession() {
                    Ok(s) => control(&s, cmd),
                    Err(_) => Err(PlatformError::Other("no media session".into())),
                };
                let _ = reply.send(res);
                std::thread::sleep(Duration::from_millis(120)); // let the app update
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn control(s: &Session, cmd: MediaCmd) -> Result<()> {
    let ok = match cmd {
        MediaCmd::PlayPause => s.TryTogglePlayPauseAsync()?.join()?,
        MediaCmd::Play => s.TryPlayAsync()?.join()?,
        MediaCmd::Pause => s.TryPauseAsync()?.join()?,
        MediaCmd::Next => s.TrySkipNextAsync()?.join()?,
        MediaCmd::Previous => s.TrySkipPreviousAsync()?.join()?,
        MediaCmd::Seek(ms) => s
            .TryChangePlaybackPositionAsync(ms as i64 * 10_000)?
            .join()?,
    };
    if ok {
        Ok(())
    } else {
        Err(PlatformError::Other("player refused the command".into()))
    }
}

fn read(s: &Session, art: &Mutex<HashMap<String, Vec<u8>>>) -> Result<NowPlaying> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let pb = s.GetPlaybackInfo()?;
    let tl = s.GetTimelineProperties()?;
    let playing = pb.PlaybackStatus()? == Status::Playing;
    let can_seek = pb
        .Controls()
        .and_then(|c| c.IsPlaybackPositionEnabled())
        .unwrap_or(false);

    let title = props.Title()?.to_string();
    let artist = props.Artist()?.to_string();
    let album = props.AlbumTitle()?.to_string();

    // Timeline position is only updated on events; extrapolate while playing.
    let ticks_to_ms = |t: i64| (t.max(0) / 10_000) as u64;
    let mut pos = ticks_to_ms(tl.Position()?.Duration);
    // DateTime is 100 ns ticks since 1601-01-01 (UTC).
    if playing && let Ok(updated) = tl.LastUpdatedTime() {
        pos += ticks_to_ms(filetime_now() - updated.UniversalTime);
    }
    let end = ticks_to_ms(tl.EndTime()?.Duration);

    let key = format!(
        "gsmtc:{:x}",
        fxhash(&format!("{title}\u{1}{artist}\u{1}{album}"))
    );
    let has_art = art.lock().unwrap().contains_key(&key);
    let art_key = if has_art {
        Some(key)
    } else {
        thumbnail(&props).ok().map(|bytes| {
            let mut a = art.lock().unwrap();
            if a.len() > 32 {
                a.clear();
            }
            a.insert(key.clone(), bytes);
            key
        })
    };

    let app = s.SourceAppUserModelId()?.to_string();
    let player = app
        .rsplit(['!', '\\'])
        .next()
        .unwrap_or(&app)
        .trim_end_matches(".exe")
        .to_ascii_lowercase();
    Ok(NowPlaying {
        player,
        title,
        artist,
        album,
        playing,
        position_ms: Some(if end > 0 { pos.min(end) } else { pos }),
        length_ms: (end > 0).then_some(end),
        can_seek,
        art_key,
    })
}

fn thumbnail(
    props: &::windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Result<Vec<u8>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()? as u32;
    if size == 0 || size > 4 * 1024 * 1024 {
        return Err(PlatformError::Other("no thumbnail".into()));
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    reader.LoadAsync(size)?.join()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}

fn filetime_now() -> i64 {
    const EPOCH_DIFF_S: i64 = 11_644_473_600; // 1601 -> 1970
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs() as i64 + EPOCH_DIFF_S) * 10_000_000 + d.subsec_nanos() as i64 / 100
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}
