//! WebSocket client transport (phone / sim side): raw messages; secure
//! them with [`crate::secure::client`].

use crate::error::LinkError;
use crate::secure::MsgPath;
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Connects to `url` (e.g. `ws://127.0.0.1:7701/link`).
pub async fn dial(url: &str, queue: usize) -> Result<MsgPath, LinkError> {
    let (ws, _) = tokio_tungstenite::connect_async_with_config(url, None, true)
        .await
        .map_err(|e| LinkError::Transport(e.to_string()))?;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Bytes>(queue);
    let (in_tx, in_rx) = mpsc::channel::<Bytes>(queue);

    tokio::spawn(async move {
        while let Some(b) = out_rx.recv().await {
            if sink.feed(Message::Binary(b)).await.is_err() {
                return;
            }
            while let Ok(b) = out_rx.try_recv() {
                if sink.feed(Message::Binary(b)).await.is_err() {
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
                Message::Binary(b) => {
                    if in_tx.send(b).await.is_err() {
                        return;
                    }
                }
                Message::Close(_) => return,
                _ => {}
            }
        }
    });

    Ok(MsgPath {
        tx: out_tx,
        rx: in_rx,
    })
}
