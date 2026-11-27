//! Application-level messages carried over a `mira-link` session.
//! Grows milestone by milestone; M1 only has what the link tests need.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ClientMsg {
    Hello { device_name: String, platform: String, app_version: String, screen: (u32, u32) },
    /// Round-trip test; the daemon echoes it back unchanged.
    Echo { n: u64, sent_us: u64 },
    Press { button: String },
    Release { button: String },
    Slider { id: String, value: f32 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    Welcome { daemon_version: String, host: String, os: String },
    Echo { n: u64, sent_us: u64 },
    Toast { text: String },
}

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("message serialization is infallible")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(bytes)
}
