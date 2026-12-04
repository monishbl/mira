//! Where lyrics come from, local first even when online: the player's own
//! (Cider), then a `.lrc` beside the song or lyrics embedded in it, and only
//! then LRCLIB on the internet. Local first because it's faster, matches
//! the exact recording, and works when the PC's internet is down.

use mira_proto::LyricLine;
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Cider,
    Local,
    Lrclib,
}

/// The sources worth asking, best first.
pub fn order(cider: bool, local_file: bool) -> Vec<Source> {
    let mut v = Vec::new();
    if cider {
        v.push(Source::Cider);
    }
    if local_file {
        v.push(Source::Local);
    }
    v.push(Source::Lrclib);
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
            // A crafted "[99999999999999999:00]" would overflow (a panic in
            // debug builds); such a stamp ends the line's stamps instead.
            let Some(ms) = m.checked_mul(60_000).and_then(|x| x.checked_add((sec * 1000.0).round() as u64)) else { break };
            stamps.push(ms);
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
    let rest = url.strip_prefix("file://")?;
    // The part before the first '/' is a host: empty or "localhost" means
    // this machine. Any other host is a share elsewhere, and stripping it
    // would turn "file://nas/x" into the relative path "nas/x".
    let (host, path) = rest.split_at(rest.find('/')?);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        // Windows can still open it as a UNC path; elsewhere there's no
        // local file to read.
        #[cfg(windows)]
        return Some(PathBuf::from(format!(r"\\{host}{}", mira_platform::media::percent_decode(path).replace('/', "\\"))));
        #[cfg(not(windows))]
        return None;
    }
    let p = mira_platform::media::percent_decode(path);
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
    let mut f = std::fs::File::open(audio).ok()?;
    let len = f.metadata().ok()?.len();
    embedded_from(&mut f, len)
}

/// Tags can carry cover art, so a few MB is normal; past this a declared
/// size is junk and not worth the memory.
const TAG_MAX: u64 = 64 << 20;
/// The Ogg comment header comes right after the ident header, but its size
/// is only known by walking pages, so just the start of the file is read.
const OGG_MAX: u64 = 16 << 20;

/// Like [embedded], but reads only the tag itself from a file instead of the
/// whole song: the ID3 tag its header declares, FLAC's comment block, the
/// start of an Ogg file, or MP4's moov/udta/meta found by seeking past the
/// (possibly huge) media data.
fn embedded_from<R: Read + Seek>(r: &mut R, len: u64) -> Option<(bool, Vec<LyricLine>)> {
    let mut head = [0u8; 10];
    let n = read_up_to(r, &mut head)?;
    let head = &head[..n];
    let found = if head.starts_with(b"ID3") && n == 10 {
        let size = 10 + syncsafe(&head[6..10]) as u64;
        id3(&read_at(r, 0, size.min(TAG_MAX))?)
    } else if head.starts_with(b"fLaC") {
        flac_file(r)
    } else if head.starts_with(b"OggS") {
        ogg(&read_at(r, 0, len.min(OGG_MAX))?)
    } else if head.get(4..8) == Some(b"ftyp") {
        mp4_file(r, len)
    } else {
        None
    };
    found.filter(|(_, l)| !l.is_empty())
}

fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]).ok()? {
            0 => break,
            k => n += k,
        }
    }
    Some(n)
}

/// Up to `n` bytes from `at` (fewer at the end of the file).
fn read_at<R: Read + Seek>(r: &mut R, at: u64, n: u64) -> Option<Vec<u8>> {
    r.seek(SeekFrom::Start(at)).ok()?;
    let mut b = Vec::new();
    r.take(n).read_to_end(&mut b).ok()?;
    Some(b)
}

/// Lyrics embedded in an audio file's bytes (ID3v2 SYLT/USLT, FLAC or Ogg
/// LYRICS / UNSYNCEDLYRICS comments, MP4 ©lyr). Files go through
/// [embedded_from], which reads only the tag; this whole-buffer form stays
/// for building test files.
#[cfg(test)]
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
    if ver == 2 && flags & 0x40 != 0 {
        return None; // v2.2 used this bit for compression, never specified
    }
    // v2.2 frames have a 3-letter ID and a 3-byte size (6-byte header);
    // read with the v2.3 layout they come out as garbage sizes.
    let hdr = if ver == 2 { 6 } else { 10 };
    let mut uslt = None;
    while i + hdr <= end {
        let (id, size) = if ver == 2 {
            let id: &[u8] = match &b[i..i + 3] {
                b"SLT" => b"SYLT",
                b"ULT" => b"USLT",
                x => x,
            };
            (id, be32(&[0, b[i + 3], b[i + 4], b[i + 5]]))
        } else {
            let size = if ver >= 4 { syncsafe(&b[i + 4..i + 8]) } else { be32(&b[i + 4..i + 8]) };
            (&b[i..i + 4], size)
        };
        if id[0] == 0 {
            break; // padding
        }
        let body = b.get(i + hdr..(i + hdr + size).min(end))?;
        i += hdr + size;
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

/// FLAC's comment block, read by seeking over the other metadata blocks
/// (pictures can be big) rather than loading them.
fn flac_file<R: Read + Seek>(r: &mut R) -> Option<(bool, Vec<LyricLine>)> {
    let mut at = 4u64;
    loop {
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 4];
        r.read_exact(&mut h).ok()?;
        let (last, kind, len) = (h[0] & 0x80 != 0, h[0] & 0x7f, be32(&[0, h[1], h[2], h[3]]) as u64);
        if kind == 4 {
            // 24-bit length: at most 16 MB.
            return vorbis_comments(&read_at(r, at + 4, len)?);
        }
        if last {
            return None;
        }
        at += 4 + len;
    }
}

