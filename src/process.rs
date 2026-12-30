//! A running plugin: a program in any language that talks to Phosphor over stdin/stdout, one JSON
//! object per line. docs/PLUGINS.md describes every message.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::engine::{Ctx, Run};
use crate::plugin::Action;
use crate::App;

/// How long a plugin that says nothing about it may take over a key press.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long a stopping plugin may take to tidy up.
const TIDY_UP: Duration = Duration::from_millis(2500);

pub struct RouteResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub cache: Option<String>,
}

/// What a plugin said about itself in "ready".
#[derive(Default, Clone)]
pub struct Said {
    /// Its actions, instead of the ones in plugin.toml
    pub actions: Option<Vec<Value>>,
    routes: HashSet<String>,
    public_routes: HashSet<String>,
    capture: bool,
    status: bool,
    keys: bool,
    /// None: takes as long as it takes
    timeout: Option<Duration>,
}

pub struct Process {
    pub id: String,
    /// None ends the program's input
    tx: mpsc::UnboundedSender<Option<String>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next: AtomicU64,
    pid: Option<u32>,
    gone: watch::Receiver<bool>,
    kill: tokio::sync::Notify,
    stopping: AtomicBool,
    pub started: Instant,
    /// Why it stopped by itself
    why: Mutex<String>,
    ready: watch::Sender<bool>,
    said: RwLock<Said>,
    /// Live keys it runs: key id → mount number. What it draws for an older one is ignored.
    mounts: Mutex<HashMap<String, u64>>,
    /// What it was last told, to only tell it changes
    told_status: Mutex<Value>,
    told_keys: Mutex<Value>,
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}
fn unb64(v: &Value) -> Vec<u8> {
    v.as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()).unwrap_or_default()
}

