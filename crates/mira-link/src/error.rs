use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LinkError {
    #[error("session closed")]
    Closed,
    #[error("handshake timed out")]
    Timeout,
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("rejected by peer: {0}")]
    Rejected(String),
    #[error("transport error: {0}")]
    Transport(String),
}
