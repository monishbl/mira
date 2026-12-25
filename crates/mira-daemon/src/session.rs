//! One connected phone: answers its messages and pushes live state.

use crate::hub::Hub;
use mira_link::{Accepted, Event};
use mira_proto::{ClientMsg, MediaCmd, ServerMsg, TileState, decode, encode};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::watch;
use tracing::{info, warn};

pub async fn run(hub: Arc<Hub>, acc: Accepted) {
    let Accepted {
        session,
        mut events,
        kind,
        peer,
    } = acc;
    // Nothing below (state, layout, actions, media, input) until the
    // device is trusted: an unknown one only gets the pairing exchange.
    let Some(peer) = crate::pairing::admit(&hub.security, &hub.apk, &session, &mut events, peer).await else {
        return;
    };
    if let Some(k) = peer.key() {
        hub.security.bind_session(k, session.clone());
        hub.security.seen(&k);
    }
    let id = session.id();
    info!(session = %id, %kind, "phone connected");
    let files_key = peer.key();
    let _files = FilesGuard { files: hub.files.clone(), key: files_key, session: id };
    // The desktop API (notifications, clipboard, trust): trusted devices
    // only (`admit` gave `Peer::Device`: Noise IK with a paired key).
    // Both from its Hello on: a phone that only follows this PC (its deck is
    // another PC's) says none, takes neither, and isn't "the phone here".
    let mut continuity = None;

    let mut cfg_rx = hub.config.subscribe();
    let mut toggles_rx = hub.toggles.subscribe();
    let mut audio_rx = hub.audio.as_ref().map(|a| a.state());
    let mut np_rx = hub.media.as_ref().map(|m| m.now_playing());
    let mut np_sent = NpSent::default();
    let (mut ai_last_key, mut ai_last_at, mut ai_due) = (String::new(), tokio::time::Instant::now(), None);
    let mut stats_rx = hub.stats.clone();
    let mut sensors_rx = hub.sensors.clone();
    let mut hardware_rx = hub.hardware.subscribe();
    let mut lite_sent = hardware_rx.borrow().lite;
    let mut extras_rx = hub.extras.subscribe();
    let mut lyrics_rx = hub.lyrics.subscribe();
    let mut services_rx = hub.music_services.subscribe();
    let mut levels_rx = hub.levels.subscribe();
    let mut focus_rx = hub.focus.clone();
    let mut cards_rx = hub.plugin_cards.subscribe();
    let mut hooks_rx = hub.hooks.subscribe();
    let mut weather_rx = hub.weather.subscribe();
    let mut feeds_rx = hub.feeds.subscribe();
    let mut sent_feeds: HashMap<String, mira_proto::Feed> = HashMap::new();
    let mut notify_rx = hub.notify_tx.subscribe();
    let mut controls_rx = hub.notifs.controls.subscribe();
    let mut speech_rx = hub.speech.state.subscribe();
    let mut ai_rx = hub.ai.overview.subscribe();
    let mut asks_rx = hub.asks.list.subscribe();
    let mut steer_rx = hub.steer.info.subscribe();
    steer_rx.borrow_and_update(); // sent after Hello
    let mut obs_rx = hub.obs.state.subscribe();
    let mut discord_rx = hub.discord.state.subscribe();
    let mut meeting_rx = hub.meeting.subscribe();
    let mut dnd_rx = hub.dnd.subscribe();
    let mut presence_rx = hub.presence.subscribe();
    presence_rx.borrow_and_update(); // sent with the Hello's answer
    let mut apk_rx = hub.apk.subscribe();
    apk_rx.borrow_and_update(); // offered after Hello
    let mut ha_rx = hub.ha.entities.subscribe();
    let mut mqtt_rx = hub.mqtt.values.subscribe();
    let mut radio_rx = hub.radio.playing.subscribe();
    let mut sound_rx = hub.sound.state.subscribe();
    let mut hub_events = hub.events.subscribe();
    let mut device_name = String::from("phone");
    let mut toasts_rx = hub.toasts.subscribe();
    let mut shown_for: Option<String> = None; // page auto-shown for the current app
    focus_rx.borrow_and_update(); // sent after Hello, with the layout
    // Start from "seen": the snapshot below covers the current values.
    if let Some(r) = audio_rx.as_mut() {
        r.borrow_and_update();
    }
    if let Some(r) = np_rx.as_mut() {
        r.borrow_and_update();
    }

    let mut sent_states: HashMap<String, TileState> = HashMap::new();
    let mut sent_art: HashSet<String> = HashSet::new();
    let mut held = Held::default();
    let mut link_up = true;
    // Counts this phone for asks while its link is up (just accepted: it is).
    let mut link = crate::asks::PhoneLink::new(hub.asks.clone());

    let send = |msg: ServerMsg| {
        let s = session.clone();
        async move { s.send(encode(&msg)).await.is_ok() }
    };

    // Initial snapshot. The layout follows the device's Hello (it depends
    // on whether it's a phone or a tablet).
    let mut form: Option<String> = None;
    let mut media = Media {
        stats: Some(StatsWatch::new(&hub.stats_watchers, &hub.watch_wake)),
        levels: None,
        quota: None,
        sinks: Default::default(),
        pc_audio: None,
        take: None,
        session: session.clone(),
        logs: None,
        phone: None,
        live: None,
    };
    send(ServerMsg::Audio(hub.audio_state())).await;
    let (shuffle, repeat, liked) = *extras_rx.borrow_and_update();
    send(ServerMsg::MediaExtras { shuffle, repeat, liked }).await;
    let ly = lyrics_rx.borrow_and_update().clone();
    if let Some((key, synced, lines)) = ly {
        send(ServerMsg::Lyrics { key, synced, lines }).await;
    }
    let w = weather_rx.borrow_and_update().clone();
    send(ServerMsg::Weather(w)).await;
    let f = hub.forecast.borrow().clone();
    if let Some(f) = f {
        send(ServerMsg::Forecast(f)).await;
    }
    let feeds = feeds_rx.borrow_and_update().clone();
    push_feeds(&hub, &session, &send, feeds, &mut sent_feeds, &mut sent_art).await;
    let mut sent = Sent::default();
    let cfg = cfg_rx.borrow_and_update().clone();
    send_notes(&send, &cfg, &mut sent).await;
    let services = services_rx.borrow_and_update().clone();
    send(ServerMsg::MusicServices(services)).await;
    let recent: Vec<_> = hub.notifications.lock().unwrap().iter().cloned().collect();
    send(ServerMsg::Notifications(recent)).await;
    let ai = ai_rx.borrow_and_update().clone();
    send(ServerMsg::Ai(ai)).await;
    let asks = asks_rx.borrow_and_update().clone();
    send_asks(&send, asks).await;
    push_states(&hub, &send, &mut sent_states).await;
    if let Some(rx) = &np_rx {
        let np = rx.borrow().clone();
        np_sent.worth_sending(&np); // the baseline
        push_now_playing(&hub, &session, &send, np, &mut sent_art).await;
    }

    loop {
        tokio::select! {
            ev = events.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    Event::Message(bytes) => match decode::<ClientMsg>(&bytes) {
                        Ok(ClientMsg::File(m)) => {
                            if let Some(k) = files_key {
                                hub.files.on_phone_msg(k, m);
                            }
                        }
                        Ok(ClientMsg::PhoneNotif(n)) => {
                            if let Some(k) = files_key {
                                hub.continuity.on_phone(k, n);
                            }
                        }
                        Ok(ClientMsg::PhoneCan(caps)) => hub.continuity.set_caps(id, caps),
                        Ok(ClientMsg::RingEnded) => hub.continuity.ring_ended(id),
                        // Off the loop: the desktop may take its time.
                        Ok(ClientMsg::NotifAct { id, act, text }) => {
                            let (hub, session) = (hub.clone(), session.clone());
                            tokio::spawn(async move {
                                if let Err(text) = hub.notifs.act(id, &act, &text).await {
                                    let _ = session.send(encode(&ServerMsg::Toast { text })).await;
                                }
                            });
                        }
                        Ok(ClientMsg::Dictate { id, op, rate }) => match op.as_str() {
                            "start" => media.take = crate::speech::Take::new(id, rate),
                            "stop" => {
                                if let Some(take) = media.take.take_if(|t| t.id == id) {
                                    let (hub, session) = (hub.clone(), session.clone());
                                    tokio::spawn(async move {
                                        let m = hub.speech.write_down(take).await;
                                        let _ = session.send(encode(&m)).await;
                                    });
                                }
                            }
                            _ => media.take = None,
                        },
                        Ok(msg) => {
                            let had_form = form.is_some();
                            if let ClientMsg::Hello { device_name: n, .. } = &msg {
                                device_name = n.clone();
                                if let Some(k) = files_key {
                                    if continuity.is_none() {
                                        // Files to and from this device go through this session now.
                                        hub.files.attach(k, &session);
                                        continuity = Some(hub.continuity.link_up(k, session.clone()));
                                        // Its path now: the ActivePath event has been.
                                        if let Ok(Ok(st)) = tokio::time::timeout(std::time::Duration::from_millis(200), session.stats()).await {
                                            hub.continuity.set_path(id, st.active);
                                        }
                                    }
                                    hub.files.set_name(k, n);
                                    hub.continuity.set_name(id, n);
                                }
                            }
                            if let ClientMsg::Vitals { battery, charging, .. } = &msg {
                                crate::battery::report(&hub, &device_name, *battery, *charging);
                            }
                            held.saw(form_of(&form), &msg);
                            handle(&hub, &send, msg, &mut form, &mut media, &mut sent, peer).await;
                            media.count_live();
                            if !had_form && form.is_some() {
                                media.phone.get_or_insert_with(crate::dev::PhoneGuard::new);
                                let _ = hub.events.send(crate::hub::HubEvent::PhoneConnected(device_name.clone()));
                            }
                            if !had_form && form.is_some() {
                                sent_states.clear();
                                push_states(&hub, &send, &mut sent_states).await;
                                // Open on the screen linked to the app in use right now.
                                let info = focus_rx.borrow().clone();
                                send(ServerMsg::Focus(info.clone())).await;
                                let steering = hub.steer.info.borrow().clone();
                                send(ServerMsg::AiSteering(steering)).await;
                                let controls = controls_rx.borrow_and_update().clone();
                                send(ServerMsg::NotifControls(controls)).await;
                                let speech = speech_rx.borrow_and_update().msg();
                                send(speech).await;
                                if let Some(page) = info.and_then(|i| page_for(&hub, form_of(&form), &i)) {
                                    send(ServerMsg::ShowPage { page: page.clone() }).await;
                                    shown_for = Some(page);
                                }
                            }
                        }
                        Err(e) => warn!(session = %id, %e, "undecodable message"),
                    },
                    Event::ActivePath(k) => {
                        info!(session = %id, active = ?k, "active path");
                        link.set(k.is_some());
                        link_up = k.is_some();
                        if !link_up {
                            held.release(&hub).await;
                        }
                        hub.continuity.set_path(id, k);
                    }
                    Event::Datagram { stream: mira_proto::STREAM_DICTATION, payload } => {
                        if let Some(t) = &mut media.take {
                            t.push(&payload);
                        }
                    }
                    Event::Datagram { stream, payload } => {
                        if let Some(sink) = media.sinks.get(&stream)
                            && let Err(why) = sink.push(payload)
                        {
                            // The phone would go on showing it as live.
                            media.sinks.remove(&stream);
                            media.count_live();
                            warn!(stream, why, "media stream ended");
                            send(ServerMsg::MediaStatus { stream, ok: false, detail: why.into() }).await;
                        }
                    }
                    Event::Closed(reason) => {
                        info!(session = %id, ?reason, "phone session ended");
                        crate::battery::disconnected(&device_name);
                        let _ = hub.events.send(crate::hub::HubEvent::PhoneDisconnected(device_name.clone()));
                        break;
                    }
                    _ => {}
                }
            }
            Ok(()) = cfg_rx.changed() => {
                // Only what changed goes out: an edit on one screen used to
                // resend notes, cities, the whole layout, the gallery and
                // every tile state to every phone.
                let cfg = cfg_rx.borrow_and_update().clone();
                send_notes(&send, &cfg, &mut sent).await;
                if let Some(f) = form.as_deref() {
                    send_view(&hub, &send, &cfg, f, &mut sent).await;
                }
                // Changed states only: the phone keeps tile states across a
                // new layout (it drops them only on a new session), and a
                // new tile has no state here yet, so it gets one. Resending
                // all of them made a one-tile edit dozens of messages, each a
                // redraw on the phone.
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = apk_rx.changed() => {
                let offer = apk_rx.borrow_and_update().clone();
                if let Some(a) = offer {
                    send(offer_of(&a)).await;
                }
            }
            Ok(()) = dnd_rx.changed() => {
                let on = *dnd_rx.borrow_and_update();
                send(ServerMsg::Dnd { on }).await;
            }
            Ok(()) = presence_rx.changed() => {
                let state = *presence_rx.borrow_and_update();
                send(ServerMsg::Presence { state }).await;
            }
            Ok(()) = obs_rx.changed() => {
                obs_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
                if form.is_some() {
                    send_catalog(&hub, &send, &mut sent).await; // scenes may have changed
                }
            }
            Ok(e) = hub_events.recv() => {
                if let (crate::hub::HubEvent::ShowPage(p), Some(f)) = (e, form.as_deref()) {
                    let id = hub.config.borrow().layout(f).pages.into_iter().find(|x| x.id == p || x.name.eq_ignore_ascii_case(&p)).map(|x| x.id);
                    if let Some(page) = id {
                        send(ServerMsg::ShowPage { page }).await;
                    }
                }
            }
            Ok(()) = discord_rx.changed() => {
                discord_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = meeting_rx.changed() => {
                meeting_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = radio_rx.changed() => {
                radio_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = sound_rx.changed() => {
                sound_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = mqtt_rx.changed() => {
                mqtt_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = ha_rx.changed() => {
                ha_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = ai_rx.changed() => {
                let ai = ai_rx.borrow_and_update().clone();
                // Status changes go now; token counts that merely ticked up
                // wait (at most 15 s) and go out together.
                let key = ai_key(&ai);
                if key != ai_last_key || ai_last_at.elapsed() >= AI_EVERY {
                    ai_last_key = key;
                    ai_last_at = tokio::time::Instant::now();
                    ai_due = None;
                    send(ServerMsg::Ai(ai)).await;
                } else if ai_due.is_none() {
                    ai_due = Some(ai_last_at + AI_EVERY);
                }
            }
            _ = tokio::time::sleep_until(ai_due.unwrap_or_else(tokio::time::Instant::now)), if ai_due.is_some() => {
                ai_due = None;
                ai_last_at = tokio::time::Instant::now();
                let ai = ai_rx.borrow().clone();
                ai_last_key = ai_key(&ai);
                send(ServerMsg::Ai(ai)).await;
            }
            Ok(n) = notify_rx.recv() => {
                send(ServerMsg::Notification(n)).await;
            }
            Ok(()) = controls_rx.changed(), if form.is_some() => {
                let controls = controls_rx.borrow_and_update().clone();
                send(ServerMsg::NotifControls(controls)).await;
            }
            Ok(()) = speech_rx.changed(), if form.is_some() => {
                let speech = speech_rx.borrow_and_update().msg();
                send(speech).await;
            }
            Ok(()) = feeds_rx.changed() => {
                let feeds = feeds_rx.borrow_and_update().clone();
                push_feeds(&hub, &session, &send, feeds, &mut sent_feeds, &mut sent_art).await;
            }
            Ok(()) = weather_rx.changed() => {
                let w = weather_rx.borrow_and_update().clone();
                // The forecast is set just before the weather: send both.
                let f = hub.forecast.borrow().clone();
                if let Some(f) = f {
                    send(ServerMsg::Forecast(f)).await;
                }
                send(ServerMsg::Weather(w)).await;
            }
            Ok(()) = steer_rx.changed() => {
                let info = steer_rx.borrow_and_update().clone();
                send(ServerMsg::AiSteering(info)).await;
            }
            Ok(()) = asks_rx.changed() => {
                let asks = asks_rx.borrow_and_update().clone();
                send_asks(&send, asks).await;
            }
            Ok(()) = hooks_rx.changed() => {
                hooks_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(()) = cards_rx.changed() => {
                cards_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Ok(text) = toasts_rx.recv() => {
                send(ServerMsg::Toast { text }).await;
            }
            Ok(()) = toggles_rx.changed() => {
                toggles_rx.borrow_and_update();
                push_states(&hub, &send, &mut sent_states).await;
            }
            Some(st) = changed(&mut audio_rx) => {
                send(ServerMsg::Audio(st)).await;
                push_states(&hub, &send, &mut sent_states).await;
            }
            Some(np) = changed(&mut np_rx) => {
                // The phone runs the clock between updates: skip ones where
                // only the position moved as expected.
                if np_sent.worth_sending(&np) {
                    push_now_playing(&hub, &session, &send, np, &mut sent_art).await;
                }
            }
            Ok(()) = focus_rx.changed() => {
                let info = focus_rx.borrow_and_update().clone();
                send(ServerMsg::Focus(info.clone())).await;
                if let (Some(f), Some(info)) = (form.as_deref(), info) {
                    match page_for(&hub, f, &info) {
                        Some(page) if shown_for.as_deref() != Some(page.as_str()) => {
                            send(ServerMsg::ShowPage { page: page.clone() }).await;
                            shown_for = Some(page);
                        }
                        Some(_) => {}
                        None => shown_for = None,
                    }
                }
            }
            Ok(()) = stats_rx.changed() => {
                let st = stats_rx.borrow_and_update().clone();
                if media.stats.is_some() && link_up {
                    send(ServerMsg::Stats(st)).await;
                }
            }
            Ok(()) = extras_rx.changed() => {
                let (shuffle, repeat, liked) = *extras_rx.borrow_and_update();
                send(ServerMsg::MediaExtras { shuffle, repeat, liked }).await;
            }
            Ok(()) = services_rx.changed() => {
                let services = services_rx.borrow_and_update().clone();
                send(ServerMsg::MusicServices(services)).await;
            }
            Ok(()) = lyrics_rx.changed() => {
                let ly = lyrics_rx.borrow_and_update().clone();
                if let Some((key, synced, lines)) = ly {
                    send(ServerMsg::Lyrics { key, synced, lines }).await;
                }
            }
            r = levels_rx.recv() => {
                if let Ok(bands) = r
                    && media.levels.is_some()
                    && link_up
                {
                    // Not while the phone is away: they'd queue up and replay.
                    send(ServerMsg::Levels { bands }).await;
                }
            }
            Ok(()) = hardware_rx.changed() => {
                let hw = hardware_rx.borrow_and_update().clone();
                // GPU and battery figures while stats are on show; lite
                // mode whenever it flips.
                let lite_changed = hw.lite != lite_sent;
                if media.stats.is_some() || lite_changed {
                    lite_sent = hw.lite;
                    send(ServerMsg::Hardware(hw)).await;
                }
                // Lite mode hides the visualizer and lyrics.
                if lite_changed && form.is_some() {
                    send_unsupported(&hub, &send, &mut sent).await;
                }
            }
            Ok(()) = sensors_rx.changed() => {
                let se = sensors_rx.borrow_and_update().clone();
                if media.stats.is_some() {
                    send(ServerMsg::Sensors(se)).await;
                }
                // What this PC can show follows the sensors (read once at
                // start, in the background).
                if form.is_some() {
                    send_unsupported(&hub, &send, &mut sent).await;
                }
            }
        }
    }
    // However the session ended, nothing stays pressed on the PC.
    held.release(&hub).await;
}

/// What this phone is holding down. If its link breaks, the release can't
/// arrive (or arrives much later): the PC lets go by itself.
#[derive(Default)]
struct Held {
    /// (form, tile)
    tiles: HashSet<(String, String)>,
    keys: HashSet<String>,
    buttons: HashSet<u8>,
}

impl Held {
    fn saw(&mut self, form: &str, msg: &ClientMsg) {
        use mira_proto::InputMsg as I;
        match msg {
            ClientMsg::Press { tile } => {
                self.tiles.insert((form.into(), tile.clone()));
            }
            ClientMsg::Release { tile } => {
                self.tiles.remove(&(form.to_string(), tile.clone()));
            }
            ClientMsg::Input(I::Key { key, down: true }) => {
                self.keys.insert(key.clone());
            }
            ClientMsg::Input(I::Key { key, down: false }) => {
                self.keys.remove(key);
            }
            ClientMsg::Input(I::Button { button, down: true }) => {
                self.buttons.insert(*button);
            }
            ClientMsg::Input(I::Button { button, down: false }) => {
                self.buttons.remove(button);
            }
            _ => {}
        }
    }

    async fn release(&mut self, hub: &Arc<Hub>) {
        use mira_proto::InputMsg as I;
        for (form, tile) in self.tiles.drain() {
            info!(tile, "the phone is gone: letting go");
            hub.release_lost(&form, &tile).await;
        }
        for key in self.keys.drain() {
            hub.input_event(I::Key { key, down: false });
        }
        for button in self.buttons.drain() {
            hub.input_event(I::Button { button, down: false });
        }
    }
}

/// Detaches the session from file sharing however the session ends.
struct FilesGuard {
    files: Arc<crate::files::Files>,
    key: Option<mira_link::secure::Key>,
    session: mira_link::SessionId,
}

impl Drop for FilesGuard {
    fn drop(&mut self) {
        if let Some(k) = self.key {
            self.files.detach(k, self.session);
        }
    }
}

/// Media streams owned by one phone session; dropped with it.
/// Counts this phone as showing stats while held.
struct StatsWatch(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl StatsWatch {
    /// Counts one watcher and wakes the samplers, which sleep (no polling)
    /// while their count is 0.
    fn new(n: &std::sync::Arc<std::sync::atomic::AtomicUsize>, wake: &crate::hub::WatchWake) -> Self {
        n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        wake.wake();
        Self(n.clone())
    }
}

impl Drop for StatsWatch {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

struct Media {
    /// Set while the phone shows stats (older apps never say: always on).
    stats: Option<StatsWatch>,
    levels: Option<StatsWatch>,
    quota: Option<StatsWatch>,
    sinks: std::collections::HashMap<u8, crate::media::Sink>,
    pc_audio: Option<crate::media::PcAudio>,
    /// What its user is saying ([`ClientMsg::Dictate`]).
    take: Option<crate::speech::Take>,
    session: mira_link::SessionHandle,
    /// Logs this phone follows (dev task / container / service sheet).
    logs: Option<crate::dev::Follow>,
    /// Counts this phone as connected (after its Hello).
    phone: Option<crate::dev::PhoneGuard>,
    /// Its mic, camera or the PC's sound is on.
    live: Option<crate::media::Live>,
}

impl Media {
    fn count_live(&mut self) {
        let on = !self.sinks.is_empty() || self.pc_audio.is_some();
        if on != self.live.is_some() {
            self.live = on.then(crate::media::Live::new);
        }
    }
}

fn offer_of(a: &crate::update::Apk) -> ServerMsg {
    ServerMsg::AppUpdate {
        version: a.version.clone(),
        size: a.bytes.len() as u64,
        sha256: a.sha256.clone(),
    }
}

async fn handle<F, Fut>(
    hub: &Arc<Hub>,
    send: &F,
    msg: ClientMsg,
    form: &mut Option<String>,
    media: &mut Media,
    sent: &mut Sent,
    peer: mira_link::secure::Peer,
) where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    match msg {
        ClientMsg::Hello {
            device_name,
            platform,
            app_version,
            form: device_form,
            ..
        } => {
            info!(
                device_name,
                platform, app_version, device_form, "device hello"
            );
            // Before the Welcome: a phone that hears none by then knows
            // this PC doesn't say (an older one) and counts it as active.
            let state = *hub.presence.borrow();
            send(ServerMsg::Presence { state }).await;
            send(ServerMsg::Welcome {
                daemon_version: env!("CARGO_PKG_VERSION").into(),
                host: crate::hostname(),
                os: std::env::consts::OS.into(),
                lan_urls: hub.lan_urls.clone(),
                pubkey: hub.security.identity.public.to_vec(),
            })
            .await;
            if let Some(k) = peer.key() {
                hub.security.trust(&k, &device_name); // keeps the name fresh
                // What this PC takes (phone notifications…): older PCs
                // never say it, so phones send them nothing.
                send(ServerMsg::Continuity(crate::continuity::CAPS)).await;
            }
            // A (re-)Hello gets the whole view.
            sent.clear_view();
            let cfg = hub.config.borrow().clone();
            send_view(hub, send, &cfg, &device_form, sent).await;
            let on = *hub.dnd.borrow();
            send(ServerMsg::Dnd { on }).await;
            // Every GPU / battery, and lite mode (the phone may lower its
            // frame rate).
            let hw = hub.hardware.borrow().clone();
            send(ServerMsg::Hardware(hw)).await;
            let macs = tokio::task::spawn_blocking(|| crate::wol::macs().to_vec()).await.unwrap_or_default();
            send(ServerMsg::Wake { macs }).await;
            let offer = hub.apk.borrow().clone();
            if let Some(a) = offer {
                send(offer_of(&a)).await;
            }
            // Windows blocking Wi-Fi (network set to Public): say why the
            // phone only connects over USB.
            if let Some(text) = crate::winnet::warning() {
                send(ServerMsg::Toast { text }).await;
            }
            *form = Some(device_form);
        }
        ClientMsg::Echo { n, sent_us } => {
            send(ServerMsg::Echo { n, sent_us }).await;
        }
        ClientMsg::Press { tile } => hub.press(form_of(form), &tile).await,
        ClientMsg::Release { tile } => hub.release(form_of(form), &tile).await,
        ClientMsg::Slider { tile, value } => hub.slider(form_of(form), &tile, value).await,
        ClientMsg::Note(op) => {
            if let Err(e) = hub.apply_note(op) {
                warn!("checklist change refused: {e:#}");
            }
        }
        ClientMsg::Edit(edit) => {
            info!(?edit, "layout edit");
            if let Err(e) = hub.apply_edit(form_of(form), edit) {
                warn!("layout edit refused: {e:#}");
                send(ServerMsg::EditRejected {
                    reason: format!("{e:#}"),
                })
                .await;
            }
        }
        ClientMsg::System { cmd } => crate::system::run(cmd),
        ClientMsg::WatchStats { on } => {
            if on != media.stats.is_some() {
                media.stats = on.then(|| StatsWatch::new(&hub.stats_watchers, &hub.watch_wake));
            }
        }
        ClientMsg::Vitals { battery, charging, rss_mb, path } => {
            // (The battery itself goes to crate::battery; scripts/soak.py reads this line.)
            info!(battery, charging, rss_mb, path, "phone vitals");
        }
        ClientMsg::Logs { source, follow } => {
            media.logs = None;
            if follow {
                media.logs = Some(crate::dev::follow(hub.clone(), media.session.clone(), source));
            } else if !source.is_empty() {
                let (title, lines) = match crate::dev::logs(hub, &source, true).await {
                    Ok(x) => x,
                    Err(e) => (source.clone(), vec![format!("{e:#}")]),
                };
                send(ServerMsg::Logs { source, title, lines }).await;
            }
        }
        ClientMsg::ApkChunk { offset } => {
            let apk = hub.apk.borrow().clone();
            if let Some(a) = apk {
                let total = a.bytes.len() as u64;
                let start = offset.min(total) as usize;
                let end = (start + crate::update::APK_CHUNK).min(a.bytes.len());
                send(ServerMsg::ApkChunk {
                    offset: start as u64,
                    total,
                    bytes: a.bytes[start..end].to_vec(),
                })
                .await;
            }
        }
        ClientMsg::SetWorldCities { cities } => {
            let saved = hub.update_config(|cfg| {
                cfg.integrations.world_cities = cities;
                true
            });
            if let Err(e) = saved {
                warn!("world cities not saved: {e:#}");
            }
        }
        ClientMsg::Players => {
            if let Some(m) = &hub.media {
                let (list, current) = m.players();
                send(ServerMsg::Players { list, current }).await;
            }
        }
        ClientMsg::MediaSelect { player } => {
            if let Some(m) = &hub.media {
                m.select(&player);
            }
        }
        ClientMsg::SetDefaultAudio { target } => {
            // Like the device widget: what plays on the old one moves too
            // (in the background: that waits a moment for PipeWire). Mira's
            // own virtual devices aren't in its list: those are just set.
            let hub = hub.clone();
            tokio::spawn(async move {
                let res = if target.starts_with("out:mira_") || target.starts_with("in:mira_") {
                    match &hub.audio {
                        Some(a) => a.set_default(&target).await.map_err(|e| anyhow::anyhow!("{e}")),
                        None => Ok(()),
                    }
                } else {
                    crate::audiodev::switch_to(&hub, &target).await.map(|_| ())
                };
                if let Err(e) = res {
                    warn!("set default device failed: {e:#}");
                }
            });
        }
        ClientMsg::Media(MediaCmd::Like(on)) => {
            let hub = hub.clone();
            tokio::spawn(async move {
                let player = hub.media.as_ref().and_then(|m| m.now_playing().borrow().as_ref().map(|n| n.player.clone())).unwrap_or_default();
                if let Err(e) = crate::feeds::music::set_liked(&hub, &player, on).await {
                    let text = crate::net::hide_urls(&e.to_string());
                    warn!("like failed: {text}");
                    hub.toast(text);
                }
                hub.extras_refresh.notify_one();
            });
        }
        ClientMsg::Media(cmd) => {
            let res = match &hub.media {
                Some(m) => m.control(cmd).await.map_err(|e| e.to_string()),
                None => Ok(()),
            };
            if let Err(e) = res {
                warn!(%e, "media control failed");
            }
            hub.extras_refresh.notify_one();
        }
        ClientMsg::WatchLevels { on } => {
            if on != media.levels.is_some() {
                media.levels = on.then(|| StatsWatch::new(&hub.levels_watchers, &hub.watch_wake));
            }
        }
        // Only reaches us over a paired (or USB) phone link.
        ClientMsg::AgentAnswer { id, answer } => {
            // Older phones send this without AgentFocus first.
            if answer == mira_proto::AgentAnswer::OpenOnPc
                && let Some(pid) = hub.asks.pid(&id)
            {
                mira_platform::focus::focus_process(pid);
            }
            hub.asks.answer(&id, answer);
        }
        ClientMsg::AgentFocus { id } => {
            let focused = hub.asks.pid(&id).is_some_and(mira_platform::focus::focus_process);
            if !focused {
                send(ServerMsg::Toast { text: "Answer it in the terminal on the PC".into() }).await;
            }
        }
        // A touch on the card: it stays on the phone (see Asks::seen).
        ClientMsg::AgentSeen { id } => hub.asks.seen(&id),
        ClientMsg::SetAskRoute { profile, route } => {
            let saved = hub.update_config(|cfg| {
                cfg.integrations.ai_questions.set(profile.trim(), &route);
                true
            });
            if let Err(e) = saved {
                warn!("AI question route not saved: {e:#}");
            }
        }
        ClientMsg::AgentProgress { id, step, answers } => hub.asks.progress(&id, step, answers),
        // Deprecated (1.11–1.12 phones): the PC no longer has an offline
        // mode, so the old switch does nothing.
        ClientMsg::SetOffline { .. } => {}
        ClientMsg::WantArt { key } => {
            // Only covers the PC itself referenced (the queue, what's
            // playing): the phone can't make the PC fetch any URL.
            let known = hub.feeds.borrow().values().any(|f| f.items.iter().any(|i| i.image.as_deref() == Some(key.as_str())))
                || hub.media.as_ref().is_some_and(|m| m.now_playing().borrow().as_ref().and_then(|n| n.art_key.as_deref()) == Some(key.as_str()));
            if known {
                let (hub, send_art) = (hub.clone(), media.session.clone());
                tokio::spawn(async move {
                    if let Some(bytes) = hub.art(&key).await {
                        let _ = send_art.send(encode(&ServerMsg::Art { key, bytes })).await;
                    }
                });
            }
        }
        ClientMsg::MusicConnect { id } => {
            // Connect probes for seconds; the session keeps handling taps
            // meanwhile and the toast follows when it's done.
            let (hub, session) = (hub.clone(), media.session.clone());
            tokio::spawn(async move {
                let text = match crate::feeds::services::connect(&hub, &id).await {
                    Ok(m) => m,
                    Err(e) => format!("{e:#}"),
                };
                let _ = session.send(encode(&ServerMsg::Toast { text })).await;
            });
        }
        ClientMsg::WatchQuota { on } => {
            if on != media.quota.is_some() {
                media.quota = on.then(|| StatsWatch::new(&hub.quota_watchers, &hub.watch_wake));
                if on {
                    hub.quota_wake.notify_one();
                }
            }
        }
        ClientMsg::SetVolume { target, volume } => {
            if let Err(e) = hub.set_volume(&target, volume).await {
                warn!(%e, "set volume failed");
            }
        }
        ClientMsg::Input(ev) => hub.input_event(ev),
        // Beside the session: some of these ask a server first.
        ClientMsg::FeedTap { feed, tap } => {
            let hub = hub.clone();
            tokio::spawn(async move { hub.feed_tap(&feed, &tap).await });
        }
        ClientMsg::AiDetail { session: id } => {
            {
                let (hub, id) = (hub.clone(), id.clone());
                tokio::spawn(async move { hub.steer.look(&hub, &id).await });
            }
            let ai = hub.ai.clone();
            if let Ok(Some(d)) = tokio::task::spawn_blocking(move || ai.detail(&id)).await {
                send(ServerMsg::AiDetail(d)).await;
            }
        }
        // Apps before 1.13 vouched for their key over plain USB. Nothing
        // pairs silently now: keys are trusted only through the code typed
        // on the PC (see crate::pairing).
        ClientMsg::RegisterDevice { .. } => warn!("device registration refused (pair with the code instead)"),
        // Already paired: nothing to cancel.
        ClientMsg::PairCancel => {}
        ClientMsg::AiSteer(m) => {
            // Beside the session: starting Claude Code takes a moment.
            let (hub, session) = (hub.clone(), media.session.clone());
            tokio::spawn(async move {
                let id = m.id.clone();
                let (ok, text) = match hub.steer.run(&hub, m).await {
                    Ok(t) => (true, t),
                    Err(e) => (false, format!("{e:#}")),
                };
                let _ = session.send(encode(&ServerMsg::AiSteered { id, ok, text })).await;
            });
        }
        ClientMsg::Unpair => {
            if let Some(k) = peer.key() {
                info!("the phone forgot this PC: removing it here too");
                hub.security.revoke(&crate::security::hex(&k)).await;
            }
        }
        // Taken by the session loop.
        ClientMsg::File(_)
        | ClientMsg::PhoneNotif(_)
        | ClientMsg::PhoneCan(_)
        | ClientMsg::RingEnded
        | ClientMsg::NotifAct { .. }
        | ClientMsg::Dictate { .. } => {}
        ClientMsg::MediaOpen { stream, kind } => {
            media.sinks.remove(&stream); // replace any previous stream
            let res = match kind {
                mira_proto::MediaKind::Mic { rate, channels } => {
                    let device = hub.config.borrow().integrations.windows_mic_device.clone();
                    crate::media::open_mic(rate, channels, &device).await
                }
                mira_proto::MediaKind::Camera { width, height, fps } => {
                    crate::media::open_camera(width, height, fps).await
                }
            };
            let (ok, detail) = match res {
                Ok(sink) => {
                    let t = sink.target.clone();
                    media.sinks.insert(stream, sink);
                    (true, t)
                }
                Err(e) => {
                    warn!("media stream {stream} refused: {e:#}");
                    (false, format!("{e:#}"))
                }
            };
            send(ServerMsg::MediaStatus { stream, ok, detail }).await;
        }
        ClientMsg::MediaClose { stream } => {
            if media.sinks.remove(&stream).is_some() {
                info!(stream, "media stream closed");
            }
        }
        ClientMsg::PcAudio { on } => {
            media.pc_audio = None;
            if on {
                match crate::media::start_pc_audio(media.session.clone()) {
                    Ok(a) => {
                        media.pc_audio = Some(a);
                        send(ServerMsg::PcAudioFormat {
                            rate: crate::media::PC_AUDIO_RATE,
                            channels: crate::media::PC_AUDIO_CHANNELS,
                        })
                        .await;
                    }
                    Err(e) => {
                        send(ServerMsg::MediaStatus {
                            stream: mira_proto::STREAM_PC_AUDIO,
                            ok: false,
                            detail: format!("{e:#}"),
                        })
                        .await;
                    }
                }
            }
        }
        ClientMsg::SetMute { target, mute } => {
            if let Some(a) = &hub.audio
                && let Err(e) = a.set_mute(&target, Some(mute)).await
            {
                warn!(%e, "set mute failed");
            }
        }
    }
}

/// Sends only tile states that changed since the last push.
async fn push_states<F, Fut>(hub: &Hub, send: &F, sent: &mut HashMap<String, TileState>)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for (tile, state) in hub.tile_states() {
        if sent.get(&tile) != Some(&state) {
            sent.insert(tile.clone(), state.clone());
            send(ServerMsg::TileState { tile, state }).await;
        }
    }
}

/// Token counts in the AI overview go to phones at most this often.
const AI_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// What makes an AI overview update urgent: sessions and their status.
/// What goes to the phone at once when it changes: statuses, and the
/// live limits (a rate-limit note or fresh numbers show at once).
fn ai_key(a: &mira_proto::AiOverview) -> String {
    let mut k: String = a.sessions.iter().map(|s| format!("{}:{}:{}|", s.id, s.status, s.detail)).collect();
    k.push_str(&a.usage.quota_note);
    for q in &a.usage.quota {
        k.push_str(&format!("|{}:{}:{}", q.profile, q.label, q.used_pct));
    }
    k
}

/// What the phone last got for "now playing", to skip position-only updates.
#[derive(Default)]
pub(crate) struct NpSent {
    last: Option<(mira_proto::NowPlaying, std::time::Instant)>,
}

impl NpSent {
    pub(crate) fn worth_sending(&mut self, np: &Option<mira_proto::NowPlaying>) -> bool {
        let now = std::time::Instant::now();
        let send = match (&self.last, np) {
            (Some((old, at)), Some(new)) => {
                let same = mira_proto::NowPlaying { position_ms: None, ..old.clone() }
                    == mira_proto::NowPlaying { position_ms: None, ..new.clone() };
                let elapsed = at.elapsed().as_millis() as u64;
                let expected = old.position_ms.map(|p| if old.playing { p + elapsed } else { p });
                let drift = match (expected, new.position_ms) {
                    (Some(e), Some(p)) => e.abs_diff(p),
                    (None, None) => 0,
                    _ => u64::MAX,
                };
                // A seek or a stall shows as drift; resync now and then anyway.
                !same || drift > 2_000 || elapsed > 30_000
            }
            (None, None) => false,
            _ => true,
        };
        if send {
            self.last = np.clone().map(|n| (n, now));
        }
        send
    }
}

async fn push_now_playing<F, Fut>(
    hub: &Arc<Hub>,
    session: &mira_link::SessionHandle,
    send: &F,
    np: Option<mira_proto::NowPlaying>,
    sent_art: &mut HashSet<String>,
) where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let art = np.as_ref().and_then(|n| n.art_key.clone());
    // The title now; the cover when it's here.
    send(ServerMsg::NowPlaying(np)).await;
    if let Some(key) = art
        && sent_art.insert(key.clone())
    {
        send_art(hub, session, vec![key]);
    }
}

/// Like `watch::Receiver::changed`, but pends forever for `None`.
async fn changed<T: Clone>(rx: &mut Option<watch::Receiver<T>>) -> Option<T> {
    match rx {
        Some(r) => match r.changed().await {
            Ok(()) => Some(r.borrow_and_update().clone()),
            Err(_) => {
                *rx = None;
                None
            }
        },
        None => std::future::pending().await,
    }
}

fn form_of(form: &Option<String>) -> &str {
    form.as_deref().unwrap_or("phone")
}

/// The first screen in this device's layout that follows `info.app`.
fn page_for(hub: &Hub, form: &str, info: &mira_proto::FocusInfo) -> Option<String> {
    hub.config
        .borrow()
        .layout(form)
        .pages
        .into_iter()
        .find(|p| mira_platform::focus::matches(info, &p.apps))
        .map(|p| p.id)
}

/// What this phone last got of the config-derived messages, so a change
/// sends only the parts that differ. `None`: not sent yet.
#[derive(Default)]
struct Sent {
    notes: Option<Vec<mira_proto::Note>>,
    cities: Option<Vec<String>>,
    routes: Option<crate::config::AskRoutes>,
    layout: Option<mira_proto::Layout>,
    parents: Option<Vec<(String, String)>>,
    catalog: Option<Arc<Vec<mira_proto::CatalogEntry>>>,
    unsupported: Option<Vec<String>>,
}

impl Sent {
    fn clear_view(&mut self) {
        (self.layout, self.parents, self.catalog, self.unsupported) = (None, None, None, None);
    }
}

/// Checklists and world clock cities, when they changed.
async fn send_notes<F, Fut>(send: &F, cfg: &crate::config::Config, sent: &mut Sent)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    if sent.notes.as_ref() != Some(&cfg.notes) {
        sent.notes = Some(cfg.notes.clone());
        send(ServerMsg::Notes(cfg.notes.clone())).await;
    }
    let cities = &cfg.integrations.world_cities;
    if sent.cities.as_ref() != Some(cities) {
        sent.cities = Some(cities.clone());
        send(ServerMsg::WorldCities { cities: cities.clone() }).await;
    }
    let routes = &cfg.integrations.ai_questions;
    if sent.routes.as_ref() != Some(routes) {
        sent.routes = Some(routes.clone());
        let (route, profiles) = ask_routes(routes, crate::admin::claude_profiles());
        send(ServerMsg::AskRoutes { route, profiles }).await;
    }
}

/// [`ServerMsg::AskRoutes`]: the default route and each profile's own
/// ("" = the default), for the profiles on disk (`found`) and any other
/// with a route set (its folder may be gone; it can still be cleared).
fn ask_routes(r: &crate::config::AskRoutes, found: Vec<String>) -> (String, Vec<(String, String)>) {
    let mut names = found;
    for p in r.profiles.keys() {
        if !names.contains(p) {
            names.push(p.clone());
        }
    }
    let own = |p: &str| {
        r.profiles.get(p).and_then(|x| crate::asks::Route::parse(x)).map_or("", |x| x.as_str()).to_string()
    };
    let route = crate::asks::Route::parse(&r.route).unwrap_or_default().as_str().to_string();
    let profiles = names
        .into_iter()
        .map(|p| {
            let o = own(&p);
            (p, o)
        })
        .collect();
    (route, profiles)
}

/// Layout, sub-page links, gallery and unsupported entries, each only when
/// it changed (in the order a Hello always sent them).
async fn send_view<F, Fut>(hub: &Hub, send: &F, cfg: &crate::config::Config, form: &str, sent: &mut Sent)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let layout = cfg.layout(form);
    if sent.layout.as_ref() != Some(&layout) {
        sent.layout = Some(layout.clone());
        send(ServerMsg::Layout(layout)).await;
    }
    let links = cfg.page_parents(form);
    if sent.parents.as_ref() != Some(&links) {
        sent.parents = Some(links.clone());
        send(ServerMsg::PageParents { links }).await;
    }
    send_catalog(hub, send, sent).await;
}

/// The gallery (and so what this PC can't show), if it changed.
async fn send_catalog<F, Fut>(hub: &Hub, send: &F, sent: &mut Sent)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let catalog = crate::catalog::entries(hub);
    if !sent.catalog.as_ref().is_some_and(|c| Arc::ptr_eq(c, &catalog) || **c == *catalog) {
        sent.catalog = Some(catalog.clone());
        send(ServerMsg::Catalog((*catalog).clone())).await;
    }
    send_unsupported(hub, send, sent).await;
}

async fn send_unsupported<F, Fut>(hub: &Hub, send: &F, sent: &mut Sent)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let un = crate::catalog::unsupported(hub);
    if sent.unsupported.as_ref() != Some(&un) {
        sent.unsupported = Some(un.clone());
        send(ServerMsg::Unsupported { catalog: un }).await;
    }
}

/// Sends only the feeds that changed since the last push.
async fn push_feeds<F, Fut>(
    hub: &Arc<Hub>,
    session: &mira_link::SessionHandle,
    send: &F,
    feeds: std::collections::BTreeMap<String, mira_proto::Feed>,
    sent: &mut HashMap<String, mira_proto::Feed>,
    sent_art: &mut HashSet<String>,
) where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let mut images = Vec::new();
    for (id, feed) in feeds {
        if sent.get(&id) != Some(&feed) {
            send(ServerMsg::Feed {
                id: id.clone(),
                feed: feed.clone(),
            })
            .await;
            // Covers in the up-next queue: the PC fetches them and sends the
            // bytes (keyed by their URL), since the phone never goes online.
            // Any it misses (past the first 40, a failed fetch) the phone
            // asks for with WantArt.
            if id == "queue" {
                images.extend(feed.items.iter().filter_map(|i| i.image.clone()));
            }
            sent.insert(id, feed);
        }
    }
    let new: Vec<String> = images.into_iter().take(40).filter(|u| sent_art.insert(u.clone())).collect();
    if !new.is_empty() {
        send_art(hub, session, new);
    }
}

/// Fetches covers and sends them, beside the session: a slow server must
/// not hold up the phone's taps. One that fails, the phone asks for again.
fn send_art(hub: &Arc<Hub>, session: &mira_link::SessionHandle, keys: Vec<String>) {
    let (hub, session) = (hub.clone(), session.clone());
    tokio::spawn(async move {
        for key in keys {
            if session.is_closed() {
                return;
            }
            if let Some(bytes) = hub.art(&key).await {
                let _ = session.send(encode(&ServerMsg::Art { key, bytes })).await;
            }
        }
    });
}

#[cfg(test)]
mod np_tests {
    use super::NpSent;
    use mira_proto::NowPlaying;

    fn np(pos: u64, playing: bool, title: &str) -> Option<NowPlaying> {
        Some(NowPlaying { title: title.into(), playing, position_ms: Some(pos), length_ms: Some(200_000), ..Default::default() })
    }

    #[test]
    fn only_real_changes_go_out() {
        let mut s = NpSent::default();
        assert!(s.worth_sending(&np(10_000, true, "a"))); // first
        assert!(!s.worth_sending(&np(10_500, true, "a"))); // clock moved: phone knows
        assert!(s.worth_sending(&np(90_000, true, "a"))); // seek
        assert!(s.worth_sending(&np(90_000, false, "a"))); // paused
        assert!(!s.worth_sending(&np(90_000, false, "a"))); // same
        assert!(s.worth_sending(&np(0, true, "b"))); // next track
        assert!(s.worth_sending(&None)); // stopped
        assert!(!s.worth_sending(&None));
    }
}

/// The asks for phones of every version: the plain list for older ones,
/// then the full queue (newer phones then ignore the plain one).
async fn send_asks<F, Fut>(send: &F, q: crate::asks::Queue)
where
    F: Fn(ServerMsg) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    send(ServerMsg::AgentAsks(q.asks.iter().map(|a| a.ask.clone()).collect())).await;
    // Before the queue, so a card shows its profile from the first frame.
    send(ServerMsg::AgentProfiles { sessions: q.profiles }).await;
    // Before the queue too: a card the terminal has never shows answerable.
    send(ServerMsg::AgentInTerminal(q.in_terminal)).await;
    send(ServerMsg::AgentQueue { asks: q.asks, ended: q.ended }).await;
    // After the queue: phones match the steps to the asks it listed.
    send(ServerMsg::AgentSteps(q.steps)).await;
    send(ServerMsg::AgentNotices(q.notices)).await;
}

