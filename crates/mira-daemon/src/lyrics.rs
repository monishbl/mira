//! Where lyrics come from, local first even when online: the player's own
//! (Cider), then a `.lrc` beside the song or lyrics embedded in it, and only
//! then LRCLIB on the internet (never with the offline switch on).

use mira_proto::LyricLine;
use std::future::Future;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Cider,
    Local,
    Lrclib,
}

/// The sources worth asking, best first.
pub fn order(cider: bool, local_file: bool, offline: bool) -> Vec<Source> {
    let mut v = Vec::new();
    if cider {
        v.push(Source::Cider);
    }
    if local_file {
        v.push(Source::Local);
    }
    if !offline {
        v.push(Source::Lrclib);
    }
    v
}

/// Asks each source in turn; the first with any lines wins.
pub async fn first<F, Fut>(order: &[Source], mut get: F) -> Option<(Source, bool, Vec<LyricLine>)>
where
    F: FnMut(Source) -> Fut,
    Fut: Future<Output = Option<(bool, Vec<LyricLine>)>>,
{
    for &s in order {
        if let Some((synced, lines)) = get(s).await
            && lines.iter().any(|l| !l.text.is_empty())
        {
            return Some((s, synced, lines));
        }
    }
    None
}

/// LRC text if it has time stamps, else plain lines.
pub fn from_text(s: &str) -> (bool, Vec<LyricLine>) {
    let lrc = parse_lrc(s);
    if !lrc.is_empty() {
        return (true, lrc);
    }
    let lines: Vec<LyricLine> = s.lines().map(|l| LyricLine { ms: 0, text: l.trim().to_string() }).collect();
    let n = lines.iter().rposition(|l| !l.text.is_empty()).map_or(0, |i| i + 1);
    (false, lines.into_iter().take(n).collect())
}

/// "[01:23.45] text" → (83450 ms, "text"). A line may carry several stamps
/// ("[00:10.00][01:10.00] chorus"); tags like "[ar:…]" are skipped.
pub fn parse_lrc(s: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in s.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some((stamp, after)) = r.split_once(']') else { break };
            let Some((m, sec)) = stamp.split_once(':') else { break };
            let (Ok(m), Ok(sec)) = (m.trim().parse::<u64>(), sec.trim().parse::<f64>()) else { break };
            stamps.push(m * 60_000 + (sec * 1000.0).round() as u64);
            rest = after;
        }
        for ms in stamps {
            out.push(LyricLine { ms, text: rest.trim().to_string() });
        }
    }
    out.sort_by_key(|l| l.ms);
    out
}

/// A local audio file from an MPRIS `xesam:url`.
pub fn file_of(url: &str) -> Option<PathBuf> {
    let p = url.strip_prefix("file://")?;
    // file://localhost/… is legal too.
    let p = p.strip_prefix("localhost").unwrap_or(p);
    let p = mira_platform::media::percent_decode(p);
    #[cfg(windows)]
    let p = p.trim_start_matches('/').to_string();
    Some(PathBuf::from(p))
}

/// Lyrics for a local song: `Song.lrc` beside `Song.flac`, else tags inside.
pub fn local(audio: &Path) -> Option<(bool, Vec<LyricLine>)> {
    for ext in ["lrc", "LRC", "txt"] {
        if let Ok(t) = std::fs::read_to_string(audio.with_extension(ext)) {
            let r = from_text(&t);
            if !r.1.is_empty() && (ext != "txt" || r.0) {
                return Some(r);
            }
        }
    }
    let ext = audio.extension()?.to_str()?.to_ascii_lowercase();
    // Tags sit at the start (ID3, FLAC, Ogg); MP4 may keep them at the end.
    let limit: u64 = if matches!(ext.as_str(), "m4a" | "mp4" | "m4b" | "aac" | "alac") { 256 << 20 } else { 16 << 20 };
    let mut b = Vec::new();
    use std::io::Read;
    std::fs::File::open(audio).ok()?.take(limit).read_to_end(&mut b).ok()?;
    embedded(&b)
}

/// Lyrics embedded in an audio file's bytes (ID3v2 SYLT/USLT, FLAC or Ogg
/// LYRICS / UNSYNCEDLYRICS comments, MP4 ©lyr).
pub fn embedded(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let found = if b.starts_with(b"ID3") {
        id3(b)
    } else if b.starts_with(b"fLaC") {
        flac(b)
    } else if b.starts_with(b"OggS") {
        ogg(b)
    } else if b.get(4..8) == Some(b"ftyp") {
        mp4(b)
    } else {
        None
    };
    found.filter(|(_, l)| !l.is_empty())
}

// ---- ID3v2 --------------------------------------------------------------------------------