/// Where a plugin's program is: "./main" and "bin/x" are in its folder. A bare name is looked for in its
/// folder, then beside Phosphor (where cargo puts the plugins that come with it), then in PATH.
fn program(prog: &str, dir: &Path) -> PathBuf {
    if prog.contains('/') {
        return dir.join(prog);
    }
    let file = format!("{prog}{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join(&file)));
    [Some(dir.join(&file)), beside].into_iter().flatten().find(|p| p.is_file()).unwrap_or_else(|| prog.into())
}

impl Process {
    pub fn send(&self, msg: &Value) {
        let _ = self.tx.send(Some(msg.to_string()));
    }

    /// Send a message and wait for the reply with its id.
    async fn request(&self, mut msg: Value, timeout: Option<Duration>) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        struct Forget<'a>(&'a Process, u64);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.pending.lock().remove(&self.1);
            }
        }
        let _forget = Forget(self, id);
        if *self.gone.borrow() {
            bail!("the plugin stopped");
        }
        msg["id"] = json!(id);
        self.send(&msg);
        let r = match timeout {
            Some(t) => tokio::time::timeout(t, rx).await.map_err(|_| anyhow!("the plugin did not answer in time"))?,
            None => rx.await,
        };
        r.map_err(|_| anyhow!("the plugin stopped"))
    }

    pub fn said(&self) -> Said {
        self.said.read().clone()
    }
    /// The program's process id, for the debug overlay.
    pub fn pid(&self) -> Option<u32> {
        self.pid.filter(|_| !*self.gone.borrow())
    }

    // ── keys ──

    /// Run a press, or a fader's value.
    pub async fn run(&self, ctx: &Ctx, action: &str) -> Result<()> {
        let mut msg = key_msg(if ctx.value.is_some() { "value" } else { "press" }, ctx, action);
        msg["device"] = json!(ctx.client.as_ref().map(|c| c.id.clone()));
        msg["value"] = json!(ctx.value);
        msg["quiet"] = json!(ctx.quiet);
        let timeout = self.said.read().timeout;
        let r = self.request(msg, timeout).await?;
        apply_reply(ctx, &r)
    }

    /// Start a live key. Returns its mount number.
    pub fn mount(&self, ctx: &Ctx, action: &str) -> u64 {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        self.mounts.lock().insert(ctx.key_id.clone(), n);
        let mut msg = key_msg("mount", ctx, action);
        msg["mount"] = json!(n);
        self.send(&msg);
        n
    }

    /// Stop a live key, unless a newer one has taken its place. Nothing it draws after this shows.
    pub fn unmount(&self, key_id: &str, n: u64) {
        let mut mounts = self.mounts.lock();
        if mounts.get(key_id) == Some(&n) {
            mounts.remove(key_id);
            self.send(&json!({"type": "unmount", "key": key_id, "mount": n}));
        }
    }

    pub async fn suggest(&self, action: &str, field: &str, settings: &Value) -> Vec<Value> {
        let msg = json!({"type": "suggest", "action": action, "field": field, "settings": settings});
        let timeout = if self.said.read().timeout.is_some() { 5 } else { 25 };
        let r = self.request(msg, Some(Duration::from_secs(timeout))).await;
        r.ok().and_then(|r| r["options"].as_array().cloned()).unwrap_or_default()
    }

    // ── web addresses and scenes ──

    /// Ask one of its addresses. None: it has no such address.
    pub async fn route(&self, path: &str, query: &HashMap<String, String>, body: Option<&[u8]>, public: bool) -> Option<Result<RouteResponse>> {
        let path = path.trim_matches('/');
        {
            let said = self.said.read();
            if !(if public { &said.public_routes } else { &said.routes }).contains(path) {
                return None;
            }
        }
        let msg = json!({"type": "route", "path": path, "query": query, "body": body.map(b64), "public": public});
        let r = match self.request(msg, Some(Duration::from_secs(60))).await {
            Ok(r) => r,
            Err(e) => return Some(Err(e)),
        };
        if let Some(e) = r["error"].as_str() {
            return Some(Err(anyhow!("{e}")));
        }
        Some(Ok(RouteResponse {
            status: r["status"].as_u64().unwrap_or(200) as u16,
            content_type: r["contentType"].as_str().unwrap_or("application/octet-stream").into(),
            body: unb64(&r["body"]),
            cache: r["cache"].as_str().map(String::from),
        }))
    }

    /// How its things are set up right now, for scenes.
    pub async fn capture(&self) -> Vec<Value> {
        if !self.said.read().capture {
            return vec![];
        }
        let r = self.request(json!({"type": "capture"}), Some(Duration::from_secs(6))).await;
        r.ok().and_then(|r| r["options"].as_array().cloned()).unwrap_or_default()
    }

    // ── what it's told about ──

    pub fn tell_status(&self, status: &Value) {
        if self.said.read().status && std::mem::replace(&mut *self.told_status.lock(), status.clone()) != *status {
            self.send(&json!({"type": "status", "status": status}));
        }
    }

    /// The keys that use this plugin's actions, from the whole deck.
    pub fn tell_keys(&self, deck: &Value) {
        if !self.said.read().keys {
            return;
        }
        let keys = keys_of(deck, &self.id);
        if std::mem::replace(&mut *self.told_keys.lock(), keys.clone()) != keys {
            self.send(&json!({"type": "keys", "keys": keys}));
        }
    }

    // ── stopping ──

    /// Ask it to stop, give it a moment to tidy up (remove a virtual microphone, clear its alerts), then make it.
    pub async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.send(&json!({"type": "stop"}));
        let _ = self.tx.send(None);
        let mut gone = self.gone.clone();
        if tokio::time::timeout(TIDY_UP, gone.wait_for(|g| *g)).await.is_err() {
            tracing::info!("plugin {} took too long to stop", self.id);
            self.kill.notify_one();
            let _ = tokio::time::timeout(Duration::from_secs(1), gone.wait_for(|g| *g)).await;
        }
    }
}

fn keys_of(deck: &Value, plugin: &str) -> Value {
    let mut keys = vec![];
    for p in deck["pages"].as_object().into_iter().flat_map(|m| m.values()) {
        for k in p["keys"].as_array().into_iter().flatten() {
            if k["action"].as_str().and_then(|a| a.split_once('.')).is_some_and(|(p, _)| p == plugin) {
                keys.push(json!({"page": {"id": p["id"], "name": p["name"]}, "key": k}));
            }
        }
    }
    Value::Array(keys)
}

fn key_msg(kind: &str, ctx: &Ctx, action: &str) -> Value {
    json!({"type": kind, "action": action, "key": ctx.key_id, "keyData": ctx.key, "settings": ctx.settings,
           "size": [ctx.key["w"].as_i64().unwrap_or(1), ctx.key["h"].as_i64().unwrap_or(1)]})
}