#[cfg(test)]
mod route_tests {
    use super::ask_routes;

    #[test]
    fn every_profile_with_its_own_route() {
        let mut r = crate::config::AskRoutes::default();
        let found = || vec!["default".to_string(), "sol".into(), "mov".into()];
        assert_eq!(
            ask_routes(&r, found()),
            ("both".into(), vec![("default".into(), "".into()), ("sol".into(), "".into()), ("mov".into(), "".into())])
        );
        r.set("", "phone_first");
        r.set("mov", "terminal");
        r.set("old", "phone"); // a profile whose folder is gone
        let (route, p) = ask_routes(&r, found());
        assert_eq!(route, "phone_first");
        assert_eq!(p[2], ("mov".to_string(), "terminal".to_string()));
        assert_eq!(p[3], ("old".to_string(), "phone".to_string()));
        assert_eq!(p.len(), 4);
    }
}

#[cfg(test)]
mod ai_key_tests {
    use super::ai_key;
    use mira_proto::{AiOverview, AiQuota};

    /// The limits changing (a new note, fresh numbers) is sent at once,
    /// not held back with the token counts.
    #[test]
    fn limits_changing_goes_out_at_once() {
        let mut a = AiOverview::default();
        a.usage.quota_note = "Anthropic asked to wait".into();
        let noted = ai_key(&a);
        a.usage.quota_note.clear();
        assert_ne!(ai_key(&a), noted);
        let empty = ai_key(&a);
        a.usage.quota.push(AiQuota { label: "5h".into(), used_pct: 40.0, ..Default::default() });
        assert_ne!(ai_key(&a), empty);
        let at40 = ai_key(&a);
        a.tokens_today += 1;
        assert_eq!(ai_key(&a), at40, "token counts still wait");
    }
}
