//! Path security: every network path is a Noise channel.
//!
//! * **Plain**: no crypto. Servers only allow it from loopback (USB via
//!   `adb reverse` arrives on 127.0.0.1 and never leaves the machine).
//! * **Known** (`Noise_IK_25519_ChaChaPoly_BLAKE2s`): the phone knows the
//!   PC's static key; the PC only accepts phones whose key it trusts.
//! * **Pair** (`Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s`): both sides prove
//!   they know a short one-time code and learn each other's static key.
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
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Plaintext per Noise message (65535 minus the 16-byte tag, rounded down).
const CHUNK: usize = 60_000;

const MODE_PLAIN: u8 = 0;
const MODE_KNOWN: u8 = 1;
const MODE_PAIR: u8 = 2;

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
}

/// Who is on the other end, as established by the handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Peer {
    /// Loopback, no crypto (USB through adb, or a local process).
    Local,
    /// A trusted device, authenticated by its static key.
    Device(Key),
    /// A device that just paired with the one-time code.
    Paired(Key),
}

impl Peer {
    pub fn key(&self) -> Option<Key> {
        match self {
            Peer::Local => None,
            Peer::Device(k) | Peer::Paired(k) => Some(*k),
        }
    }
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

/// Client handshake. Returns the frame path and, for Known/Pair, the
/// server's static key (for Pair: the key to remember from now on).
pub async fn client(
    mut io: MsgPath,
    mode: ClientMode,
    queue: usize,
) -> Result<(PathHandle, Option<Key>), LinkError> {
    let mut buf = vec![0u8; 65535];
    match mode {
        ClientMode::Plain => {
            send(&io, vec![b'M', b'1', MODE_PLAIN]).await?;
            Ok((spawn_codec(io, None, queue), None))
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
            hs.read_message(&reply, &mut buf)
                .map_err(|_| LinkError::Rejected("PC refused this device (not paired?)".into()))?;
            let t = hs.into_transport_mode().map_err(err)?;
            Ok((spawn_codec(io, Some(t), queue), Some(server)))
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
            Ok((spawn_codec(io, Some(t), queue), Some(server)))
        }
    }
}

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
        let (cp, key) = client(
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
        let (cp, key) = client(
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
}
