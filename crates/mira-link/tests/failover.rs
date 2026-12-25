//! End-to-end failover tests over in-memory paths with fault injection.

use bytes::Bytes;
use mira_link::*;
use std::time::Duration;
use tokio::time::timeout;

struct Rig {
    server_sess: SessionHandle,
    server_ev: Events,
    client: SessionHandle,
    client_ev: Events,
    server: Server,
    cfg: LinkConfig,
}

/// Opens a session over a first path of `kind`; returns rig + that path's cutter.
async fn rig(kind: PathKind) -> (Rig, LinkCutter) {
    let cfg = LinkConfig::fast();
    let (server, mut incoming) = Server::new(cfg.clone());
    let (c_end, s_end, cut) = memory_pair(cfg.path_queue);
    let srv = server.clone();
    tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
    let (client, client_ev, _w) = connect(c_end, kind, cfg.clone()).await.unwrap();
    let acc = incoming.recv().await.unwrap();
    (
        Rig {
            server_sess: acc.session,
            server_ev: acc.events,
            client,
            client_ev,
            server,
            cfg,
        },
        cut,
    )
}

impl Rig {
    async fn add_path(&self, kind: PathKind) -> LinkCutter {
        let (c_end, s_end, cut) = memory_pair(self.cfg.path_queue);
        let srv = self.server.clone();
        tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
        self.client.attach(c_end, kind).await.unwrap();
        cut
    }
}

async fn next_matching(ev: &mut Events, mut f: impl FnMut(&Event) -> bool) -> Event {
    timeout(Duration::from_secs(5), async {
        loop {
            let e = ev.recv().await.expect("events closed");
            if f(&e) {
                return e;
            }
        }
    })
    .await
    .expect("timed out waiting for event")
}

