use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::fmt;

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(pub [u8; 16]);

impl SessionId {
    pub fn random() -> Self {
        Self(rand::random())
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..6] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SessionId({self})")
    }
}

/// Secret that authorises resuming a session on a new path.
#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct Token(pub [u8; 16]);

impl Token {
    pub fn random() -> Self {
        Self(rand::random())
    }

    /// Constant-time comparison.
    pub fn matches(&self, other: &Token) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// Physical path type. Order = preference: lower is better.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PathKind {
    Usb,
    Lan,
    Remote,
}

impl fmt::Display for PathKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathKind::Usb => "usb",
            PathKind::Lan => "lan",
            PathKind::Remote => "remote",
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Resume {
    pub session_id: SessionId,
    pub token: Token,
}

/// Wire frame. One frame per transport message (e.g. a WebSocket binary message).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum Frame {
    /// Client -> server, first frame on every path.
    Hello {
        version: u16,
        resume: Option<Resume>,
        kind: PathKind,
        last_rx: u64,
    },
    /// Server -> client reply to `Hello`.
    Welcome {
        session_id: SessionId,
        token: Token,
        last_rx: u64,
        resumed: bool,
    },
    Reject {
        reason: String,
    },
    /// Reliable, sequenced payload with a piggybacked cumulative ack.
    Data {
        seq: u64,
        ack: u64,
        payload: Bytes,
    },
    /// Best-effort payload, e.g. media.
    Datagram {
        stream: u8,
        payload: Bytes,
    },
    Ack {
        ack: u64,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    Close,
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_stdvec(self).expect("frame serialization is infallible")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, postcard::Error> {
        postcard::from_bytes(bytes)
    }
}
