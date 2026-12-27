//! Twitch: your stream (live, viewers, uptime, title, category), followers, subs, events as they happen
//! (follows, subs, gifts, cheers, raids), channels you follow, and stream actions: marker, clip, title and
//! category, ads, chat modes, chat messages, announcements, shoutouts and raids.
//!
//! Signing in uses Twitch's device code flow: Settings shows a code to enter at twitch.tv/activate, so no
//! password or redirect ever passes through Phosphor. It needs a Twitch app of your own (a Client ID, type
//! "Public", so there is no secret to keep). Events arrive over Twitch's EventSub WebSocket; the rest is
//! checked every minute while a deck is visible.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};


mod interactive;
use phosphor_sdk::alerts::{self, Alert, Button};
use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

const SCOPES: &str = "user:read:follows moderator:read:followers channel:read:subscriptions bits:read channel:manage:broadcast clips:edit \
channel:edit:commercial channel:read:ads channel:manage:ads moderator:manage:chat_settings user:write:chat moderator:manage:announcements \
moderator:manage:shoutouts channel:manage:raids channel:manage:redemptions channel:manage:polls channel:manage:predictions channel:read:hype_train";

/// Another plugin asks to look at the stream again now (the Stream Starter, right after OBS started).
static CHECK_NOW: std::sync::LazyLock<Notify> = std::sync::LazyLock::new(Notify::new);

