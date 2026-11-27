//! OBS (obs-websocket v5) and Home Assistant (REST).
//!
//! Both are configured in the admin panel; nothing connects until then.
//! Tiles bind to their state:
//!
//! * `obs:recording`, `obs:streaming`, `obs:scene:<name>`, `obs:mute:<input>`
//! * `ha:<entity_id>` (on / open / playing / unlocked count as "on")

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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObsState {
    pub connected: bool,
    pub scene: String,
    pub scenes: Vec<String>,
    pub recording: bool,
    pub streaming: bool,
    /// Audio inputs and whether they're muted.
    pub inputs: BTreeMap<String, bool>,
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

impl Obs {
    pub fn new() -> Self {
        Self {
            state: watch::Sender::new(ObsState::default()),
            tx: Mutex::new(None),
        }
    }

    /// Sends a request to OBS and waits for its response data.
    pub async fn request(&self, request: &str, data: Value) -> Result<Value> {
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
        let (ws, _) = tokio_tungstenite::connect_async(&url)
            .await
            .context("connecting")?;
        let (mut sink, mut stream) = ws.split();
        let hello = next_json(&mut stream).await?;
        let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": 1 | 4 | 8 | 64 });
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
        let mut seq = 0u64;
        let send_req = |sink_req: &str, data: Value, seq: &mut u64| {
            *seq += 1;
            let id = format!("m{seq}");
            (
                id.clone(),
                json!({ "op": 6, "d": { "requestType": sink_req, "requestId": id, "requestData": data } }),
            )
        };
        // Initial state.
        // Our own requests: id -> (kind, input name for GetInputMute).
        let mut internal: HashMap<String, (&'static str, Option<String>)> = HashMap::new();
        for r in [
            "GetSceneList",
            "GetRecordStatus",
            "GetStreamStatus",
            "GetInputList",
        ] {
            let (id, msg) = send_req(r, json!({}), &mut seq);
            internal.insert(id, (r, None));
            sink.send(Message::text(msg.to_string())).await?;
        }
        self.state.send_modify(|s| s.connected = true);

        loop {
            tokio::select! {
                Some((r, data, reply)) = rx.recv() => {
                    let (id, msg) = send_req(&r, data, &mut seq);
                    pending.insert(id, reply);
                    sink.send(Message::text(msg.to_string())).await?;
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
                                if let Some(name) = input {
                                    let muted = data["inputMuted"].as_bool().unwrap_or(false);
                                    self.state.send_modify(|s| {
                                        s.inputs.insert(name, muted);
                                    });
                                }
                                self.apply_response(kind, &data);
                                if kind == "GetInputList" {
                                    // Ask each audio input for its mute state.
                                    let names: Vec<String> = self.state.borrow().inputs.keys().cloned().collect();
                                    for name in names {
                                        let (id, msg) = send_req("GetInputMute", json!({ "inputName": name }), &mut seq);
                                        internal.insert(id, ("GetInputMute", Some(name)));
                                        sink.send(Message::text(msg.to_string())).await?;
                                    }
                                }
                            } else if let Some(reply) = pending.remove(&id) {
                                let _ = reply.send(if ok {
                                    Ok(data)
                                } else {
                                    Err(anyhow!("OBS: {}", d["requestStatus"]["comment"].as_str().unwrap_or("request failed")))
                                });
                            }
                        }
                        Some(5) => self.apply_event(d),
                        _ => {}
                    }
                }
                r = cfg_rx.changed() => {
                    if r.is_err() || cfg_rx.borrow().integrations.obs.as_ref() != Some(cfg) {
                        return Ok(()); // settings changed: reconnect
                    }
                }
            }
        }
    }

    fn apply_response(&self, kind: &str, data: &Value) {
        self.state.send_modify(|s| match kind {
            "GetSceneList" => {
                s.scene = data["currentProgramSceneName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                // OBS lists scenes bottom-up.
                s.scenes = data["scenes"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .rev()
                            .filter_map(|x| x["sceneName"].as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
            }
            "GetRecordStatus" => s.recording = data["outputActive"].as_bool().unwrap_or(false),
            "GetStreamStatus" => s.streaming = data["outputActive"].as_bool().unwrap_or(false),
            "GetInputList" => {
                s.inputs = data["inputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|i| {
                        let k = i["inputKind"].as_str().unwrap_or_default();
                        k.contains("audio")
                            || k.contains("pulse")
                            || k.contains("wasapi")
                            || k.contains("pipewire")
                    })
                    .filter_map(|i| i["inputName"].as_str().map(|n| (n.to_string(), false)))
                    .collect();
            }
            _ => {}
        });
    }

    fn apply_event(&self, d: &Value) {
        let e = &d["eventData"];
        self.state
            .send_modify(|s| match d["eventType"].as_str().unwrap_or_default() {
                "CurrentProgramSceneChanged" => {
                    s.scene = e["sceneName"].as_str().unwrap_or_default().to_string()
                }
                "SceneListChanged" => {
                    s.scenes = e["scenes"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .rev()
                                .filter_map(|x| x["sceneName"].as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default()
                }
                "RecordStateChanged" => s.recording = e["outputActive"].as_bool().unwrap_or(false),
                "StreamStateChanged" => s.streaming = e["outputActive"].as_bool().unwrap_or(false),
                "InputMuteStateChanged" => {
                    if let Some(n) = e["inputName"].as_str() {
                        s.inputs
                            .insert(n.to_string(), e["inputMuted"].as_bool().unwrap_or(false));
                    }
                }
                _ => {}
            });
    }

    pub fn bound(&self, key: &str) -> Option<bool> {
        let s = self.state.borrow();
        if !s.connected {
            return None;
        }
        match key {
            "recording" => Some(s.recording),
            "streaming" => Some(s.streaming),
            k => k.strip_prefix("scene:").map(|n| s.scene == n).or_else(|| {
                k.strip_prefix("mute:")
                    .and_then(|n| s.inputs.get(n).copied())
            }),
        }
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
        http: &reqwest::Client,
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

async fn fetch_states(http: &reqwest::Client, cfg: &HaCfg) -> Result<BTreeMap<String, HaEntity>> {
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
            let mut answered = 0;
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
                    "GetRecordStatus" | "GetStreamStatus" => json!({"outputActive": false}),
                    "GetInputList" => {
                        json!({"inputs":[{"inputName":"Mic","inputKind":"pulse_input_capture"}]})
                    }
                    "GetInputMute" => json!({"inputMuted": true}),
                    "ToggleRecord" => json!({"outputActive": true}),
                    k => panic!("unexpected {k}"),
                };
                ws.send(Message::text(json!({"op":7,"d":{"requestType":kind,"requestId":rid,"requestStatus":{"result":true,"code":100},"responseData":data}}).to_string())).await.unwrap();
                answered += 1;
                if answered == 5 {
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
        let r = obs.request("ToggleRecord", Value::Null).await.unwrap();
        assert_eq!(r["outputActive"], json!(true));
        server.await.unwrap();
    }

    #[test]
    fn ha_helpers() {
        assert_eq!(split_service("light.toggle"), Some(("light", "toggle")));
        assert_eq!(split_service("toggle"), None);
        assert!(ha_on("on") && ha_on("playing") && !ha_on("off") && !ha_on("unavailable"));
    }
}
