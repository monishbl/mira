//! OBS (obs-websocket v5) and Home Assistant (REST).
//!
//! Both are configured in the admin panel; nothing connects until then.
//! Tiles bind to their state:
//!
//! * `obs:recording`, `obs:streaming`, `obs:paused`, `obs:virtualcam`,
//!   `obs:scene:<name>`, `obs:mute:<input>`, `obs:source:<source in the
//!   current scene>`
//! * `ha:<entity_id>` (on / open / playing / unlocked count as "on")
//!
//! OBS also publishes three list feeds: `obs:scenes`, `obs:inputs` and
//! `obs:sources` (tap a row to switch / mute / show-hide).

use crate::config::{HaCfg, ObsCfg};
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info};

// ---- OBS -------------------------------------------------------------------------

/// Events Mira listens to: General, Scenes, Inputs, Outputs, SceneItems.
pub const OBS_EVENTS: u32 = 1 | (1 << 2) | (1 << 3) | (1 << 6) | (1 << 7);

/// Mira's own request: flips a source's visibility in the current program
/// scene (OBS needs the item id and the new state, which the phone can't know).
pub const TOGGLE_SOURCE: &str = "ToggleSourceVisibility";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObsState {
    pub connected: bool,
    pub scene: String,
    pub scenes: Vec<String>,
    pub recording: bool,
    pub record_paused: bool,
    pub streaming: bool,
    pub virtualcam: bool,
    /// Audio inputs and whether they're muted.
    pub inputs: BTreeMap<String, bool>,
    /// Sources in the current program scene, top first: (name, item id, shown).
    pub sources: Vec<(String, i64, bool)>,
}

