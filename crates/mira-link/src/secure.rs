//! Path security: every network path is a Noise channel.
//!
//! * **Plain**: no crypto. Servers only allow it from loopback (USB via
//!   `adb reverse` arrives on 127.0.0.1 and never leaves the machine).
//! * **Known** (`Noise_IK_25519_ChaChaPoly_BLAKE2s`): the phone knows the
//!   PC's static key; the PC only accepts phones whose key it trusts.
//! * **Pair** (`Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s`): both sides prove
//!   they know a short one-time code shown by the PC and learn each other's
//!   static key. Legacy (apps before 1.13); only while the admin panel has
//!   "pair an older app" open.
//! * **Sas** (`Noise_XX_25519_ChaChaPoly_BLAKE2s` + commit/reveal): an
//!   unknown device. Both static keys are exchanged, and both sides derive
//!   the same 6-digit short authentication string (SAS). The phone shows
//!   it; the PC's user types it into the PC. A man in the middle runs two
//!   handshakes and gets two unrelated codes. The initiator commits to its
//!   nonce and static key in message 1 and reveals them in message 3, so
//!   neither side (nor a MITM playing either role) can grind its keys or
//!   nonces until the two codes collide: the code is uniformly random to
//!   whoever chose last. The path always comes back as
//!   [`Peer::Unverified`], even for a key the PC trusts: a phone dials XX
//!   only when it doesn't know (or couldn't reach) this PC's key, and it
//!   adopts the PC's key only once the PC's user confirmed the code. The
//!   application gives an unverified path no capabilities until then.
//!
//! The first message on a path is `b"M1"` + a mode byte + the first Noise
//! handshake message. Afterwards each transport message is a flag byte
//! (1 = more chunks follow) + one Noise ciphertext, so frames larger than
//! Noise's 64 KiB limit (camera key frames) are split and reassembled.

use crate::error::LinkError;
use crate::frame::Frame;
use crate::path::PathHandle;
use bytes::Bytes;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

pub type Key = [u8; 32];

const IK: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const XXPSK: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
const XX: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Plaintext per Noise message (65535 minus the 16-byte tag, rounded down).
const CHUNK: usize = 60_000;

const MODE_PLAIN: u8 = 0;
const MODE_KNOWN: u8 = 1;
const MODE_PAIR: u8 = 2;
const MODE_SAS: u8 = 3;
/// Sent (plain) instead of the IK answer when the device key isn't trusted,
/// so the phone can fall back to pairing. Forging it only makes a phone
/// offer to pair; it grants nothing.
const UNKNOWN_DEVICE: u8 = 0xFF;

/// Number of decimal digits in a pairing code.
pub const SAS_DIGITS: u32 = 6;

/// One side's long-term X25519 key pair.
#[derive(Clone)]
pub struct Identity {
    pub private: Key,
    pub public: Key,
}

impl Identity {
    pub fn generate() -> Self {
        let kp = snow::Builder::new(IK.parse().unwrap())
            .generate_keypair()
            .expect("keygen");
        Self {
            private: kp.private.try_into().unwrap(),
            public: kp.public.try_into().unwrap(),
        }
    }

    /// A stored pair (both halves are persisted; nothing is derived).
    pub fn from_parts(private: Key, public: Key) -> Self {
        Self { private, public }
    }
}

/// Raw messages over a transport (one WebSocket message each).
pub struct MsgPath {
    pub tx: mpsc::Sender<Bytes>,
    pub rx: mpsc::Receiver<Bytes>,
}

/// How a client secures a new path.
pub enum ClientMode {
    Plain,
    Known { identity: Identity, server: Key },
    Pair { identity: Identity, code: String },
    /// Unknown to the PC (or the PC unknown to us): Noise XX + a short
    /// authentication string the users compare.
    Sas { identity: Identity },
}

/// A secured client path.
pub struct Secured {
    pub path: PathHandle,
    /// The PC's static key (from the handshake; None for plain).
    pub server: Option<Key>,
    /// For [`ClientMode::Sas`]: the code to show (0..10^6).
    pub sas: Option<u32>,
}

