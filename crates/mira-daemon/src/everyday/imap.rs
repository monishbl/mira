//! Just enough IMAP for "what's unread": sign in over TLS with an app
//! password, read who and what the newest unread mails are, mark one read.
//! Nothing is downloaded but those headers, and reading them doesn't mark
//! them as seen.

use anyhow::{Context, Result, bail};
use base64::Engine;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Unread {
    pub uid: u32,
    pub from: String,
    pub subject: String,
    /// Seconds since 1970.
    pub at: i64,
    /// Gmail's own number, for its web address.
    pub gmail: Option<u64>,
}

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

#[cfg(target_os = "linux")]
async fn tls(host: &str, tcp: TcpStream) -> Result<Box<dyn Stream>> {
    use rustls_platform_verifier::BuilderVerifierExt;
    use std::sync::{Arc, OnceLock};
    use tokio_rustls::rustls::{ClientConfig, crypto::aws_lc_rs, pki_types::ServerName};
    // Reads the system's certificates: once.
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    let c = match CONFIG.get() {
        Some(c) => c.clone(),
        None => {
            let c = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider())).with_safe_default_protocol_versions()?.with_platform_verifier()?.with_no_client_auth();
            CONFIG.get_or_init(|| Arc::new(c)).clone()
        }
    };
    Ok(Box::new(tokio_rustls::TlsConnector::from(c).connect(ServerName::try_from(host.to_string())?, tcp).await?))
}

#[cfg(not(target_os = "linux"))]
async fn tls(host: &str, tcp: TcpStream) -> Result<Box<dyn Stream>> {
    let c = tokio_native_tls::TlsConnector::from(native_tls::TlsConnector::new()?);
    Ok(Box::new(c.connect(host, tcp).await?))
}

pub struct Imap<S> {
    io: BufReader<S>,
    n: u32,
}

/// The longest header block a mail may have here.
const MOST: usize = 256 << 10;

/// `"a \"b\""`; a line break would start a command of its own.
fn quoted(s: &str) -> Result<String> {
    if s.chars().any(|c| c.is_control()) {
        bail!("That has characters mail servers don't take");
    }
    Ok(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
}

impl<S: Stream> Imap<S> {
    /// One answer line, with the literals (`{12}` + 12 bytes) inside it.
    async fn line(&mut self) -> Result<Vec<u8>> {
        let mut all = Vec::new();
        loop {
            let from = all.len();
            if (&mut self.io).take(MOST as u64).read_until(b'\n', &mut all).await? == 0 {
                bail!("the mail server hung up");
            }
            let end = String::from_utf8_lossy(&all[from..]).trim_end().to_string();
            let Some(n) = end.strip_suffix('}').and_then(|e| e.rsplit_once('{')).and_then(|(_, n)| n.parse::<usize>().ok()) else { return Ok(all) };
            if all.len() + n > MOST {
                bail!("a mail's headers are too long");
            }
            let at = all.len();
            all.resize(at + n, 0);
            self.io.read_exact(&mut all[at..]).await?;
        }
    }

    /// Runs a command; its `*` lines, or the server's words when it says no.
    async fn run(&mut self, cmd: &str) -> Result<Vec<Vec<u8>>> {
        self.n += 1;
        let tag = format!("m{} ", self.n);
        self.io.write_all(format!("{tag}{cmd}\r\n").as_bytes()).await?;
        self.io.flush().await?;
        let mut got = Vec::new();
        loop {
            let l = self.line().await?;
            let Some(end) = l.strip_prefix(tag.as_bytes()) else {
                got.push(l);
                if got.len() > 5000 {
                    bail!("too long an answer");
                }
                continue;
            };
            let end = String::from_utf8_lossy(end).trim().to_string();
            return if end.starts_with("OK") { Ok(got) } else { bail!("{}", end.split_once(' ').map_or("refused", |e| e.1)) };
        }
    }

    pub async fn sign_in(io: S, user: &str, password: &str) -> Result<Self> {
        let mut c = Self { io: BufReader::new(io), n: 0 };
        c.line().await?;
        c.run(&format!("LOGIN {} {}", quoted(user)?, quoted(password)?)).await.context("The mailbox refused the sign-in (it needs an app password)")?;
        c.run("SELECT INBOX").await?;
        Ok(c)
    }

    /// How many are unread, and the newest `most` of them.
    pub async fn unread(&mut self, most: usize, gmail: bool) -> Result<(usize, Vec<Unread>)> {
        let found = self.run("UID SEARCH UNSEEN").await?;
        let mut uids: Vec<u32> = found.iter().filter_map(|l| String::from_utf8_lossy(l).trim().strip_prefix("* SEARCH").map(|n| n.split_whitespace().filter_map(|n| n.parse().ok()).collect::<Vec<u32>>())).flatten().collect();
        let count = uids.len();
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids.truncate(most);
        if uids.is_empty() {
            return Ok((0, vec![]));
        }
        let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let more = if gmail { "X-GM-MSGID " } else { "" };
        let got = self.run(&format!("UID FETCH {set} (UID {more}BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])")).await?;
        let mut v: Vec<Unread> = got.iter().filter_map(|l| mail(l)).filter(|m| uids.contains(&m.uid)).collect();
        v.sort_by(|a, b| b.uid.cmp(&a.uid));
        Ok((count, v))
    }

    pub async fn seen(&mut self, uids: &[u32]) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        self.run(&format!("UID STORE {set} +FLAGS.SILENT (\\Seen)")).await.map(|_| ())
    }

    pub async fn bye(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(3), self.run("LOGOUT")).await;
    }
}