/// A request Mira sends on its own: (request type, data, input name for
/// GetInputMute replies).
pub type ObsFollowUp = (&'static str, Value, Option<String>);

/// OBS lists scenes and scene items bottom-up; Mira shows them top first.
fn names_top_first(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .map(|a| a.iter().rev().filter_map(|x| x[key].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn scene_items(data: &Value) -> Vec<(String, i64, bool)> {
    data["sceneItems"]
        .as_array()
        .map(|a| {
            a.iter()
                .rev()
                .filter_map(|i| {
                    Some((
                        i["sourceName"].as_str()?.to_string(),
                        i["sceneItemId"].as_i64()?,
                        i["sceneItemEnabled"].as_bool().unwrap_or(true),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn is_audio_input(kind: &str) -> bool {
    ["audio", "pulse", "wasapi", "pipewire", "coreaudio", "alsa", "jack"]
        .iter()
        .any(|k| kind.contains(k))
}

impl ObsState {
    /// Requests that fill the state right after Identified.
    pub fn initial_requests() -> Vec<ObsFollowUp> {
        ["GetSceneList", "GetRecordStatus", "GetStreamStatus", "GetVirtualCamStatus", "GetInputList"]
            .into_iter()
            .map(|r| (r, json!({}), None))
            .collect()
    }

    fn scene_items_request(&self) -> Vec<ObsFollowUp> {
        if self.scene.is_empty() {
            return Vec::new();
        }
        vec![("GetSceneItemList", json!({ "sceneName": self.scene }), None)]
    }

    /// Applies the answer to one of Mira's own requests; returns follow-ups.
    pub fn on_response(&mut self, kind: &str, input: Option<String>, data: &Value) -> Vec<ObsFollowUp> {
        match kind {
            "GetSceneList" => {
                self.scene = data["currentProgramSceneName"].as_str().unwrap_or_default().to_string();
                self.scenes = names_top_first(&data["scenes"], "sceneName");
                return self.scene_items_request();
            }
            "GetSceneItemList" => self.sources = scene_items(data),
            "GetRecordStatus" => {
                self.recording = data["outputActive"].as_bool().unwrap_or(false);
                self.record_paused = data["outputPaused"].as_bool().unwrap_or(false);
            }
            "GetStreamStatus" => self.streaming = data["outputActive"].as_bool().unwrap_or(false),
            "GetVirtualCamStatus" => self.virtualcam = data["outputActive"].as_bool().unwrap_or(false),
            "GetInputList" => {
                self.inputs = data["inputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|i| is_audio_input(i["inputKind"].as_str().unwrap_or_default()))
                    .filter_map(|i| i["inputName"].as_str().map(|n| (n.to_string(), false)))
                    .collect();
                // Ask each audio input for its mute state.
                return self
                    .inputs
                    .keys()
                    .map(|n| ("GetInputMute", json!({ "inputName": n }), Some(n.clone())))
                    .collect();
            }
            "GetInputMute" => {
                if let Some(n) = input {
                    self.inputs.insert(n, data["inputMuted"].as_bool().unwrap_or(false));
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Applies an OBS event (`d` of an op 5 message); returns follow-ups.
    pub fn on_event(&mut self, d: &Value) -> Vec<ObsFollowUp> {
        let e = &d["eventData"];
        let on = e["outputActive"].as_bool().unwrap_or(false);
        match d["eventType"].as_str().unwrap_or_default() {
            "CurrentProgramSceneChanged" => {
                self.scene = e["sceneName"].as_str().unwrap_or_default().to_string();
                self.sources.clear();
                return self.scene_items_request();
            }
            "SceneListChanged" => self.scenes = names_top_first(&e["scenes"], "sceneName"),
            "SceneNameChanged" => {
                let (old, new) = (e["oldSceneName"].as_str(), e["sceneName"].as_str());
                if let (Some(old), Some(new)) = (old, new) {
                    for s in &mut self.scenes {
                        if s == old {
                            *s = new.to_string();
                        }
                    }
                    if self.scene == old {
                        self.scene = new.to_string();
                    }
                }
            }
            "RecordStateChanged" => {
                self.recording = on;
                match e["outputState"].as_str().unwrap_or_default() {
                    "OBS_WEBSOCKET_OUTPUT_PAUSED" => self.record_paused = true,
                    "OBS_WEBSOCKET_OUTPUT_RESUMED" | "OBS_WEBSOCKET_OUTPUT_STOPPED" | "OBS_WEBSOCKET_OUTPUT_STARTED" => {
                        self.record_paused = false
                    }
                    _ => {}
                }
                if !on {
                    self.record_paused = false;
                }
            }
            "StreamStateChanged" => self.streaming = on,
            "VirtualcamStateChanged" => self.virtualcam = on,
            "InputMuteStateChanged" => {
                if let Some(n) = e["inputName"].as_str()
                    && self.inputs.contains_key(n)
                {
                    self.inputs.insert(n.to_string(), e["inputMuted"].as_bool().unwrap_or(false));
                }
            }
            "InputCreated" | "InputRemoved" | "InputNameChanged" => {
                return vec![("GetInputList", json!({}), None)];
            }
            "SceneItemEnableStateChanged" if e["sceneName"].as_str() == Some(self.scene.as_str()) => {
                let id = e["sceneItemId"].as_i64();
                for s in &mut self.sources {
                    if Some(s.1) == id {
                        s.2 = e["sceneItemEnabled"].as_bool().unwrap_or(s.2);
                    }
                }
            }
            "SceneItemCreated" | "SceneItemRemoved" | "SceneItemListReindexed"
                if e["sceneName"].as_str() == Some(self.scene.as_str()) =>
            {
                return self.scene_items_request();
            }
            _ => {}
        }
        Vec::new()
    }

    /// The real OBS request behind [`TOGGLE_SOURCE`] for `name`.
    pub fn toggle_source(&self, name: &str) -> Option<Value> {
        let (_, id, shown) = self.sources.iter().find(|s| s.0 == name)?;
        Some(json!({ "sceneName": self.scene, "sceneItemId": id, "sceneItemEnabled": !shown }))
    }

    pub fn bound(&self, key: &str) -> Option<bool> {
        if !self.connected {
            return None;
        }
        match key {
            "recording" => Some(self.recording),
            "streaming" => Some(self.streaming),
            "paused" => Some(self.record_paused),
            "virtualcam" => Some(self.virtualcam),
            k => k
                .strip_prefix("scene:")
                .map(|n| self.scene == n)
                .or_else(|| k.strip_prefix("mute:").and_then(|n| self.inputs.get(n).copied()))
                .or_else(|| {
                    let n = k.strip_prefix("source:")?;
                    self.sources.iter().find(|s| s.0 == n).map(|s| s.2)
                }),
        }
    }

    /// The scene switcher, audio inputs and sources lists for the phones.
    pub fn feeds(&self) -> [(&'static str, mira_proto::Feed); 3] {
        let off = |title: &str| mira_proto::Feed {
            title: title.into(),
            status: "OBS isn't connected".into(),
            items: Vec::new(),
        };
        if !self.connected {
            return [
                ("obs:scenes", off("Scenes")),
                ("obs:inputs", off("OBS audio")),
                ("obs:sources", off("Sources")),
            ];
        }
        let row = |title: &str, sub: &str, accent: &str, tap: String| mira_proto::FeedItem {
            title: title.into(),
            sub: sub.into(),
            accent: accent.into(),
            tap: Some(tap),
            ..Default::default()
        };
        let live = match (self.streaming, self.recording, self.record_paused) {
            (true, true, _) => "● live · rec",
            (true, false, _) => "● live",
            (false, true, true) => "rec paused",
            (false, true, false) => "● rec",
            _ => "",
        };
        [
            (
                "obs:scenes",
                mira_proto::Feed {
                    title: "Scenes".into(),
                    status: live.into(),
                    items: self
                        .scenes
                        .iter()
                        .map(|s| {
                            let cur = *s == self.scene;
                            row(s, if cur { "On air" } else { "" }, if cur { "green" } else { "" }, format!("scene:{s}"))
                        })
                        .collect(),
                },
            ),
            (
                "obs:inputs",
                mira_proto::Feed {
                    title: "OBS audio".into(),
                    status: format!("{} muted", self.inputs.values().filter(|m| **m).count()),
                    items: self
                        .inputs
                        .iter()
                        .map(|(n, m)| row(n, if *m { "Muted" } else { "Live" }, if *m { "red" } else { "green" }, format!("mute:{n}")))
                        .collect(),
                },
            ),
            (
                "obs:sources",
                mira_proto::Feed {
                    title: "Sources".into(),
                    status: self.scene.clone(),
                    items: self
                        .sources
                        .iter()
                        .map(|(n, _, on)| row(n, if *on { "Shown" } else { "Hidden" }, if *on { "green" } else { "" }, format!("source:{n}")))
                        .collect(),
                },
            ),
        ]
    }
}

type ObsReq = (String, Value, oneshot::Sender<Result<Value>>);

pub struct Obs {
    pub state: watch::Sender<ObsState>,
    tx: Mutex<Option<mpsc::Sender<ObsReq>>>,
}

/// obs-websocket v5 authentication string.
pub fn obs_auth(password: &str, salt: &str, challenge: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = b64.encode(Sha256::digest(format!("{password}{salt}")));
    b64.encode(Sha256::digest(format!("{secret}{challenge}")))
}

/// An op 6 request message.
pub fn obs_request_msg(request: &str, id: &str, data: &Value) -> Value {
    let mut d = json!({ "requestType": request, "requestId": id });
    if data.is_object() {
        d["requestData"] = data.clone();
    }
    json!({ "op": 6, "d": d })
}

impl Obs {
    pub fn new() -> Self {
        Self {
            state: watch::Sender::new(ObsState::default()),
            tx: Mutex::new(None),
        }
    }

    /// Sends a request to OBS and waits for its response data. Also takes
    /// Mira's own [`TOGGLE_SOURCE`] (`{"sourceName": …}`).
    pub async fn request(&self, request: &str, data: Value) -> Result<Value> {
        let (request, data) = if request == TOGGLE_SOURCE {
            let name = data["sourceName"].as_str().unwrap_or_default();
            let d = self
                .state
                .borrow()
                .toggle_source(name)
                .ok_or_else(|| anyhow!("“{name}” isn't in the current OBS scene"))?;
            ("SetSceneItemEnabled", d)
        } else {
            (request, data)
        };
        let tx = self
            .tx
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("OBS isn't connected"))?;
        let (rtx, rrx) = oneshot::channel();
        tx.send((request.to_string(), data, rtx))
            .await
            .map_err(|_| anyhow!("OBS connection closed"))?;
        tokio::time::timeout(Duration::from_secs(5), rrx)
            .await
            .context("OBS didn't answer")?
            .context("OBS closed")?
    }

    pub fn spawn(self: Arc<Self>, hub: Arc<Hub>) {
        // The lists follow the state; rows run their tap here.
        {
            let (obs, hub) = (self.clone(), hub.clone());
            tokio::spawn(async move {
                let mut rx = obs.state.subscribe();
                loop {
                    if hub.config.borrow().integrations.obs.is_some() {
                        for (id, f) in rx.borrow_and_update().feeds() {
                            hub.set_feed(id, f);
                        }
                    }
                    if rx.changed().await.is_err() {
                        return;
                    }
                }
            });
        }
        {
            let obs = self.clone();
            hub.on_feed_tap(
                "obs:",
                Arc::new(move |tap: String| {
                    let obs = obs.clone();
                    Box::pin(async move {
                        let (req, data) = if let Some(s) = tap.strip_prefix("scene:") {
                            ("SetCurrentProgramScene", json!({ "sceneName": s }))
                        } else if let Some(i) = tap.strip_prefix("mute:") {
                            ("ToggleInputMute", json!({ "inputName": i }))
                        } else if let Some(n) = tap.strip_prefix("source:") {
                            (TOGGLE_SOURCE, json!({ "sourceName": n }))
                        } else {
                            return Ok(());
                        };
                        obs.request(req, data).await.map(|_| ())
                    })
                }),
            );
        }
        tokio::spawn(async move {
            let mut cfg_rx = hub.config.subscribe();
            loop {
                let cfg = cfg_rx.borrow_and_update().integrations.obs.clone();
                if let Some(c) = &cfg {
                    if let Err(e) = self.session(c, &mut cfg_rx).await {
                        debug!("OBS: {e:#}");
                    }
                    *self.tx.lock().unwrap() = None;
                    self.state.send_replace(ObsState::default());
                }
                // Retry every 5 s, or right away when the settings change.
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    while cfg_rx.changed().await.is_ok() {
                        if cfg_rx.borrow().integrations.obs != cfg {
                            return;
                        }
                    }
                })
                .await;
            }
        });
    }

    async fn session(
        &self,
        cfg: &ObsCfg,
        cfg_rx: &mut watch::Receiver<Arc<crate::config::Config>>,
    ) -> Result<()> {
        let url = format!("ws://{}:{}", cfg.host, cfg.port);
        // A websocket, outside the HTTP guard: offline, only an OBS whose
        // address is on the LAN (by its DNS answers, so split-horizon names
        // work).
        if cfg_rx.borrow().offline && !crate::net::socket_host_ok(&cfg.host).await {
            anyhow::bail!("Offline: OBS at {} is on the internet", cfg.host);
        }
        // Offline turning on later ends the session (checked in the loop).
        let cut = crate::net::offline_cut(cfg_rx.clone(), &cfg.host);
        tokio::pin!(cut);
        let (ws, _) = tokio_tungstenite::connect_async(&url)
            .await
            .context("connecting")?;
        let (mut sink, mut stream) = ws.split();
        let hello = next_json(&mut stream).await?;
        let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": OBS_EVENTS });
        if let Some(a) = hello["d"].get("authentication") {
            let (salt, challenge) = (
                a["salt"].as_str().unwrap_or(""),
                a["challenge"].as_str().unwrap_or(""),
            );
            identify["authentication"] = json!(obs_auth(&cfg.password, salt, challenge));
        }
        sink.send(Message::text(json!({ "op": 1, "d": identify }).to_string()))
            .await?;
        let identified = next_json(&mut stream).await?;
        if identified["op"] != 2 {
            bail!("OBS refused to identify (wrong password?)");
        }
        info!(%url, "connected to OBS");

        let (tx, mut rx) = mpsc::channel::<ObsReq>(16);
        *self.tx.lock().unwrap() = Some(tx);
        let mut pending: HashMap<String, oneshot::Sender<Result<Value>>> = HashMap::new();
        // Our own requests: id -> (kind, input name for GetInputMute).
        let mut internal: HashMap<String, (&'static str, Option<String>)> = HashMap::new();
        let mut seq = 0u64;
        let mut next_id = || {
            seq += 1;
            format!("m{seq}")
        };
        let mut queue = ObsState::initial_requests();
        self.state.send_modify(|s| s.connected = true);

        loop {
            // Send whatever the last message made us want to know.
            for (kind, data, input) in queue.drain(..) {
                let id = next_id();
                sink.send(Message::text(obs_request_msg(kind, &id, &data).to_string())).await?;
                internal.insert(id, (kind, input));
            }
            tokio::select! {
                Some((r, data, reply)) = rx.recv() => {
                    let id = next_id();
                    pending.insert(id.clone(), reply);
                    sink.send(Message::text(obs_request_msg(&r, &id, &data).to_string())).await?;
                }
                m = stream.next() => {
                    let v: Value = match m {
                        Some(Ok(Message::Text(t))) => serde_json::from_str(&t)?,
                        Some(Ok(_)) => continue,
                        _ => bail!("OBS disconnected"),
                    };
                    let d = &v["d"];
                    match v["op"].as_u64() {
                        Some(7) => {
                            let id = d["requestId"].as_str().unwrap_or_default().to_string();
                            let ok = d["requestStatus"]["result"].as_bool().unwrap_or(false);
                            let data = d["responseData"].clone();
                            if let Some((kind, input)) = internal.remove(&id) {
                                if ok {
                                    self.state.send_modify(|s| queue = s.on_response(kind, input, &data));
                                }
                            } else if let Some(reply) = pending.remove(&id) {
                                let _ = reply.send(if ok {
                                    Ok(data)
                                } else {
                                    Err(anyhow!("OBS: {}", d["requestStatus"]["comment"].as_str().unwrap_or("request failed")))
                                });
                            }
                        }
                        Some(5) => self.state.send_modify(|s| queue = s.on_event(d)),
                        _ => {}
                    }
                }
                r = cfg_rx.changed() => {
                    if r.is_err() || cfg_rx.borrow().integrations.obs.as_ref() != Some(cfg) {
                        return Ok(()); // settings changed: reconnect
                    }
                }
                _ = &mut cut => bail!("Offline: OBS at {} is on the internet", cfg.host),
            }
        }
    }

    pub fn bound(&self, key: &str) -> Option<bool> {
        self.state.borrow().bound(key)
    }
}

async fn next_json<S>(stream: &mut S) -> Result<Value>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match stream.next().await {
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t)?),
            Some(Ok(_)) => continue,
            _ => bail!("connection closed"),
        }
    }
}

// ---- Home Assistant -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct HaEntity {
    pub state: String,
    pub name: String,
}

pub struct HomeAssistant {
    pub entities: watch::Sender<BTreeMap<String, HaEntity>>,
    poke: tokio::sync::Notify,
}

/// `light.toggle` -> ("light", "toggle")
pub fn split_service(s: &str) -> Option<(&str, &str)> {
    let (d, v) = s.split_once('.')?;
    (!d.is_empty() && !v.is_empty()).then_some((d, v))
}

pub fn ha_on(state: &str) -> bool {
    matches!(
        state,
        "on" | "open" | "opening" | "playing" | "unlocked" | "home" | "active"
    )
}

impl HomeAssistant {
    pub fn new() -> Self {
        Self {
            entities: watch::Sender::new(BTreeMap::new()),
            poke: tokio::sync::Notify::new(),
        }
    }

    pub async fn call(
        &self,
        http: &crate::net::Net,
        cfg: &HaCfg,
        service: &str,
        entity: Option<&str>,
        data: &Value,
    ) -> Result<()> {
        let (domain, svc) =
            split_service(service).ok_or_else(|| anyhow!("service must look like light.toggle"))?;
        let mut body = if data.is_object() {
            data.clone()
        } else {
            json!({})
        };
        if let Some(e) = entity {
            body["entity_id"] = json!(e);
        }
        let url = format!(
            "{}/api/services/{domain}/{svc}",
            cfg.url.trim_end_matches('/')
        );
        http.post(url)
            .bearer_auth(&cfg.token)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        self.poke.notify_one(); // refresh states right away
        Ok(())
    }

    pub fn spawn(self: Arc<Self>, hub: Arc<Hub>) {
        tokio::spawn(async move {
            let mut warned = false;
            loop {
                let cfg = hub.config.borrow().integrations.home_assistant.clone();
                if let Some(c) = cfg {
                    match fetch_states(&hub.http, &c).await {
                        Ok(m) => {
                            warned = false;
                            self.entities.send_if_modified(|cur| {
                                let changed = *cur != m;
                                *cur = m;
                                changed
                            });
                        }
                        Err(e) if !warned => {
                            debug!("Home Assistant: {e:#}");
                            warned = true;
                        }
                        Err(_) => {}
                    }
                } else if !self.entities.borrow().is_empty() {
                    self.entities.send_replace(BTreeMap::new());
                }
                let _ = tokio::time::timeout(Duration::from_secs(3), self.poke.notified()).await;
            }
        });
    }
}

async fn fetch_states(http: &crate::net::Net, cfg: &HaCfg) -> Result<BTreeMap<String, HaEntity>> {
    let url = format!("{}/api/states", cfg.url.trim_end_matches('/'));
    let v: Vec<Value> = http
        .get(url)
        .bearer_auth(&cfg.token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v.into_iter()
        .filter_map(|e| {
            let id = e["entity_id"].as_str()?.to_string();
            let name = e["attributes"]["friendly_name"]
                .as_str()
                .unwrap_or(&id)
                .to_string();
            Some((
                id,
                HaEntity {
                    state: e["state"].as_str().unwrap_or_default().to_string(),
                    name,
                },
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obs_auth_matches_protocol_example() {
        // From the obs-websocket protocol docs' worked example.
        assert_eq!(
            obs_auth(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    /// A tiny fake OBS: checks the auth string, answers the initial
    /// requests, pushes a scene change, and answers a ToggleRecord.
    #[tokio::test]
    async fn obs_client_against_mock_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let (salt, challenge) = ("c2FsdA==", "Y2hhbGxlbmdl");
            ws.send(Message::text(json!({"op":0,"d":{"rpcVersion":1,"authentication":{"salt":salt,"challenge":challenge}}}).to_string())).await.unwrap();
            let id: Value = match ws.next().await.unwrap().unwrap() {
                Message::Text(t) => serde_json::from_str(&t).unwrap(),
                m => panic!("{m:?}"),
            };
            assert_eq!(
                id["d"]["authentication"],
                json!(obs_auth("pw", salt, challenge)),
                "auth string"
            );
            ws.send(Message::text(
                json!({"op":2,"d":{"negotiatedRpcVersion":1}}).to_string(),
            ))
            .await
            .unwrap();
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let v: Value = serde_json::from_str(&t).unwrap();
                let (kind, rid) = (
                    v["d"]["requestType"].as_str().unwrap().to_string(),
                    v["d"]["requestId"].clone(),
                );
                let data = match kind.as_str() {
                    "GetSceneList" => {
                        json!({"currentProgramSceneName":"Desk","scenes":[{"sceneName":"Live"},{"sceneName":"Desk"}]})
                    }
                    "GetRecordStatus" | "GetStreamStatus" | "GetVirtualCamStatus" => json!({"outputActive": false}),
                    "GetSceneItemList" => {
                        let scene = v["d"]["requestData"]["sceneName"].as_str().unwrap().to_string();
                        json!({"sceneItems":[{"sourceName": format!("{scene} cam"),"sceneItemId":3,"sceneItemEnabled":true}]})
                    }
                    "GetInputList" => {
                        json!({"inputs":[{"inputName":"Mic","inputKind":"pulse_input_capture"}]})
                    }
                    "GetInputMute" => json!({"inputMuted": true}),
                    "ToggleRecord" => json!({"outputActive": true}),
                    k => panic!("unexpected {k}"),
                };
                ws.send(Message::text(json!({"op":7,"d":{"requestType":kind,"requestId":rid,"requestStatus":{"result":true,"code":100},"responseData":data}}).to_string())).await.unwrap();
                if kind == "GetInputMute" {
                    ws.send(Message::text(json!({"op":5,"d":{"eventType":"CurrentProgramSceneChanged","eventData":{"sceneName":"Live"}}}).to_string())).await.unwrap();
                    ws.send(Message::text(json!({"op":5,"d":{"eventType":"RecordStateChanged","eventData":{"outputActive":true}}}).to_string())).await.unwrap();
                }
                if kind == "ToggleRecord" {
                    break;
                }
            }
        });

        let obs = Arc::new(Obs::new());
        let mut cfg = crate::config::Config::starter();
        let oc = ObsCfg {
            host: "127.0.0.1".into(),
            port,
            password: "pw".into(),
        };
        cfg.integrations.obs = Some(oc.clone());
        let (_tx, mut rx) = watch::channel(Arc::new(cfg));
        let o2 = obs.clone();
        tokio::spawn(async move { o2.session(&oc, &mut rx).await });

        let mut st = obs.state.subscribe();
        let ok = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                {
                    let s = st.borrow_and_update();
                    if s.connected
                        && s.scene == "Live"
                        && s.recording
                        && s.inputs.get("Mic") == Some(&true)
                        && s.sources.first().map(|x| x.0.as_str()) == Some("Live cam")
                    {
                        return s.clone();
                    }
                }
                st.changed().await.unwrap();
            }
        })
        .await
        .expect("state never converged");
        assert_eq!(ok.scenes, vec!["Desk".to_string(), "Live".to_string()]);
        assert_eq!(obs.bound("scene:Live"), Some(true));
        assert_eq!(obs.bound("mute:Mic"), Some(true));
        assert_eq!(obs.bound("source:Live cam"), Some(true));
        let r = obs.request("ToggleRecord", Value::Null).await.unwrap();
        assert_eq!(r["outputActive"], json!(true));
        server.await.unwrap();
    }

    #[test]
    fn obs_request_messages() {
        let m = obs_request_msg("SetCurrentProgramScene", "m1", &json!({"sceneName": "Live"}));
        assert_eq!(
            m,
            json!({"op":6,"d":{"requestType":"SetCurrentProgramScene","requestId":"m1","requestData":{"sceneName":"Live"}}})
        );
        // No data: no requestData at all.
        assert_eq!(obs_request_msg("StartVirtualCam", "m2", &Value::Null)["d"].get("requestData"), None);
        assert_eq!(OBS_EVENTS, 205);
        let kinds: Vec<_> = ObsState::initial_requests().into_iter().map(|r| r.0).collect();
        assert!(kinds.contains(&"GetVirtualCamStatus") && kinds.contains(&"GetSceneList"));
    }

    #[test]
    fn obs_state_follows_responses_and_events() {
        let mut s = ObsState { connected: true, ..Default::default() };
        let f = s.on_response(
            "GetSceneList",
            None,
            &json!({"currentProgramSceneName":"Desk","scenes":[{"sceneName":"BRB"},{"sceneName":"Desk"}]}),
        );
        assert_eq!(s.scenes, ["Desk", "BRB"]);
        assert_eq!(f[0].0, "GetSceneItemList");
        assert_eq!(f[0].1, json!({"sceneName":"Desk"}));
        s.on_response(
            "GetSceneItemList",
            None,
            &json!({"sceneItems":[{"sourceName":"Cam","sceneItemId":1,"sceneItemEnabled":true},{"sourceName":"Overlay","sceneItemId":2,"sceneItemEnabled":false}]}),
        );
        assert_eq!(s.sources[0], ("Overlay".to_string(), 2, false));
        assert_eq!(s.bound("source:Cam"), Some(true));
        assert_eq!(
            s.toggle_source("Overlay"),
            Some(json!({"sceneName":"Desk","sceneItemId":2,"sceneItemEnabled":true}))
        );
        assert_eq!(s.toggle_source("Nope"), None);

        let ev = |t: &str, d: Value| json!({"eventType": t, "eventData": d});
        s.on_event(&ev("SceneItemEnableStateChanged", json!({"sceneName":"Desk","sceneItemId":2,"sceneItemEnabled":true})));
        assert_eq!(s.bound("source:Overlay"), Some(true));
        s.on_event(&ev("RecordStateChanged", json!({"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED"})));
        s.on_event(&ev("RecordStateChanged", json!({"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_PAUSED"})));
        assert_eq!((s.bound("recording"), s.bound("paused")), (Some(true), Some(true)));
        s.on_event(&ev("RecordStateChanged", json!({"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_RESUMED"})));
        assert_eq!(s.bound("paused"), Some(false));
        s.on_event(&ev("RecordStateChanged", json!({"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STOPPED","outputPath":"/x.mkv"})));
        assert_eq!(s.bound("recording"), Some(false));
        s.on_event(&ev("VirtualcamStateChanged", json!({"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED"})));
        assert_eq!(s.bound("virtualcam"), Some(true));
        s.on_event(&ev("StreamStateChanged", json!({"outputActive":true})));
        assert!(s.streaming);

        // Inputs: only audio kinds, then their mute states.
        let f = s.on_response(
            "GetInputList",
            None,
            &json!({"inputs":[{"inputName":"Mic","inputKind":"pulse_input_capture"},{"inputName":"Screen","inputKind":"pipewire-screen-capture-source"},{"inputName":"Cam","inputKind":"v4l2_input"}]}),
        );
        // pipewire screen capture matches "pipewire": OBS gives it audio too.
        assert_eq!(f.iter().map(|x| x.2.clone().unwrap()).collect::<Vec<_>>(), ["Mic", "Screen"]);
        s.on_response("GetInputMute", Some("Mic".into()), &json!({"inputMuted":true}));
        assert_eq!(s.bound("mute:Mic"), Some(true));
        s.on_event(&ev("InputMuteStateChanged", json!({"inputName":"Mic","inputMuted":false})));
        assert_eq!(s.bound("mute:Mic"), Some(false));
        assert_eq!(s.on_event(&ev("InputCreated", json!({"inputName":"New"})))[0].0, "GetInputList");

        // A scene switch re-reads the new scene's sources.
        let f = s.on_event(&ev("CurrentProgramSceneChanged", json!({"sceneName":"BRB"})));
        assert!(s.sources.is_empty());
        assert_eq!(f[0].1, json!({"sceneName":"BRB"}));
        assert_eq!(s.bound("scene:BRB"), Some(true));
        // Item changes in another scene don't refetch.
        assert!(s.on_event(&ev("SceneItemCreated", json!({"sceneName":"Desk"}))).is_empty());

        let feeds = s.feeds();
        assert_eq!(feeds[0].1.items[1].accent, "green"); // BRB is on air
        assert_eq!(feeds[0].1.items[1].tap.as_deref(), Some("scene:BRB"));
        assert_eq!(feeds[1].1.items[0].tap.as_deref(), Some("mute:Mic"));
        assert_eq!(ObsState::default().bound("recording"), None);
        assert_eq!(ObsState::default().feeds()[0].1.status, "OBS isn't connected");
    }

    #[test]
    fn ha_helpers() {
        assert_eq!(split_service("light.toggle"), Some(("light", "toggle")));
        assert_eq!(split_service("toggle"), None);
        assert!(ha_on("on") && ha_on("playing") && !ha_on("off") && !ha_on("unavailable"));
    }
}