/// A "done" can also show a message and open something on the deck that pressed.
fn apply_reply(ctx: &Ctx, r: &Value) -> Result<()> {
    if let Some(t) = r.get("toast") {
        let (m, l) = match t {
            Value::String(s) => (s.as_str(), "info"),
            _ => (t["message"].as_str().unwrap_or(""), t["level"].as_str().unwrap_or("info")),
        };
        let msg = json!({"t": "toast", "message": m, "level": l});
        match &ctx.client {
            Some(c) => c.send(&msg),
            None => ctx.app.engine.broadcast(&msg),
        }
    }
    if let Some(c) = &ctx.client {
        match r["navigate"].as_str() {
            Some("back") => c.send(&json!({"t": "navigate", "back": true})),
            Some("home") => c.send(&json!({"t": "navigate", "page": ctx.app.store.deck()["home"].as_str().unwrap_or("main")})),
            Some(page) => c.send(&json!({"t": "navigate", "page": page})),
            None => {}
        }
        if let Some(u) = r["openUrl"].as_str() {
            c.send(&json!({"t": "open-url", "url": u}));
        }
    }
    match r["error"].as_str() {
        Some(e) if !e.is_empty() => Err(anyhow!("{e}")),
        _ => Ok(()),
    }
}

/// Start the plugin in `dir` and wait until it's ready.
pub async fn start(app: &Arc<App>, manifest: &Value, dir: &Path, settings: Value, data_dir: &Path) -> Result<Arc<Process>> {
    let id = manifest["id"].as_str().unwrap_or("").to_string();
    let cmd: Vec<String> = match &manifest["command"] {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Value::String(s) => s.split_whitespace().map(String::from).collect(),
        _ => vec![],
    };
    let Some((prog, args)) = cmd.split_first() else { bail!("plugin.toml has no command = [\"program\", \"args…\"]") };
    std::fs::create_dir_all(data_dir)?;
    // the program runs in its own folder, so paths it's given are absolute
    let data_dir = data_dir.canonicalize()?;
    let mut child = phosphor_sdk::helper(program(prog, dir))
        .args(args)
        .current_dir(dir)
        .env("PHOSPHOR_PLUGIN_ID", &id)
        .env("PHOSPHOR_DATA_DIR", &data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound if prog.starts_with("phosphor-") => anyhow!("{prog} isn't built yet: run cargo build --release"),
            std::io::ErrorKind::NotFound => anyhow!("could not start {prog}: not found"),
            _ => anyhow!("could not start {prog}: {e}"),
        })?;
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<String>>();
    let (gone_tx, gone) = watch::channel(false);
    let status = app.engine.status(app);
    let keys = keys_of(&app.store.deck(), &id);
    let proc = Arc::new(Process {
        id: id.clone(), tx, pending: Mutex::default(), next: AtomicU64::new(1), pid: child.id(), gone, kill: Default::default(), stopping: false.into(),
        started: Instant::now(), why: Mutex::default(), ready: watch::channel(false).0, said: RwLock::new(Said { timeout: Some(PATIENCE), ..Default::default() }),
        mounts: Mutex::default(), told_status: Mutex::new(status.clone()), told_keys: Mutex::new(keys.clone()),
    });

    // to the program
    tokio::spawn(async move {
        let mut to = tokio::io::BufWriter::new(&mut stdin);
        while let Some(Some(line)) = rx.recv().await {
            let mut next = Ok(Some(line));
            while let Ok(Some(l)) = next {
                if to.write_all(l.as_bytes()).await.is_err() || to.write_all(b"\n").await.is_err() {
                    return;
                }
                next = rx.try_recv(); // write a burst at once
            }
            if to.flush().await.is_err() || matches!(next, Ok(None)) {
                return;
            }
        }
    });

    // what it writes to stderr goes to the log; the last lines explain a crash
    let tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
    let (name, last) = (id.clone(), tail.clone());
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            tracing::info!(target: "plugin", "[{name}] {l}");
            let mut t = last.lock();
            t.push_back(l);
            if t.len() > 6 {
                t.pop_front();
            }
        }
    });

    // from the program, until it ends
    let (weak, me) = (Arc::downgrade(app), proc.clone());
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            tokio::select! {
                l = lines.next_line() => {
                    let Ok(Some(line)) = l else { break };
                    let Some(app) = weak.upgrade() else { break };
                    match serde_json::from_str::<Value>(&line) {
                        Ok(m) if m.is_object() => me.handle(&app, m),
                        _ => tracing::info!(target: "plugin", "[{}] {line}", me.id),
                    }
                }
                _ = me.kill.notified() => break,
            }
        }
        let ended = match tokio::time::timeout(Duration::from_millis(500), child.wait()).await {
            Ok(r) => r.ok(),
            Err(_) => {
                #[cfg(unix)]
                if let Some(p) = me.pid {
                    unsafe { libc::kill(-(p as i32), libc::SIGKILL); } // and the programs it started
                }
                let _ = child.start_kill();
                child.wait().await.ok()
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(200), errors).await;
        let why = tail.lock().iter().rev().find(|l| !l.trim().is_empty()).cloned()
            .unwrap_or_else(|| format!("the program stopped{}", ended.map(|s| format!(" ({s})")).unwrap_or_default()));
        *me.why.lock() = why.clone();
        gone_tx.send_replace(true);
        me.pending.lock().clear();
        if *me.ready.borrow() && !me.stopping.load(Ordering::SeqCst) {
            tracing::error!("plugin {} stopped: {why}", me.id);
            if let Some(app) = weak.upgrade() {
                app.plugins.crashed(&app, &me, why);
            }
        }
    });

    proc.send(&json!({
        "type": "start", "plugin": id, "settings": settings, "dataDir": data_dir, "version": env!("CARGO_PKG_VERSION"), "port": app.port,
        "debug": crate::debuglog::verbose(), "status": status, "keys": keys, "alertLooks": crate::alerts::sizes(app),
    }));

    // A plugin may say it's ready, and with what. One that lists its actions in plugin.toml doesn't have to:
    // it only gets a moment to fail (no interpreter, a syntax error).
    let listed = manifest["actions"].as_array().is_some_and(|a| !a.is_empty());
    let (mut ready, mut gone) = (proc.ready.subscribe(), proc.gone.clone());
    let wait = if listed { Duration::from_millis(150) } else { Duration::from_secs(15) };
    let in_time = tokio::select! {
        _ = async { let _ = ready.wait_for(|r| *r).await; } => true,
        _ = async { let _ = gone.wait_for(|g| *g).await; } => true,
        _ = tokio::time::sleep(wait) => listed,
    };
    if !in_time {
        proc.stop().await;
        bail!("it didn't say it was ready");
    }
    proc.ready.send_replace(true);
    if *proc.gone.borrow() {
        bail!("{}", proc.why.lock());
    }
    Ok(proc)
}

