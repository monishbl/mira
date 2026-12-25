//! "Sign in with Microsoft / Google" for mail, tasks and calendars.
//!
//! The browser on this PC does the sign-in (OAuth with PKCE) and comes back
//! to the admin address. The long-lived tokens live in `accounts.json` next
//! to the config, readable only by this user: never on phones, not in the
//! config the panel reads or in its backups.
//!
//! Mira's own registrations go in [`MICROSOFT`] and [`GOOGLE`]; until then,
//! or to use your own, `everyday.clients` in the config names them.

use super::cfg;
use crate::hub::Hub;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Mira's registration ("" until there is one).
    client: &'static str,
    secret: &'static str,
    auth: &'static str,
    pub token: &'static str,
    pub scopes: &'static str,
    /// The host the registration's redirect address names. Microsoft takes
    /// any port on `localhost`; Google any on `127.0.0.1`.
    host: &'static str,
    /// Asks for a token that lasts, and which account.
    more: &'static [(&'static str, &'static str)],
}

pub static MICROSOFT: Provider = Provider {
    id: "microsoft",
    name: "Microsoft",
    client: "",
    secret: "",
    auth: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scopes: "openid profile email offline_access User.Read Mail.ReadWrite Calendars.ReadWrite Tasks.ReadWrite",
    host: "localhost",
    more: &[("prompt", "select_account")],
};

pub static GOOGLE: Provider = Provider {
    id: "google",
    name: "Google",
    client: "",
    secret: "",
    auth: "https://accounts.google.com/o/oauth2/v2/auth",
    token: "https://oauth2.googleapis.com/token",
    scopes: "openid email https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/tasks https://www.googleapis.com/auth/youtube.readonly https://www.googleapis.com/auth/gmail.modify",
    host: "127.0.0.1",
    more: &[("access_type", "offline"), ("prompt", "consent select_account")],
};

/// Signed in with a code typed on twitch.tv, so nothing comes back here.
pub static TWITCH: Provider = Provider {
    id: "twitch",
    name: "Twitch",
    client: "",
    secret: "",
    auth: "",
    token: "https://id.twitch.tv/oauth2/token",
    scopes: "user:read:follows",
    host: "localhost",
    more: &[],
};

pub static ALL: [&Provider; 2] = [&MICROSOFT, &GOOGLE];

/// A registration of the user's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Client {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
}

/// A signed-in account, as the config (and so the panel) knows it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Account {
    pub provider: String,
    /// The address, or the name when it has none.
    pub name: String,
}

impl Account {
    fn key(&self) -> String {
        format!("{}:{}", self.provider, self.name)
    }
}

fn client(p: &Provider, own: &BTreeMap<String, Client>) -> Option<Client> {
    own.get(p.id).cloned().or_else(|| Some(Client { id: p.client.into(), secret: p.secret.into() })).filter(|c| !c.id.trim().is_empty())
}

/// Mira's registration with it, or the user's own.
pub fn client_of(hub: &Hub, p: &Provider) -> Option<Client> {
    client(p, &cfg(hub).clients)
}

pub fn available(p: &Provider, own: &BTreeMap<String, Client>) -> bool {
    client(p, own).is_some()
}

struct Pending {
    provider: &'static Provider,
    verifier: String,
    redirect: String,
    at: Instant,
}

/// Sign-ins under way, by their `state`.
static PENDING: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Default::default);
const SIGN_IN_TIME: Duration = Duration::from_secs(15 * 60);

fn random() -> String {
    use rand::Rng;
    rand::rng().sample_iter(rand::distr::Alphanumeric).take(64).map(char::from).collect()
}

/// Where the browser goes to sign in. `port`: the admin panel's.
fn start(p: &'static Provider, c: &Client, port: u16) -> String {
    let (state, verifier) = (random(), random());
    let redirect = format!("http://{}:{port}/api/oauth/callback", p.host);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut u = reqwest::Url::parse(p.auth).expect("a fixed address");
    u.query_pairs_mut()
        .append_pair("client_id", c.id.trim())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", p.scopes)
        .append_pair("state", &state)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .extend_pairs(p.more);
    let mut all = PENDING.lock().unwrap();
    all.retain(|_, p| p.at.elapsed() < SIGN_IN_TIME);
    all.insert(state, Pending { provider: p, verifier, redirect, at: Instant::now() });
    u.into()
}

