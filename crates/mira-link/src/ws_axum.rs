//! WebSocket server transport for axum (daemon side).

use crate::frame::Frame;
use crate::path::PathHandle;
use axum::extract::ws::{Message, WebSocket};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tracing::warn;

/// Wraps an upgraded axum WebSocket as a path.
pub fn path(ws: WebSocket, queue: usize) -> PathHandle {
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

    PathHandle {
        tx: out_tx,
        rx: in_rx,
    }
}