// ───────────────────────── what plugins say ─────────────────────────

impl Process {
    fn handle(self: &Arc<Self>, app: &Arc<App>, m: Value) {
        let text = |k: &str| m[k].as_str().unwrap_or("");
        match text("type") {
            "set" => {
                let key = text("key");
                match m["mount"].as_u64() {
                    // drawn by a live key: only while that one is still running
                    Some(n) => {
                        let mounts = self.mounts.lock();
                        if mounts.get(key) == Some(&n) {
                            app.engine.set_state(key, &m["state"]);
                        }
                    }
                    None => app.engine.set_state(key, &m["state"]),
                }
            }
            "frame" => {
                let peaks = m["peaks"].is_string().then(|| unb64(&m["peaks"]));
                app.engine.send_frame(text("key"), &unb64(&m["levels"]), peaks.as_deref());
            }
            "done" | "options" | "response" => {
                if let Some(tx) = m["id"].as_u64().and_then(|id| self.pending.lock().remove(&id)) {
                    let _ = tx.send(m);
                }
            }
            "ready" => self.hello(app, &m),
            "log" => {
                let msg = text("message");
                match text("level") {
                    "error" => tracing::error!(target: "plugin", "[{}] {msg}", self.id),
                    "warn" => tracing::warn!(target: "plugin", "[{}] {msg}", self.id),
                    "debug" | "trace" => tracing::debug!(target: "plugin", "[{}] {msg}", self.id),
                    _ => tracing::info!(target: "plugin", "[{}] {msg}", self.id),
                }
            }
            "notify" => app.engine.broadcast(&json!({"t": "toast", "message": m["message"], "level": m["level"].as_str().unwrap_or("info")})),
            "broadcast" if m["message"].is_object() => app.engine.broadcast(&m["message"]),
            "device" if m["message"].is_object() => {
                if let Some(c) = app.engine.client(text("device")) {
                    c.send(&m["message"]);
                }
            }
            "key-settings" => {
                if let Some(patch) = m["settings"].as_object() {
                    change_key(app, text("key"), patch);
                }
            }
            "alert" => crate::alerts::raise_json(app, &self.id, &m["alert"]),
            "alert-clear" => crate::alerts::clear(app, text("id")),
            "alert-dismiss" => crate::alerts::dismiss(app, m["id"].as_str()),
            "alert-hide" => crate::alerts::hide(app, &self.id, &m["ids"]),
            "publish" => app.plugins.topics.publish(app, &format!("{}/{}", self.id, text("topic")), m["value"].clone()),
            "follow" => app.plugins.topics.follow(app, self, text("topic")),
            "unfollow" => app.plugins.topics.unfollow(app, self, text("topic")),
            // the rest are questions: each gets a "result" with the same id
            _ => {
                let (me, app) = (self.clone(), app.clone());
                tokio::spawn(async move {
                    let mut r = match me.answer(&app, &m).await {
                        Ok(Some(r)) => r,
                        Ok(None) => return, // from a newer plugin
                        Err(e) => json!({"error": format!("{e:#}")}),
                    };
                    r["type"] = json!("result");
                    r["id"] = m["id"].clone();
                    me.send(&r);
                });
            }
        }
    }

