//! What a running plugin uses to talk to Phosphor.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use base64::Engine as _;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::action::BoxFut;
use crate::Storage;

pub(crate) type RouteFn = Arc<dyn Fn(HashMap<String, String>, Vec<u8>) -> BoxFut<Result<RouteResponse>> + Send + Sync>;
pub(crate) type CaptureFn = Arc<dyn Fn() -> BoxFut<Vec<Value>> + Send + Sync>;

pub struct RouteResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// A Cache-Control header
    pub cache: Option<String>,
}

impl RouteResponse {
    pub fn json(v: &Value) -> Self {
        RouteResponse { status: 200, content_type: "application/json".into(), body: v.to_string().into_bytes(), cache: Some("no-store".into()) }
    }
}

/// What another plugin's route answered.
pub struct Fetched {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// How Phosphor is right now.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Status {
    /// A deck is visible somewhere (not hidden, not behind its idle screen)
    pub watched: bool,
    /// Open decks
    pub devices: usize,
    /// A deck wants visualizer frames
    pub visualizer: bool,
    /// A deck pulses with the music
    pub beat: bool,
    /// The deck's main colour, "#33ff66"
    pub accent: String,
    /// The home page's id
    pub home: String,
}

impl Status {
    pub(crate) fn from_json(v: &Value) -> Self {
        Status {
            watched: v["watched"] == true, devices: v["devices"].as_u64().unwrap_or(0) as usize, visualizer: v["visualizer"] == true, beat: v["beat"] == true,
            accent: v["accent"].as_str().unwrap_or("").into(), home: v["home"].as_str().unwrap_or("main").into(),
        }
    }
}

/// Tells the writer it has written the last message (never valid JSON, so never a message).
pub(crate) const END: &str = "";

pub struct PluginApi {
    pub id: String,
    /// Phosphor's port on this computer
    pub port: u16,
    pub storage: Storage,
    /// The plugin's own folder for files. It survives updates.
    pub data_dir: PathBuf,
    out: mpsc::UnboundedSender<String>,
    next: AtomicU64,
    pub(crate) pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    pub(crate) settings: watch::Sender<Value>,
    pub(crate) status: watch::Sender<Status>,
    pub(crate) keys: RwLock<Vec<(Value, Value)>>,
    /// Actions with a live key running now: action id → how many
    pub(crate) mounted: Mutex<HashMap<String, usize>>,
    pub(crate) routes: RwLock<HashMap<String, RouteFn>>,
    pub(crate) public_routes: RwLock<HashMap<String, RouteFn>>,
    pub(crate) capture: RwLock<Option<CaptureFn>>,
    /// Topics followed: name → (latest value, followers here)
    pub(crate) topics: Mutex<HashMap<String, (watch::Sender<Value>, usize)>>,
    /// Alerts this plugin put up
    pub(crate) raised: Mutex<HashSet<String>>,
    /// Followers of topics this plugin publishes, as Phosphor counts them
    pub(crate) followers: watch::Sender<HashMap<String, usize>>,
    tasks: Mutex<Vec<AbortHandle>>,
    #[cfg(feature = "http")]
    http: reqwest::Client,
}

impl PluginApi {
    pub(crate) fn new(start: &Value, out: mpsc::UnboundedSender<String>) -> Arc<Self> {
        let id = start["plugin"].as_str().unwrap_or("plugin").to_string();
        let data_dir = PathBuf::from(start["dataDir"].as_str().unwrap_or("."));
        Arc::new(PluginApi {
            port: start["port"].as_u64().unwrap_or(7430) as u16,
            storage: Storage::open(data_dir.join("storage.json")),
            data_dir,
            out,
            next: AtomicU64::new(1),
            pending: Mutex::default(),
            settings: watch::channel(start["settings"].clone()).0,
            status: watch::channel(Status::from_json(&start["status"])).0,
            keys: RwLock::default(),
            mounted: Mutex::default(),
            routes: RwLock::default(),
            public_routes: RwLock::default(),
            capture: RwLock::default(),
            topics: Mutex::default(),
            raised: Mutex::default(),
            followers: watch::channel(HashMap::new()).0,
            tasks: Mutex::default(),
            #[cfg(feature = "http")]
            http: http_client(start["version"].as_str().unwrap_or("0")),
            id,
        })
    }

    /// Send a message to Phosphor (docs/PLUGINS.md).
    pub fn send(&self, msg: Value) {
        let _ = self.out.send(msg.to_string());
    }

    /// Everything queued goes out, and nothing after it.
    pub(crate) fn finish(&self) {
        let _ = self.out.send(END.into());
    }