#[cfg(test)]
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
    let mut i = 0usize;
    while i + 8 <= b.len() {
        let rest = (b.len() - i) as u64;
        let mut size = be32(&b[i..i + 4]) as u64;
        let mut head = 8;
        if size == 1 {
            size = u64::from_be_bytes(b.get(i + 8..i + 16)?.try_into().ok()?);
            head = 16;
        } else if size == 0 {
            size = rest;
        }
        // The size is the file's word: a crafted 64-bit one could wrap `i`
        // back to the start and loop forever, so it must fit what's left.
        if size < head || size > rest {
            return None;
        }
        if &b[i + 4..i + 8] == name {
            return b.get(i + head as usize..i + size as usize);
        }
        i = i.checked_add(size as usize)?;
    }
    None
}

/// The body (start, end) of the first atom `name` in `start..end` of a file,
/// found by reading only atom headers and seeking past the rest.
fn find_atom<R: Read + Seek>(r: &mut R, start: u64, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    let mut i = start;
    while i.checked_add(8)? <= end {
        r.seek(SeekFrom::Start(i)).ok()?;
        let mut h = [0u8; 8];
        r.read_exact(&mut h).ok()?;
        let mut size = be32(&h[..4]) as u64;
        let mut head = 8;
        if size == 1 {
            let mut x = [0u8; 8];
            r.read_exact(&mut x).ok()?;
            size = u64::from_be_bytes(x);
            head = 16;
        } else if size == 0 {
            size = end - i;
        }
        // Same rule as `atom`: a size past the parent's end is a lie.
        if size < head || size > end - i {
            return None;
        }
        if &h[4..8] == name {
            return Some((i + head, i + size));
        }
        i = i.checked_add(size)?;
    }
    None
}

/// moov sits before or after the media data (mdat, most of the file); only
/// its meta atom is loaded.
fn mp4_file<R: Read + Seek>(r: &mut R, len: u64) -> Option<(bool, Vec<LyricLine>)> {
    let (s, e) = find_atom(r, 0, len, b"moov")?;
    let (s, e) = find_atom(r, s, e, b"udta")?;
    let (s, e) = find_atom(r, s, e, b"meta")?;
    mp4_meta(&read_at(r, s, (e - s).min(TAG_MAX))?)
}

#[cfg(test)]
fn mp4(b: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
    mp4_meta(atom(atom(atom(b, b"moov")?, b"udta")?, b"meta")?)
}

