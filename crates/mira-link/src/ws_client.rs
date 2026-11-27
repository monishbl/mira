//! WebSocket client transport (phone / sim side).

use crate::error::LinkError;
use crate::frame::Frame;
use crate::path::PathHandle;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::warn;

/// Connects to `url` (e.g. `ws://127.0.0.1:7701/link`) and returns a path.
pub async fn dial(url: &str, queue: usize) -> Result<PathHandle, LinkError> {
    let (ws, _) = tokio_tungstenite::connect_async_with_config(url, None, true)
        .await
        .map_err(|e| LinkError::Transport(e.to_string()))?;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Frame>(queue);
    let (in_tx, in_rx) = mpsc::channel::<Frame>(queue);

    tokio::spawn(async move {
        while let Some(f) = out_rx.recv().await {
            if sink.feed(Message::Binary(f.encode().into())).await.is_err() {
                return;
            }
            while let Ok(f) = out_rx.try_recv() {
                if sink.feed(Message::Binary(f.encode().into())).await.is_err() {
                    return;
                }
            }
            if sink.flush().await.is_err() {
                return;
            }
        }
        let _ = sink.close().await;
    });

    tokio::spawn(async move {
        while let Some(Ok(msg)) = stream.next().await {
            match msg {
                Message::Binary(b) => match Frame::decode(&b) {
                    Ok(f) => {
                        if in_tx.send(f).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        warn!(%e, "undecodable frame; dropping path");
                        return;
                    }
                },
                Message::Close(_) => return,
                _ => {}
            }
        }
    });

    Ok(PathHandle {
        tx: out_tx,
        rx: in_rx,
    })
}