/// Twitch's addresses. Tests point these at a stand-in with PHOSPHOR_TWITCH_ID / _API / _EVENTSUB.
fn id_url() -> String {
    std::env::var("PHOSPHOR_TWITCH_ID").unwrap_or_else(|_| "https://id.twitch.tv".into())
}
fn api_url() -> String {
    std::env::var("PHOSPHOR_TWITCH_API").unwrap_or_else(|_| "https://api.twitch.tv/helix".into())
}
fn eventsub_url() -> String {
    std::env::var("PHOSPHOR_TWITCH_EVENTSUB").unwrap_or_else(|_| "wss://eventsub.wss.twitch.tv/ws".into())
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// "1:05" (hours:minutes) since an RFC 3339 time.
fn uptime(started: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(started).ok()?.timestamp();
    let s = (now() - t).max(0);
    Some(format!("{}:{:02}", s / 3600, s % 3600 / 60))
}

fn count(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{:.0}K", n as f64 / 1e3),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

fn opt(b: bool) -> Value {
    if b { json!(true) } else { Value::Null }
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

#[derive(Clone, Default)]
struct Me {
    id: String,
    login: String,
    name: String,
}

/// A sign-in in progress: the code to enter, and when it runs out.
#[derive(Clone)]
struct Flow {
    code: String,
    uri: String,
    until: i64,
}

#[derive(Default)]
struct Info {
    /// Your stream and channel: live, viewers, started, title, game, followers, follower, subs, points,
    /// chat (settings), ads.
    mine: Value,
    /// Other channels on keys, by login: live, viewers, started, title, game, name, image.
    channels: HashMap<String, Value>,
    /// Channels you follow that are live now.
    followed: Vec<Value>,
    /// Newest first: kind, user, detail, at.
    events: VecDeque<Value>,
    status: String,
    /// The stream (its start time) each channel last raised a go-live alert for, so a stream that
    /// briefly drops out of Twitch's list doesn't alert twice.
    alerted: HashMap<String, String>,
}

struct Tw {
    api: Arc<PluginApi>,
    me: Mutex<Option<Me>>,
    info: Mutex<Info>,
    flow: Mutex<Option<Flow>>,
    changed: watch::Sender<u64>,
    wake: Notify,
    signed_in: watch::Sender<u64>,
    /// Channel points, polls, predictions and hype trains (see interactive.rs).
    live: Mutex<interactive::Live>,
    /// One renewal at a time: a Public app's refresh token works once, so two at
    /// once would have the second refused and sign you out.
    renewing: tokio::sync::Mutex<()>,
}

/// How a channel's go-live alert comes up: (look, sound, volume, repeat the sound).
type Loudness = (&'static str, String, u8, bool);

/// Something that happened on the channel, to list (Latest Event) and maybe put up as an alert.
pub(crate) struct Event {
    /// the kind, as alert settings name it: follow, sub, gift, cheer, raid, redeem, poll, prediction, hype, ad
    what: &'static str,
    who: String,
    /// their Twitch login, for their picture and the Open / Shout out buttons
    login: Option<String>,
    detail: String,
    /// compared with the kind's minimum (bits, viewers, gifts...)
    amount: i64,
    /// buttons of its own instead of the usual ones
    extra: Vec<Button>,
}

impl Event {
    pub(crate) fn new(what: &'static str, who: String, login: Option<String>, detail: String, amount: i64, extra: Vec<Button>) -> Self {
        Event { what, who, login, detail, amount, extra }
    }
}

impl Tw {
    fn client_id(&self) -> String {
        self.api.setting_str("client_id").trim().to_string()
    }
    /// Only for a Confidential app: its sign-in never runs out.
    fn client_secret(&self) -> String {
        self.api.setting_str("client_secret").trim().to_string()
    }
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
    fn me(&self) -> Result<Me> {
        self.me.lock().clone().ok_or_else(|| anyhow!("Sign in to Twitch first: Settings → Plugins → Twitch"))
    }
    fn set_status(&self, s: impl Into<String>) {
        self.info.lock().status = s.into();
        self.emit();
    }

    fn forget(&self) {
        *self.live.lock() = Default::default();
        for k in ["access_token", "refresh_token", "user", "scopes", "expires_at"] {
            self.api.storage.set(k, Value::Null);
        }
        *self.me.lock() = None;
        *self.flow.lock() = None;
        self.api.storage.flush();
        self.signed_in.send_modify(|n| *n += 1);
        self.emit();
    }

    fn store_tokens(&self, v: &Value) -> Result<()> {
        let tok = v["access_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| anyhow!("Twitch sent no token"))?;
        self.api.storage.set("access_token", json!(tok));
        if let Some(r) = v["refresh_token"].as_str() {
            self.api.storage.set("refresh_token", json!(r));
        }
        self.api.storage.set("client", json!(self.client_id()));
        if let Some(secs) = v["expires_in"].as_i64() {
            self.api.storage.set("expires_at", json!(now() + secs));
        }
        if v["scope"].is_array() {
            self.api.storage.set("scopes", v["scope"].clone()); // what this sign-in allows
        }
        self.api.storage.flush();
        Ok(())
    }

    // ── sign-in (device code) ──

    /// Start a sign-in, or keep showing the one in progress.
    async fn start_flow(self: &Arc<Self>) -> Result<Flow> {
        if let Some(f) = self.flow.lock().clone().filter(|f| f.until > now() + 30) {
            return Ok(f);
        }
        let cid = self.client_id();
        let r = self.api.http().post(format!("{}/oauth2/device", id_url())).form(&[("client_id", cid.as_str()), ("scopes", SCOPES)]).send().await?;
        let ok = r.status().is_success();
        let v: Value = r.json().await.unwrap_or_default();
        if !ok {
            bail!("Twitch said: {}", v["message"].as_str().unwrap_or("no")); // e.g. the Client ID is wrong, or not a Public app
        }
        let f = Flow {
            code: v["user_code"].as_str().unwrap_or("").to_string(),
            uri: v["verification_uri"].as_str().unwrap_or("https://www.twitch.tv/activate").to_string(),
            until: now() + v["expires_in"].as_i64().unwrap_or(1800),
        };
        *self.flow.lock() = Some(f.clone());
        tracing::info!("twitch: waiting for sign-in with code {}", f.code);
        let (me, device, every) = (self.clone(), v["device_code"].as_str().unwrap_or("").to_string(), v["interval"].as_u64().unwrap_or(5).max(1));
        self.api.task(async move { me.wait_for_approval(device, every).await });
        Ok(f)
    }

    async fn wait_for_approval(self: Arc<Self>, device: String, mut every: u64) {
        let (cid, secret) = (self.client_id(), self.client_secret());
        let grant = "urn:ietf:params:oauth:grant-type:device_code";
        loop {
            tokio::time::sleep(Duration::from_secs(every)).await;
            if self.flow.lock().as_ref().is_none_or(|f| f.until < now()) {
                *self.flow.lock() = None;
                return;
            }
            let r = match self.api.http().post(format!("{}/oauth2/token", id_url()))
                .form(&with_secret(vec![("client_id", cid.as_str()), ("scopes", SCOPES), ("device_code", device.as_str()), ("grant_type", grant)], &secret)).send().await {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("twitch: couldn't check the sign-in: {e:#}");
                    continue;
                }
            };
            let ok = r.status().is_success();
            let v: Value = r.json().await.unwrap_or_default();
            if ok {
                *self.flow.lock() = None;
                if let Err(e) = self.store_tokens(&v) {
                    tracing::warn!("twitch: sign-in approved, but {e:#}");
                    self.set_status(format!("{e:#}"));
                } else {
                    match self.load_me().await {
                        Ok(()) => {
                            tracing::info!("twitch: signed in");
                            self.set_status("")
                        }
                        Err(e) => {
                            tracing::warn!("twitch: signed in, but couldn't load the account: {e:#}");
                            self.set_status(format!("{e:#}"))
                        }
                    }
                    self.signed_in.send_modify(|n| *n += 1);
                    self.wake.notify_one();
                }
                return;
            }
            match v["message"].as_str().unwrap_or("") {
                "authorization_pending" => {}
                "slow_down" => every += 5,
                m => {
                    *self.flow.lock() = None; // denied, or the code ran out
                    tracing::warn!("twitch: sign-in didn't finish: {m}");
                    self.set_status(format!("Sign-in didn't finish: {m}"));
                    return;
                }
            }
        }
    }

    /// Swaps the refresh token for a new pair. `Ok(Err(why))` is Twitch refusing it (sign in
    /// again); a plain `Err` is Twitch not answering, so the sign-in is kept for next time.
    async fn refresh(&self) -> Result<std::result::Result<(), String>> {
        let Some(rt) = self.api.storage.get("refresh_token").as_str().map(String::from) else {
            return Ok(Err("there's no refresh token".into()));
        };
        let (cid, secret) = (self.client_id(), self.client_secret());
        let r = self.api.http().post(format!("{}/oauth2/token", id_url()))
            .form(&with_secret(vec![("client_id", cid.as_str()), ("grant_type", "refresh_token"), ("refresh_token", rt.as_str())], &secret))
            .send().await.context("Twitch didn't answer")?;
        let status = r.status();
        let v: Value = r.json().await.unwrap_or_default();
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            bail!("Twitch said {status}");
        }
        if !status.is_success() {
            return Ok(Err(v["message"].as_str().unwrap_or("refresh refused").to_string()));
        }
        self.store_tokens(&v)?;
        Ok(Ok(()))
    }

    /// Renews the sign-in, unless another task already did since `used` was read.
    /// `Ok(false)`: Twitch refused, and Phosphor has signed out.
    async fn renew(&self, used: Option<&str>) -> Result<bool> {
        let _one = self.renewing.lock().await;
        let current = self.api.storage.get("access_token").as_str().map(String::from);
        if current.is_none() {
            return Ok(false);
        }
        if used.is_some_and(|u| current.as_deref() != Some(u)) {
            return Ok(true); // renewed meanwhile
        }
        match self.refresh().await? {
            Ok(()) => {
                tracing::info!("twitch: renewed the sign-in");
                Ok(true)
            }
            Err(why) => {
                tracing::warn!("twitch: Twitch refused to renew the sign-in ({why}), signing out");
                self.forget();
                Ok(false)
            }
        }
    }

    /// Renews a little before the token runs out, so nothing has to fail first.
    async fn renew_early(&self) {
        let until = self.api.storage.get("expires_at").as_i64();
        if until.is_none_or(|t| t > now() + 900) {
            return;
        }
        if let Err(e) = self.renew(None).await {
            tracing::warn!("twitch: couldn't renew the sign-in yet: {e:#}");
        }
    }

    async fn load_me(&self) -> Result<()> {
        let v = self.helix(reqwest::Method::GET, "/users", &[], None).await?;
        let u = &v["data"][0];
        let me = Me {
            id: u["id"].as_str().unwrap_or("").into(),
            login: u["login"].as_str().unwrap_or("").into(),
            name: u["display_name"].as_str().unwrap_or("").into(),
        };
        if me.id.is_empty() {
            bail!("Twitch didn't say who you are");
        }
        self.api.storage.set("user", json!({"id": me.id, "login": me.login, "name": me.name}));
        *self.me.lock() = Some(me);
        Ok(())
    }

    // ── the API ──

    /// A Helix request, signing in again once if the token has run out.
    async fn helix(&self, method: reqwest::Method, path: &str, query: &[(&str, String)], body: Option<Value>) -> Result<Value> {
        for attempt in 0..2 {
            let tok = self.api.storage.get("access_token").as_str().map(String::from)
                .ok_or_else(|| anyhow!("Sign in to Twitch first: Settings → Plugins → Twitch"))?;
            let mut req = self.api.http().request(method.clone(), format!("{}{path}", api_url())).query(query)
                .bearer_auth(&tok).header("Client-Id", self.client_id());
            if let Some(b) = &body {
                req = req.json(b);
            }
            let r = req.send().await.context("Twitch didn't answer")?;
            let status = r.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                match self.renew(Some(&tok)).await {
                    Ok(true) => continue,
                    Ok(false) => bail!("Signed out of Twitch: sign in again in Settings → Plugins → Twitch"),
                    Err(e) => bail!("Couldn't renew the Twitch sign-in, will try again: {e:#}"),
                }
            }
            let text = r.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if !status.is_success() {
                let m = v["message"].as_str().unwrap_or("").to_string();
                bail!("{}", if m.contains("Missing scope") || m.contains("missing scope") {
                    "Phosphor needs more permissions: sign in to Twitch again (Settings → Plugins → Twitch)".into()
                } else if m.is_empty() { format!("Twitch said {status}") } else { m });
            }
            return Ok(v);
        }
        unreachable!()
    }

    async fn user_id(&self, login: &str) -> Result<(String, String)> {
        let login = login.trim().trim_start_matches('@').to_lowercase();
        let v = self.helix(reqwest::Method::GET, "/users", &[("login", login.clone())], None).await?;
        let u = &v["data"][0];
        let id = u["id"].as_str().ok_or_else(|| anyhow!("No Twitch channel called {login}"))?;
        Ok((id.to_string(), u["display_name"].as_str().unwrap_or(&login).to_string()))
    }

    // ── keeping up to date ──

    async fn refresh_all(&self, round: u64) -> Result<()> {
        let me = self.me()?;
        let id = me.id.clone();
        let q = |k: &'static str, v: &str| (k, v.to_string());
        let mut mine = self.info.lock().mine.clone();
        if !mine.is_object() {
            mine = json!({});
        }
        let s = self.helix(reqwest::Method::GET, "/streams", &[q("user_id", &id)], None).await?;
        let st = &s["data"][0];
        mine["live"] = json!(st.is_object());
        if st.is_object() {
            for (k, f) in [("viewers", "viewer_count"), ("started", "started_at"), ("title", "title"), ("game", "game_name")] {
                mine[k] = st[f].clone();
            }
        } else {
            mine["viewers"] = Value::Null;
            mine["started"] = Value::Null;
            if let Ok(c) = self.helix(reqwest::Method::GET, "/channels", &[q("broadcaster_id", &id)], None).await {
                mine["title"] = c["data"][0]["title"].clone();
                mine["game"] = c["data"][0]["game_name"].clone();
            }
        }
        if let Ok(f) = self.helix(reqwest::Method::GET, "/channels/followers", &[q("broadcaster_id", &id), q("first", "1")], None).await {
            mine["followers"] = f["total"].clone();
            mine["follower"] = f["data"][0]["user_name"].clone();
        }
        if round.is_multiple_of(5) || mine["subs"].is_null() {
            match self.helix(reqwest::Method::GET, "/subscriptions", &[q("broadcaster_id", &id), q("first", "1")], None).await {
                Ok(v) => {
                    mine["subs"] = v["total"].clone();
                    mine["points"] = v["points"].clone();
                }
                Err(_) => mine["subs"] = json!(-1), // not an affiliate or partner
            }
        }
        // Controls (Ad Break, Chat Mode, Followed Live) are checked every round while a deck shows one,
        // otherwise every fifth (5 minutes). Opening their layout checks at once. Go-live checks below never slow down.
        let wanted = |action: &str| !self.api.keys_using(action).is_empty() && (round.is_multiple_of(5) || self.api.mounted(action));
        if wanted("ads")
            && let Ok(v) = self.helix(reqwest::Method::GET, "/channels/ads", &[q("broadcaster_id", &id)], None).await {
                mine["ads"] = v["data"][0].clone();
            }
        if wanted("chatmode")
            && let Ok(v) = self.helix(reqwest::Method::GET, "/chat/settings", &[q("broadcaster_id", &id), q("moderator_id", &id)], None).await {
                mine["chat"] = v["data"][0].clone();
            }
        // for the Stream Starter
        self.api.publish("stream", json!({"login": me.login, "live": mine["live"], "title": mine["title"], "category": mine["game"]}));
        self.info.lock().mine = mine;
        // polls, predictions, rewards, hype train: now and then (events keep them current between)
        if now() - self.live.lock().loaded >= 600 {
            self.check_scopes().await;
            if self.has_live_scopes() {
                self.load_live().await;
            }
        }

        // other channels on keys, and how loudly each wants to hear about going live
        let mut logins: HashSet<String> = HashSet::new();
        // login → (style, sound, volume, repeat) from the loudest key showing it
        let mut loud: HashMap<String, Loudness> = HashMap::new();
        for (_, k) in self.api.keys_using("channel") {
            let Some(l) = k["settings"]["channel"].as_str().map(|s| s.trim().trim_start_matches('@').to_lowercase()).filter(|s| !s.is_empty()) else { continue };
            let style = alerts::style(k["settings"]["golive"].as_str()).unwrap_or("");
            let sound = k["settings"]["golive_sound"]["url"].as_str().unwrap_or("").to_string();
            let volume = phosphor_sdk::num(&k["settings"]["golive_volume"]).unwrap_or(80.0).clamp(0.0, 100.0) as u8;
            let repeat = k["settings"]["golive_repeat"].as_bool().unwrap_or(true);
            // full screen beats a card beats a banner or ticker beats nothing; between equals, one with a sound
            let rank = alerts::rank;
            let e = loud.entry(l.clone()).or_insert(("", String::new(), 80, true));
            if rank(style) > rank(e.0) || (rank(style) == rank(e.0) && rank(style) > 0 && e.1.is_empty() && !sound.is_empty()) {
                *e = (style, sound, volume, repeat);
            }
            logins.insert(l);
        }
        let mut went_live: Vec<(String, Value, Loudness)> = vec![];
        if !logins.is_empty() {
            let list: Vec<(&str, String)> = logins.iter().take(100).map(|l| ("user_login", l.clone())).collect();
            let streams = self.helix(reqwest::Method::GET, "/streams", &list, None).await.unwrap_or_default();
            let need_users: Vec<(&str, String)> = {
                let info = self.info.lock();
                logins.iter().filter(|l| info.channels.get(*l).is_none_or(|c| c["image"].is_null())).take(100).map(|l| ("login", l.clone())).collect()
            };
            let users = if need_users.is_empty() { Value::Null } else { self.helix(reqwest::Method::GET, "/users", &need_users, None).await.unwrap_or_default() };
            let mut info = self.info.lock();
            info.channels.retain(|l, _| logins.contains(l));
            for l in &logins {
                let c = info.channels.entry(l.clone()).or_insert_with(|| json!({"name": l}));
                if let Some(u) = users["data"].as_array().and_then(|a| a.iter().find(|u| u["login"] == l.as_str())) {
                    c["name"] = u["display_name"].clone();
                    c["image"] = u["profile_image_url"].clone();
                }
                let st = streams["data"].as_array().and_then(|a| a.iter().find(|s| s["user_login"] == l.as_str())).cloned();
                let was = c["live"].as_bool(); // None the first time: a channel that's already live doesn't alert
                c["live"] = json!(st.is_some());
                let st = st.unwrap_or_default();
                for (k, f) in [("viewers", "viewer_count"), ("started", "started_at"), ("title", "title"), ("game", "game_name")] {
                    c[k] = st[f].clone();
                }
                // went live since the last look; or, the first look after Phosphor started, went live
                // only minutes ago (Phosphor was restarting just then)
                let just_started = c["started"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).is_some_and(|t| now() - t.timestamp() <= 600);
                if c["live"] == true && (was == Some(false) || (was.is_none() && just_started)) {
                    went_live.push((l.clone(), c.clone(), loud.get(l).cloned().unwrap_or_default()));
                }
                if c["live"] == false {
                    went_live.push((l.clone(), Value::Null, Default::default())); // gone offline: its alert goes too
                }
            }
            for (l, c, (style, sound, volume, repeat)) in went_live {
                let id = format!("twitch:live:{l}");
                if c.is_null() {
                    alerts::clear(&self.api, &id);
                    continue;
                }
                let started = c["started"].as_str().unwrap_or("").to_string();
                if style.is_empty() || info.alerted.get(&l) == Some(&started) {
                    continue;
                }
                info.alerted.insert(l.clone(), started);
                let name = c["name"].as_str().unwrap_or(&l).to_string();
                let detail = match (c["game"].as_str().filter(|g| !g.is_empty()), c["title"].as_str().filter(|t| !t.is_empty())) {
                    (Some(g), Some(t)) => format!("is live: {g} · {t}"),
                    (Some(g), None) => format!("is live: {g}"),
                    (None, Some(t)) => format!("is live: {t}"),
                    _ => "is live".to_string(),
                };
                tracing::info!("twitch: {name} went live");
                let image = c["image"].as_str().unwrap_or("");
                alerts::raise(&self.api, Alert { id: &id, title: &name, detail: &detail, value: "LIVE", level: "done", style, image, sound: &sound, volume, repeat,
                    buttons: vec![Button::new("Open", "twitch.channel", json!({"channel": l}))] });
            }
        }
        if wanted("followed")
            && let Ok(v) = self.helix(reqwest::Method::GET, "/streams/followed", &[q("user_id", &id), q("first", "100")], None).await {
                self.info.lock().followed = v["data"].as_array().cloned().unwrap_or_default();
            }
        Ok(())
    }

    /// Signed out while channel keys want go-live alerts: say so (once), since nothing else shows it
    /// unless the deck happens to be on the page with those keys.
    fn signin_warning(&self) {
        const ID: &str = "twitch:signed-out";
        let app = self.api.clone();
        let signed_in = self.me.lock().is_some();
        let wanted = !signed_in && self.api.keys_using("channel").iter().any(|(_, k)| alerts::style(k["settings"]["golive"].as_str()).is_some());
        if wanted {
            if !alerts::raised(&app, ID) {
                alerts::raise(&app, Alert { id: ID, title: "Twitch is signed out", detail: "live alerts for your channels are paused until you sign in again (Settings → Plugins → Twitch)",
                    value: "", level: "warn", style: "card", image: "", sound: "", volume: 0, repeat: false, buttons: vec![] });
            }
        } else if alerts::raised(&app, ID) {
            alerts::clear(&app, ID);
        }
    }

    /// Checks every minute while a deck is visible, and right away when asked (sign-in, a stream starting...).
    async fn poller(self: Arc<Self>) {
        let mut settings = self.api.watch_settings();
        let mut round = 0u64;
        loop {
            self.signin_warning();
            if self.me.lock().is_some() {
                self.renew_early().await;
            }
            if self.me.lock().is_some() {
                match self.refresh_all(round).await {
                    Ok(()) => {
                        let mut i = self.info.lock();
                        if i.status.starts_with("Couldn't reach") {
                            i.status.clear();
                        }
                    }
                    Err(e) => self.set_status(format!("Couldn't reach Twitch: {e:#}")),
                }
                round += 1;
                self.emit();
            }
            tokio::select! {
                _ = async { tokio::time::sleep(Duration::from_secs(60)).await; self.api.rest().await; } => {}
                _ = self.wake.notified() => {}
                _ = CHECK_NOW.notified() => {}
                r = settings.changed() => {
                    if r.is_err() { return; }
                    // another app: the old token is no good with it
                    if self.api.storage.get("client").as_str().is_some_and(|c| c != self.client_id()) {
                        self.forget();
                    }
                }
            }
        }
    }

    // ── events as they happen (EventSub) ──

    async fn events(self: Arc<Self>) {
        let mut signed = self.signed_in.subscribe();
        loop {
            if self.me.lock().is_some() {
                let r = self.eventsub(eventsub_url()).await;
                if let Err(e) = r {
                    tracing::debug!("twitch events: {e:#}");
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                    _ = signed.changed() => {}
                }
            } else if signed.changed().await.is_err() {
                return;
            }
        }
    }

    async fn eventsub(self: &Arc<Self>, mut url: String) -> Result<()> {
        let mut subscribed = false;
        loop {
            let (ws, _) = tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(url.as_str())).await??;
            let (mut tx, mut rx) = ws.split();
            let mut keepalive = 20u64;
            let moved: Option<String>;
            loop {
                let msg = match tokio::time::timeout(Duration::from_secs(keepalive + 10), rx.next()).await {
                    Ok(Some(Ok(m))) => m,
                    Ok(_) => bail!("events link closed"),
                    Err(_) => bail!("events link went quiet"),
                };
                let text = match msg {
                    tokio_tungstenite::tungstenite::Message::Text(t) => t.to_string(),
                    tokio_tungstenite::tungstenite::Message::Ping(p) => {
                        let _ = tx.send(tokio_tungstenite::tungstenite::Message::Pong(p)).await;
                        continue;
                    }
                    tokio_tungstenite::tungstenite::Message::Close(_) => bail!("events link closed"),
                    _ => continue,
                };
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                match v["metadata"]["message_type"].as_str().unwrap_or("") {
                    "session_welcome" => {
                        keepalive = v["payload"]["session"]["keepalive_timeout_seconds"].as_u64().unwrap_or(10);
                        if !subscribed {
                            let session = v["payload"]["session"]["id"].as_str().unwrap_or("").to_string();
                            self.subscribe(&session).await;
                            subscribed = true;
                        }
                    }
                    "session_reconnect" => {
                        moved = v["payload"]["session"]["reconnect_url"].as_str().map(String::from);
                        break;
                    }
                    "notification" => self.on_event(&v["payload"]),
                    "revocation" => tracing::debug!("twitch event stopped: {}", v["payload"]["subscription"]["type"]),
                    _ => {} // session_keepalive
                }
            }
            // Twitch moves us to another server: subscriptions carry over
            url = moved.ok_or_else(|| anyhow!("no reconnect address"))?;
        }
    }

    async fn subscribe(&self, session: &str) {
        let Ok(me) = self.me() else { return };
        let b = json!({"broadcaster_user_id": me.id});
        let types = [
            ("stream.online", "1", b.clone()), ("stream.offline", "1", b.clone()), ("channel.update", "2", b.clone()),
            ("channel.follow", "2", json!({"broadcaster_user_id": me.id, "moderator_user_id": me.id})),
            ("channel.subscribe", "1", b.clone()), ("channel.subscription.gift", "1", b.clone()), ("channel.subscription.message", "1", b.clone()),
            ("channel.cheer", "1", b.clone()), ("channel.raid", "1", json!({"to_broadcaster_user_id": me.id})),
            ("channel.ad_break.begin", "1", b.clone()),
        ];
        let live = if self.has_live_scopes() { interactive::TOPICS.iter().map(|(k, v)| (*k, *v, b.clone())).collect() } else { vec![] };
        for (kind, version, condition) in types.into_iter().chain(live) {
            let body = |version: &str| json!({"type": kind, "version": version, "condition": condition, "transport": {"method": "websocket", "session_id": session}});
            if let Err(e) = self.helix(reqwest::Method::POST, "/eventsub/subscriptions", &[], Some(body(version))).await {
                // hype trains moved to version 2; an older one where it hasn't
                if kind.starts_with("channel.hype_train") && self.helix(reqwest::Method::POST, "/eventsub/subscriptions", &[], Some(body("1"))).await.is_ok() {
                    continue;
                }
                tracing::debug!("twitch: no {kind} events: {e:#}"); // e.g. subs and cheers before affiliate
            }
        }
    }

    fn on_event(self: &Arc<Self>, p: &Value) {
        let kind = p["subscription"]["type"].as_str().unwrap_or("");
        let e = &p["event"];
        let user = e["user_name"].as_str().or(e["from_broadcaster_user_name"].as_str()).unwrap_or("Someone").to_string();
        // what happened, in words, and how much (bits, viewers, gifts), for the alert's minimum
        let (what, detail, amount) = match kind {
            "stream.online" | "stream.offline" | "channel.update" => {
                self.wake.notify_one(); // fetch the details now
                return;
            }
            "channel.ad_break.begin" => {
                self.wake.notify_one();
                let secs = e["duration_seconds"].as_i64().unwrap_or(0);
                self.event_alert(Event::new("ad", "Ad break".into(), None, format!("starting now, {secs} seconds"), secs, vec![]), "");
                return;
            }
            "channel.follow" => ("follow", "followed".to_string(), 1),
            "channel.subscribe" => {
                if e["is_gift"] == true {
                    return; // the gift event covers it
                }
                ("sub", format!("subscribed (tier {})", tier(e)), 1)
            }
            "channel.subscription.message" => ("sub", format!("resubscribed for {} months", e["cumulative_months"].as_i64().unwrap_or(0)), 1),
            "channel.subscription.gift" => ("gift", format!("gifted {} subs", e["total"].as_i64().unwrap_or(1)), e["total"].as_i64().unwrap_or(1)),
            "channel.cheer" => ("cheer", format!("cheered {} bits", e["bits"].as_i64().unwrap_or(0)), e["bits"].as_i64().unwrap_or(0)),
            "channel.raid" => ("raid", format!("is raiding with {} viewers", e["viewers"].as_i64().unwrap_or(0)), e["viewers"].as_i64().unwrap_or(0)),
            k if interactive::TOPICS.iter().any(|(t, _)| *t == k) => {
                let ev = self.on_live_event(k, e);
                self.emit();
                if let Some(ev) = ev {
                    self.announce(ev);
                }
                return;
            }
            _ => return,
        };
        let user = if e["is_anonymous"] == true { "Anonymous".to_string() } else { user };
        let login = e["user_login"].as_str().or(e["from_broadcaster_user_login"].as_str()).filter(|_| e["is_anonymous"] != true).map(str::to_string);
        self.announce(Event::new(what, user, login, detail, amount, vec![]));
    }

    /// An event to list (Latest Event) and put up as its alert settings say, with the person's picture.
    fn announce(self: &Arc<Self>, ev: Event) {
        let what = ev.what;
        {
            let mut i = self.info.lock();
            i.events.push_front(json!({"kind": what, "user": ev.who, "detail": ev.detail, "at": now()}));
            i.events.truncate(30);
            if what == "follow" {
                let n = i.mine["followers"].as_i64().unwrap_or(0);
                if i.mine.is_object() {
                    i.mine["followers"] = json!(n + 1);
                    i.mine["follower"] = json!(ev.who);
                }
            }
        }
        self.emit();
        // the person's picture for the alert, looked up first (briefly: the alert matters more)
        if alerts::style(event_alerts(&self.api.settings())[what]["style"].as_str()).is_none() {
            return; // no alert for this kind: nothing to look up
        }
        let me = self.clone();
        tokio::spawn(async move {
            let image = match &ev.login {
                Some(l) => tokio::time::timeout(Duration::from_secs(3), me.picture(l)).await.ok().flatten().unwrap_or_default(),
                None => String::new(),
            };
            me.event_alert(ev, &image);
        });
    }

    /// Someone's profile picture, by login: from the channels already known, or asked of Twitch.
    async fn picture(&self, login: &str) -> Option<String> {
        let login = login.to_lowercase();
        if let Some(url) = self.info.lock().channels.get(&login).and_then(|c| c["image"].as_str().map(str::to_string)) {
            return Some(url);
        }
        let v = self.helix(reqwest::Method::GET, "/users", &[("login", login)], None).await.ok()?;
        v["data"][0]["profile_image_url"].as_str().filter(|u| !u.is_empty()).map(str::to_string)
    }

    /// Puts an event on screen as its alert settings say. Banners, tickers and cards without a repeating
    /// sound go after 20 seconds; full-screen alerts and repeating sounds stay until dismissed.
    fn event_alert(&self, ev: Event, image: &str) {
        let Event { what, who: title, login, detail, amount, extra } = ev;
        let (title, detail, login) = (title.as_str(), detail.as_str(), login.as_deref());
        let rules = event_alerts(&self.api.settings());
        let r = &rules[what];
        let Some(style) = alerts::style(r["style"].as_str()) else { return };
        if amount < r["min"].as_i64().unwrap_or(1) {
            return;
        }
        let sound = r["sound"]["url"].as_str().unwrap_or("");
        let repeat = !sound.is_empty() && r["repeat"] == true;
        let volume = phosphor_sdk::num(&rules["volume"]).unwrap_or(80.0).clamp(0.0, 100.0) as u8;
        let id = format!("twitch:{what}:{}", chrono::Utc::now().timestamp_millis());
        let app = self.api.clone();
        // a raid: shout them out or go and see them; anyone else: their channel
        let buttons = match login {
            _ if !extra.is_empty() || what == "redeem" => extra,
            Some(l) if what == "raid" => vec![Button::new("Shout out", "twitch.shoutout", json!({"channel": l})), Button::new("Open", "twitch.channel", json!({"channel": l}))],
            Some(l) => vec![Button::new("Open", "twitch.channel", json!({"channel": l}))],
            None => vec![],
        };
        alerts::raise(&app, Alert { id: &id, title, detail, value: "", level: "done", style, image, sound, volume, repeat, buttons });
        if matches!(style, "banner" | "ticker" | "card" | "red-frame" | "red-banner") && !repeat {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                alerts::clear(&app, &id);
            });
        }
    }

    /// Repaint a key whenever something changes, and every half minute (uptime), until it goes away.
    async fn follow(&self, ctx: &Ctx, paint: impl Fn(&Tw, &Ctx) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            let patch = if self.me.lock().is_none() {
                json!({"view": "text", "big": "TWITCH", "sub": "SIGN IN", "active": null, "alert": null, "image": null})
            } else {
                paint(self, ctx)
            };
            ctx.set(patch);
            tokio::select! {
                r = rx.changed() => if r.is_err() { return Ok(()) },
                _ = async { tokio::time::sleep(Duration::from_secs(30)).await; ctx.rest().await; } => {}
            }
        }
    }

    /// Opens a channel where the plugin settings say.
    fn open(&self, ctx: &Ctx, login: &str) -> Result<()> {
        let url = match self.api.setting_str("open").as_str() {
            "chat" => format!("https://www.twitch.tv/popout/{login}/chat"),
            _ => format!("https://www.twitch.tv/{login}"),
        };
        if self.api.setting_str("open_on") == "computer" {
            match web_app() {
                Some(id) => phosphor_sdk::spawn_detached("firefoxpwa", &["site", "launch", &id, "--url", &url]),
                None => phosphor_sdk::open_on_computer(&url),
            }
        } else {
            ctx.open_on_device(&url);
            Ok(())
        }
    }
}