/// Who is on the other end, as established by the handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Peer {
    /// Loopback, no crypto (USB through adb, or a local process).
    Local,
    /// A trusted device, authenticated by its static key.
    Device(Key),
    /// A device that just paired with the PC-shown code (legacy XXpsk3).
    Paired(Key),
    /// A device whose key was exchanged (Noise XX) but isn't trusted yet.
    /// `sas` is the code its user must type on the PC. Give it nothing
    /// until then.
    Unverified { key: Key, sas: u32 },
}

impl Peer {
    pub fn key(&self) -> Option<Key> {
        match self {
            Peer::Local => None,
            Peer::Device(k) | Peer::Paired(k) | Peer::Unverified { key: k, .. } => Some(*k),
        }
    }
}

/// A pairing code as shown to people: "123 456".
pub fn format_sas(sas: u32) -> String {
    let s = format!("{:06}", sas % 10u32.pow(SAS_DIGITS));
    format!("{} {}", &s[..3], &s[3..])
}

/// A short, non-secret fingerprint of a public key (16 hex digits): lets
/// people and phones tell PCs apart and notice a changed key.
pub fn fingerprint(key: &Key) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mira-fp-v1\0");
    h.update(key);
    h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn sas_commit(static_key: &[u8], nonce: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mira-sas-commit-v1\0");
    h.update(static_key);
    h.update(nonce);
    h.finalize().into()
}

/// The code both ends of one XX handshake agree on.
fn sas_of(handshake_hash: &[u8], initiator_nonce: &[u8; 32], responder_nonce: &[u8; 32]) -> u32 {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mira-sas-v1\0");
    h.update(handshake_hash);
    h.update(initiator_nonce);
    h.update(responder_nonce);
    let d = h.finalize();
    // 64 bits mod 10^6: the bias is below 2^-40.
    (u64::from_le_bytes(d[..8].try_into().unwrap()) % 10u64.pow(SAS_DIGITS)) as u32
}

/// Server-side rules for accepting a path.
#[derive(Clone)]
pub struct ServerPolicy {
    pub identity: Identity,
    /// Is this connection from loopback? (plain mode allowed)
    pub local: bool,
    /// Is this device key trusted?
    pub trusted: Arc<dyn Fn(&Key) -> bool + Send + Sync>,
    /// The current pairing code, if pairing is open. Called once per pairing
    /// attempt (the callee counts attempts and expires the code).
    pub pairing_code: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

fn pair_psk(code: &str) -> Key {
    // BLAKE2s through snow's hash is not exposed; a domain-separated SHA-256
    // keeps this dependency-light.
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mira-pair-v1\0");
    h.update(code.trim().as_bytes());
    h.finalize().into()
}

fn err(e: impl std::fmt::Display) -> LinkError {
    LinkError::Protocol(e.to_string())
}

async fn recv(io: &mut MsgPath) -> Result<Bytes, LinkError> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, io.rx.recv())
        .await
        .map_err(|_| LinkError::Timeout)?
        .ok_or_else(|| LinkError::Transport("closed during handshake".into()))
}

async fn send(io: &MsgPath, b: Vec<u8>) -> Result<(), LinkError> {
    io.tx
        .send(Bytes::from(b))
        .await
        .map_err(|_| LinkError::Transport("closed during handshake".into()))
}