fn syncsafe(b: &[u8]) -> usize {
    b.iter().take(4).fold(0, |a, &x| (a << 7) | (x & 0x7f) as usize)
}

fn be32(b: &[u8]) -> usize {
    b.iter().take(4).fold(0, |a, &x| (a << 8) | x as usize)
}

/// Text in an ID3 encoding, up to its terminator; returns (text, bytes used).
fn id3_text(enc: u8, b: &[u8], terminated: bool) -> (String, usize) {
    let wide = enc == 1 || enc == 2;
    let end = if !terminated {
        b.len()
    } else if wide {
        (0..b.len() / 2).map(|i| i * 2).find(|&i| b[i] == 0 && b[i + 1] == 0).unwrap_or(b.len())
    } else {
        b.iter().position(|&x| x == 0).unwrap_or(b.len())
    };
    let raw = &b[..end];
    let used = (end + if terminated { if wide { 2 } else { 1 } } else { 0 }).min(b.len());
    let s = match enc {
        0 => raw.iter().map(|&c| c as char).collect(),
        1 | 2 => {
            let (mut be, mut r) = (enc == 2, raw);
            if r.starts_with(&[0xff, 0xfe]) {
                (be, r) = (false, &r[2..]);
            } else if r.starts_with(&[0xfe, 0xff]) {
                (be, r) = (true, &r[2..]);
            }
            let u: Vec<u16> = r.chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
            String::from_utf16_lossy(&u)
        }
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    (s, used)
}

fn id3(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let ver = *b.get(3)?;
    let flags = *b.get(5)?;
    let end = (10 + syncsafe(b.get(6..10)?)).min(b.len());
    let mut i = 10;
    if flags & 0x40 != 0 {
        // Extended header: v4 counts itself in a syncsafe size, v3 doesn't.
        let n = if ver >= 4 { syncsafe(b.get(10..14)?) } else { be32(b.get(10..14)?) + 4 };
        i += n;
    }
    let mut uslt = None;
    while i + 10 <= end {
        let id = &b[i..i + 4];
        if id[0] == 0 {
            break; // padding
        }
        let size = if ver >= 4 { syncsafe(&b[i + 4..i + 8]) } else { be32(&b[i + 4..i + 8]) };
        let body = b.get(i + 10..(i + 10 + size).min(end))?;
        i += 10 + size;
        match id {
            b"SYLT" if body.len() > 6 => {
                let enc = body[0];
                let stamp_ms = body[4] == 2;
                let (_, used) = id3_text(enc, &body[6..], true);
                let mut j = 6 + used;
                let mut lines = Vec::new();
                while j < body.len() {
                    let (text, used) = id3_text(enc, &body[j..], true);
                    j += used;
                    let Some(t) = body.get(j..j + 4) else { break };
                    j += 4;
                    // MPEG frame stamps can't be turned into time without the
                    // stream; those lines stay unsynced.
                    let ms = if stamp_ms { be32(t) as u64 } else { 0 };
                    lines.push(LyricLine { ms, text: text.trim_matches(['\r', '\n']).trim().to_string() });
                }
                if !lines.is_empty() {
                    return Some((stamp_ms, lines));
                }
            }
            b"USLT" if body.len() > 4 && uslt.is_none() => {
                let enc = body[0];
                let (_, used) = id3_text(enc, &body[4..], true);
                let (text, _) = id3_text(enc, &body[4 + used..], false);
                uslt = Some(from_text(&text));
            }
            _ => {}
        }
    }
    uslt
}

// ---- Vorbis comments (FLAC, Ogg) ----------------------------------------------------------

fn le32(b: &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize)
}

/// A Vorbis comment block: picks LYRICS, else UNSYNCEDLYRICS.
fn vorbis_comments(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let vendor = le32(b)?;
    let mut i = 4 + vendor;
    let n = le32(b.get(i..)?)?;
    i += 4;
    let (mut synced, mut plain) = (None, None);
    for _ in 0..n {
        let len = le32(b.get(i..)?)?;
        let c = String::from_utf8_lossy(b.get(i + 4..i + 4 + len)?);
        i += 4 + len;
        if let Some((k, v)) = c.split_once('=') {
            match k.to_ascii_uppercase().as_str() {
                "LYRICS" | "SYNCEDLYRICS" => synced = synced.or(Some(v.to_string())),
                "UNSYNCEDLYRICS" | "UNSYNCED LYRICS" => plain = plain.or(Some(v.to_string())),
                _ => {}
            }
        }
    }
    synced.or(plain).map(|t| from_text(&t))
}

