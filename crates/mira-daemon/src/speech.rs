//! Speech to text on this PC, for phones without an on-device recogniser:
//! the phone records, the PC writes it down with whisper.cpp's
//! `whisper-cli`, the phone shows the text to check before anything is
//! sent. Nothing leaves the PC. The sound is in a file only its user can
//! read while whisper reads it, then deleted.
//!
//! Needs `whisper-cli` (whisper.cpp) and a speech model, which Mira
//! downloads only when asked (Admin → Integrations).

use mira_proto::ServerMsg;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::{Semaphore, watch};

/// Longest recording; the rest isn't kept.
const MAX_SECS: usize = 120;
/// Shorter than this isn't speech.
const MIN_MS: usize = 300;
const TIME_LIMIT: Duration = Duration::from_secs(90);

pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    file: &'static str,
    size: u64,
    sha256: &'static str,
}

/// whisper.cpp's own models (MIT), many languages. The checksum is the
/// file's here: a changed file isn't used.
pub const MODELS: [Model; 2] = [
    Model {
        id: "base",
        name: "Fast",
        file: "ggml-base-q5_1.bin",
        size: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    },
    Model {
        id: "small",
        name: "More accurate",
        file: "ggml-small-q5_1.bin",
        size: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    },
];
const SOURCE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// Can this PC write down speech; if not, why (words for the user).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Ready {
    pub ready: bool,
    pub why: String,
}

impl Ready {
    pub fn msg(&self) -> ServerMsg {
        ServerMsg::Speech { ready: self.ready, why: self.why.clone() }
    }
}

pub struct Speech {
    dir: PathBuf,
    pub state: watch::Sender<Ready>,
    /// Percent of a download that's on.
    download: Mutex<Option<u8>>,
    error: Mutex<String>,
    /// One at a time: it takes every core.
    turn: Semaphore,
}

/// A recording coming in from a phone.
pub struct Take {
    pub id: u32,
    rate: u32,
    pcm: Vec<u8>,
}

impl Take {
    pub fn new(id: u32, rate: u32) -> Option<Self> {
        (8000..=48000).contains(&rate).then(|| Self { id, rate, pcm: Vec::new() })
    }

    pub fn push(&mut self, b: &[u8]) {
        let room = (self.rate as usize * 2 * MAX_SECS).saturating_sub(self.pcm.len());
        self.pcm.extend_from_slice(&b[..b.len().min(room) & !1]);
    }

    fn wav(&self) -> Vec<u8> {
        let n = self.pcm.len() as u32;
        let mut w = Vec::with_capacity(44 + self.pcm.len());
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + n).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&self.rate.to_le_bytes());
        w.extend_from_slice(&(self.rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&n.to_le_bytes());
        w.extend_from_slice(&self.pcm);
        w
    }

    fn too_short(&self) -> bool {
        self.pcm.len() < self.rate as usize * 2 * MIN_MS / 1000
    }
}