/// Client handshake. Returns the frame path, the server's static key
/// (Known/Pair/Sas) and, for Sas, the code to show.
pub async fn client(mut io: MsgPath, mode: ClientMode, queue: usize) -> Result<Secured, LinkError> {
    let mut buf = vec![0u8; 65535];
    let done = |path, server: Option<Key>, sas| Secured { path, server, sas };
    match mode {
        ClientMode::Plain => {
            send(&io, vec![b'M', b'1', MODE_PLAIN]).await?;
            Ok(done(spawn_codec(io, None, queue), None, None))
        }
        ClientMode::Known { identity, server } => {
            let mut hs = snow::Builder::new(IK.parse().unwrap())
                .local_private_key(&identity.private)
                .and_then(|b| b.remote_public_key(&server))
                .and_then(|b| b.build_initiator())
                .map_err(err)?;
            let n = hs.write_message(&[], &mut buf).map_err(err)?;
            let mut first = vec![b'M', b'1', MODE_KNOWN];
            first.extend_from_slice(&buf[..n]);
            send(&io, first).await?;
            let reply = recv(&mut io).await?;
            if reply.as_ref() == [UNKNOWN_DEVICE] {
                return Err(LinkError::Rejected(UNKNOWN_DEVICE_MSG.into()));
            }
            hs.read_message(&reply, &mut buf)
                .map_err(|_| LinkError::Rejected("PC refused this device (not paired?)".into()))?;
            let t = hs.into_transport_mode().map_err(err)?;
            Ok(done(spawn_codec(io, Some(t), queue), Some(server), None))
        }
        ClientMode::Pair { identity, code } => {
            let psk = pair_psk(&code);
            let mut hs = snow::Builder::new(XXPSK.parse().unwrap())
                .local_private_key(&identity.private)
                .and_then(|b| b.psk(3, &psk))
                .and_then(|b| b.build_initiator())
                .map_err(err)?;
            let n = hs.write_message(&[], &mut buf).map_err(err)?; // -> e
            let mut first = vec![b'M', b'1', MODE_PAIR];
            first.extend_from_slice(&buf[..n]);
            send(&io, first).await?;
            let m2 = recv(&mut io).await?; // <- e, ee, s, es
            hs.read_message(&m2, &mut buf).map_err(err)?;
            let server: Key = hs
                .get_remote_static()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| err("no server key"))?;
            let n = hs.write_message(&[], &mut buf).map_err(err)?; // -> s, se, psk
            send(&io, buf[..n].to_vec()).await?;
            // The server only answers if the code matched.
            let ok = recv(&mut io)
                .await
                .map_err(|_| LinkError::Rejected("wrong or expired pairing code".into()))?;
            let mut t = hs.into_transport_mode().map_err(err)?;
            let mut out = [0u8; 64];
            if ok.first() != Some(&0) || t.read_message(&ok[1..], &mut out).is_err() {
                return Err(LinkError::Rejected("wrong or expired pairing code".into()));
            }
            Ok(done(spawn_codec(io, Some(t), queue), Some(server), None))
        }
        ClientMode::Sas { identity } => {
            let mut hs = snow::Builder::new(XX.parse().unwrap())
                .local_private_key(&identity.private)
                .and_then(|b| b.build_initiator())
                .map_err(err)?;
            // -> e, commit(s, nonce)
            let nonce: [u8; 32] = rand::random();
            let n = hs
                .write_message(&sas_commit(&identity.public, &nonce), &mut buf)
                .map_err(err)?;
            let mut first = vec![b'M', b'1', MODE_SAS];
            first.extend_from_slice(&buf[..n]);
            send(&io, first).await?;
            // <- e, ee, s, es, the PC's nonce
            let m2 = recv(&mut io).await?;
            let got = hs.read_message(&m2, &mut buf).map_err(err)?;
            let theirs: [u8; 32] = buf[..got]
                .try_into()
                .map_err(|_| err("bad pairing message"))?;
            let server: Key = hs
                .get_remote_static()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| err("no server key"))?;
            // -> s, se, nonce (opens the commitment)
            let n = hs.write_message(&nonce, &mut buf).map_err(err)?;
            send(&io, buf[..n].to_vec()).await?;
            let sas = sas_of(hs.get_handshake_hash(), &nonce, &theirs);
            let t = hs.into_transport_mode().map_err(err)?;
            Ok(done(spawn_codec(io, Some(t), queue), Some(server), Some(sas)))
        }
    }
}

/// What a client reports when the PC doesn't know its key (see
/// [`UNKNOWN_DEVICE`]).
pub const UNKNOWN_DEVICE_MSG: &str = "this PC doesn't know this device (pair it)";