    async fn answer(&self, app: &Arc<App>, m: &Value) -> Result<Option<Value>> {
        let text = |k: &str| m[k].as_str().unwrap_or("");
        Ok(Some(match text("type") {
            // one step of a Multi Action or scene, for the key and deck it was pressed on
            "run" => {
                let step = &m["step"];
                let key = app.store.find_key(text("key")).map_or(Value::Null, |(_, k)| k);
                let run = Run {
                    action: step["action"].as_str().unwrap_or(""), settings: step["settings"].clone(), key,
                    client: app.engine.client(text("device")), value: phosphor_sdk::num(&step["value"]),
                };
                app.engine.run_step(app, run).await?;
                json!({})
            }
            "fetch" => {
                let query = m["query"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), String::from))).collect();
                let other = app.plugins.running(text("plugin")).ok_or_else(|| anyhow!("{} is not running", text("plugin")))?;
                let r = other.route(text("path"), &query, None, false).await.ok_or_else(|| anyhow!("no such address"))??;
                json!({"status": r.status, "contentType": r.content_type, "body": b64(&r.body)})
            }
            "capture-all" => json!({"value": app.plugins.capture().await}),
            "action-name" => json!({"value": app.plugins.actions.read().get(text("action")).map(|a| a.name.clone())}),
            "switch-look" => {
                let kept = app.store.switch_look(text("look"))?;
                app.deck_changed(None);
                json!({"value": kept})
            }
            "restart" => {
                crate::console::can_restart()?;
                tokio::spawn(async {
                    tokio::time::sleep(Duration::from_millis(300)).await; // the key lights up first
                    if let Err(e) = crate::console::restart() {
                        tracing::warn!("{e}");
                    }
                });
                json!({})
            }
            _ => return Ok(None),
        }))
    }

    /// "ready": what it can do. A plugin may say it again when that changes.
    fn hello(self: &Arc<Self>, app: &Arc<App>, m: &Value) {
        let set = |v: &Value| v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(|s| s.trim_matches('/').to_string())).collect();
        let wants = |k: &str| m["wants"].as_array().is_some_and(|w| w.iter().any(|x| x == k));
        *self.said.write() = Said {
            actions: m["actions"].as_array().cloned(),
            routes: set(&m["routes"]), public_routes: set(&m["publicRoutes"]), capture: m["capture"] == true,
            status: wants("status"), keys: wants("keys"),
            timeout: match m["timeout"].as_f64() {
                Some(t) if t > 0.0 => Some(Duration::from_secs_f64(t.min(3600.0))),
                Some(_) => None,
                None => Some(PATIENCE),
            },
        };
        if self.ready.send_replace(true) {
            app.plugins.said_again(app, self);
        }
    }
}

/// Changes some of a key's saved settings (a key on any page), as if edited in the editor.
fn change_key(app: &Arc<App>, key_id: &str, patch: &Map<String, Value>) {
    let mut deck = app.store.deck();
    let mut found = false;
    for p in deck["pages"].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
        for k in p["keys"].as_array_mut().into_iter().flatten().filter(|k| k["id"] == key_id) {
            if !k["settings"].is_object() {
                k["settings"] = json!({});
            }
            for (name, v) in patch {
                k["settings"][name] = v.clone();
            }
            found = true;
        }
    }
    if found {
        app.store.set_deck(&deck);
        app.deck_changed(None);
    }
}

/// An action as plugin.toml or "ready" describes it.
pub fn action_from(proc: &Arc<Process>, category: &str, a: &Value) -> Option<Action> {
    let id = a["id"].as_str()?;
    let text = |k: &str, or: &str| a[k].as_str().unwrap_or(or).to_string();
    let side = |i: usize| a["size"][i].as_i64().unwrap_or(1).max(1);
    Some(Action {
        id: id.into(), plugin: proc.id.clone(), category: category.into(), name: text("name", id), icon: text("icon", "i:plug"),
        description: text("description", ""), fields: if a["fields"].is_array() { a["fields"].clone() } else { json!([]) }, size: (side(0), side(1)),
        fader: a["fader"] == true, release: a["release"] == true, pressable: a["pressable"] != false, live: a["live"] == true,
        background: a["background"] == true, suggest: a["suggest"] == true, holds: a["holds"].as_str().map(String::from),
        momentary: a["momentary"].clone(), process: proc.clone(),
    })
}
