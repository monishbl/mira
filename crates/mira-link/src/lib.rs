//! `mira-link`: one logical, reliable session carried over several physical
//! paths (USB, USB tethering, LAN) at once, with failover you don't notice. (`PathKind::Remote`
//! stays on the wire, but phones never dial one: see [`local`].)
//!
//! * **Reliable** messages ([`SessionHandle::send`]) are sequenced, acked and
//!   retransmitted on another path if the active one dies. The receiver sees
//!   each message exactly once, in order.
//! * **Datagrams** ([`SessionHandle::send_datagram`]) are best-effort and never
//!   retransmitted (media frames). Watch [`Event::ActivePath`] to force a
//!   keyframe after a switch.
//!
//! The session is independent of any transport. A path is anything that moves
//! [`Frame`]s both ways ([`PathHandle`]). Adapters for WebSockets live behind
//! the `ws-client` / `ws-axum` features.

mod client;
mod config;
mod error;
mod frame;
pub mod local;
pub mod nearby;
mod path;
pub mod secure;
mod server;
mod session;

#[cfg(feature = "ws-axum")]
pub mod ws_axum;
#[cfg(feature = "ws-client")]
pub mod ws_client;

pub use client::{connect, keep_path};
pub use config::LinkConfig;
pub use error::LinkError;
pub use frame::{Frame, PROTOCOL_VERSION, PathKind, Resume, SessionId, Token};
pub use path::{LinkCutter, PathHandle, memory_pair};
pub use server::{Accepted, Server};
pub use session::{CloseReason, EVENTS_CAP, Event, Events, PathInfo, PathWatch, SessionHandle, Stats};