/// Server handshake for a fresh transport.
pub async fn server(
    mut io: MsgPath,
    policy: &ServerPolicy,
    queue: usize,
) -> Result<(PathHandle, Peer), LinkError> {
    let first = recv(&mut io).await?;
    if first.len() < 3 || &first[..2] != b"M1" {
        return Err(err("not a Mira link"));
    }
    let mut buf = vec![0u8; 65535];
    match first[2] {
        MODE_PLAIN if policy.local => Ok((spawn_codec(io, None, queue), Peer::Local)),
        MODE_PLAIN => Err(LinkError::Rejected(
            "unencrypted connections are only allowed over USB".into(),
        )),
        MODE_KNOWN => {
            let mut hs = snow::Builder::new(IK.parse().unwrap())
                .local_private_key(&policy.identity.private)
                .and_then(|b| b.build_responder())
                .map_err(err)?;
            hs.read_message(&first[3..], &mut buf).map_err(err)?;
            let device: Key = hs
                .get_remote_static()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| err("no device key"))?;
            if !(policy.trusted)(&device) {
                let _ = send(&io, vec![UNKNOWN_DEVICE]).await;
                return Err(LinkError::Rejected("unknown device; pair it first".into()));
            }
            let n = hs.write_message(&[], &mut buf).map_err(err)?;
            send(&io, buf[..n].to_vec()).await?;
            let t = hs.into_transport_mode().map_err(err)?;
            Ok((spawn_codec(io, Some(t), queue), Peer::Device(device)))
        }
        MODE_PAIR => {
            let code = (policy.pairing_code)()
                .ok_or_else(|| LinkError::Rejected("pairing isn't open".into()))?;
            let psk = pair_psk(&code);
            let mut hs = snow::Builder::new(XXPSK.parse().unwrap())
                .local_private_key(&policy.identity.private)
                .and_then(|b| b.psk(3, &psk))
                .and_then(|b| b.build_responder())
                .map_err(err)?;
            hs.read_message(&first[3..], &mut buf).map_err(err)?;
            let n = hs.write_message(&[], &mut buf).map_err(err)?;
            send(&io, buf[..n].to_vec()).await?;
            let m3 = recv(&mut io).await?;
            // Fails if the client used a different code.
            hs.read_message(&m3, &mut buf)
                .map_err(|_| LinkError::Rejected("wrong pairing code".into()))?;
            let device: Key = hs
                .get_remote_static()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| err("no device key"))?;
            let mut t = hs.into_transport_mode().map_err(err)?;
            let n = t.write_message(b"ok", &mut buf).map_err(err)?;
            let mut ok = vec![0u8];
            ok.extend_from_slice(&buf[..n]);
            send(&io, ok).await?;
            Ok((spawn_codec(io, Some(t), queue), Peer::Paired(device)))
        }
        MODE_SAS => {
            let mut hs = snow::Builder::new(XX.parse().unwrap())
                .local_private_key(&policy.identity.private)
                .and_then(|b| b.build_responder())
                .map_err(err)?;
            let got = hs.read_message(&first[3..], &mut buf).map_err(err)?;
            let commit: [u8; 32] = buf[..got]
                .try_into()
                .map_err(|_| err("bad pairing message"))?;
            let nonce: [u8; 32] = rand::random();
            let n = hs.write_message(&nonce, &mut buf).map_err(err)?;
            send(&io, buf[..n].to_vec()).await?;
            let m3 = recv(&mut io).await?;
            let got = hs.read_message(&m3, &mut buf).map_err(err)?;
            let theirs: [u8; 32] = buf[..got]
                .try_into()
                .map_err(|_| err("bad pairing message"))?;
            let device: Key = hs
                .get_remote_static()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| err("no device key"))?;
            // The device must open exactly what it committed to before it
            // saw our nonce (no grinding of its key or nonce).
            if sas_commit(&device, &theirs) != commit {
                return Err(LinkError::Rejected("pairing commitment mismatch".into()));
            }
            let sas = sas_of(hs.get_handshake_hash(), &theirs, &nonce);
            let t = hs.into_transport_mode().map_err(err)?;
            Ok((spawn_codec(io, Some(t), queue), Peer::Unverified { key: device, sas }))
        }
        m => Err(err(format!("unknown mode {m}"))),
    }
}