fn flac(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let mut i = 4;
    loop {
        let h = b.get(i..i + 4)?;
        let (last, kind, len) = (h[0] & 0x80 != 0, h[0] & 0x7f, be32(&[0, h[1], h[2], h[3]]));
        if kind == 4 {
            return vorbis_comments(b.get(i + 4..i + 4 + len)?);
        }
        if last {
            return None;
        }
        i += 4 + len;
    }
}

/// The second packet of the first Ogg stream (its comment header),
/// gathered across pages.
fn ogg(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let (mut i, mut packet, mut n) = (0, Vec::new(), 0);
    while n < 2 {
        let h = b.get(i..i + 27)?;
        if &h[..4] != b"OggS" {
            return None;
        }
        let segs = h[26] as usize;
        let table = b.get(i + 27..i + 27 + segs)?;
        let mut j = i + 27 + segs;
        for &l in table {
            if n == 1 {
                packet.extend_from_slice(b.get(j..j + l as usize)?);
            }
            j += l as usize;
            if l < 255 {
                n += 1;
                if n == 2 {
                    break;
                }
            }
        }
        i = j;
    }
    let body = if let Some(r) = packet.strip_prefix(b"\x03vorbis") {
        r
    } else {
        packet.strip_prefix(b"OpusTags")?
    };
    vorbis_comments(body)
}

// ---- MP4 ----------------------------------------------------------------------------------

/// The body of the first child atom `name` among `b`'s atoms.
fn atom<'a>(b: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut i = 0;
    while i + 8 <= b.len() {
        let mut size = be32(&b[i..i + 4]);
        let mut head = 8;
        if size == 1 {
            size = u64::from_be_bytes(b.get(i + 8..i + 16)?.try_into().ok()?) as usize;
            head = 16;
        } else if size == 0 {
            size = b.len() - i;
        }
        if size < head {
            return None;
        }
        if &b[i + 4..i + 8] == name {
            return b.get(i + head..(i + size).min(b.len()));
        }
        i += size;
    }
    None
}

