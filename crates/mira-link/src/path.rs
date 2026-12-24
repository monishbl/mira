use crate::frame::Frame;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

/// One physical path, as two frame channels. Dropping `tx` closes the path.
/// `rx` yielding `None` means the transport is gone.
pub struct PathHandle {
    pub tx: mpsc::Sender<Frame>,
    pub rx: mpsc::Receiver<Frame>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CutState {
    Open,
    Blackhole,
    Closed,
}

/// Fault injection for an in-memory path: unplug or blackhole it.
#[derive(Clone)]
pub struct LinkCutter(Arc<watch::Sender<CutState>>);

impl LinkCutter {
    /// Like pulling a cable: both ends see the path close.
    pub fn close(&self) {
        let _ = self.0.send(CutState::Closed);
    }

    /// Frames are silently dropped (like Wi-Fi going dead without a FIN).
    pub fn blackhole(&self, on: bool) {
        let _ = self.0.send_if_modified(|s| {
            if *s == CutState::Closed {
                return false;
            }
            *s = if on {
                CutState::Blackhole
            } else {
                CutState::Open
            };
            true
        });
    }
}

/// Two connected in-memory path ends plus a cutter for fault injection.
pub fn memory_pair(queue: usize) -> (PathHandle, PathHandle, LinkCutter) {
    let (a_tx, a_out) = mpsc::channel(queue);
    let (b_in_tx, b_rx) = mpsc::channel(queue);
    let (b_tx, b_out) = mpsc::channel(queue);
    let (a_in_tx, a_rx) = mpsc::channel(queue);
    let (state_tx, state_rx) = watch::channel(CutState::Open);
    tokio::spawn(relay(a_out, b_in_tx, state_rx.clone()));
    tokio::spawn(relay(b_out, a_in_tx, state_rx));
    (
        PathHandle { tx: a_tx, rx: a_rx },
        PathHandle { tx: b_tx, rx: b_rx },
        LinkCutter(Arc::new(state_tx)),
    )
}

async fn relay(
    mut from: mpsc::Receiver<Frame>,
    to: mpsc::Sender<Frame>,
    mut state: watch::Receiver<CutState>,
) {
    let mut watching = true;
    loop {
        tokio::select! {
            changed = state.changed(), if watching => {
                if changed.is_err() {
                    watching = false; // cutter dropped; link stays as is
                } else if *state.borrow() == CutState::Closed {
                    return;
                }
            }
            frame = from.recv() => {
                let Some(frame) = frame else {
                    // A dead radio doesn't carry the goodbye either.
                    let _ = state.wait_for(|s| *s != CutState::Blackhole).await;
                    return;
                };
                match *state.borrow() {
                    CutState::Open => {}
                    CutState::Blackhole => continue,
                    CutState::Closed => return,
                }
                if to.send(frame).await.is_err() {
                    return;
                }
            }
        }
    }
}