/// Frames <-> (optionally encrypted, chunked) messages.
fn spawn_codec(io: MsgPath, crypto: Option<snow::TransportState>, queue: usize) -> PathHandle {
    let MsgPath {
        tx: out,
        rx: mut inp,
    } = io;
    let (frame_tx, mut frame_rx) = mpsc::channel::<Frame>(queue);
    let (in_tx, in_rx) = mpsc::channel::<Frame>(queue);
    let crypto = crypto.map(|c| Arc::new(Mutex::new(c)));

    let wc = crypto.clone();
    tokio::spawn(async move {
        let mut cbuf = vec![0u8; 65535];
        while let Some(f) = frame_rx.recv().await {
            let plain = f.encode();
            let Some(c) = &wc else {
                if out.send(Bytes::from(plain)).await.is_err() {
                    return;
                }
                continue;
            };
            let chunks: Vec<&[u8]> = if plain.is_empty() {
                vec![&[][..]]
            } else {
                plain.chunks(CHUNK).collect()
            };
            let last = chunks.len() - 1;
            for (i, chunk) in chunks.into_iter().enumerate() {
                let msg = {
                    let mut t = c.lock().unwrap();
                    let Ok(n) = t.write_message(chunk, &mut cbuf) else {
                        return;
                    };
                    let mut m = Vec::with_capacity(n + 1);
                    m.push(u8::from(i != last));
                    m.extend_from_slice(&cbuf[..n]);
                    m
                };
                if out.send(Bytes::from(msg)).await.is_err() {
                    return;
                }
            }
        }
    });

    tokio::spawn(async move {
        let mut pbuf = vec![0u8; 65535];
        let mut pending: Vec<u8> = Vec::new();
        while let Some(m) = inp.recv().await {
            let whole = match &crypto {
                None => m.to_vec(),
                Some(c) => {
                    if m.is_empty() {
                        return;
                    }
                    let n = match c.lock().unwrap().read_message(&m[1..], &mut pbuf) {
                        Ok(n) => n,
                        Err(_) => return, // tampered or out of sync: drop the path
                    };
                    pending.extend_from_slice(&pbuf[..n]);
                    if m[0] == 1 {
                        if pending.len() > 16 * 1024 * 1024 {
                            return;
                        }
                        continue;
                    }
                    std::mem::take(&mut pending)
                }
            };
            match Frame::decode(&whole) {
                Ok(f) => {
                    if in_tx.send(f).await.is_err() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });

    PathHandle {
        tx: frame_tx,
        rx: in_rx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe() -> (MsgPath, MsgPath) {
        let (a_tx, b_rx) = mpsc::channel(64);
        let (b_tx, a_rx) = mpsc::channel(64);
        (
            MsgPath { tx: a_tx, rx: a_rx },
            MsgPath { tx: b_tx, rx: b_rx },
        )
    }

    fn policy(
        server: &Identity,
        local: bool,
        trusted: Option<Key>,
        code: Option<&str>,
    ) -> ServerPolicy {
        let code = code.map(String::from);
        ServerPolicy {
            identity: server.clone(),
            local,
            trusted: Arc::new(move |k| Some(*k) == trusted),
            pairing_code: Arc::new(move || code.clone()),
        }
    }

    async fn roundtrip(mut a: PathHandle, mut b: PathHandle) {
        let big = Bytes::from(vec![7u8; 200_000]); // larger than one Noise message
        a.tx.send(Frame::Datagram {
            stream: 2,
            payload: big.clone(),
        })
        .await
        .unwrap();
        match b.rx.recv().await.unwrap() {
            Frame::Datagram { payload, .. } => assert_eq!(payload, big),
            f => panic!("{f:?}"),
        }
        b.tx.send(Frame::Ping { nonce: 5 }).await.unwrap();
        assert!(matches!(
            a.rx.recv().await.unwrap(),
            Frame::Ping { nonce: 5 }
        ));
    }

    #[tokio::test]
    async fn known_device_connects_and_chunks_large_frames() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        let p = policy(&server_id, false, Some(phone.public), None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let Secured { path: cp, server: key, .. } = client(
            c,
            ClientMode::Known {
                identity: phone.clone(),
                server: server_id.public,
            },
            64,
        )
        .await
        .unwrap();
        let (sp, peer) = srv.await.unwrap().unwrap();
        assert_eq!(peer, Peer::Device(phone.public));
        assert_eq!(key, Some(server_id.public));
        roundtrip(cp, sp).await;
    }

    #[tokio::test]
    async fn unknown_device_is_refused() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        let p = policy(&server_id, false, None, None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let _ = client(
            c,
            ClientMode::Known {
                identity: phone,
                server: server_id.public,
            },
            64,
        )
        .await;
        assert!(matches!(srv.await.unwrap(), Err(LinkError::Rejected(_))));
    }

    #[tokio::test]
    async fn plain_only_from_loopback() {
        let server_id = Identity::generate();
        for local in [true, false] {
            let (c, s) = pipe();
            let p = policy(&server_id, local, None, None);
            let srv = tokio::spawn(async move { server(s, &p, 64).await });
            let _ = client(c, ClientMode::Plain, 64).await.unwrap();
            assert_eq!(srv.await.unwrap().is_ok(), local);
        }
    }

    #[tokio::test]
    async fn pairing_with_right_code_exchanges_keys() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        let p = policy(&server_id, false, None, Some("482916"));
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let Secured { path: cp, server: key, .. } = client(
            c,
            ClientMode::Pair {
                identity: phone.clone(),
                code: "482916".into(),
            },
            64,
        )
        .await
        .unwrap();
        let (sp, peer) = srv.await.unwrap().unwrap();
        assert_eq!(peer, Peer::Paired(phone.public));
        assert_eq!(key, Some(server_id.public));
        roundtrip(cp, sp).await;
    }

    #[tokio::test]
    async fn pairing_with_wrong_code_fails_both_sides() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        let p = policy(&server_id, false, None, Some("482916"));
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let res = client(
            c,
            ClientMode::Pair {
                identity: phone,
                code: "000000".into(),
            },
            64,
        )
        .await;
        assert!(res.is_err());
        assert!(srv.await.unwrap().is_err());
    }

    /// Runs one SAS handshake; returns (phone's code, server's peer, phone's view of the PC key).
    async fn sas_once(server_id: &Identity, phone: &Identity, trusted: Option<Key>) -> (u32, Peer, Key, PathHandle, PathHandle) {
        let (c, s) = pipe();
        let p = policy(server_id, false, trusted, None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let got = client(c, ClientMode::Sas { identity: phone.clone() }, 64).await.unwrap();
        let (sp, peer) = srv.await.unwrap().unwrap();
        (got.sas.unwrap(), peer, got.server.unwrap(), got.path, sp)
    }

    #[tokio::test]
    async fn sas_codes_match_on_both_sides() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (code, peer, pc, cp, sp) = sas_once(&server_id, &phone, None).await;
        assert_eq!(peer, Peer::Unverified { key: phone.public, sas: code });
        assert_eq!(pc, server_id.public);
        assert!(code < 1_000_000);
        assert_eq!(format_sas(42).as_str(), "000 042");
        roundtrip(cp, sp).await;
        // A fresh handshake gives a fresh code (nonces), with the same keys.
        let mut codes = std::collections::HashSet::new();
        for _ in 0..4 {
            codes.insert(sas_once(&server_id, &phone, None).await.0);
        }
        assert!(codes.len() > 1);
    }

    /// A phone that forgot the PC's key pairs again, even though the PC
    /// still trusts its key: the phone adopts a PC key only through the code.
    #[tokio::test]
    async fn sas_from_a_trusted_key_still_needs_the_code() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (code, peer, _, _, _) = sas_once(&server_id, &phone, Some(phone.public)).await;
        assert_eq!(peer, Peer::Unverified { key: phone.public, sas: code });
    }

    /// A man in the middle terminates two handshakes: the phone's code and
    /// the PC's code come from different handshakes and don't match.
    #[tokio::test]
    async fn sas_mitm_gets_different_codes() {
        let (pc, phone, mitm) = (Identity::generate(), Identity::generate(), Identity::generate());
        let mut equal = 0;
        for _ in 0..3 {
            // phone <-> MITM (posing as the PC)
            let (phone_code, _, seen_pc, _, _) = sas_once(&mitm, &phone, None).await;
            assert_ne!(seen_pc, pc.public, "the phone sees the MITM's key");
            // MITM (posing as the phone) <-> PC
            let (_, pc_peer, _, _, _) = sas_once(&pc, &mitm, None).await;
            let Peer::Unverified { key, sas: pc_code } = pc_peer else { panic!() };
            assert_eq!(key, mitm.public, "the PC sees the MITM's key, never the phone's");
            if pc_code == phone_code {
                equal += 1;
            }
        }
        assert!(equal < 3, "codes of separate handshakes are independent");
    }

    /// The initiator must open the commitment it sent first: a different
    /// nonce or key in message 3 is refused.
    #[tokio::test]
    async fn sas_commitment_is_checked() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (mut c, s) = pipe();
        let p = policy(&server_id, false, None, None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let mut buf = vec![0u8; 65535];
        let mut hs = snow::Builder::new(XX.parse().unwrap())
            .local_private_key(&phone.private)
            .unwrap()
            .build_initiator()
            .unwrap();
        let committed: [u8; 32] = rand::random();
        let n = hs.write_message(&sas_commit(&phone.public, &committed), &mut buf).unwrap();
        let mut first = vec![b'M', b'1', MODE_SAS];
        first.extend_from_slice(&buf[..n]);
        c.tx.send(Bytes::from(first)).await.unwrap();
        let m2 = c.rx.recv().await.unwrap();
        hs.read_message(&m2, &mut buf).unwrap();
        let other: [u8; 32] = rand::random(); // "ground" after seeing the PC's nonce
        let n = hs.write_message(&other, &mut buf).unwrap();
        c.tx.send(Bytes::from(buf[..n].to_vec())).await.unwrap();
        assert!(matches!(srv.await.unwrap(), Err(LinkError::Rejected(_))));
    }

    #[tokio::test]
    async fn unknown_device_learns_it_should_pair() {
        let (server_id, phone) = (Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        let p = policy(&server_id, false, None, None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let res = client(c, ClientMode::Known { identity: phone, server: server_id.public }, 64).await;
        assert!(matches!(res, Err(LinkError::Rejected(m)) if m == UNKNOWN_DEVICE_MSG));
        assert!(srv.await.unwrap().is_err());
    }

    /// A PC whose key changed (reinstalled, or another machine answering
    /// at that address) can't complete Noise IK with the key the phone
    /// remembered: the phone never connects to it silently, and its
    /// fingerprint differs from the one the phone stored.
    #[tokio::test]
    async fn changed_pc_key_is_never_accepted_silently() {
        let (old_pc, new_pc, phone) = (Identity::generate(), Identity::generate(), Identity::generate());
        let (c, s) = pipe();
        // The new PC even trusts the phone: IK still fails (wrong PC key).
        let p = policy(&new_pc, false, Some(phone.public), None);
        let srv = tokio::spawn(async move { server(s, &p, 64).await });
        let res = client(c, ClientMode::Known { identity: phone, server: old_pc.public }, 64).await;
        assert!(res.is_err());
        assert!(srv.await.unwrap().is_err());
        assert_ne!(fingerprint(&old_pc.public), fingerprint(&new_pc.public));
    }

    #[test]
    fn fingerprints_are_short_and_stable() {
        let k = [9u8; 32];
        assert_eq!(fingerprint(&k).len(), 16);
        assert_eq!(fingerprint(&k), fingerprint(&k));
        assert_ne!(fingerprint(&k), fingerprint(&[8u8; 32]));
    }
}