/// A Twitch web app installed with Firefox PWA (PWAsForFirefox), if there is one: its ID.
fn web_app() -> Option<String> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    let data = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    let text = std::fs::read_to_string(data.join("firefoxpwa/config.json")).ok()?;
    twitch_site(&serde_json::from_str(&text).ok()?)
}

fn twitch_site(config: &Value) -> Option<String> {
    let host = |u: &Value| u.as_str().and_then(|u| reqwest::Url::parse(u).ok()).and_then(|u| u.host_str().map(String::from));
    let twitch = |h: Option<String>| h.is_some_and(|h| h == "twitch.tv" || h.ends_with(".twitch.tv"));
    config["sites"].as_object()?.iter()
        .find(|(_, s)| twitch(host(&s["config"]["document_url"])) || twitch(host(&s["manifest"]["scope"])) || twitch(host(&s["manifest"]["start_url"])))
        .map(|(id, _)| id.clone())
}

/// The event alert settings: for each of follow, sub, gift, cheer, raid and ad: style ("off", "banner",
/// "full"), sound ({url, name}), repeat, min (bits, viewers, gifted subs); and one volume. Filled in
/// from the older "alerts" choice until they're saved.
fn event_alerts(settings: &Value) -> Value {
    const KINDS: [&str; 10] = ["follow", "sub", "gift", "cheer", "raid", "ad", "redeem", "poll", "prediction", "hype"];
    let old = settings["alerts"].as_str().unwrap_or("big");
    let was_on = |k: &str| match old {
        "all" => k != "ad",
        "big" => matches!(k, "sub" | "gift" | "cheer" | "raid"),
        "raids" => k == "raid",
        _ => false,
    };
    let saved = &settings["event_alerts"];
    let mut out = json!({"volume": saved["volume"].as_f64().unwrap_or(80.0)});
    for k in KINDS {
        let mut r = json!({"style": if was_on(k) { "banner" } else { "off" }, "sound": null, "repeat": false,
                           "min": if k == "cheer" && old == "big" { 100 } else { 1 }});
        if let Some(o) = saved[k].as_object() {
            for (f, v) in o {
                r[f] = v.clone();
            }
        }
        out[k] = r;
    }
    out
}

