//! File and text sharing between the Mira phone app and the PC, over
//! whatever link is up (USB accessory, adb, tethering, Wi-Fi).
//!
//! One [`Engine`] per peer (the PC keeps one per paired phone, the phone
//! one for its PC). It outlives sessions: transfers wait while the link is
//! down and resume where they stopped when it's back. The protocol is
//! [`mira_proto::FileMsg`]; chunks travel on the link's bulk lane
//! ([`mira_link::SessionHandle::send_bulk`]), below input and controls, and
//! the receiver's acks bound how far the sender runs ahead (so a slow disk
//! never piles chunks up in memory). Every file is checked against the
//! sender's SHA-256 before it's handed over.
//!
//! What's done with received files (where they're saved, asking first,
//! notifications) is the app's: see [`Host`].

mod engine;
pub mod name;

pub use engine::{Decision, Engine, Host, Link, Offered, SessionLink, Snapshot, Status, Transfer};
pub use engine::{ACK_EVERY, CHUNK, WINDOW, human};
