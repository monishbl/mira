//! WebSocket server transport for axum (daemon side): raw messages; secure
//! them with [`crate::secure::server`].

use crate::secure::MsgPath;
use axum::extract::ws::{Message, WebSocket};
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;

pub fn path(ws: WebSocket, queue: usize) -> MsgPath {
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

    MsgPath {
        tx: out_tx,
        rx: in_rx,
    }
}