pub async fn open(host: &str, user: &str, password: &str) -> Result<Imap<Box<dyn Stream>>> {
    let go = async {
        let (name, port) = host.trim().rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))).unwrap_or((host.trim(), 993));
        let tcp = TcpStream::connect((name, port)).await.with_context(|| format!("Can't reach {name}"))?;
        Imap::sign_in(tls(name, tcp).await?, user, password).await
    };
    tokio::time::timeout(Duration::from_secs(20), go).await.context("The mail server didn't answer")?
}

/// `* 12 FETCH (UID 7 X-GM-MSGID 99 BODY[…] {n}` + the headers
fn mail(l: &[u8]) -> Option<Unread> {
    let cut = l.iter().position(|b| *b == b'\n')?;
    let (first, rest) = l.split_at(cut);
    let first = String::from_utf8_lossy(first);
    if !first.contains(" FETCH ") {
        return None;
    }
    let (headers, tail) = rest.split_at(memchr::memmem::find(rest, b"\r\n\r\n").unwrap_or(rest.len()));
    let tail = String::from_utf8_lossy(tail);
    // Some servers put the numbers after the headers.
    let num = |k: &str| [&first[..], &tail[..]].iter().find_map(|t| t.split_once(k)?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok());
    let mut m = Unread { uid: num("UID ")? as u32, gmail: num("X-GM-MSGID "), ..Default::default() };
    let text = match std::str::from_utf8(headers) {
        Ok(t) => t.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(headers).0.into_owned(),
    };
    // A header goes on in lines that start with a space.
    let text = text.replace("\r\n", "\n").replace("\n ", " ").replace("\n\t", " ");
    for h in text.lines() {
        let Some((k, v)) = h.split_once(':') else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "from" => m.from = sender(v),
            "subject" => m.subject = words(v.trim()),
            "date" => m.at = date(v),
            _ => {}
        }
    }
    Some(m)
}

fn date(v: &str) -> i64 {
    // "Fri, 25 Dec 2026 10:00:00 +0530 (IST)"
    let v = v.split('(').next().unwrap_or("").trim();
    chrono::DateTime::parse_from_rfc2822(v).map_or(0, |d| d.timestamp())
}

/// `"Ann B" <ann@x>` → `Ann B`
pub fn sender(v: &str) -> String {
    let v = v.trim();
    let name = v.rsplit_once('<').map_or("", |(n, _)| n.trim().trim_matches('"').trim());
    match name {
        "" => v.trim_matches(['<', '>']).to_string(),
        n => words(&n.replace("\\\"", "\"")),
    }
}

