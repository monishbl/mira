use crate::config::LinkConfig;
use crate::error::LinkError;
use crate::frame::{Frame, PROTOCOL_VERSION, PathKind};
use crate::path::PathHandle;
use crate::session::{self, AttachMode, Events, PathWatch, SessionHandle};
use std::future::Future;
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::debug;

/// Opens a new session over `path`. Add more paths with
/// [`SessionHandle::attach`], or let [`keep_path`] manage them.
pub async fn connect(
    mut path: PathHandle,
    kind: PathKind,
    cfg: LinkConfig,
) -> Result<(SessionHandle, Events, PathWatch), LinkError> {
    path.tx
        .send(Frame::Hello {
            version: PROTOCOL_VERSION,
            resume: None,
            kind,
            last_rx: 0,
        })
        .await
        .map_err(|_| LinkError::Transport("closed during handshake".into()))?;
    let reply = tokio::time::timeout(cfg.handshake_timeout, path.rx.recv())
        .await
        .map_err(|_| LinkError::Timeout)?
        .ok_or_else(|| LinkError::Transport("closed during handshake".into()))?;
    match reply {
        Frame::Welcome {
            session_id,
            token,
            last_rx,
            ..
        } => {
            let (handle, events) = session::spawn(session_id, token, cfg, None);
            let watch = handle
                .attach_with(
                    path,
                    kind,
                    AttachMode::Established {
                        peer_last_rx: last_rx,
                    },
                )
                .await?;
            Ok((handle, events, watch))
        }
        Frame::Reject { reason } => Err(LinkError::Rejected(reason)),
        other => Err(LinkError::Protocol(format!(
            "expected Welcome, got {other:?}"
        ))),
    }
}

/// Keeps one path kind attached for the session's whole life: whenever the
/// path drops, redials every `retry` until it works again. This is what makes
/// re-plugging USB (or Wi-Fi coming back) automatic.
///
/// Pass the watch from [`connect`] as `initial` if this kind is already attached.
pub fn keep_path<F, Fut, E>(
    session: SessionHandle,
    kind: PathKind,
    retry: Duration,
    initial: Option<PathWatch>,
    dial: F,
) -> JoinHandle<()>
where
    F: Fn() -> Fut + Send + 'static,
    Fut: Future<Output = Result<PathHandle, E>> + Send,
    E: std::fmt::Display + Send,
{
    tokio::spawn(async move {
        if let Some(w) = initial {
            w.closed().await;
        }
        while !session.is_closed() {
            match dial().await {
                Ok(path) => match session.attach(path, kind).await {
                    Ok(w) => w.closed().await,
                    Err(_) => return,
                },
                Err(e) => debug!(%kind, %e, "dial failed"),
            }
            tokio::time::sleep(retry).await;
        }
    })
}
