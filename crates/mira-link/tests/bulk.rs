//! The bulk lane (file transfers): reliable, in order, survives failover,
//! and never holds up ordinary messages for long.

use bytes::Bytes;
use mira_link::*;
use std::time::Duration;
use tokio::time::timeout;

async fn rig(kind: PathKind) -> (SessionHandle, Events, SessionHandle, Events, Server, LinkCutter) {
    let cfg = LinkConfig::fast();
    let (server, mut incoming) = Server::new(cfg.clone());
    let (c_end, s_end, cut) = memory_pair(cfg.path_queue);
    let srv = server.clone();
    tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
    let (client, client_ev, _w) = connect(c_end, kind, cfg).await.unwrap();
    let acc = incoming.recv().await.unwrap();
    (acc.session, acc.events, client, client_ev, server, cut)
}

fn tagged(tag: u8, i: u32, len: usize) -> Bytes {
    let mut v = vec![tag; len.max(5)];
    v[1..5].copy_from_slice(&i.to_le_bytes());
    Bytes::from(v)
}

fn untag(b: &Bytes) -> (u8, u32) {
    (b[0], u32::from_le_bytes(b[1..5].try_into().unwrap()))
}

/// Bulk messages arrive exactly once and in order; a control message sent
/// while lots of bulk data waits arrives long before the bulk is done.
#[tokio::test]
async fn control_overtakes_queued_bulk() {
    let (server, _sev, _client, mut cev, _srv, _cut) = rig(PathKind::Lan).await;
    const N: u32 = 400; // 400 x 32 KiB = 12.5 MiB
    let s = server.clone();
    let bulk = tokio::spawn(async move {
        for i in 0..N {
            s.send_bulk(tagged(b'B', i, 32 * 1024)).await.unwrap();
        }
    });
    // Let the bulk lane fill up, then send a tap.
    tokio::time::sleep(Duration::from_millis(20)).await;
    server.send(tagged(b'C', 0, 8)).await.unwrap();
    let mut next_bulk = 0u32;
    let mut control_at = None;
    timeout(Duration::from_secs(20), async {
        while next_bulk < N {
            if let Some(Event::Message(b)) = cev.recv().await {
                match untag(&b) {
                    (b'B', i) => {
                        assert_eq!(i, next_bulk, "bulk out of order / duplicate");
                        next_bulk += 1;
                    }
                    (b'C', _) => control_at = Some(next_bulk),
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    })
    .await
    .expect("bulk didn't finish");
    bulk.await.unwrap();
    let at = control_at.expect("control message lost");
    assert!(at < N / 2, "the tap waited behind {at} of {N} bulk messages");
}

/// A cable pulled mid-transfer loses no bulk data (it moves to Wi-Fi).
#[tokio::test]
async fn bulk_survives_failover() {
    let (server, mut sev, client, mut cev, srv, usb) = rig(PathKind::Usb).await;
    let (c_end, s_end, _lan) = memory_pair(LinkConfig::fast().path_queue);
    tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
    client.attach(c_end, PathKind::Lan).await.unwrap();
    timeout(Duration::from_secs(5), async {
        while let Some(e) = sev.recv().await {
            if e == Event::PathUp(PathKind::Lan) {
                return;
            }
        }
    })
    .await
    .unwrap();
    const N: u32 = 300;
    let s = server.clone();
    let tx = tokio::spawn(async move {
        for i in 0..N {
            s.send_bulk(tagged(b'B', i, 16 * 1024)).await.unwrap();
            if i == N / 3 {
                usb.close();
            }
        }
    });
    let mut next = 0;
    timeout(Duration::from_secs(20), async {
        while next < N {
            if let Some(Event::Message(b)) = cev.recv().await {
                assert_eq!(untag(&b), (b'B', next));
                next += 1;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("only {next}/{N} arrived"));
    tx.await.unwrap();
}