fn mp4_meta(meta: &[u8]) -> Option<(bool, Vec<LyricLine>)> {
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

    /// Local first: Cider, then the file, then LRCLIB, which is only asked
    /// when nothing local had lines.
    #[tokio::test]
    async fn sources_go_local_first() {
        use std::sync::Mutex;
        assert_eq!(order(true, true), [Source::Cider, Source::Local, Source::Lrclib]);
        assert_eq!(order(false, true), [Source::Local, Source::Lrclib]);
        assert_eq!(order(false, false), [Source::Lrclib]);

        let line = |t: &str| vec![LyricLine { ms: 0, text: t.into() }];
        let asked = Mutex::new(Vec::new());
        let got = first(&order(true, true), |s| {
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

        // Empty local answers fall through to LRCLIB.
        asked.lock().unwrap().clear();
        let got = first(&order(true, true), |s| {
            asked.lock().unwrap().push(s);
            let r = match s {
                Source::Lrclib => Some((true, line("web"))),
                _ => Some((false, vec![LyricLine { ms: 0, text: String::new() }])),
            };
            async move { r }
        })
        .await
        .unwrap();
        assert_eq!(got.0, Source::Lrclib);
        assert_eq!(*asked.lock().unwrap(), [Source::Cider, Source::Local, Source::Lrclib]);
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
        #[cfg(not(windows))]
        assert_eq!(file_of("file:///x/My%20Song.flac").as_deref(), Some(Path::new("/x/My Song.flac")));
        // Windows: file:///C:/… is the drive path, file://host/… a share.
        #[cfg(windows)]
        {
            assert_eq!(file_of("file:///C:/x/My%20Song.flac").as_deref(), Some(Path::new("C:/x/My Song.flac")));
            assert_eq!(file_of("file://nas/music/a.flac").as_deref(), Some(Path::new(r"\\nas\music\a.flac")));
        }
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

    /// A 64-bit atom size that wraps the cursor back to the start used to
    /// loop forever in release (and panic in debug).
    #[test]
    fn mp4_wrapping_atom_size_terminates() {
        let mut f = 16u32.to_be_bytes().to_vec();
        f.extend(b"ftypM4A \0\0\0\0");
        f.extend(1u32.to_be_bytes());
        f.extend(b"free");
        f.extend((u64::MAX - 15).to_be_bytes()); // 16 + this wraps to 0
        assert!(embedded(&f).is_none());
        let len = f.len() as u64;
        assert!(embedded_from(&mut std::io::Cursor::new(f), len).is_none());
    }

    /// A size claiming more than is left is refused rather than trusted.
    #[test]
    fn mp4_atom_larger_than_its_parent_is_refused() {
        let mut b = 1000u32.to_be_bytes().to_vec();
        b.extend(b"moov");
        b.extend([0u8; 16]);
        assert!(atom(&b, b"moov").is_none());
    }

    /// moov after a big mdat: found by seeking, not by reading the file
    /// (the old code read the first 256 MB and gave up).
    #[test]
    fn m4a_moov_after_big_mdat_is_found_by_seeking() {
        let a = |name: &[u8], body: &[u8]| {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend(name);
            v.extend(body);
            v
        };
        let data = a(b"data", &[&[0u8, 0, 0, 1, 0, 0, 0, 0][..], b"[00:02.00]Late"].concat());
        let meta = a(b"meta", &[&[0u8; 4][..], &a(b"ilst", &a(b"\xa9lyr", &data))].concat());
        let moov = a(b"moov", &a(b"udta", &meta));
        let mdat_len: u64 = 300 << 20;
        let d = std::env::temp_dir().join(format!("mira-m4a-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let song = d.join("big.m4a");
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&song).unwrap();
            f.write_all(&a(b"ftyp", b"M4A ")).unwrap();
            f.write_all(&1u32.to_be_bytes()).unwrap();
            f.write_all(b"mdat").unwrap();
            f.write_all(&mdat_len.to_be_bytes()).unwrap();
            // Sparse: skips the media data without writing 300 MB.
            f.seek(SeekFrom::Current(mdat_len as i64 - 16)).unwrap();
            f.write_all(&moov).unwrap();
        }
        let got = local(&song);
        let _ = std::fs::remove_dir_all(d);
        let (synced, l) = got.unwrap();
        assert!(synced);
        assert_eq!(texts(&l), ["Late"]);
    }

    /// Only the tag the ID3 header declares is read.
    #[test]
    fn id3_reads_declared_size_from_file() {
        let mut uslt = vec![3];
        uslt.extend(b"eng\0Just this");
        let mut f = id3_tag(&[(b"USLT", uslt)]);
        f.extend(std::iter::repeat_n(0xffu8, 4096)); // audio
        let len = f.len() as u64;
        let (_, l) = embedded_from(&mut std::io::Cursor::new(f), len).unwrap();
        assert_eq!(texts(&l), ["Just this"]);
    }

    /// Minutes big enough to overflow `m * 60_000` used to panic.
    #[test]
    fn lrc_huge_minutes_do_not_overflow() {
        let l = parse_lrc("[1000000000000000:00.00] boom\n[99:1e300] big\n[00:01.00] ok");
        assert_eq!(texts(&l), ["ok"]);
    }

    /// ID3v2.2: 3-letter frame IDs and 3-byte sizes.
    #[test]
    fn id3v22_ult_frame() {
        let mut ult = vec![0];
        ult.extend(b"eng\0[00:04.00] Old tag");
        let mut body = b"TT2".to_vec();
        body.extend([0, 0, 3]);
        body.extend(b"\0Hi");
        body.extend(b"ULT");
        body.extend(&(ult.len() as u32).to_be_bytes()[1..]);
        body.extend(ult);
        let n = body.len();
        let mut b = b"ID3\x02\0\0".to_vec();
        b.extend([0, 0, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
        b.extend(body);
        let (synced, l) = embedded(&b).unwrap();
        assert!(synced);
        assert_eq!((texts(&l), l[0].ms), (vec!["Old tag"], 4000));
    }

    /// file://host/path is not a local file and must not become "host/path".
    #[test]
    fn file_urls_with_hosts() {
        #[cfg(not(windows))]
        {
            assert_eq!(file_of("file://localhost/x/a%20b.mp3").as_deref(), Some(Path::new("/x/a b.mp3")));
            assert_eq!(file_of("file://LOCALHOST/x").as_deref(), Some(Path::new("/x")));
            assert_eq!(file_of("file://nas/music/a.flac"), None);
            assert_eq!(file_of("file://localhostish/x"), None);
            assert_eq!(file_of("file://nas"), None);
        }
    }
}