    /// Send a message and wait for its "result".
    pub(crate) async fn request(&self, mut msg: Value, timeout: Option<Duration>) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        struct Forget<'a>(&'a PluginApi, u64);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.pending.lock().remove(&self.1);
            }
        }
        let _forget = Forget(self, id);
        msg["id"] = json!(id);
        self.send(msg);
        let answer = match timeout {
            Some(t) => tokio::time::timeout(t, rx).await.map_err(|_| anyhow!("Phosphor did not answer in time"))?,
            None => rx.await,
        }
        .map_err(|_| anyhow!("Phosphor is shutting down"))?;
        match answer["error"].as_str() {
            Some(e) if !e.is_empty() => Err(anyhow!("{e}")),
            _ => Ok(answer),
        }
    }

    // ── settings ──

    pub fn settings(&self) -> Value {
        self.settings.borrow().clone()
    }
    pub fn setting_str(&self, k: &str) -> String {
        match &self.settings.borrow()[k] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            v => v.to_string(),
        }
    }
    /// Notified with the plugin's settings whenever the user changes them.
    pub fn watch_settings(&self) -> watch::Receiver<Value> {
        self.settings.subscribe()
    }

    // ── decks and keys ──

    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }
    pub fn watch_status(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }
    /// For loops that only keep a key's display fresh: returns at once while a deck is visible,
    /// otherwise when one becomes visible, or after half a minute at the most.
    pub async fn rest(&self) {
        let mut rx = self.status.subscribe();
        if rx.borrow_and_update().watched {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_secs(30), rx.wait_for(|s| s.watched)).await;
    }
    pub fn devices_connected(&self) -> usize {
        self.status.borrow().devices
    }
    /// A message on every deck. Levels: info, success, warn, error.
    pub fn notify(&self, message: &str, level: &str) {
        self.send(json!({"type": "notify", "message": message, "level": level}));
    }
    /// Send a message to every deck's page.
    pub fn broadcast(&self, msg: &Value) {
        self.send(json!({"type": "broadcast", "message": msg}));
    }
    pub fn set_key(&self, key_id: &str, patch: Value) {
        self.send(json!({"type": "set", "key": key_id, "state": patch}));
    }
    /// Changes some of a key's saved settings, as if edited in the editor.
    pub fn update_key_settings(&self, key_id: &str, patch: &Map<String, Value>) {
        self.send(json!({"type": "key-settings", "key": key_id, "settings": patch}));
    }
    /// (page {id, name}, key) for every key using one of this plugin's actions (local id, e.g. "counter").
    pub fn keys_using(&self, action: &str) -> Vec<(Value, Value)> {
        let full = format!("{}.{action}", self.id);
        self.keys.read().iter().filter(|(_, k)| k["action"] == full.as_str()).cloned().collect()
    }
    /// Is a live key with this action running now, that is, on a layout some deck shows?
    pub fn mounted(&self, action: &str) -> bool {
        self.mounted.lock().contains_key(action)
    }
    /// Is any live key of this plugin running?
    pub fn any_mounted(&self) -> bool {
        !self.mounted.lock().is_empty()
    }
    /// See [`crate::Ctx::frame`].
    pub fn send_frame(&self, key_id: &str, levels: &[u8], peaks: Option<&[u8]>) {
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        self.send(json!({"type": "frame", "key": key_id, "levels": b64(levels), "peaks": peaks.map(b64)}));
    }

    // ── tasks ──

    /// Run a background task that stops when the plugin does.
    pub fn task<F>(&self, fut: F) -> AbortHandle
    where F: Future<Output = ()> + Send + 'static {
        let h = tokio::spawn(fut).abort_handle();
        let mut tasks = self.tasks.lock();
        tasks.retain(|t| !t.is_finished());
        tasks.push(h.clone());
        h
    }
    pub(crate) fn shutdown(&self) {
        for t in self.tasks.lock().drain(..) {
            t.abort();
        }
        self.storage.flush();
    }

    // ── web addresses ──

    /// Serve GET /p/<plugin>/<path> (e.g. cover art). Query parameters are passed in. Add routes before
    /// the setup function returns.
    pub fn route<F, Fut>(&self, path: &str, f: F)
    where F: Fn(HashMap<String, String>) -> Fut + Send + Sync + 'static, Fut: Future<Output = Result<RouteResponse>> + Send + 'static {
        self.routes.write().insert(path.trim_matches('/').into(), Arc::new(move |q, _| Box::pin(f(q))));
    }
    /// Serve GET/POST /pub/<plugin>/<path> WITHOUT the PIN, for things that can't log in (e.g. a
    /// userscript in another site). The handler must check a secret token itself.
    pub fn public_route<F, Fut>(&self, path: &str, f: F)
    where F: Fn(HashMap<String, String>, Vec<u8>) -> Fut + Send + Sync + 'static, Fut: Future<Output = Result<RouteResponse>> + Send + 'static {
        self.public_routes.write().insert(path.trim_matches('/').into(), Arc::new(move |q, b| Box::pin(f(q, b))));
    }
    pub fn url(&self, path: &str) -> String {
        format!("/p/{}/{}", self.id, path.trim_start_matches('/'))
    }

    // ── scenes ──

    /// Tells scenes how this plugin's things are set up right now: [{id, label, detail, on, steps}].
    pub fn on_capture<F, Fut>(&self, f: F)
    where F: Fn() -> Fut + Send + Sync + 'static, Fut: Future<Output = Vec<Value>> + Send + 'static {
        *self.capture.write() = Some(Arc::new(move || Box::pin(f())));
    }
    /// The current setup of everything that can be part of a scene, from every plugin.
    pub async fn capture_all(&self) -> Vec<Value> {
        match self.request(json!({"type": "capture-all"}), Some(Duration::from_secs(12))).await {
            Ok(r) => r["value"].as_array().cloned().unwrap_or_default(),
            Err(_) => vec![],
        }
    }
    /// Put one of the saved looks on the deck. True if the look before it had unsaved changes, which were kept.
    pub async fn switch_look(&self, look: &str) -> Result<bool> {
        Ok(self.request(json!({"type": "switch-look", "look": look}), Some(Duration::from_secs(10))).await?["value"] == true)
    }
    /// What an action ("media.play-pause") is called in the library.
    pub async fn action_name(&self, id: &str) -> String {
        let r = self.request(json!({"type": "action-name", "action": id}), Some(Duration::from_secs(5))).await;
        r.ok().and_then(|r| r["value"].as_str().map(String::from)).unwrap_or_else(|| id.into())
    }
    /// Stop Phosphor and start it again.
    pub async fn restart_phosphor(&self) -> Result<()> {
        self.request(json!({"type": "restart"}), Some(Duration::from_secs(10))).await.map(|_| ())
    }

    // ── other plugins ──

    /// Share a value other plugins can follow as "<this plugin>/<topic>". The latest one is kept.
    pub fn publish(&self, topic: &str, value: Value) {
        self.send(json!({"type": "publish", "topic": topic, "value": value}));
    }
    /// How many others follow each of this plugin's topics, to work only when someone listens.
    pub fn followers(&self) -> watch::Receiver<HashMap<String, usize>> {
        self.followers.subscribe()
    }
    /// Follow a value another plugin publishes ("media/cover"). It's null while that plugin is off
    /// or hasn't published yet. Unfollowed when dropped.
    pub fn follow(self: &Arc<Self>, topic: &str) -> Follow {
        let rx = {
            let mut t = self.topics.lock();
            let e = t.entry(topic.into()).or_insert_with(|| (watch::channel(Value::Null).0, 0));
            e.1 += 1;
            if e.1 == 1 {
                self.send(json!({"type": "follow", "topic": topic}));
            }
            e.0.subscribe()
        };
        Follow { api: self.clone(), topic: topic.into(), rx }
    }
    /// Ask another plugin's route (/p/<plugin>/<path>).
    pub async fn fetch(&self, plugin: &str, path: &str, query: Value) -> Result<Fetched> {
        let r = self.request(json!({"type": "fetch", "plugin": plugin, "path": path, "query": query}), Some(Duration::from_secs(30))).await?;
        Ok(Fetched {
            status: r["status"].as_u64().unwrap_or(500) as u16,
            content_type: r["contentType"].as_str().unwrap_or("").into(),
            body: base64::engine::general_purpose::STANDARD.decode(r["body"].as_str().unwrap_or("")).unwrap_or_default(),
        })
    }

    #[cfg(feature = "http")]
    pub fn http(&self) -> reqwest::Client {
        self.http.clone()
    }
}

#[cfg(feature = "http")]
fn http_client(version: &str) -> reqwest::Client {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder().user_agent(format!("Phosphor/{version}")).timeout(Duration::from_secs(20)).build().expect("HTTP client")
}

/// A value another plugin publishes; see [`PluginApi::follow`].
pub struct Follow {
    api: Arc<PluginApi>,
    topic: String,
    rx: watch::Receiver<Value>,
}

impl Follow {
    pub fn get(&self) -> Value {
        self.rx.borrow().clone()
    }
    /// For several places at once, for as long as this `Follow` is kept.
    pub fn watch(&self) -> watch::Receiver<Value> {
        self.rx.clone()
    }
    /// Waits for the next value and returns it.
    pub async fn next(&mut self) -> Value {
        if self.rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        self.rx.borrow_and_update().clone()
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        let mut t = self.api.topics.lock();
        if let Some(e) = t.get_mut(&self.topic) {
            e.1 -= 1;
            if e.1 == 0 {
                t.remove(&self.topic);
                self.api.send(json!({"type": "unfollow", "topic": self.topic}));
            }
        }
    }
}