/// whisper's words for sounds that aren't speech ("[BLANK_AUDIO]",
/// "(music)") out, lines joined.
fn clean(out: &str) -> String {
    let mut s = String::new();
    let mut depth = 0u32;
    for c in out.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            c if depth == 0 => s.push(c),
            _ => {}
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Gone(PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_private(path: &Path, b: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(b)
}

impl Speech {
    /// `dir`: where the models are kept.
    pub fn new(dir: PathBuf) -> Self {
        let s = Self {
            dir,
            state: watch::Sender::new(Ready::default()),
            download: Mutex::default(),
            error: Mutex::default(),
            turn: Semaphore::new(1),
        };
        s.look();
        s
    }

    pub fn default_dir() -> PathBuf {
        directories::ProjectDirs::from("", "", "mira").map(|d| d.data_local_dir().join("speech")).unwrap_or_else(|| "mira-speech".into())
    }

    /// The model in use: the most accurate one that's here.
    fn model(&self) -> Option<(&'static Model, PathBuf)> {
        MODELS.iter().rev().map(|m| (m, self.dir.join(m.file))).find(|(m, p)| std::fs::metadata(p).is_ok_and(|d| d.len() == m.size))
    }

    /// Looks again at what's installed.
    pub fn look(&self) {
        let why = if !mira_platform::desktop::which("whisper-cli") {
            "This PC needs whisper.cpp for that (its whisper-cli)"
        } else if self.model().is_none() {
            "Get a speech model first: on the PC, Mira → Integrations → Voice typing"
        } else {
            ""
        };
        let new = Ready { ready: why.is_empty(), why: why.into() };
        self.state.send_if_modified(|r| {
            let changed = *r != new;
            *r = new;
            changed
        });
    }

    /// The answer for the phone.
    pub async fn write_down(&self, take: Take) -> ServerMsg {
        let id = take.id;
        match self.run(take).await {
            Ok(text) => ServerMsg::Dictated { id, ok: true, text },
            Err(e) => ServerMsg::Dictated { id, ok: false, text: e },
        }
    }

    async fn run(&self, take: Take) -> Result<String, String> {
        const NOTHING: &str = "Didn't catch any words";
        if take.too_short() {
            return Err(NOTHING.into());
        }
        let _turn = self.turn.acquire().await.map_err(|e| e.to_string())?;
        self.look();
        let Some((_, model)) = self.model().filter(|_| self.state.borrow().ready) else {
            return Err(self.state.borrow().why.clone());
        };
        let wav = self.dir.join(format!("take-{}.wav", crate::auth::nonce()));
        let failed = |e: String| {
            tracing::warn!("speech to text: {e}");
            "The PC couldn't write that down".to_string()
        };
        let _gone = Gone(wav.clone());
        write_private(&wav, &take.wav()).map_err(|e| failed(e.to_string()))?;
        drop(take);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().div_ceil(2)).clamp(1, 8);
        let mut cmd = tokio::process::Command::new("whisper-cli");
        cmd.args(["-l", "auto", "-nt", "-np", "-sns", "-t", &threads.to_string(), "-m"]).arg(&model).arg("-f").arg(&wav);
        cmd.stdin(std::process::Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(TIME_LIMIT, cmd.output())
            .await
            .map_err(|_| failed("took too long".into()))?
            .map_err(|e| failed(e.to_string()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(failed(format!("{}: {}", out.status, err.lines().last().unwrap_or(""))));
        }
        let text = clean(&String::from_utf8_lossy(&out.stdout));
        if text.is_empty() { Err(NOTHING.into()) } else { Ok(text) }
    }

    /// For Admin.
    pub fn status(&self) -> serde_json::Value {
        self.look();
        let r = self.state.borrow().clone();
        serde_json::json!({
            "tool": mira_platform::desktop::which("whisper-cli"),
            "ready": r.ready,
            "model": self.model().map(|(m, _)| m.id),
            "models": MODELS.iter().map(|m| serde_json::json!({ "id": m.id, "name": m.name, "mb": m.size / 1_000_000 })).collect::<Vec<_>>(),
            "downloading": *self.download.lock().unwrap(),
            "error": *self.error.lock().unwrap(),
        })
    }

    /// Gets the model `id` (the user asked for it in Admin).
    pub async fn get(&self, http: &crate::net::Net, id: &str) {
        let Some(m) = MODELS.iter().find(|m| m.id == id) else { return };
        {
            let mut d = self.download.lock().unwrap();
            if d.is_some() {
                return;
            }
            *d = Some(0);
        }
        self.error.lock().unwrap().clear();
        let part = self.dir.join(format!("{}.part", m.file));
        let r = self.fetch(http, &format!("{SOURCE}{}", m.file), m, &part).await;
        let _ = std::fs::remove_file(&part);
        if let Err(e) = r {
            tracing::warn!("speech model: {}", crate::net::explain(&e));
            *self.error.lock().unwrap() = format!("The download didn't work: {}", crate::net::explain(&e));
        }
        *self.download.lock().unwrap() = None;
        self.look();
    }

    async fn fetch(&self, http: &crate::net::Net, url: &str, m: &Model, part: &Path) -> anyhow::Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(&self.dir)?;
        let mut f = std::fs::File::create(part)?;
        let mut r = http.get(url).timeout(Duration::from_secs(1800)).send().await?.error_for_status()?;
        let (mut n, mut sum) = (0u64, Sha256::new());
        while let Some(b) = r.chunk().await? {
            n += b.len() as u64;
            anyhow::ensure!(n <= m.size, "bigger than it should be");
            sum.update(&b);
            f.write_all(&b)?;
            *self.download.lock().unwrap() = Some((n * 100 / m.size) as u8);
        }
        let got: String = sum.finalize().iter().map(|x| format!("{x:02x}")).collect();
        anyhow::ensure!(got == m.sha256, "not the file it should be");
        f.sync_all()?;
        drop(f);
        std::fs::rename(part, self.dir.join(m.file))?;
        Ok(())
    }

    /// Deletes the models Mira downloaded.
    pub fn remove(&self) {
        for m in &MODELS {
            let _ = std::fs::remove_file(self.dir.join(m.file));
        }
        self.look();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings() {
        assert!(Take::new(1, 1).is_none());
        let mut t = Take::new(1, 16000).unwrap();
        t.push(&[1; 100]);
        assert!(t.too_short());
        t.push(&[1; 32001]);
        assert!(!t.too_short());
        let w = t.wav();
        assert_eq!(w.len(), 44 + 32100, "whole samples only");
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 32100);
        for _ in 0..200 {
            t.push(&[0; 32000]);
        }
        assert_eq!(t.pcm.len(), 16000 * 2 * MAX_SECS);
    }

    #[test]
    fn only_words_are_kept() {
        assert_eq!(clean("\n Run the tests\n and fix them.\n"), "Run the tests and fix them.");
        assert_eq!(clean(" [BLANK_AUDIO]\n"), "");
        assert_eq!(clean("(music) Hello [noise] there :)"), "Hello there :)");
    }

    #[tokio::test]
    async fn says_why_it_cant() {
        let dir = std::env::temp_dir().join(format!("mira-speech-{}", std::process::id()));
        let s = Speech::new(dir);
        assert!(!s.state.borrow().ready && !s.state.borrow().why.is_empty());
        let mut t = Take::new(3, 16000).unwrap();
        t.push(&[1; 32000]);
        let ServerMsg::Dictated { id: 3, ok: false, text } = s.write_down(t).await else { panic!() };
        assert!(!text.is_empty());
    }

    /// `MIRA_SPEECH_DIR=<models> MIRA_SPEECH_WAV=<16 kHz mono wav> cargo test -p mira-daemon really_writes -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn really_writes_down_speech() {
        let s = Speech::new(std::env::var_os("MIRA_SPEECH_DIR").unwrap().into());
        let wav = std::fs::read(std::env::var_os("MIRA_SPEECH_WAV").unwrap()).unwrap();
        let mut t = Take::new(1, 16000).unwrap();
        t.push(&wav[44..]);
        println!("{:?}", s.write_down(t).await);
        assert!(std::fs::read_dir(&s.dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".wav")));
    }
}