fn mp4(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    let meta = atom(atom(atom(b, b"moov")?, b"udta")?, b"meta")?;
    // `meta` is a full atom: version and flags come first.
    let lyr = atom(atom(meta.get(4..)?, b"ilst")?, b"\xa9lyr")?;
    let data = atom(lyr, b"data")?;
    Some(from_text(&String::from_utf8_lossy(data.get(8..)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(l: &[LyricLine]) -> Vec<&str> {
        l.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn lrc() {
        let l = parse_lrc("[ar:Someone]\n[00:12.30] Hello\n[01:02.00]World\nnot a line\n[00:05.00][00:40.00] Again");
        assert_eq!(texts(&l), ["Again", "Hello", "Again", "World"]);
        assert_eq!((l[1].ms, l[3].ms), (12_300, 62_000));
    }

    /// Local first: Cider, then the file, then LRCLIB, which offline never
    /// gets asked.
    #[tokio::test]
    async fn sources_go_local_first() {
        use std::sync::Mutex;
        assert_eq!(order(true, true, false), [Source::Cider, Source::Local, Source::Lrclib]);
        assert_eq!(order(false, true, true), [Source::Local]);
        assert_eq!(order(true, false, true), [Source::Cider]);

        let line = |t: &str| vec![LyricLine { ms: 0, text: t.into() }];
        let asked = Mutex::new(Vec::new());
        let got = first(&order(true, true, false), |s| {
            asked.lock().unwrap().push(s);
            let r = match s {
                Source::Cider => None,                       // nothing from Cider
                Source::Local => Some((true, line("local"))), // the .lrc
                Source::Lrclib => Some((true, line("web"))),
            };
            async move { r }
        })
        .await
        .unwrap();
        assert_eq!((got.0, texts(&got.2)), (Source::Local, vec!["local"]));
        assert_eq!(*asked.lock().unwrap(), [Source::Cider, Source::Local]); // LRCLIB never asked

        // Empty answers fall through; offline, nothing reaches LRCLIB.
        asked.lock().unwrap().clear();
        let got = first(&order(true, true, true), |s| {
            asked.lock().unwrap().push(s);
            async move { Some((false, vec![LyricLine { ms: 0, text: String::new() }])) }
        })
        .await;
        assert!(got.is_none());
        assert!(!asked.lock().unwrap().contains(&Source::Lrclib));
    }

    #[test]
    fn sidecar_lrc_beside_the_song() {
        let d = std::env::temp_dir().join(format!("mira-lyrics-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let song = d.join("My Song.flac");
        std::fs::write(&song, b"fLaC\x80\0\0\0").unwrap();
        assert!(local(&song).is_none());
        std::fs::write(d.join("My Song.lrc"), "[00:01.00] one\n[00:02.50] two\n").unwrap();
        let (synced, l) = local(&song).unwrap();
        assert!(synced);
        assert_eq!((texts(&l), l[1].ms), (vec!["one", "two"], 2_500));
        assert_eq!(file_of("file:///x/My%20Song.flac").as_deref(), Some(Path::new("/x/My Song.flac")));
        let _ = std::fs::remove_dir_all(d);
    }

    fn id3_tag(frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, f) in frames {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(f.len() as u32).to_be_bytes());
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(f);
        }
        let n = body.len();
        let mut b = b"ID3\x03\0\0".to_vec();
        b.extend([(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
        b.extend(body);
        b
    }

    #[test]
    fn id3_uslt_and_sylt() {
        let mut uslt = vec![3];
        uslt.extend(b"eng\0[00:03.00] Sung\nplain");
        let (synced, l) = embedded(&id3_tag(&[(b"USLT", uslt)])).unwrap();
        assert!(synced);
        assert_eq!(texts(&l), ["Sung"]);

        let mut uslt16 = vec![1];
        uslt16.extend(b"eng");
        uslt16.extend([0xff, 0xfe, 0, 0]); // empty descriptor
        uslt16.extend([0xff, 0xfe]);
        for c in "Line one\nLine two".encode_utf16() {
            uslt16.extend(c.to_le_bytes());
        }
        let (synced, l) = embedded(&id3_tag(&[(b"USLT", uslt16)])).unwrap();
        assert!(!synced);
        assert_eq!(texts(&l), ["Line one", "Line two"]);

        let mut sylt = vec![3];
        sylt.extend(b"eng\x02\x01\0");
        sylt.extend(b"Hi\0");
        sylt.extend(1500u32.to_be_bytes());
        sylt.extend(b"There\0");
        sylt.extend(4000u32.to_be_bytes());
        let (synced, l) = embedded(&id3_tag(&[(b"TIT2", b"\x03T".to_vec()), (b"SYLT", sylt)])).unwrap();
        assert!(synced);
        assert_eq!((texts(&l), l[1].ms), (vec!["Hi", "There"], 4000));
    }

    fn comments(c: &[&str]) -> Vec<u8> {
        let mut b = 3u32.to_le_bytes().to_vec();
        b.extend(b"abc");
        b.extend((c.len() as u32).to_le_bytes());
        for s in c {
            b.extend((s.len() as u32).to_le_bytes());
            b.extend(s.as_bytes());
        }
        b
    }

    #[test]
    fn flac_and_ogg_comments() {
        let vc = comments(&["TITLE=x", "UNSYNCEDLYRICS=la la", "LYRICS=[00:01.00]la"]);
        let mut f = b"fLaC".to_vec();
        f.extend([0x00, 0, 0, 2, 0xaa, 0xbb]); // STREAMINFO-ish block
        f.push(0x84);
        f.extend(&(vc.len() as u32).to_be_bytes()[1..]);
        f.extend(&vc);
        let (synced, l) = embedded(&f).unwrap();
        assert!(synced && texts(&l) == ["la"]);

        // Opus: ident packet on page 1, tags split across pages 2 and 3.
        let mut tags = b"OpusTags".to_vec();
        tags.extend(comments(&["unsyncedlyrics=Hello\nWorld"]));
        let page = |segs: &[u8], data: &[u8]| {
            let mut p = b"OggS".to_vec();
            p.extend([0u8; 22]);
            p.push(segs.len() as u8);
            p.extend(segs);
            p.extend(data);
            p
        };
        // Padded past one page so the packet must be stitched together.
        let pad: Vec<u8> = tags.iter().copied().chain(std::iter::repeat_n(0, 300)).collect();
        let mut o2 = page(&[19], &[0u8; 19]);
        o2.extend(page(&[255], &pad[..255]));
        o2.extend(page(&[(pad.len() - 255) as u8], &pad[255..]));
        let (synced, l) = embedded(&o2).unwrap();
        assert!(!synced);
        assert_eq!(texts(&l), ["Hello", "World"]);
    }

    #[test]
    fn mp4_lyr_atom() {
        let a = |name: &[u8], body: &[u8]| {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend(name);
            v.extend(body);
            v
        };
        let data = a(b"data", &[&[0u8, 0, 0, 1, 0, 0, 0, 0][..], b"[00:02.00]Hey"].concat());
        let ilst = a(b"ilst", &a(b"\xa9lyr", &data));
        let meta = a(b"meta", &[&[0u8; 4][..], &a(b"hdlr", &[0u8; 8]), &ilst].concat());
        let file = [a(b"ftyp", b"M4A "), a(b"moov", &a(b"udta", &meta))].concat();
        let (synced, l) = embedded(&file).unwrap();
        assert!(synced);
        assert_eq!((texts(&l), l[0].ms), (vec!["Hey"], 2000));
    }
}