fn tier(e: &Value) -> String {
    match e["tier"].as_str().unwrap_or("1000") {
        "2000" => "2".into(),
        "3000" => "3".into(),
        _ => "1".into(),
    }
}

fn label(kind: &str) -> &'static str {
    match kind {
        "follow" => "FOLLOW",
        "sub" => "SUB",
        "gift" => "GIFT SUBS",
        "cheer" => "CHEER",
        "raid" => "RAID",
        "redeem" => "REDEEM",
        "poll" => "POLL",
        "prediction" => "PREDICTION",
        "hype" => "HYPE TRAIN",
        _ => "EVENT",
    }
}

/// Channel login from a key's field, or your own.
fn channel_or_me(ctx: &Ctx, tw: &Tw) -> Result<String> {
    let c = ctx.str("channel").trim().trim_start_matches('@').to_lowercase();
    if c.is_empty() { Ok(tw.me()?.login) } else { Ok(c) }
}

/// Press once to arm, again within a few seconds to do it: for things that are hard to undo.
static ARMED: std::sync::LazyLock<Mutex<HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
fn armed(ctx: &Ctx) -> bool {
    if ctx.quiet {
        return true; // a step of a Multi Action, scene or the Stream Starter: already decided
    }
    let mut a = ARMED.lock();
    if a.get(&ctx.key_id).is_some_and(|t| t.elapsed() < Duration::from_secs(4)) {
        a.remove(&ctx.key_id);
        return true;
    }
    a.insert(ctx.key_id.clone(), std::time::Instant::now());
    let c = ctx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        c.set(json!({"sub": null, "alert": null}));
    });
    ctx.set(json!({"sub": "PRESS AGAIN", "alert": true}));
    false
}

