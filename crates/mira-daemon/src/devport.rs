//! Serving the device port (7701, open to the Wi-Fi when LAN is on).
//!
//! `axum::serve` sets no timer, so hyper's header-read timeout never fires
//! and a client could hold a connection open forever by trickling bytes.
//! This accept loop serves HTTP/1 with a timer, caps open connections (in
//! total and per address) and tells handlers who connected.

use axum::Router;
use axum::extract::ConnectInfo;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::{debug, warn};

/// Open connections on the device port, all addresses together.
const MAX_CONNS: usize = 256;
/// Open connections from one address (loopback is exempt: the USB bridges
/// and local tools all come from there).
const MAX_PER_IP: usize = 16;
/// Time to send the request headers (also between requests on a kept-alive
/// connection).
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// Connection counts on the device port.
pub struct Limits {
    total: Arc<Semaphore>,
    per_ip: Mutex<HashMap<IpAddr, usize>>,
    max_per_ip: usize,
}

impl Limits {
    pub fn new(total: usize, per_ip: usize) -> Arc<Self> {
        Arc::new(Self {
            total: Arc::new(Semaphore::new(total)),
            per_ip: Mutex::new(HashMap::new()),
            max_per_ip: per_ip,
        })
    }

    /// A slot for one connection from `ip`, or None when full.
    pub fn enter(self: &Arc<Self>, ip: IpAddr) -> Option<Slot> {
        let permit = self.total.clone().try_acquire_owned().ok()?;
        if !ip.is_loopback() {
            let mut m = self.per_ip.lock().unwrap();
            let n = m.entry(ip).or_insert(0);
            if *n >= self.max_per_ip {
                return None;
            }
            *n += 1;
        }
        Some(Slot {
            _permit: permit,
            ip,
            limits: self.clone(),
        })
    }
}

/// Held for as long as a connection is open. Handlers get it as an
/// `Extension<Arc<Slot>>`, so an upgraded WebSocket keeps counting too.
pub struct Slot {
    _permit: OwnedSemaphorePermit,
    ip: IpAddr,
    limits: Arc<Limits>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.ip.is_loopback() {
            return;
        }
        let mut m = self.limits.per_ip.lock().unwrap();
        if let Some(n) = m.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

/// Serves `app` on `listener` until an accept fails for good. Handlers can
/// extract `ConnectInfo<SocketAddr>` and `Extension<Arc<Slot>>`.
pub async fn serve(listener: TcpListener, app: Router) -> std::io::Result<()> {
    let limits = Limits::new(MAX_CONNS, MAX_PER_IP);
    let mut http = hyper::server::conn::http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT);
    loop {
        let (tcp, remote) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                // Out of file handles and the like: wait, don't spin.
                if !matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                ) {
                    warn!(%e, "device port: accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let Some(slot) = limits.enter(remote.ip()) else {
            debug!(%remote, "device port full: connection dropped");
            continue;
        };
        let _ = tcp.set_nodelay(true);
        let slot = Arc::new(slot);
        let svc = app
            .clone()
            .layer(axum::Extension(ConnectInfo(remote)))
            .layer(axum::Extension(slot.clone()));
        let conn = http
            .serve_connection(TokioIo::new(tcp), TowerToHyperService::new(svc))
            .with_upgrades();
        tokio::spawn(async move {
            let _slot = slot;
            if let Err(e) = conn.await {
                debug!(%remote, %e, "device connection ended");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_per_address_and_in_total() {
        let l = Limits::new(4, 2);
        let a: IpAddr = "192.168.1.20".parse().unwrap();
        let b: IpAddr = "192.168.1.21".parse().unwrap();
        let a1 = l.enter(a).unwrap();
        let _a2 = l.enter(a).unwrap();
        assert!(l.enter(a).is_none(), "third from one address");
        drop(a1);
        let _a3 = l.enter(a).unwrap();
        let _b1 = l.enter(b).unwrap();
        let _b2 = l.enter(b).unwrap();
        assert!(l.enter("10.0.0.1".parse().unwrap()).is_none(), "total full");
    }

    #[test]
    fn loopback_has_no_per_address_cap() {
        let l = Limits::new(8, 1);
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        let held: Vec<_> = (0..5).map(|_| l.enter(lo).unwrap()).collect();
        assert_eq!(held.len(), 5);
        assert!(l.per_ip.lock().unwrap().is_empty());
    }
}