pub fn login_url(hub: &Hub, provider: &str) -> Result<String> {
    let p = ALL.into_iter().find(|p| p.id == provider).context("no such service")?;
    let c = client(p, &cfg(hub).clients).ok_or_else(|| anyhow!("Mira isn't registered with {} yet. You can enter your own client ID.", p.name))?;
    Ok(start(p, &c, crate::feeds::music::admin_port()))
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Kept {
    refresh: String,
}

fn file(hub: &Hub) -> PathBuf {
    hub.config_path.with_file_name("accounts.json")
}

static FILE: Mutex<()> = Mutex::new(());

fn read(path: &Path) -> BTreeMap<String, Kept> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn change(path: &Path, f: impl FnOnce(&mut BTreeMap<String, Kept>)) -> Result<()> {
    let _one = FILE.lock().unwrap();
    let mut all = read(path);
    f(&mut all);
    let new = path.with_extension("json.new");
    crate::config::write_private(&new, &serde_json::to_vec_pretty(&all)?)?;
    Ok(std::fs::rename(new, path)?)
}

/// Access tokens in use: account → (token, good until).
static ACCESS: LazyLock<tokio::sync::Mutex<HashMap<String, (String, Instant)>>> = LazyLock::new(Default::default);

fn access(v: &Value) -> Result<(String, Instant)> {
    let t = v["access_token"].as_str().context("no access token")?;
    Ok((t.into(), Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(120))))
}

/// The browser came back: `state` says which sign-in this is.
pub async fn finish(hub: &Hub, state: &str, code: &str) -> Result<Account> {
    let p = PENDING.lock().unwrap().remove(state).filter(|p| p.at.elapsed() < SIGN_IN_TIME);
    let p = p.context("That sign-in is too old. Start it again from Mira.")?;
    let c = client(p.provider, &cfg(hub).clients).context("no client id")?;
    let mut form = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &p.redirect), ("client_id", c.id.trim()), ("code_verifier", &p.verifier)];
    if !c.secret.is_empty() {
        form.push(("client_secret", c.secret.trim()));
    }
    let v = ask(hub.http.post(p.provider.token).form(&form)).await?;
    let name = who(&v).context("It didn't say whose account this is")?;
    let a = Account { provider: p.provider.id.into(), name };
    keep(hub, &a, &v).await?;
    hub.update_config(|cfg| {
        let l = &mut cfg.integrations.everyday.accounts;
        l.retain(|o| *o != a);
        l.push(a.clone());
        true
    })?;
    Ok(a)
}

/// A token request; the service's own words when it says no.
pub async fn ask(r: reqwest::RequestBuilder) -> Result<Value> {
    let r = r.timeout(Duration::from_secs(20)).send().await?;
    let ok = r.status().is_success();
    let v: Value = r.json().await.unwrap_or_default();
    if !ok {
        let what = v["error"].as_str().unwrap_or("refused");
        // (Twitch: {"status": 400, "message": …})
        let more = v["error_description"].as_str().or(v["message"].as_str()).unwrap_or("").lines().next().unwrap_or("");
        bail!("{what}: {more}");
    }
    Ok(v)
}

/// The address in the sign-in's id token. It came straight from the service
/// over TLS, so its signature needs no check.
fn who(v: &Value) -> Option<String> {
    let part = v["id_token"].as_str()?.split('.').nth(1)?;
    let j: Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()?).ok()?;
    ["email", "preferred_username", "name"].iter().find_map(|k| j[*k].as_str().filter(|s| !s.is_empty())).map(String::from)
}

