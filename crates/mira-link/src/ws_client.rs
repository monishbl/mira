//! WebSocket client transport (phone / sim side): raw messages; secure
//! them with [`crate::secure::client`].

use crate::error::LinkError;
use crate::secure::MsgPath;
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Connects to `url`: `ws://127.0.0.1:7701/link`, or `unix:@name` for a
/// Linux/Android abstract socket (the phone's USB accessory bridge, which
/// checks that the caller is this app).
pub async fn dial(url: &str, queue: usize) -> Result<MsgPath, LinkError> {
    let t = |e: &dyn std::fmt::Display| LinkError::Transport(e.to_string());
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(name) = url.strip_prefix("unix:@") {
        let stream = abstract_stream(name).map_err(|e| t(&e))?;
        let (ws, _) = tokio_tungstenite::client_async_with_config("ws://127.0.0.1/link", stream, None)
            .await
            .map_err(|e| t(&e))?;
        return Ok(pump(ws, queue));
    }
    let (ws, _) = tokio_tungstenite::connect_async_with_config(url, None, true)
        .await
        .map_err(|e| t(&e))?;
    Ok(pump(ws, queue))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn abstract_stream(name: &str) -> std::io::Result<tokio::net::UnixStream> {
    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
    let s = std::os::unix::net::UnixStream::connect_addr(&addr)?;
    s.set_nonblocking(true)?;
    tokio::net::UnixStream::from_std(s)
}

fn pump<S>(ws: tokio_tungstenite::WebSocketStream<S>, queue: usize) -> MsgPath
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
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