/// Show a short word on the key after a press (leaving whether it's lit to the key itself).
fn flash(ctx: &Ctx, word: &str) {
    ctx.set(json!({"sub": word}));
    let c = ctx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        c.set(json!({"sub": null}));
    });
}

/// Adds the Client Secret to a token request, for a Confidential app.
fn with_secret<'a>(mut form: Vec<(&'a str, &'a str)>, secret: &'a str) -> Vec<(&'a str, &'a str)> {
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    form
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let looks = alerts::names(); // fields shown only when an alert is on
    let (tx, _) = watch::channel(0);
    let (sx, _) = watch::channel(0);
    let tw = Arc::new(Tw { api: api.clone(), me: Mutex::new(None), info: Mutex::default(), flow: Mutex::new(None), changed: tx, wake: Notify::new(), signed_in: sx, live: Mutex::default(), renewing: tokio::sync::Mutex::new(()) });
    let u = api.storage.get("user");
    if api.storage.get("access_token").is_string() && u["id"].is_string() {
        *tw.me.lock() = Some(Me {
            id: u["id"].as_str().unwrap_or("").into(),
            login: u["login"].as_str().unwrap_or("").into(),
            name: u["name"].as_str().unwrap_or("").into(),
        });
    }
    api.route("check", |_q: HashMap<String, String>| async {
        CHECK_NOW.notify_one();
        reply(&json!({"ok": true}))
    });
    api.task(tw.clone().poller());
    api.task(tw.clone().events());

    let t = tw.clone();
    api.route("signin", move |_q: HashMap<String, String>| {
        let t = t.clone();
        async move {
            let status = t.info.lock().status.clone();
            if t.client_id().is_empty() {
                return reply(&json!({"href": "https://dev.twitch.tv/console/apps/create", "label": "Register a Twitch app", "status": "Add its Client ID above first"}));
            }
            let me_now = t.me.lock().clone();
            if me_now.is_some() && !t.has_live_scopes()
                && let Ok(f) = t.start_flow().await {
                    return reply(&json!({"href": f.uri, "label": "Allow the new features", "wait": true,
                        "status": format!("Signed in as {}. Polls, predictions, channel points and hype trains need a few more permissions: press the button, check Twitch shows the code {}, and press Authorize", me_now.map(|m| m.name).unwrap_or_default(), f.code)}));
                }
            if let Some(me) = t.me.lock().clone() {
                let s = if status.is_empty() { format!("Signed in as {}", me.name) } else { format!("Signed in as {} · {status}", me.name) };
                return reply(&json!({"href": format!("https://www.twitch.tv/{}", me.login), "label": "Open your channel", "status": s, "ok": status.is_empty()}));
            }
            match t.start_flow().await {
                Ok(f) => {
                    let s = if status.is_empty() {
                        format!("Not signed in yet. Press the button, check Twitch shows the code {}, and press Authorize", f.code)
                    } else {
                        format!("{status}. Press the button to try again (code {})", f.code)
                    };
                    reply(&json!({"href": f.uri, "label": "Sign in with Twitch", "status": s, "wait": true}))
                }
                Err(e) => reply(&json!({"href": "https://dev.twitch.tv/console/apps", "label": "Check the app", "status": format!("{e:#}")})),
            }
        }
    });
    let t = tw.clone();
    api.route("event-alerts", move |_q: HashMap<String, String>| {
        let t = t.clone();
        async move { reply(&event_alerts(&t.api.settings())) }
    });
    let t = tw.clone();
    api.route("signout", move |_q: HashMap<String, String>| {
        let t = t.clone();
        async move {
            t.forget();
            reply(&json!({"ok": true, "message": "Signed out of Twitch"}))
        }
    });

    let c = |x: &Arc<Tw>| x.clone();
    let ch_field = |label: &str| json!({"key": "channel", "label": label, "type": "text", "default": "", "placeholder": "Your channel"});
    let (s1, s2, f1, sb1, e1, e2, c1, c2, fl1, fl2, a1, a2, m1, m2) =
        (c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw));
    let (mk, cl, ti, ti2, ad, msg, ann, so, rd) = (c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw), c(&tw));
    let ad_lengths: Vec<Value> = ["30", "60", "90", "120", "150", "180"].iter().map(|s| json!({"value": s, "label": format!("{s} seconds")})).collect();
    let mut actions = vec![
        // ── live keys ──
        Action::new("stream", "My Stream").icon("i:radio")
            .desc("Live or offline, with viewers and how long you've been live. Lit while live. Press to open your channel.")
            .fields(json!([{"key": "show", "label": "Shows", "type": "select", "default": "viewers",
                            "options": [{"value": "viewers", "label": "Viewers"}, {"value": "uptime", "label": "Time live"}, {"value": "title", "label": "Title"}]}]))
            .on_press(move |ctx| {
                let t = s1.clone();
                async move { let login = t.me()?.login; t.open(&ctx, &login) }
            })
            .on_mount(move |ctx| {
                let t = s2.clone();
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let m = t.info.lock().mine.clone();
                        let live = m["live"] == true;
                        let up = m["started"].as_str().and_then(uptime);
                        let (big, sub) = if !live {
                            ("OFFLINE".to_string(), m["game"].as_str().unwrap_or("").to_uppercase())
                        } else {
                            match ctx.str("show").as_str() {
                                "uptime" => (up.clone().unwrap_or_default(), format!("LIVE · {} WATCHING", count(m["viewers"].as_i64().unwrap_or(0)))),
                                "title" => (m["title"].as_str().unwrap_or("").to_string(), format!("LIVE {}", up.clone().unwrap_or_default())),
                                _ => (count(m["viewers"].as_i64().unwrap_or(0)), format!("LIVE {}", up.clone().unwrap_or_default())),
                            }
                        };
                        json!({"view": "text", "big": big, "sub": sub, "active": opt(live), "alert": null})
                    }).await
                }
            }),
        Action::new("followers", "Followers").icon("i:heart")
            .desc("How many follow you, and who followed last.")
            .on_mount(move |ctx| {
                let t = f1.clone();
                async move {
                    t.follow(&ctx, |t, _| {
                        let m = t.info.lock().mine.clone();
                        json!({"view": "text", "big": m["followers"].as_i64().map(count).unwrap_or_else(|| "–".into()),
                               "sub": m["follower"].as_str().map(|s| s.to_uppercase()).unwrap_or_else(|| "FOLLOWERS".into())})
                    }).await
                }
            }),
        Action::new("subs", "Subscribers").icon("i:star")
            .desc("How many subscribe (affiliates and partners), and your sub points.")
            .on_mount(move |ctx| {
                let t = sb1.clone();
                async move {
                    t.follow(&ctx, |t, _| {
                        let m = t.info.lock().mine.clone();
                        match m["subs"].as_i64() {
                            Some(-1) => json!({"view": "text", "big": "–", "sub": "NO SUBS YET"}),
                            Some(n) => json!({"view": "text", "big": count(n), "sub": format!("SUBS · {} PTS", m["points"].as_i64().unwrap_or(0))}),
                            None => json!({"view": "text", "big": "–", "sub": "SUBS"}),
                        }
                    }).await
                }
            }),
        Action::new("events", "Latest Event").icon("i:bell")
            .desc("The newest follow, sub, gift, cheer or raid, lit for a minute. Press to step back through earlier ones.")
            .on_press(move |ctx| {
                let t = e1.clone();
                async move {
                    let n = t.info.lock().events.len().max(1);
                    let mut s = t.api.storage.get("event_pos");
                    let pos = (s[&ctx.key_id].as_u64().unwrap_or(0) as usize + 1) % n;
                    if !s.is_object() { s = json!({}); }
                    s[&ctx.key_id] = json!(pos);
                    t.api.storage.set("event_pos", s);
                    t.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = e2.clone();
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let i = t.info.lock();
                        let pos = t.api.storage.get("event_pos")[&ctx.key_id].as_u64().unwrap_or(0) as usize;
                        let Some(e) = i.events.get(pos.min(i.events.len().saturating_sub(1))).cloned() else {
                            return json!({"view": "text", "big": "–", "sub": "NO EVENTS YET", "active": null});
                        };
                        let fresh = pos == 0 && now() - e["at"].as_i64().unwrap_or(0) < 60;
                        let ago = (now() - e["at"].as_i64().unwrap_or(0)) / 60;
                        json!({"view": "text", "big": e["user"], "active": opt(fresh),
                               "sub": format!("{}{}", label(e["kind"].as_str().unwrap_or("")), if ago > 0 { format!(" · {ago}M AGO") } else { String::new() })})
                    }).await
                }
            }),
        Action::new("channel", "Twitch Channel").icon("i:radio")
            .desc("Whether a channel is live, with viewers and the game, over its picture. Press to open it. It can also put an alert on screen when the channel goes live.")
            .fields(json!([ch_field("Channel"),
                {"key": "look", "label": "Look", "type": "select", "default": "behind", "options": [
                    {"value": "behind", "label": "Picture behind the text"}, {"value": "avatar", "label": "Profile picture, with the name and status under it"},
                    {"value": "picture", "label": "Picture fills the key, name and viewers along the bottom"}],
                 "help": "The streamer's profile picture from Twitch. Offline it goes grey (or darker, behind the text)."},
                {"key": "golive", "label": "When it goes live", "type": "select", "default": "none", "options": alerts::options(&[("none", "Just light up the key")]),
                 "help": "Twitch is checked about once a minute, so an alert can come up to a minute or two after the stream starts. It stays until you dismiss it or the stream ends."},
                {"key": "golive_sound", "type": "sound", "label": "Sound", "solo": true, "only": {"golive": looks},
                 "help": "Plays on the decks when the alert comes up (MP3, OGG, WAV, FLAC or M4A, up to 10 MB). Dismissing the alert stops it. A deck plays sounds once it's been tapped since it was opened: browsers don't allow it before."},
                {"key": "golive_repeat", "type": "toggle", "label": "Repeat the sound until the alert is dismissed", "default": true, "solo": true, "only": {"golive": looks}},
                {"key": "golive_volume", "type": "range", "label": "Sound volume", "default": 80, "min": 0, "max": 100, "unit": "%", "solo": true, "only": {"golive": looks}},
                {"key": "_try", "type": "alert-preview", "label": "Try it", "text": "Preview the alert", "solo": true, "only": {"golive": looks},
                 "id": "twitch:live:preview", "buttons": ["Open"], "style": "golive", "title": "channel", "sound": "golive_sound", "volume": "golive_volume", "repeat": "golive_repeat", "titleText": "Channel", "value": "LIVE",
                 "detail": "is live: Category · Stream title", "help": "The first shows it on this screen only; the second shows it on every connected screen. Either lasts 10 seconds."}]))
            .on_press(move |ctx| {
                let t = c1.clone();
                async move { let l = channel_or_me(&ctx, &t)?; t.open(&ctx, &l) }
            })
            .on_mount(move |ctx| {
                let t = c2.clone();
                t.wake.notify_one(); // a new channel to look up
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let login = ctx.str("channel").trim().trim_start_matches('@').to_lowercase();
                        if login.is_empty() {
                            return json!({"view": "text", "big": "CHANNEL?", "sub": "PICK ONE"});
                        }
                        let c = t.info.lock().channels.get(&login).cloned().unwrap_or_default();
                        let live = c["live"] == true;
                        let look = ctx.str("look");
                        if look == "avatar" || look == "picture" {
                            // the streamer's picture is the main thing on the key
                            let line = if live {
                                let game = c["game"].as_str().filter(|g| !g.is_empty()).map(|g| format!(" · {}", g.to_uppercase())).unwrap_or_default();
                                format!("{}{game}", count(c["viewers"].as_i64().unwrap_or(0)))
                            } else {
                                "OFFLINE".to_string()
                            };
                            return json!({"view": "avatar", "layout": look, "image": c["image"], "live": live, "name": c["name"].as_str().unwrap_or(&login),
                                          "line": line, "active": opt(live), "dim": null, "big": null, "sub": null});
                        }
                        json!({"view": "text", "image": c["image"], "dim": opt(!live), "active": opt(live),
                               "big": if live { count(c["viewers"].as_i64().unwrap_or(0)) } else { "OFFLINE".into() },
                               "sub": if live { c["game"].as_str().unwrap_or("LIVE").to_uppercase() } else { c["name"].as_str().unwrap_or(&login).to_uppercase() }})
                    }).await
                }
            }),
        Action::new("followed", "Followed Live").icon("i:eye")
            .desc("How many channels you follow are live. Press to step through them; it shows each one's viewers and game.")
            .fields(json!([{"key": "press", "label": "Pressing it", "type": "select", "default": "next",
                            "options": [{"value": "next", "label": "Shows the next live channel"}, {"value": "open", "label": "Opens the one shown"}]}]))
            .on_press(move |ctx| {
                let t = fl1.clone();
                async move {
                    let list = t.info.lock().followed.clone();
                    if list.is_empty() {
                        bail!("Nobody you follow is live right now");
                    }
                    let mut s = t.api.storage.get("followed_pos");
                    if !s.is_object() { s = json!({}); }
                    let pos = s[&ctx.key_id].as_u64().unwrap_or(0) as usize % list.len();
                    if ctx.str("press") == "open" {
                        // the key shows list[pos - 1], or the first one while it shows the count
                        let raw = s[&ctx.key_id].as_u64().unwrap_or(0) as usize;
                        let shown = if raw == 0 || raw > list.len() { 0 } else { raw - 1 };
                        return t.open(&ctx, list[shown]["user_login"].as_str().unwrap_or(""));
                    }
                    s[&ctx.key_id] = json!((pos + 1) % (list.len() + 1)); // after the last one: back to the count
                    t.api.storage.set("followed_pos", s);
                    t.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = fl2.clone();
                t.wake.notify_one();
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let list = t.info.lock().followed.clone();
                        let pos = t.api.storage.get("followed_pos")[&ctx.key_id].as_u64().unwrap_or(0) as usize;
                        if pos == 0 || pos > list.len() {
                            return json!({"view": "text", "big": list.len().to_string(), "sub": if list.is_empty() { "NONE LIVE".to_string() } else {
                                format!("LIVE · {}", list[0]["user_name"].as_str().unwrap_or("").to_uppercase()) }, "active": opt(!list.is_empty())});
                        }
                        let c = &list[pos - 1];
                        json!({"view": "text", "big": c["user_name"], "active": true,
                               "sub": format!("{} · {}", count(c["viewer_count"].as_i64().unwrap_or(0)), c["game_name"].as_str().unwrap_or("").to_uppercase())})
                    }).await
                }
            }),
        Action::new("ads", "Ad Break").icon("i:clock")
            .desc("Time until your next scheduled ad, or the ad running now. Press to snooze it by 5 minutes, or run one now.")
            .fields(json!([{"key": "press", "label": "Pressing it", "type": "select", "default": "snooze",
                            "options": [{"value": "snooze", "label": "Snoozes the next ad"}, {"value": "run", "label": "Runs an ad now (3 minutes)"}]}]))
            .on_press(move |ctx| {
                let t = a1.clone();
                async move {
                    let id = t.me()?.id;
                    if ctx.str("press") == "run" {
                        if !armed(&ctx) { return Ok(()); }
                        t.helix(reqwest::Method::POST, "/channels/commercial", &[], Some(json!({"broadcaster_id": id, "length": 180}))).await?;
                        flash(&ctx, "AD RUNNING");
                    } else {
                        t.helix(reqwest::Method::POST, "/channels/ads/schedule/snooze", &[("broadcaster_id", id)], None).await?;
                        flash(&ctx, "SNOOZED");
                    }
                    t.wake.notify_one();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = a2.clone();
                t.wake.notify_one();
                async move {
                    t.follow(&ctx, |t, _| {
                        let a = t.info.lock().mine["ads"].clone();
                        let next = a["next_ad_at"].as_i64().or_else(|| a["next_ad_at"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                        let last = a["last_ad_at"].as_i64().or_else(|| a["last_ad_at"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                        let len = a["duration"].as_i64().unwrap_or(0);
                        let snoozes = a["snooze_count"].as_i64().unwrap_or(0);
                        if last > 0 && now() < last + len {
                            return json!({"view": "text", "big": format!("{}s", last + len - now()), "sub": "AD RUNNING", "alert": true});
                        }
                        if next > now() {
                            let s = next - now();
                            return json!({"view": "text", "big": format!("{}:{:02}", s / 60, s % 60), "sub": format!("NEXT AD · {snoozes} SNOOZES"), "alert": opt(s < 120)});
                        }
                        json!({"view": "text", "big": "–", "sub": "NO AD SCHEDULED", "alert": null})
                    }).await
                }
            }),
        Action::new("chatmode", "Chat Mode").icon("i:message")
            .desc("Turns a chat mode on or off for your channel: slow, followers-only, subscribers-only, emote-only or unique. Lit while on.")
            .fields(json!([
                {"key": "mode", "label": "Mode", "type": "select", "default": "slow",
                 "options": [{"value": "slow", "label": "Slow mode"}, {"value": "follower", "label": "Followers-only"}, {"value": "subscriber", "label": "Subscribers-only"},
                             {"value": "emote", "label": "Emote-only"}, {"value": "unique_chat", "label": "Unique chat"}]},
                {"key": "amount", "label": "Seconds (slow) or minutes followed (followers-only)", "type": "number", "default": 30, "min": 0, "max": 129600}]))
            .on_press(move |ctx| {
                let t = m1.clone();
                async move {
                    let id = t.me()?.id;
                    let mode = ctx.str("mode");
                    let field = format!("{mode}_mode");
                    let on = t.info.lock().mine["chat"][&field] == true;
                    let mut body = json!({});
                    body[&field] = json!(!on);
                    let amount = ctx.f64("amount", 30.0).max(0.0) as i64;
                    if !on && mode == "slow" { body["slow_mode_wait_time"] = json!(amount.clamp(3, 120)); }
                    if !on && mode == "follower" { body["follower_mode_duration"] = json!(amount); }
                    let v = t.helix(reqwest::Method::PATCH, "/chat/settings", &[("broadcaster_id", id.clone()), ("moderator_id", id)], Some(body)).await?;
                    t.info.lock().mine["chat"] = v["data"][0].clone();
                    t.emit();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = m2.clone();
                t.wake.notify_one();
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let mode = ctx.str("mode");
                        let c = t.info.lock().mine["chat"].clone();
                        let on = c[format!("{mode}_mode")] == true;
                        let name = match mode.as_str() { "slow" => "SLOW", "follower" => "FOLLOWERS", "subscriber" => "SUBS ONLY", "emote" => "EMOTES", _ => "UNIQUE" };
                        let extra = match mode.as_str() {
                            "slow" if on => format!(" {}s", c["slow_mode_wait_time"].as_i64().unwrap_or(0)),
                            "follower" if on => format!(" {}m", c["follower_mode_duration"].as_i64().unwrap_or(0)),
                            _ => String::new(),
                        };
                        json!({"active": opt(on), "sub": format!("{name}{extra} · {}", if on { "ON" } else { "OFF" })})
                    }).await
                }
            }),

        // ── actions ──
        Action::new("marker", "Stream Marker").icon("i:hash")
            .desc("Marks this moment in your stream, to find it later when making highlights. Only while live.")
            .fields(json!([{"key": "note", "label": "Note", "type": "text", "default": "", "placeholder": "Optional, up to 140 characters"}]))
            .on_press(move |ctx| {
                let t = mk.clone();
                async move {
                    let id = t.me()?.id;
                    let note: String = ctx.str("note").chars().take(140).collect();
                    t.helix(reqwest::Method::POST, "/streams/markers", &[], Some(json!({"user_id": id, "description": note}))).await?;
                    flash(&ctx, "MARKED");
                    Ok(())
                }
            }),
        Action::new("clip", "Clip").icon("i:clapper")
            .desc("Clips the last 30 seconds of a live stream (yours unless you pick a channel).")
            .fields(json!([ch_field("Channel"),
                {"key": "then", "label": "Then", "type": "select", "default": "none",
                 "options": [{"value": "none", "label": "Nothing"}, {"value": "device", "label": "Open the clip editor on this device"}, {"value": "computer", "label": "Open the clip editor on the host computer"}]}]))
            .on_press(move |ctx| {
                let t = cl.clone();
                async move {
                    let login = channel_or_me(&ctx, &t)?;
                    let (id, _) = t.user_id(&login).await?;
                    let v = t.helix(reqwest::Method::POST, "/clips", &[("broadcaster_id", id)], None).await?;
                    let edit = v["data"][0]["edit_url"].as_str().unwrap_or("").to_string();
                    flash(&ctx, "CLIPPED");
                    match ctx.str("then").as_str() {
                        "device" if !edit.is_empty() => ctx.open_on_device(&edit),
                        "computer" if !edit.is_empty() => phosphor_sdk::open_on_computer(&edit)?,
                        _ => {}
                    }
                    Ok(())
                }
            }),
        Action::new("title", "Stream Info").icon("i:edit")
            .desc("Sets your stream title and category in one press. Lit while they match. Leave one empty to keep it.")
            .fields(json!([{"key": "title", "label": "Title", "type": "text", "default": ""},
                           {"key": "category", "label": "Category", "type": "text", "default": "", "placeholder": "e.g. Just Chatting"}]))
            .on_press(move |ctx| {
                let t = ti.clone();
                async move {
                    let id = t.me()?.id;
                    let mut body = json!({});
                    let title = ctx.str("title");
                    if !title.trim().is_empty() { body["title"] = json!(title.trim()); }
                    let cat = ctx.str("category");
                    if !cat.trim().is_empty() {
                        let g = t.helix(reqwest::Method::GET, "/games", &[("name", cat.trim().to_string())], None).await?;
                        let gid = match g["data"][0]["id"].as_str() {
                            Some(x) => x.to_string(),
                            None => {
                                let s = t.helix(reqwest::Method::GET, "/search/categories", &[("query", cat.trim().to_string()), ("first", "1".into())], None).await?;
                                s["data"][0]["id"].as_str().map(String::from).ok_or_else(|| anyhow!("No category called {}", cat.trim()))?
                            }
                        };
                        body["game_id"] = json!(gid);
                    }
                    if body.as_object().is_some_and(|o| o.is_empty()) { bail!("Add a title or category to this key first"); }
                    t.helix(reqwest::Method::PATCH, "/channels", &[("broadcaster_id", id)], Some(body)).await?;
                    t.wake.notify_one();
                    flash(&ctx, "UPDATED");
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let t = ti2.clone();
                async move {
                    t.follow(&ctx, |t, ctx| {
                        let m = t.info.lock().mine.clone();
                        let same = |want: String, have: &Value| want.trim().is_empty() || have.as_str().is_some_and(|h| h.eq_ignore_ascii_case(want.trim()));
                        json!({"active": opt(same(ctx.str("title"), &m["title"]) && same(ctx.str("category"), &m["game"]) && !(ctx.str("title").is_empty() && ctx.str("category").is_empty()))})
                    }).await
                }
            }),
        Action::new("commercial", "Run Ad").icon("i:video")
            .desc("Starts an ad break now. Press twice to confirm.")
            .fields(json!([{"key": "length", "label": "Length", "type": "select", "default": "60",
                            "options": ad_lengths}]))
            .on_press(move |ctx| {
                let t = ad.clone();
                async move {
                    let id = t.me()?.id;
                    if !armed(&ctx) { return Ok(()); }
                    let len: i64 = ctx.str("length").parse().unwrap_or(60);
                    t.helix(reqwest::Method::POST, "/channels/commercial", &[], Some(json!({"broadcaster_id": id, "length": len}))).await?;
                    flash(&ctx, "AD RUNNING");
                    Ok(())
                }
            }),
        Action::new("chat", "Chat Message").icon("i:send")
            .desc("Sends a message to a channel's chat as you.")
            .fields(json!([{"key": "text", "label": "Message", "type": "text", "default": ""}, ch_field("Channel")]))
            .on_press(move |ctx| {
                let t = msg.clone();
                async move {
                    let me = t.me()?;
                    let text = ctx.str("text");
                    if text.trim().is_empty() { bail!("This key has no message yet"); }
                    let login = channel_or_me(&ctx, &t)?;
                    let to = if login == me.login { me.id.clone() } else { t.user_id(&login).await?.0 };
                    let v = t.helix(reqwest::Method::POST, "/chat/messages", &[], Some(json!({"broadcaster_id": to, "sender_id": me.id, "message": text}))).await?;
                    if v["data"][0]["is_sent"] == false {
                        bail!("Twitch didn't send it: {}", v["data"][0]["drop_reason"]["message"].as_str().unwrap_or("no reason given"));
                    }
                    flash(&ctx, "SENT");
                    Ok(())
                }
            }),
        Action::new("announce", "Announcement").icon("i:bell")
            .desc("Posts a highlighted announcement in your chat.")
            .fields(json!([{"key": "text", "label": "Message", "type": "text", "default": ""},
                           {"key": "color", "label": "Colour", "type": "select", "default": "primary",
                            "options": [{"value": "primary", "label": "Your channel's colour"}, {"value": "blue", "label": "Blue"}, {"value": "green", "label": "Green"}, {"value": "orange", "label": "Orange"}, {"value": "purple", "label": "Purple"}]}]))
            .on_press(move |ctx| {
                let t = ann.clone();
                async move {
                    let id = t.me()?.id;
                    let text = ctx.str("text");
                    if text.trim().is_empty() { bail!("This key has no message yet"); }
                    t.helix(reqwest::Method::POST, "/chat/announcements", &[("broadcaster_id", id.clone()), ("moderator_id", id)], Some(json!({"message": text, "color": ctx.str("color")}))).await?;
                    flash(&ctx, "POSTED");
                    Ok(())
                }
            }),
        Action::new("shoutout", "Shoutout").icon("i:megaphone")
            .desc("Gives a channel a shoutout in your chat (while you're live).")
            .fields(json!([{"key": "channel", "label": "Channel", "type": "text", "default": ""}]))
            .on_press(move |ctx| {
                let t = so.clone();
                async move {
                    let me = t.me()?;
                    let login = ctx.str("channel");
                    if login.trim().is_empty() { bail!("Pick a channel for this key"); }
                    let (to, _) = t.user_id(&login).await?;
                    t.helix(reqwest::Method::POST, "/chat/shoutouts", &[("from_broadcaster_id", me.id.clone()), ("to_broadcaster_id", to), ("moderator_id", me.id)], None).await?;
                    flash(&ctx, "SHOUTED OUT");
                    Ok(())
                }
            }),
        Action::new("raid", "Raid").icon("i:rocket")
            .desc("Starts a raid to a channel (press twice to confirm), or cancels the one waiting to go.")
            .fields(json!([{"key": "channel", "label": "Channel", "type": "text", "default": ""},
                           {"key": "do", "label": "Pressing it", "type": "select", "default": "start",
                            "options": [{"value": "start", "label": "Starts the raid"}, {"value": "cancel", "label": "Cancels a raid"}]}]))
            .on_press(move |ctx| {
                let t = rd.clone();
                async move {
                    let me = t.me()?;
                    if ctx.str("do") == "cancel" {
                        t.helix(reqwest::Method::DELETE, "/raids", &[("broadcaster_id", me.id)], None).await?;
                        flash(&ctx, "CANCELLED");
                        return Ok(());
                    }
                    let login = ctx.str("channel");
                    if login.trim().is_empty() { bail!("Pick a channel for this key"); }
                    if !armed(&ctx) { return Ok(()); }
                    let (to, name) = t.user_id(&login).await?;
                    t.helix(reqwest::Method::POST, "/raids", &[("from_broadcaster_id", me.id), ("to_broadcaster_id", to)], None).await?;
                    ctx.toast(&format!("Raiding {name}: it goes when you press Raid Now on Twitch, or in 90 seconds"), "success");
                    flash(&ctx, "RAIDING");
                    Ok(())
                }
            }),
    ];
    actions.extend(interactive::actions(&tw, api));
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_alerts_follow_the_older_setting_until_saved() {
        let r = event_alerts(&json!({"alerts": "big"}));
        assert_eq!(r["raid"]["style"], "banner");
        assert_eq!(r["follow"]["style"], "off");
        assert_eq!(r["cheer"]["min"], 100);
        let r = event_alerts(&json!({"alerts": "big", "event_alerts": {"follow": {"style": "full"}, "volume": 50}}));
        assert_eq!(r["follow"]["style"], "full");
        assert_eq!(r["volume"], 50.0);
        assert_eq!(r["ad"]["style"], "off");
    }

    #[test]
    fn finds_the_twitch_web_app() {
        let c = json!({"sites": {
            "A1": {"config": {"document_url": "https://music.youtube.com/"}, "manifest": {"scope": "https://music.youtube.com/"}},
            "B2": {"config": {"document_url": "https://www.twitch.tv/"}, "manifest": {"scope": "https://www.twitch.tv/"}},
        }});
        assert_eq!(twitch_site(&c).as_deref(), Some("B2"));
        assert_eq!(twitch_site(&json!({"sites": {"A1": {"config": {"document_url": "https://nottwitch.tv/"}}}})), None);
    }

    #[test]
    fn counts_read_well() {
        assert_eq!(count(999), "999");
        assert_eq!(count(1234), "1.2K");
        assert_eq!(count(45_600), "46K");
        assert_eq!(count(2_500_000), "2.5M");
        assert_eq!(tier(&json!({"tier": "2000"})), "2");
    }
}