/// Collects `n` messages, ignoring other events; asserts strict order.
async fn collect(ev: &mut Events, n: u64) {
    let mut expect = 0u64;
    let mut news = Vec::new();
    timeout(Duration::from_secs(10), async {
        while expect < n {
            match ev.recv().await {
                Some(Event::Message(b)) => {
                    let got = u64::from_le_bytes(b[..8].try_into().unwrap());
                    assert_eq!(got, expect, "out of order / duplicate / gap");
                    expect += 1;
                }
                Some(e) => news.push((expect, e)),
                None => panic!("the session ended after {expect}/{n} messages: {news:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("only received {expect}/{n} messages: {news:?}"));
}

fn msg(i: u64) -> Bytes {
    Bytes::copy_from_slice(&i.to_le_bytes())
}

#[tokio::test]
async fn basic_both_directions() {
    let (mut r, _cut) = rig(PathKind::Lan).await;
    for i in 0..100 {
        r.client.send(msg(i)).await.unwrap();
        r.server_sess.send(msg(i)).await.unwrap();
    }
    collect(&mut r.server_ev, 100).await;
    collect(&mut r.client_ev, 100).await;
}

#[tokio::test]
async fn usb_unplug_mid_stream_loses_nothing() {
    let (mut r, usb) = rig(PathKind::Usb).await;
    let _lan = r.add_path(PathKind::Lan).await;
    next_matching(&mut r.server_ev, |e| *e == Event::PathUp(PathKind::Lan)).await;

    const N: u64 = 20_000;
    let sender = r.server_sess.clone();
    let tx = tokio::spawn(async move {
        for i in 0..N {
            sender.send(msg(i)).await.unwrap();
            if i == N / 3 {
                usb.close(); // yank the cable
            }
        }
    });
    collect(&mut r.client_ev, N).await;
    tx.await.unwrap();
    let st = r.server_sess.stats().await.unwrap();
    assert_eq!(st.active, Some(PathKind::Lan));
}

#[tokio::test]
async fn silent_drop_fails_over_without_loss() {
    // Wi-Fi active, a worse backup path (remote/Tailscale) idle.
    let (mut r, lan) = rig(PathKind::Lan).await;
    let _remote = r.add_path(PathKind::Remote).await;
    next_matching(&mut r.client_ev, |e| *e == Event::PathUp(PathKind::Remote)).await;

    // Wi-Fi goes silent: no FIN, frames just vanish. Only heartbeats notice.
    lan.blackhole(true);
    let sender = r.client.clone();
    tokio::spawn(async move {
        for i in 0..500 {
            sender.send(msg(i)).await.unwrap();
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
    });
    collect(&mut r.server_ev, 500).await;
    assert_eq!(
        r.client.stats().await.unwrap().active,
        Some(PathKind::Remote)
    );
}

#[tokio::test]
async fn resume_after_all_paths_lost() {
    let (mut r, lan) = rig(PathKind::Lan).await;
    lan.close();
    next_matching(&mut r.client_ev, |e| *e == Event::ActivePath(None)).await;

    // Server keeps producing while the phone is fully offline.
    for i in 0..300 {
        r.server_sess.send(msg(i)).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _lan2 = r.add_path(PathKind::Lan).await;
    collect(&mut r.client_ev, 300).await;
}

#[tokio::test]
async fn replug_usb_moves_traffic_back() {
    let (mut r, usb) = rig(PathKind::Usb).await;
    let _lan = r.add_path(PathKind::Lan).await;
    next_matching(&mut r.client_ev, |e| *e == Event::PathUp(PathKind::Lan)).await;
    usb.close();
    next_matching(&mut r.client_ev, |e| {
        *e == Event::ActivePath(Some(PathKind::Lan))
    })
    .await;
    let _usb2 = r.add_path(PathKind::Usb).await;
    next_matching(&mut r.client_ev, |e| {
        *e == Event::ActivePath(Some(PathKind::Usb))
    })
    .await;
}

#[tokio::test]
async fn expired_session_rejects_resume() {
    let (mut r, lan) = rig(PathKind::Lan).await;
    lan.close();
    next_matching(&mut r.server_ev, |e| {
        *e == Event::Closed(CloseReason::Expired)
    })
    .await;
    // Client still lingering? Its linger equals the server's, so it may have
    // expired too; either way the session must end, not silently resume.
    let (c_end, s_end, _cut) = memory_pair(r.cfg.path_queue);
    let srv = r.server.clone();
    tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
    let _ = r.client.attach(c_end, PathKind::Lan).await;
    let ev = next_matching(&mut r.client_ev, |e| matches!(e, Event::Closed(_))).await;
    assert!(matches!(
        ev,
        Event::Closed(CloseReason::Rejected(_) | CloseReason::Expired)
    ));
}

#[tokio::test]
async fn datagrams_flow_and_are_not_retransmitted() {
    let (mut r, _cut) = rig(PathKind::Usb).await;
    r.server_sess.send_datagram(1, Bytes::from_static(b"frame"));
    let ev = next_matching(&mut r.client_ev, |e| matches!(e, Event::Datagram { .. })).await;
    assert_eq!(
        ev,
        Event::Datagram {
            stream: 1,
            payload: Bytes::from_static(b"frame")
        }
    );
    let st = r.server_sess.stats().await.unwrap();
    assert_eq!(st.unacked_frames, 0);
}

/// A consumer that stops reading can't make the session queue without end
/// or stall: past EVENTS_CAP queued messages it closes, and what was
/// delivered before is still whole and in order.
#[tokio::test]
async fn stuck_consumer_closes_instead_of_growing() {
    let (mut r, _cut) = rig(PathKind::Usb).await;
    let n = EVENTS_CAP as u64 + 64;
    let client = r.client.clone();
    tokio::spawn(async move {
        for i in 0..n {
            if client.send(msg(i)).await.is_err() {
                return;
            }
        }
    });
    // The server side doesn't read: wait for its session to give up.
    timeout(Duration::from_secs(10), async {
        while !r.server_sess.is_closed() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("session should close when its consumer is stuck");
    let mut expect = 0u64;
    while let Some(ev) = r.server_ev.recv().await {
        if let Event::Message(b) = ev {
            assert_eq!(u64::from_le_bytes(b[..8].try_into().unwrap()), expect);
            expect += 1;
        }
    }
    assert!(expect <= EVENTS_CAP as u64);
}

/// The server says when sessions come and go (the tray's phone count).
#[tokio::test]
async fn server_reports_session_changes() {
    let cfg = LinkConfig::fast();
    let (server, mut incoming) = Server::new(cfg.clone());
    let mut changes = server.changes();
    changes.borrow_and_update();
    let (c_end, s_end, _cut) = memory_pair(cfg.path_queue);
    let srv = server.clone();
    tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
    let (client, _client_ev, _w) = connect(c_end, PathKind::Usb, cfg.clone()).await.unwrap();
    let _acc = incoming.recv().await.unwrap();
    timeout(Duration::from_secs(2), changes.changed()).await.unwrap().unwrap();
    changes.borrow_and_update();
    client.close().await;
    timeout(Duration::from_secs(5), changes.changed()).await.expect("a close is reported").unwrap();
}

/// A peer whose socket closed (app killed, cable out) is let go after
/// `linger_closed`; one that only went quiet keeps the full `linger`.
#[tokio::test]
async fn closed_transport_lingers_shorter_than_silence() {
    async fn open(cfg: &LinkConfig) -> (Events, LinkCutter, (Server, SessionHandle, SessionHandle, Events)) {
        let (server, mut incoming) = Server::new(cfg.clone());
        let (c_end, s_end, cut) = memory_pair(cfg.path_queue);
        let srv = server.clone();
        tokio::spawn(async move { srv.accept(s_end, mira_link::secure::Peer::Local).await });
        let (client, cev, _w) = connect(c_end, PathKind::Lan, cfg.clone()).await.unwrap();
        let acc = incoming.recv().await.unwrap();
        (acc.events, cut, (server, acc.session, client, cev))
    }
    let cfg = LinkConfig {
        linger: Duration::from_secs(30),
        linger_closed: Duration::from_millis(150),
        ..LinkConfig::fast()
    };
    let (mut ev, cut, _c) = open(&cfg).await;
    cut.close();
    let t = std::time::Instant::now();
    next_matching(&mut ev, |e| *e == Event::Closed(CloseReason::Expired)).await;
    assert!(t.elapsed() < Duration::from_secs(2));

    let (mut ev, cut, _c) = open(&cfg).await;
    cut.blackhole(true);
    next_matching(&mut ev, |e| *e == Event::ActivePath(None)).await;
    let gone = timeout(Duration::from_secs(1), async {
        while let Some(e) = ev.recv().await {
            if matches!(e, Event::Closed(_)) {
                return;
            }
        }
    })
    .await;
    assert!(gone.is_err(), "a silent path keeps the long linger");
}

/// A second path joins a session only when its handshake authenticated the
/// same device key: a stolen token on another key (or plain) is refused.
#[tokio::test]
async fn resume_needs_the_same_device_key() {
    use mira_link::secure::Peer;
    let a = [1u8; 32];
    for (peer, ok) in [(Peer::Unverified { key: a, sas: 1 }, true), (Peer::Device([2u8; 32]), false), (Peer::Local, false)] {
        let cfg = LinkConfig::fast();
        let (server, mut incoming) = Server::new(cfg.clone());
        let (c_end, s_end, _cut) = memory_pair(cfg.path_queue);
        let srv = server.clone();
        tokio::spawn(async move { srv.accept(s_end, Peer::Device(a)).await });
        let (client, _ev, _w) = connect(c_end, PathKind::Usb, cfg.clone()).await.unwrap();
        let _acc = incoming.recv().await.unwrap();
        let (c_end, s_end, _cut2) = memory_pair(cfg.path_queue);
        let srv = server.clone();
        let accepted = tokio::spawn(async move { srv.accept(s_end, peer).await });
        let _ = client.attach(c_end, PathKind::Lan).await;
        assert_eq!(accepted.await.unwrap().is_ok(), ok, "{peer:?}");
    }
}

/// USB tethering ranks between the USB bridges and the LAN: a session on
/// Wi-Fi moves to the tether link once it is stable, and to the accessory
/// / adb bridge above that; unplugging steps back down in the same order,
/// without losing a message.
#[tokio::test]
async fn tether_ranks_between_usb_and_lan() {
    let (mut r, _lan) = rig(PathKind::Lan).await;
    let tether = r.add_path(PathKind::Tether).await;
    next_matching(&mut r.client_ev, |e| *e == Event::ActivePath(Some(PathKind::Tether))).await;
    let usb = r.add_path(PathKind::Usb).await;
    next_matching(&mut r.client_ev, |e| *e == Event::ActivePath(Some(PathKind::Usb))).await;

    const N: u64 = 6_000;
    let sender = r.server_sess.clone();
    let tx = tokio::spawn(async move {
        for i in 0..N {
            sender.send(msg(i)).await.unwrap();
            if i == N / 3 {
                usb.close(); // accessory gone: the tether link takes over
            }
            if i == 2 * N / 3 {
                tether.close(); // cable out: Wi-Fi
            }
        }
    });
    collect(&mut r.client_ev, N).await;
    tx.await.unwrap();
    assert_eq!(r.server_sess.stats().await.unwrap().active, Some(PathKind::Lan));
}

/// With Wi-Fi active and the tether link coming up later, traffic moves
/// to the cable; with only the tether link and the LAN, a silent tether
/// drop fails over to the LAN.
#[tokio::test]
async fn tether_preferred_over_lan_and_fails_over_silently() {
    let (mut r, _lan) = rig(PathKind::Lan).await;
    let tether = r.add_path(PathKind::Tether).await;
    next_matching(&mut r.client_ev, |e| *e == Event::ActivePath(Some(PathKind::Tether))).await;
    assert_eq!(r.client.stats().await.unwrap().active, Some(PathKind::Tether));

    tether.blackhole(true);
    let sender = r.client.clone();
    tokio::spawn(async move {
        for i in 0..300 {
            sender.send(msg(i)).await.unwrap();
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
    });
    collect(&mut r.server_ev, 300).await;
    assert_eq!(r.client.stats().await.unwrap().active, Some(PathKind::Lan));
}

/// A tap made while the link silently dies must not happen when it comes
/// back; what was sent normally around it still arrives, in order.
#[tokio::test]
async fn late_input_is_given_up_and_the_rest_arrives() {
    let (mut r, lan) = rig(PathKind::Lan).await;
    r.client.send(msg(0)).await.unwrap();
    collect(&mut r.server_ev, 1).await;

    lan.blackhole(true);
    let ttl = Duration::from_millis(60);
    r.client.send_expiring(Bytes::from_static(b"late tap"), ttl).await.unwrap();
    r.client.send(msg(1)).await.unwrap();
    next_matching(&mut r.client_ev, |e| *e == Event::ActivePath(None)).await;
    // No path at all: not kept either.
    r.client.send_expiring(Bytes::from_static(b"offline tap"), ttl).await.unwrap();
    let _back = r.add_path(PathKind::Lan).await;
    next_matching(&mut r.client_ev, |e| matches!(e, Event::ActivePath(Some(_)))).await;
    r.client.send_expiring(Bytes::from_static(b"fresh tap"), Duration::from_secs(5)).await.unwrap();

    let mut got = Vec::new();
    while got.len() < 2 {
        if let Event::Message(b) = next_matching(&mut r.server_ev, |e| matches!(e, Event::Message(_))).await {
            got.push(b);
        }
    }
    assert_eq!(got, [msg(1), Bytes::from_static(b"fresh tap")]);
}

/// Moving to another path quickly keeps a fresh tap.
#[tokio::test]
async fn fresh_input_survives_a_failover() {
    let (mut r, usb) = rig(PathKind::Usb).await;
    let _lan = r.add_path(PathKind::Lan).await;
    next_matching(&mut r.client_ev, |e| *e == Event::PathUp(PathKind::Lan)).await;
    usb.blackhole(true);
    r.client.send_expiring(Bytes::from_static(b"tap"), Duration::from_secs(5)).await.unwrap();
    let ev = next_matching(&mut r.server_ev, |e| matches!(e, Event::Message(_))).await;
    assert_eq!(ev, Event::Message(Bytes::from_static(b"tap")));
}

/// Steady incoming traffic must not keep putting the ack off.
#[tokio::test]
async fn acks_are_not_postponed_by_traffic() {
    let (r, _cut) = rig(PathKind::Lan).await;
    let phone = r.client.clone();
    let media = tokio::spawn(async move {
        loop {
            phone.send_datagram(1, Bytes::from_static(b"sound"));
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    r.client.send(msg(0)).await.unwrap();
    // Well before a ping (20 ms) could carry it by chance many times over.
    let start = std::time::Instant::now();
    while r.client.stats().await.unwrap().unacked_frames > 0 {
        assert!(start.elapsed() < Duration::from_millis(200), "no ack");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    media.abort();
}

/// A pulled cable, at many points of a full-speed stream: the receiver has
/// to keep acking and answering pings however fast messages come in, and
/// repeat an ack that went down with the cable. Else the sender's window
/// stays full, or it gives up on the path that works.
#[tokio::test]
async fn unplugging_under_full_load_never_stalls() {
    for round in 0..40u64 {
        let (mut r, usb) = rig(PathKind::Usb).await;
        let _lan = r.add_path(PathKind::Lan).await;
        next_matching(&mut r.server_ev, |e| *e == Event::PathUp(PathKind::Lan)).await;
        let n = 3 * r.cfg.max_unacked_frames as u64;
        let sender = r.server_sess.clone();
        let tx = tokio::spawn(async move {
            for i in 0..n {
                sender.send(msg(i)).await.unwrap();
                if i == round * 150 {
                    usb.close();
                }
            }
        });
        collect(&mut r.client_ev, n).await;
        tx.await.unwrap();
    }
}

/// `Stats` says when each path last heard from the peer: heartbeats keep
/// it fresh on an idle session, and a path gone silent stops it (what the
/// PC's "phone nearby" trust check reads).
#[tokio::test]
async fn last_receive_follows_heartbeats() {
    let (r, lan) = rig(PathKind::Lan).await;
    tokio::time::sleep(r.cfg.heartbeat * 3).await;
    let st = r.server_sess.stats().await.unwrap();
    let p = &st.paths[0];
    assert!(p.up);
    assert!(p.last_rx_ago <= r.cfg.heartbeat * 5, "idle but pinged: {:?}", p.last_rx_ago);
    let wall = std::time::SystemTime::now().duration_since(p.last_rx_at).unwrap();
    assert!(wall <= r.cfg.heartbeat * 5 + Duration::from_millis(50), "{wall:?}");
    // Silent: nothing arrives any more, so the age only grows.
    lan.blackhole(true);
    let quiet = r.cfg.heartbeat * 3;
    tokio::time::sleep(quiet).await;
    if let Some(p) = r.server_sess.stats().await.unwrap().paths.first() {
        assert!(p.last_rx_ago >= quiet - r.cfg.heartbeat, "{:?}", p.last_rx_ago);
    }
}