/// A token for a request now; gets a new one when the old one runs out.
pub async fn token(hub: &Hub, a: &Account) -> Result<String> {
    // Held while asking: two lists don't both renew it.
    let mut all = ACCESS.lock().await;
    if let Some((t, until)) = all.get(&a.key())
        && Instant::now() < *until
    {
        return Ok(t.clone());
    }
    let p = ALL.into_iter().chain([&TWITCH]).find(|p| p.id == a.provider).context("no such service")?;
    let c = client(p, &cfg(hub).clients).context("no client id")?;
    let again = || anyhow!("Sign in to {} again (admin panel → Apps & services)", p.name);
    let kept = read(&file(hub)).remove(&a.key()).ok_or_else(again)?;
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", kept.refresh.as_str()), ("client_id", c.id.trim())];
    if !c.secret.is_empty() {
        form.push(("client_secret", c.secret.trim()));
    }
    let v = match ask(hub.http.post(p.token).form(&form)).await {
        Err(e) if e.to_string().starts_with("invalid_grant") || e.to_string().contains("Invalid refresh token") => return Err(again()),
        r => r?,
    };
    // Microsoft and Twitch give a new one each time.
    if let Some(r) = v["refresh_token"].as_str().filter(|r| *r != kept.refresh) {
        change(&file(hub), |all| {
            all.insert(a.key(), Kept { refresh: r.into() });
        })?;
    }
    let (t, until) = access(&v)?;
    all.insert(a.key(), (t.clone(), until));
    Ok(t)
}

/// Keeps a finished sign-in.
pub async fn keep(hub: &Hub, a: &Account, v: &Value) -> Result<()> {
    let refresh = v["refresh_token"].as_str().context("It gave no lasting sign-in")?.to_string();
    let now = access(v)?;
    change(&file(hub), |all| {
        all.insert(a.key(), Kept { refresh });
    })?;
    ACCESS.lock().await.insert(a.key(), now);
    Ok(())
}

pub async fn forget(hub: &Hub, a: &Account) -> Result<()> {
    ACCESS.lock().await.remove(&a.key());
    change(&file(hub), |all| {
        all.remove(&a.key());
    })
}

pub async fn sign_out(hub: &Arc<Hub>, a: &Account) -> Result<()> {
    forget(hub, a).await?;
    hub.update_config(|cfg| {
        let l = &mut cfg.integrations.everyday.accounts;
        let had = l.len();
        l.retain(|o| o != a);
        l.len() != had
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_gets_the_address_it_was_registered_with() {
        let c = Client { id: " abc ".into(), secret: String::new() };
        let redirect = |p: &'static Provider| {
            let u = reqwest::Url::parse(&start(p, &c, 7700)).unwrap();
            let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
            assert_eq!((q["client_id"].as_str(), q["code_challenge_method"].as_str(), q["response_type"].as_str()), ("abc", "S256", "code"));
            let all = PENDING.lock().unwrap();
            let p = &all[&q["state"]];
            assert_eq!(q["code_challenge"], base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(p.verifier.as_bytes())));
            assert_eq!(p.redirect, q["redirect_uri"]);
            q["redirect_uri"].clone()
        };
        assert_eq!(redirect(&MICROSOFT), "http://localhost:7700/api/oauth/callback");
        assert_eq!(redirect(&GOOGLE), "http://127.0.0.1:7700/api/oauth/callback");
    }

    #[test]
    fn whose_account() {
        let id = |j: &str| serde_json::json!({ "id_token": format!("x.{}.y", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(j)) });
        assert_eq!(who(&id(r#"{"email":"a@b.c","name":"A"}"#)).as_deref(), Some("a@b.c"));
        assert_eq!(who(&id(r#"{"email":"","preferred_username":"w@x"}"#)).as_deref(), Some("w@x"));
        assert_eq!(who(&serde_json::json!({})), None);
    }

    #[test]
    fn tokens_are_private_and_your_own_client_wins() {
        let dir = std::env::temp_dir().join(format!("mira-accounts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("accounts.json");
        change(&f, |a| {
            a.insert("google:a@b".into(), Kept { refresh: "r1".into() });
        })
        .unwrap();
        change(&f, |a| {
            a.insert("microsoft:c@d".into(), Kept { refresh: "r2".into() });
        })
        .unwrap();
        assert_eq!(read(&f).values().map(|k| k.refresh.as_str()).collect::<Vec<_>>(), ["r1", "r2"]);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&f).unwrap().permissions()) & 0o777, 0o600);
        let own = BTreeMap::from([("google".to_string(), Client { id: "mine".into(), secret: "s".into() })]);
        assert_eq!(client(&GOOGLE, &own).unwrap().id, "mine");
        assert_eq!(available(&MICROSOFT, &own), !MICROSOFT.client.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
