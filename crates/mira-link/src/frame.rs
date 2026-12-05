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

/// Physical path type. Ordered by preference (lower is better):
/// `Usb < Tether < Lan < Remote`. The wire tag is the declaration order, so
/// new kinds go at the end; [`PathKind::preference`] gives the ranking.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PathKind {
    /// The USB accessory bridge or adb reverse (loopback on the phone).
    Usb,
    /// Wi-Fi or Ethernet on the same network.
    Lan,
    Remote,
    /// USB tethering: the phone shares its network to the PC over the
    /// cable and dials the PC's address on that link. A cable, so it beats
    /// the LAN; below the accessory/adb bridges, which need no IP at all.
    Tether,
}

impl PathKind {
    /// Lower is better.
    pub fn preference(self) -> u8 {
        match self {
            PathKind::Usb => 0,
            PathKind::Tether => 1,
            PathKind::Lan => 2,
            PathKind::Remote => 3,
        }
    }

    /// Over the USB cable (the accessory/adb bridges or USB tethering).
    pub fn is_cable(self) -> bool {
        matches!(self, PathKind::Usb | PathKind::Tether)
    }
}

impl PartialOrd for PathKind {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PathKind {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.preference().cmp(&other.preference())
    }
}

impl fmt::Display for PathKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathKind::Usb => "usb",
            PathKind::Lan => "lan",
            PathKind::Remote => "remote",
            PathKind::Tether => "tether",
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire tags of the old kinds never move (old peers decode them),
    /// while the ranking puts the tether link between USB and the LAN.
    #[test]
    fn path_kind_wire_tags_and_preference() {
        let tag = |k: PathKind| postcard::to_stdvec(&k).unwrap();
        assert_eq!(tag(PathKind::Usb), [0]);
        assert_eq!(tag(PathKind::Lan), [1]);
        assert_eq!(tag(PathKind::Remote), [2]);
        assert_eq!(tag(PathKind::Tether), [3]);
        let mut v = vec![PathKind::Remote, PathKind::Lan, PathKind::Tether, PathKind::Usb];
        v.sort();
        assert_eq!(v, [PathKind::Usb, PathKind::Tether, PathKind::Lan, PathKind::Remote]);
        assert!(PathKind::Tether.is_cable() && PathKind::Usb.is_cable() && !PathKind::Lan.is_cable());
    }
}