/// `=?utf-8?B?…?=` words (RFC 2047) as text.
fn words(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    let mut after_word = false;
    while let Some(i) = rest.find("=?") {
        let word = (|| {
            let mut p = rest[i + 2..].splitn(3, '?');
            let (set, how, more) = (p.next()?, p.next()?, p.next()?);
            let (text, _) = more.split_once("?=")?;
            let bytes = match how {
                "B" | "b" => base64::engine::general_purpose::STANDARD_NO_PAD.decode(text.trim_end_matches('=')).ok()?,
                "Q" | "q" => q(text),
                _ => return None,
            };
            let set = encoding_rs::Encoding::for_label(set.split('*').next()?.as_bytes()).unwrap_or(encoding_rs::UTF_8);
            let len = 2 + set_len(&rest[i + 2..], text)? + 2;
            Some((set.decode(&bytes).0.into_owned(), i + len))
        })();
        let Some((text, end)) = word else {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
            after_word = false;
            continue;
        };
        // The space between two such words isn't part of the text.
        if !(after_word && rest[..i].trim().is_empty()) {
            out.push_str(&rest[..i]);
        }
        out.push_str(&text);
        rest = &rest[end..];
        after_word = true;
    }
    out.push_str(rest);
    out
}

/// Bytes of `set?how?text` in `w`.
fn set_len(w: &str, text: &str) -> Option<usize> {
    let a = w.find('?')?;
    let b = w[a + 1..].find('?')?;
    Some(a + 1 + b + 1 + text.len())
}

fn q(s: &str) -> Vec<u8> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'_' => out.push(b' '),
            b'=' if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) => {
                out.push(v);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subjects_and_senders() {
        assert_eq!(words("=?UTF-8?B?SMOpbGxv?= =?utf-8?Q?_w=C3=B6rld?= now"), "Héllo wörld now");
        assert_eq!(words("=?iso-8859-1?Q?caf=E9?="), "café");
        assert_eq!(words("50% =? off"), "50% =? off");
        assert_eq!(words("=?x?y?z"), "=?x?y?z");
        assert_eq!([sender("\"Ann B\" <a@x>"), sender("<a@x>"), sender("a@x"), sender("=?utf-8?q?J=C3=B6?= <j@x>")], ["Ann B", "a@x", "a@x", "Jö"]);
        assert!(quoted("a\r\nb").is_err());
        assert_eq!(quoted("a\"b\\").unwrap(), "\"a\\\"b\\\\\"");
    }

    /// A mail server's side of a whole visit.
    #[tokio::test]
    async fn a_visit() {
        let (ours, theirs) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let mut io = BufReader::new(theirs);
            io.write_all(b"* OK hi\r\n").await.unwrap();
            let head = "From: \"Ann B\" <a@x>\r\nSubject: =?utf-8?B?SMOpbGxv?=\r\n there\r\nDate: Fri, 25 Dec 2026 10:00:00 +0530 (IST)\r\n\r\n";
            let answers = [
                "* CAPABILITY X\r\n".to_string(),
                "* 9 EXISTS\r\n".into(),
                "* SEARCH 3 7 5\r\n".into(),
                format!("* 2 FETCH (UID 7 X-GM-MSGID 255 BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n{head})\r\n* 1 FETCH (BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{13}}\r\nFrom: b@x\r\n\r\n UID 5)\r\n", head.len()),
                String::new(),
            ];
            let mut asked = Vec::new();
            for a in answers {
                let mut l = String::new();
                io.read_line(&mut l).await.unwrap();
                let (tag, cmd) = l.trim().split_once(' ').unwrap();
                asked.push(cmd.to_string());
                io.write_all(format!("{a}{tag} OK done\r\n").as_bytes()).await.unwrap();
            }
            let mut l = String::new();
            io.read_line(&mut l).await.unwrap();
            io.write_all(format!("{} NO [LIMIT] later\r\n", l.split(' ').next().unwrap()).as_bytes()).await.unwrap();
            asked
        });
        let mut c = Imap::sign_in(ours, "me", "p\"w").await.unwrap();
        let (n, v) = c.unread(2, true).await.unwrap();
        assert_eq!((n, v.len()), (3, 2));
        assert_eq!(v[0], Unread { uid: 7, from: "Ann B".into(), subject: "Héllo there".into(), at: 1798173000, gmail: Some(255) });
        assert_eq!((v[1].uid, v[1].from.as_str()), (5, "b@x"));
        c.seen(&[7, 5]).await.unwrap();
        assert!(c.seen(&[7]).await.unwrap_err().to_string().contains("later"));
        let asked = server.await.unwrap();
        assert_eq!(asked[0], "LOGIN \"me\" \"p\\\"w\"");
        assert!(asked[3].starts_with("UID FETCH 7,5 (UID X-GM-MSGID BODY.PEEK["), "{}", asked[3]);
        assert_eq!(asked[4], "UID STORE 7,5 +FLAGS.SILENT (\\Seen)");
    }
}
