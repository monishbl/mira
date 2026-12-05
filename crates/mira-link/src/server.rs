use crate::config::LinkConfig;
use crate::error::LinkError;
use crate::frame::{Frame, PROTOCOL_VERSION, PathKind, SessionId, Token};
use crate::path::PathHandle;
use crate::session::{self, AttachMode, Events, SessionHandle};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tracing::info;

/// A newly created session, handed to the application.
pub struct Accepted {
    pub session: SessionHandle,
    pub events: Events,
    /// Kind of the path that created it.
    pub kind: PathKind,
    /// Who opened it (from the path's security handshake).
    pub peer: crate::secure::Peer,
}

struct Entry {
    token: Token,
    handle: SessionHandle,
    /// The device key that opened it (None: plain loopback). Another path
    /// only joins with the same key, so a token alone never moves a
    /// session to a different (or unauthenticated) device.
    key: Option<crate::secure::Key>,
}

/// Accepts paths and routes each one to a new or existing session.
#[derive(Clone)]
pub struct Server {
    cfg: LinkConfig,
    sessions: Arc<Mutex<HashMap<SessionId, Entry>>>,
    incoming: mpsc::Sender<Accepted>,
    changes: Arc<tokio::sync::watch::Sender<u64>>,
}

/// New sessions waiting for the application. It takes them as they come;
/// one that doesn't fit is refused rather than queued without end.
const INCOMING_CAP: usize = 64;

impl Server {
    pub fn new(cfg: LinkConfig) -> (Self, mpsc::Receiver<Accepted>) {
        let (tx, rx) = mpsc::channel(INCOMING_CAP);
        (
            Self {
                cfg,
                sessions: Default::default(),
                incoming: tx,
                changes: Arc::new(tokio::sync::watch::Sender::new(0)),
            },
            rx,
        )
    }

    /// Runs the handshake on a fresh transport. Returns once the path has
    /// been handed to a session (or refused).
    /// `peer` is what the path's security handshake established.
    pub async fn accept(
        &self,
        mut path: PathHandle,
        peer: crate::secure::Peer,
    ) -> Result<(), LinkError> {
        let first = tokio::time::timeout(self.cfg.handshake_timeout, path.rx.recv())
            .await
            .map_err(|_| LinkError::Timeout)?
            .ok_or_else(|| LinkError::Transport("closed during handshake".into()))?;

        let Frame::Hello {
            version,
            resume,
            kind,
            last_rx,
        } = first
        else {
            return Err(LinkError::Protocol("expected Hello".into()));
        };
        if version != PROTOCOL_VERSION {
            let reason = format!("unsupported protocol version {version}");
            let _ = path
                .tx
                .send(Frame::Reject {
                    reason: reason.clone(),
                })
                .await;
            return Err(LinkError::Protocol(reason));
        }

        if let Some(resume) = resume {
            let handle = {
                let mut sessions = self.sessions.lock().unwrap();
                sessions.retain(|_, e| !e.handle.is_closed());
                sessions
                    .get(&resume.session_id)
                    .filter(|e| e.token.matches(&resume.token) && e.key == peer.key())
                    .map(|e| e.handle.clone())
            };
            let Some(handle) = handle else {
                let reason = "unknown session".to_string();
                let _ = path
                    .tx
                    .send(Frame::Reject {
                        reason: reason.clone(),
                    })
                    .await;
                return Err(LinkError::Rejected(reason));
            };
            info!(session = %resume.session_id, %kind, "path resumed into session");
            handle
                .attach_with(
                    path,
                    kind,
                    AttachMode::SendWelcome {
                        peer_last_rx: last_rx,
                        resumed: true,
                    },
                )
                .await?;
            return Ok(());
        }

        let (id, token) = (SessionId::random(), Token::random());
        let (handle, events) = session::spawn(id, token, self.cfg.clone(), Some(self.changes.clone()));
        handle
            .attach_with(
                path,
                kind,
                AttachMode::SendWelcome {
                    peer_last_rx: 0,
                    resumed: false,
                },
            )
            .await?;
        self.sessions.lock().unwrap().insert(
            id,
            Entry {
                token,
                handle: handle.clone(),
                key: peer.key(),
            },
        );
        info!(session = %id, %kind, "new session");
        let accepted = Accepted {
            session: handle.clone(),
            events,
            kind,
            peer,
        };
        if self.incoming.try_send(accepted).is_err() {
            handle.close().await;
            return Err(LinkError::Transport("too many new sessions waiting".into()));
        }
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }

    /// Bumped whenever a session is added, closes, or changes its active
    /// path: wait on this instead of polling [Self::sessions].
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn sessions(&self) -> Vec<SessionHandle> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, e| !e.handle.is_closed());
        sessions.values().map(|e| e.handle.clone()).collect()
    }
}
