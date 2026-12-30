//! Runs actions, keeps live key state and talks to connected decks.
//!
//! - press: runs a key's action. A press has a kind: "tap", "hold" (long press) or "double"
//!   (double tap); hold and double run the key's `hold` / `double` action when it has one.
//!   Toggle keys flip between off and on with each tap (state `on`), and can run a different
//!   action to turn off. Which toggles are on is saved in toggles.json.
//! - fader: keys whose action takes values get the latest value, one at a time.
//! - mount: an action's mount handler runs as a task for as long as a key uses it. Live keys
//!   (clock, now playing, CPU, visualizer) use it to keep themselves fresh.
//! - state: per-key look overrides pushed to every deck (title, icon, image, active, value, badge…).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use phosphor_sdk::num;
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::Notify;

use crate::process::Process;
use crate::App;

const GATHER: Duration = Duration::from_millis(40);

/// An action to run, and what it runs for: the key it's on, the deck that pressed it, and a fader's
/// value. The key is null for actions run from elsewhere (an alert's button).
pub struct Run<'a> {
    pub action: &'a str,
    pub settings: Value,
    pub key: Value,
    pub client: Option<Arc<Client>>,
    pub value: Option<f64>,
}

/// What a plugin is told about a press, a fader's value or a live key.
pub struct Ctx {
    pub app: Arc<App>,
    pub key: Value,
    pub key_id: String,
    pub settings: Value,
    pub client: Option<Arc<Client>>,
    pub value: Option<f64>,
    /// Running as one step of something bigger (a scene, a Multi Action): the key isn't this action's to paint.
    pub quiet: bool,
}

/// Something to write to a deck's WebSocket.
pub enum Out {
    Text(String),
    Binary(Vec<u8>),
}

/// Traffic counters for one deck (Settings → Device → debug overlay).
#[derive(Default)]
pub struct ClientStats {
    pub text: AtomicU64,
    pub binary: AtomicU64,
    pub bytes: AtomicU64,
    /// Visualizer frames not sent: the device asked for fewer, or it was still busy with the last one.
    pub skipped: AtomicU64,
}

/// One open deck (a browser tab on some device).
pub struct Client {
    pub id: String,
    pub address: String,
    pub connected: Instant,
    queue: Mutex<VecDeque<String>>,
    // Key state is "latest wins": a slow device skips stale updates (meters, clocks) instead
    // of queueing them, and they never crowd out other messages.
    states: Mutex<IndexMap<String, String>>,
    // Visualizer frames: binary, latest wins per key, and paced to the rate this device asked for.
    frames: Mutex<IndexMap<String, Vec<u8>>>,
    frame_due: Mutex<HashMap<String, Instant>>,
    /// Milliseconds between visualizer frames this device wants; 0 = none (tab hidden).
    pub viz_interval: AtomicU32,
    pub stats: ClientStats,
    wake: Notify,
    /// The keys this device has on screen; None = all of them (an older page, or the editor).
    /// Updates for other keys wait in `held` until the device shows them, unless they carry
    /// what's playing (the background art, status line and idle screen use that from any key).
    view: Mutex<Option<HashSet<String>>>,
    held: Mutex<HashSet<String>>,
    /// This deck is visible (not hidden, not behind its idle screen).
    pub present: std::sync::atomic::AtomicBool,
    /// It has a visualizer on screen.
    pub shows_viz: std::sync::atomic::AtomicBool,
    /// When a text message was last written, to gather a burst of updates into one message.
    last_write: Mutex<Option<Instant>>,
}

impl Client {
    pub fn new(address: String) -> Arc<Client> {
        Arc::new(Client {
            id: crate::store::uid(""), address, connected: Instant::now(), queue: Mutex::new(VecDeque::new()),
            states: Mutex::new(IndexMap::new()), frames: Mutex::new(IndexMap::new()), frame_due: Mutex::new(HashMap::new()),
            viz_interval: AtomicU32::new(33), stats: ClientStats::default(), wake: Notify::new(),
            view: Mutex::new(None), held: Mutex::default(), last_write: Mutex::new(None),
            present: true.into(), shows_viz: true.into(),
        })
    }

    /// Queue a visualizer frame for a key, unless this device wants frames less often.
    pub fn send_frame(&self, key_id: &str, data: &[u8]) {
        let iv = self.viz_interval.load(Ordering::Relaxed);
        if iv == 0 || !self.shows(key_id) {
            self.stats.skipped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let now = Instant::now();
        {
            let mut due = self.frame_due.lock();
            let iv = Duration::from_millis(iv as u64);
            let d = due.entry(key_id.to_string()).or_insert(now);
            if now + Duration::from_millis(3) < *d {
                self.stats.skipped.fetch_add(1, Ordering::Relaxed);
                return;
            }
            // next one is due one interval later, without building up debt after a pause
            *d = (*d + iv).max(now + iv / 2);
        }
        if self.frames.lock().insert(key_id.to_string(), data.to_vec()).is_some() {
            self.stats.skipped.fetch_add(1, Ordering::Relaxed); // the previous one was never written: the link is slow
        }
        self.wake.notify_one();
    }

    pub fn queued(&self) -> (usize, usize, usize) {
        (self.queue.lock().len(), self.states.lock().len(), self.frames.lock().len())
    }

    fn shows(&self, key_id: &str) -> bool {
        self.view.lock().as_ref().is_none_or(|v| v.contains(key_id))
    }

    /// The device now shows these keys (None = all). Returns the ones it missed updates for.
    pub fn set_view(&self, keys: Option<HashSet<String>>) -> Vec<String> {
        let mut held = self.held.lock();
        let due: Vec<String> = match &keys {
            None => held.drain().collect(),
            Some(k) => {
                let d: Vec<String> = held.iter().filter(|id| k.contains(*id)).cloned().collect();
                for id in &d {
                    held.remove(id);
                }
                d
            }
        };
        if let Some(k) = &keys {
            self.frame_due.lock().retain(|id, _| k.contains(id));
            self.frames.lock().retain(|id, _| k.contains(id));
        }
        *self.view.lock() = keys;
        due
    }

    pub fn send(&self, msg: &Value) {
        let data = msg.to_string();
        if msg["t"] == "state" {
            let id = msg["id"].as_str().unwrap_or("").to_string();
            if !self.shows(&id) && msg["state"].get("media").is_none() {
                self.states.lock().shift_remove(&id);
                self.held.lock().insert(id);
                return;
            }
            let mut st = self.states.lock();
            st.shift_remove(&id); // re-insert so updates go out in order
            st.insert(id, data);
        } else {
            let mut q = self.queue.lock();
            if q.len() < 500 {
                q.push_back(data); // a stuck client must not grow without limit
            }
        }
        self.wake.notify_one();
    }

    /// Next message to write, waiting if there is none.
    pub async fn next(&self) -> Out {
        let mut gathered = false;
        let out = loop {
            if let Some(m) = self.queue.lock().pop_front() {
                break Out::Text(m);
            }
            if !self.states.lock().is_empty() {
                // Right after a write, wait a moment so a burst (a song change touching several keys)
                // goes out as one message: fewer wake-ups for a phone's radio. A lone update isn't delayed.
                if !gathered && self.last_write.lock().is_some_and(|t| t.elapsed() < GATHER * 4) {
                    gathered = true;
                    tokio::time::sleep(GATHER).await;
                    continue;
                }
                let mut st = self.states.lock();
                if st.len() == 1 {
                    break Out::Text(st.shift_remove_index(0).unwrap().1);
                }
                let all: Vec<String> = st.drain(..).map(|(_, m)| m).collect();
                break Out::Text(format!("{{\"t\":\"batch\",\"m\":[{}]}}", all.join(",")));
            }
            if let Some((_, f)) = self.frames.lock().shift_remove_index(0) {
                break Out::Binary(f);
            }
            self.wake.notified().await;
        };
        let (n, len) = match &out {
            Out::Text(s) => (&self.stats.text, s.len()),
            Out::Binary(b) => (&self.stats.binary, b.len()),
        };
        n.fetch_add(1, Ordering::Relaxed);
        self.stats.bytes.fetch_add(len as u64, Ordering::Relaxed);
        if matches!(out, Out::Text(_)) {
            *self.last_write.lock() = Some(Instant::now()); // frames don't count: a visualizer would delay every update
        }
        out
    }
}

struct Mount {
    sig: String,
    process: Arc<Process>,
    n: u64,
}

#[derive(Default)]
struct Fader {
    running: bool,
    pending: Option<(Arc<Client>, f64)>,
}

/// A finger on a momentary key.
struct Finger {
    action: String,
    settings: Value,
    key: Value,
    client: Arc<Client>,
    /// The press itself, still running or done
    down: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub struct Engine {
    clients: Mutex<HashMap<String, Arc<Client>>>,
    pub states: Mutex<Map<String, Value>>,
    mounts: Mutex<HashMap<String, Mount>>,
    faders: Mutex<HashMap<String, Fader>>,
    /// Momentary keys a finger is on: (deck, key) → what to tell when it lifts
    fingers: Mutex<HashMap<(String, String), Finger>>,
    pub frames_made: AtomicU64,
    toggles_file: Mutex<Option<std::path::PathBuf>>,
    /// Something plugins are told about changed (see `status`).
    pub news: Notify,
    /// What decks have had on screen lately, for pausing live keys nobody looks at.
    seen: Mutex<Seen>,
}

/// When keys and layouts were last on some visible deck, and the live keys paused for it.
#[derive(Default)]
struct Seen {
    keys: HashMap<String, Instant>,
    layouts: HashMap<String, Instant>,
    /// key id → its layout (top-level page), for every key with a live action
    layout_of: HashMap<String, String>,
    /// key id → its mount signature, for live keys paused because no deck shows them
    paused: HashMap<String, String>,
}

/// Live keys keep running this long after they leave every screen, so flipping between
/// layouts doesn't restart them each time.
pub const OFFSCREEN_GRACE: Duration = Duration::from_secs(45);

impl Engine {
    // ───────────── clients ─────────────
    pub fn add_client(&self, c: Arc<Client>) {
        self.clients.lock().insert(c.id.clone(), c);
        self.update_watched();
    }
    pub fn remove_client(&self, app: &Arc<App>, id: &str) {
        self.clients.lock().remove(id);
        // a deck that goes away lets go of what it held
        let held: Vec<String> = self.fingers.lock().keys().filter(|(c, _)| c == id).map(|(_, k)| k.clone()).collect();
        for key in held {
            self.finger_up(app, id, &key);
        }
        self.update_watched();
    }
    /// After a deck connects, leaves, hides or comes back.
    pub fn update_watched(&self) {
        self.news.notify_one();
    }
    pub fn client(&self, id: &str) -> Option<Arc<Client>> {
        self.clients.lock().get(id).cloned()
    }
    /// What plugins are told, so they only work when it's of use.
    pub fn status(&self, app: &App) -> Value {
        let deck = app.store.deck();
        json!({
            "watched": self.clients.lock().values().any(|c| c.present.load(Ordering::Relaxed)),
            "devices": self.client_count(), "visualizer": self.viz_wanted(), "beat": self.anyone_shows("__beat"),
            "accent": deck["theme"]["accent"].as_str().unwrap_or(""), "home": deck["home"].as_str().unwrap_or("main"),
        })
    }
    pub fn client_count(&self) -> usize {
        self.clients.lock().len()
    }
    pub fn clients(&self) -> Vec<Arc<Client>> {
        self.clients.lock().values().cloned().collect()
    }
    pub fn mount_count(&self) -> usize {
        self.mounts.lock().len()
    }
    /// Does any open deck have this id in its view (not counting the editor, which takes everything)?
    fn anyone_shows(&self, id: &str) -> bool {
        self.clients.lock().values().any(|c| c.viz_interval.load(Ordering::Relaxed) > 0 && c.view.lock().as_ref().is_some_and(|v| v.contains(id)))
    }
    /// Does any open deck want visualizer frames right now?
    fn viz_wanted(&self) -> bool {
        self.clients.lock().values().any(|c| c.viz_interval.load(Ordering::Relaxed) > 0 && c.shows_viz.load(Ordering::Relaxed))
    }

    /// A visualizer frame for one key: levels (and optional peak markers) as bytes 0–255.
    /// Binary layout: [1, flags (1 = has peaks), id length, id…, n, levels×n, peaks×n].
    pub fn send_frame(&self, key_id: &str, levels: &[u8], peaks: Option<&[u8]>) {
        let id = key_id.as_bytes();
        let n = levels.len().min(255);
        let mut b = Vec::with_capacity(4 + id.len() + n * 2);
        b.extend_from_slice(&[1, peaks.is_some() as u8, id.len().min(255) as u8]);
        b.extend_from_slice(&id[..id.len().min(255)]);
        b.push(n as u8);
        b.extend_from_slice(&levels[..n]);
        if let Some(p) = peaks {
            b.extend_from_slice(&p[..n.min(p.len())]);
            b.resize(4 + id.len().min(255) + n * 2, 0);
        }
        self.frames_made.fetch_add(1, Ordering::Relaxed);
        for c in self.clients.lock().values() {
            c.send_frame(key_id, &b);
        }
    }
    pub fn broadcast(&self, msg: &Value) {
        for c in self.clients.lock().values() {
            c.send(msg);
        }
    }

    // ───────────── state ─────────────
    pub fn set_state(&self, key_id: &str, patch: &Value) {
        let msg = {
            let mut states = self.states.lock();
            let mut cur = states.get(key_id).and_then(Value::as_object).cloned().unwrap_or_default();
            let mut changed = false;
            for (k, v) in patch.as_object().into_iter().flatten() {
                if v.is_null() {
                    changed |= cur.remove(k).is_some();
                } else if cur.get(k) != Some(v) {
                    cur.insert(k.clone(), v.clone());
                    changed = true;
                }
            }
            if !changed {
                return;
            }
            let v = Value::Object(cur);
            states.insert(key_id.into(), v.clone());
            json!({"t": "state", "id": key_id, "state": v})
        };
        self.broadcast(&msg);
    }

    /// Forgets what a live key drew. A toggle key keeps whether it is on.
    fn clear_state(&self, key_id: &str) {
        let left = {
            let mut states = self.states.lock();
            let Some(old) = states.get(key_id) else { return };
            let keep = if old["on"] == json!(true) { json!({"on": true}) } else { json!({}) };
            if *old == keep {
                return;
            }
            if keep == json!({}) {
                states.remove(key_id);
            } else {
                states.insert(key_id.into(), keep.clone());
            }
            keep
        };
        self.broadcast(&json!({"t": "state", "id": key_id, "state": left}));
    }

    // ───────────── running ─────────────
    fn ctx(&self, app: &Arc<App>, run: Run) -> Result<(Ctx, Arc<crate::plugin::Action>)> {
        let Run { action: action_id, settings, key, client, value } = run;
        let action = app.plugins.actions.read().get(action_id).cloned()
            .ok_or_else(|| anyhow!("\"{action_id}\" is not available. Is its plugin turned on?"))?;
        let mut merged = action.defaults();
        for (k, v) in settings.as_object().into_iter().flatten() {
            merged.insert(k.clone(), v.clone());
        }
        let key_id = key["id"].as_str().unwrap_or("").to_string();
        Ok((Ctx { app: app.clone(), key, key_id, settings: Value::Object(merged), client, value, quiet: false }, action))
    }

    pub async fn run_action(&self, app: &Arc<App>, run: Run<'_>) -> Result<()> {
        let (ctx, action) = self.ctx(app, run)?;
        Self::call(ctx, &action).await
    }

    /// Runs an action as part of a scene or Multi Action: it can't change how the key looks.
    pub async fn run_step(&self, app: &Arc<App>, run: Run<'_>) -> Result<()> {
        let (mut ctx, action) = self.ctx(app, run)?;
        ctx.quiet = true;
        Self::call(ctx, &action).await
    }

    async fn call(ctx: Ctx, action: &crate::plugin::Action) -> Result<()> {
        if if ctx.value.is_some() { action.fader } else { action.pressable } {
            return action.process.run(&ctx, &action.id).await;
        }
        if ctx.value.is_some() && action.pressable {
            return action.process.run(&Ctx { value: None, ..ctx }, &action.id).await;
        }
        Ok(())
    }

    // ───────────── toggles ─────────────
    /// Restores which toggle keys were on (from toggles.json in the data folder).
    pub fn load_toggles(&self, dir: &std::path::Path) {
        let file = dir.join("toggles.json");
        let on: Vec<String> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        {
            let mut states = self.states.lock();
            for id in on {
                states.insert(id, json!({"on": true}));
            }
        }
        *self.toggles_file.lock() = Some(file);
    }

    pub fn toggle_on(&self, key_id: &str) -> bool {
        self.states.lock().get(key_id).is_some_and(|s| s["on"] == json!(true))
    }

    fn set_toggle(&self, key_id: &str, on: bool) {
        self.set_state(key_id, &json!({"on": if on { json!(true) } else { Value::Null }}));
        self.save_toggles();
    }

    fn save_toggles(&self) {
        let Some(file) = self.toggles_file.lock().clone() else { return };
        let on: Vec<String> = self.states.lock().iter().filter(|(_, s)| s["on"] == json!(true)).map(|(k, _)| k.clone()).collect();
        if let Err(e) = std::fs::write(&file, serde_json::to_string(&on).unwrap_or_default()) {
            tracing::warn!("could not save {}: {e}", file.display());
        }
    }

    /// Which action a press runs: hold/double use their own action when the key has one,
    /// and a tap on a toggle that is on uses the toggle's "turn off" action when it has one.
    /// Returns (action, settings, flip toggle?).
    fn pick_action(&self, key: &Value, kind: &str) -> Option<(String, Value, bool)> {
        let main = || key["action"].as_str().map(|a| (a.to_string(), key["settings"].clone()));
        let sub = |v: &Value| v["action"].as_str().filter(|a| !a.is_empty()).map(|a| (a.to_string(), v["settings"].clone()));
        let is_toggle = key["toggle"].is_object();
        match kind {
            "hold" | "double" | "down" => match sub(&key[kind]) {
                Some((a, s)) => Some((a, s, false)),
                // no special action: acts like a tap, though the action can tell (see Action::holds)
                None => main().map(|(a, mut s)| {
                    if let Some(o) = s.as_object_mut() {
                        o.insert("_press".into(), json!(kind));
                    } else if s.is_null() {
                        s = json!({"_press": kind});
                    }
                    (a, s, is_toggle)
                }),
            },
            _ if is_toggle => {
                let id = key["id"].as_str().unwrap_or("");
                let alt = if self.toggle_on(id) { sub(&key["toggle"]) } else { None };
                // a toggle with no action at all still flips (a plain on/off switch)
                Some(alt.or_else(main).map_or((String::new(), Value::Null, true), |(a, s)| (a, s, true)))
            }
            _ => main().map(|(a, s)| (a, s, false)),
        }
    }

    /// A finger lands on a momentary key. Its action hears `_press: "down"` now and `_press: "up"` later, with
    /// the same settings, even if the key has changed or gone by then.
    fn finger_down(&self, app: &Arc<App>, client: Arc<Client>, key_id: String) {
        let Some((_, key)) = app.store.find_key(&key_id) else { return };
        let Some((action, settings, _)) = self.pick_action(&key, "down") else { return };
        let mut fingers = self.fingers.lock();
        let std::collections::hash_map::Entry::Vacant(e) = fingers.entry((client.id.clone(), key_id.clone())) else { return };
        let (app, a, s, k, c) = (app.clone(), action.clone(), settings.clone(), key.clone(), client.clone());
        let down = tokio::spawn(async move {
            let t0 = Instant::now();
            let r = app.engine.run_action(&app, Run { action: &a, settings: s, key: k, client: Some(c.clone()), value: None }).await;
            Self::feedback(&c, &key_id, &a, t0, r);
        });
        e.insert(Finger { action, settings, key, client, down });
    }

    fn finger_up(&self, app: &Arc<App>, client: &str, key_id: &str) {
        let Some(f) = self.fingers.lock().remove(&(client.to_string(), key_id.to_string())) else { return };
        let app = app.clone();
        tokio::spawn(async move {
            let _ = f.down.await; // never overtakes the press
            let mut settings = f.settings;
            settings["_press"] = json!("up");
            if let Err(e) = app.engine.run_action(&app, Run { action: &f.action, settings, key: f.key, client: Some(f.client.clone()), value: None }).await {
                tracing::warn!("{} let go: {e:#}", f.action);
                f.client.send(&json!({"t": "toast", "message": format!("{e:#}"), "level": "error"}));
            }
        });
    }

    /// Tells the deck how a press went.
    fn feedback(client: &Client, key_id: &str, action: &str, t0: Instant, r: Result<()>) {
        let ms = (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0; // time the action took on this computer
        tracing::debug!("press {action} on {key_id} from {}: {ms} ms{}", client.address, if r.is_err() { " (failed)" } else { "" });
        client.send(&json!({"t": "feedback", "id": key_id, "ok": r.is_ok(), "ms": ms}));
        if let Err(e) = r {
            tracing::warn!("{action} on {key_id}: {e:#}");
            client.send(&json!({"t": "toast", "message": format!("{e:#}"), "level": "error"}));
        }
    }

    pub fn press(&self, app: &Arc<App>, client: Arc<Client>, key_id: String, kind: &str) {
        match kind {
            "down" => return self.finger_down(app, client, key_id),
            "up" => return self.finger_up(app, &client.id, &key_id),
            _ => {}
        }
        let Some((_, key)) = app.store.find_key(&key_id) else { return };
        let Some((action, settings, flip)) = self.pick_action(&key, kind) else { return };
        let app = app.clone();
        tokio::spawn(async move {
            let t0 = Instant::now();
            let r = if action.is_empty() {
                Ok(())
            } else {
                app.engine.run_action(&app, Run { action: &action, settings, key: key.clone(), client: Some(client.clone()), value: None }).await
            };
            if flip && r.is_ok() {
                let on = !app.engine.toggle_on(&key_id);
                app.engine.set_toggle(&key_id, on);
            }
            Self::feedback(&client, &key_id, &action, t0, r);
        });
    }

    pub fn fader(&self, app: &Arc<App>, client: Arc<Client>, key_id: String, value: &Value) {
        let Some(v) = num(value) else { return };
        let v = v.clamp(0.0, 100.0);
        self.set_state(&key_id, &json!({"value": v.round()}));
        {
            let mut faders = self.faders.lock();
            let q = faders.entry(key_id.clone()).or_default();
            q.pending = Some((client, v));
            if q.running {
                return;
            }
            q.running = true;
        }
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                let next = app.engine.faders.lock().get_mut(&key_id).and_then(|q| q.pending.take());
                let Some((c, val)) = next else { break };
                let Some((_, key)) = app.store.find_key(&key_id) else { break };
                let Some(action) = key["action"].as_str().map(String::from) else { break };
                if let Err(e) = app.engine.run_action(&app, Run { action: &action, settings: key["settings"].clone(), key: key.clone(), client: Some(c.clone()), value: Some(val) }).await {
                    c.send(&json!({"t": "toast", "message": format!("{e:#}"), "level": "error"}));
                    if let Some(q) = app.engine.faders.lock().get_mut(&key_id) {
                        q.pending = None;
                    }
                }
            }
            if let Some(q) = app.engine.faders.lock().get_mut(&key_id) {
                q.running = false;
            }
        });
    }

    // ───────────── live keys ─────────────
    /// Start/stop mount tasks so every key with a live action has exactly one running.
    /// A deck shows these keys now. True when one of them (or, by layout, one near them) is paused
    /// and sync_mounts should run to start it again.
    pub fn note_view(&self, ids: &HashSet<String>) -> bool {
        let mut seen = self.seen.lock();
        self.note_view_locked(&mut seen, ids, Instant::now())
    }
    fn note_view_locked(&self, seen: &mut Seen, ids: &HashSet<String>, now: Instant) -> bool {
        let mut roots = HashSet::new();
        for id in ids {
            seen.keys.insert(id.clone(), now);
            if let Some(r) = seen.layout_of.get(id) {
                roots.insert(r.clone());
            }
        }
        for r in &roots {
            seen.layouts.insert(r.clone(), now);
        }
        seen.paused.keys().any(|k| ids.contains(k) || seen.layout_of.get(k).is_some_and(|r| roots.contains(r)))
    }
    /// How many live keys are paused because no deck shows them.
    pub fn paused_count(&self) -> usize {
        self.seen.lock().paused.len()
    }

    /// Start, restart or stop live keys to match the deck. Keys no visible deck has shown lately
    /// are stopped too (keeping their last look), unless the deck says to keep everything running
    /// or the action asks to run in the background.
    pub fn sync_mounts(&self, app: &Arc<App>) {
        let deck = app.store.deck();
        let actions = app.plugins.actions.read().clone();
        let mode = deck["theme"]["offscreen"].as_str().unwrap_or("layout");
        let root_of = |pid: &str| {
            let mut id = pid.to_string();
            for _ in 0..32 {
                match deck["pages"][&id]["parent"].as_str() {
                    Some(p) if deck["pages"].get(p).is_some() => id = p.to_string(),
                    _ => break,
                }
            }
            id
        };
        // every key with a live action: id → (signature, key, action, runs in background)
        let mut live_keys: HashMap<String, (String, Value, String, bool)> = HashMap::new();
        let mut layout_of = HashMap::new();
        for (pid, page) in deck["pages"].as_object().into_iter().flatten() {
            for key in page["keys"].as_array().into_iter().flatten() {
                let Some(aid) = key["action"].as_str() else { continue };
                let Some(action) = actions.get(aid) else { continue };
                if !action.live {
                    continue;
                }
                let kid = key["id"].as_str().unwrap_or("").to_string();
                let sig = format!("{aid}|{}|{}x{}|{}", key["settings"], key["w"], key["h"], key["half"]);
                layout_of.insert(kid.clone(), root_of(pid));
                live_keys.insert(kid, (sig, key.clone(), aid.into(), action.background));
            }
        }
        // what visible decks show right now counts as seen
        let mut everything = mode == "all";
        let mut on_screen = HashSet::new();
        for c in self.clients() {
            // a hidden tab doesn't count; an idle screen counts for the visualizer it shows (its view says which)
            if !c.present.load(Ordering::Relaxed) && c.viz_interval.load(Ordering::Relaxed) == 0 {
                continue;
            }
            match &*c.view.lock() {
                None => everything = true, // the editor, or a page too old to say
                Some(v) => on_screen.extend(v.iter().cloned()),
            }
        }
        let now = Instant::now();
        let wanted: HashMap<String, (String, Value, String)> = {
            let mut seen = self.seen.lock();
            seen.layout_of = layout_of;
            let _ = self.note_view_locked(&mut seen, &on_screen, now);
            seen.keys.retain(|_, t| now.duration_since(*t) < OFFSCREEN_GRACE);
            seen.layouts.retain(|_, t| now.duration_since(*t) < OFFSCREEN_GRACE);
            let mut wanted = HashMap::new();
            let mut paused = HashMap::new();
            for (kid, (sig, key, aid, background)) in live_keys {
                let shown = everything || background
                    || if mode == "page" { seen.keys.contains_key(&kid) } else { seen.layout_of.get(&kid).is_some_and(|r| seen.layouts.contains_key(r)) };
                if shown {
                    wanted.insert(kid, (sig, key, aid));
                } else {
                    paused.insert(kid, sig);
                }
            }
            // a paused key that changed or went away shouldn't keep its old look
            let gone: Vec<String> = seen.paused.iter()
                .filter(|(k, sig)| paused.get(*k).or_else(|| wanted.get(*k).map(|w: &(String, Value, String)| &w.0)).is_none_or(|s| s != *sig))
                .map(|(k, _)| k.clone()).collect();
            if paused.len() != seen.paused.len() {
                tracing::debug!("live keys: {} paused (no deck shows them), {} running", paused.len(), wanted.len());
            }
            seen.paused = paused;
            drop(seen);
            for k in gone {
                self.clear_state(&k);
            }
            wanted
        };
        let paused = self.seen.lock().paused.clone();
        let stale: Vec<(String, bool)> = {
            let mut mounts = self.mounts.lock();
            let stale: Vec<(String, bool)> = mounts.iter().filter(|(k, m)| wanted.get(*k).is_none_or(|w| w.0 != m.sig))
                .map(|(k, m)| (k.clone(), paused.get(k).is_some_and(|s| *s == m.sig))).collect();
            for (k, _) in &stale {
                if let Some(m) = mounts.remove(k) {
                    m.process.unmount(k, m.n);
                }
            }
            stale
        };
        for (k, just_paused) in stale {
            if !just_paused {
                self.clear_state(&k);
            }
        }
        for (kid, (sig, key, aid)) in wanted {
            if self.mounts.lock().contains_key(&kid) {
                continue;
            }
            let Ok((ctx, action)) = self.ctx(app, Run { action: &aid, settings: key["settings"].clone(), key, client: None, value: None }) else { continue };
            let n = action.process.mount(&ctx, &action.id);
            self.mounts.lock().insert(kid, Mount { sig, process: action.process.clone(), n });
        }
        let live: std::collections::HashSet<String> = deck["pages"].as_object().into_iter().flat_map(|m| m.values())
            .flat_map(|p| p["keys"].as_array().cloned().unwrap_or_default())
            .filter_map(|k| k["id"].as_str().map(String::from)).collect();
        let toggles: std::collections::HashSet<String> = deck["pages"].as_object().into_iter().flat_map(|m| m.values())
            .flat_map(|p| p["keys"].as_array().cloned().unwrap_or_default())
            .filter(|k| k["toggle"].is_object()).filter_map(|k| k["id"].as_str().map(String::from)).collect();
        let dropped_toggle = {
            let mut states = self.states.lock();
            states.retain(|k, _| live.contains(k));
            let stale: Vec<String> = states.iter().filter(|(k, s)| s["on"] == json!(true) && !toggles.contains(*k)).map(|(k, _)| k.clone()).collect();
            !stale.is_empty() && { for k in &stale { states.remove(k); } true }
        };
        if dropped_toggle {
            self.save_toggles();
        }
    }

    pub fn unmount_plugin(&self, plugin: &str) {
        let gone: Vec<String> = {
            let mut mounts = self.mounts.lock();
            let ids: Vec<String> = mounts.iter().filter(|(_, m)| m.process.id == plugin).map(|(k, _)| k.clone()).collect();
            for k in &ids {
                if let Some(m) = mounts.remove(k) {
                    m.process.unmount(k, m.n);
                }
            }
            ids
        };
        for k in gone {
            self.clear_state(&k);
        }
    }

    pub fn shutdown(&self) {
        for (k, m) in self.mounts.lock().drain() {
            m.process.unmount(&k, m.n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showing_a_key_wakes_its_paused_layout() {
        let e = Engine::default();
        {
            let mut seen = e.seen.lock();
            for (k, root) in [("a1", "A"), ("b1", "B"), ("b2", "B")] {
                seen.layout_of.insert(k.into(), root.into());
            }
            seen.paused.insert("b2".into(), "sig".into());
        }
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<HashSet<String>>();
        assert!(!e.note_view(&ids(&["a1"])), "layout A has nothing paused");
        assert!(e.note_view(&ids(&["b1"])), "b2 is on b1's layout");
        let seen = e.seen.lock();
        assert!(seen.layouts.contains_key("A") && seen.layouts.contains_key("B"));
        assert!(seen.keys.contains_key("b1") && !seen.keys.contains_key("b2"));
    }

    fn text(o: Out) -> String {
        match o {
            Out::Text(t) => t,
            Out::Binary(_) => panic!("expected text"),
        }
    }

    #[tokio::test]
    async fn holds_updates_for_keys_not_on_screen() {
        let c = Client::new("test".into());
        assert!(c.set_view(Some(["a".to_string()].into())).is_empty());
        c.send(&json!({"t": "state", "id": "b", "state": {"big": "1"}}));
        c.send(&json!({"t": "state", "id": "m", "state": {"media": {"title": "x"}}})); // what's playing always goes
        c.send(&json!({"t": "state", "id": "a", "state": {"big": "2"}}));
        let first = text(c.next().await);
        assert!(first.contains("\"batch\"") && first.contains("\"m\"") && first.contains("\"a\"") && !first.contains("\"b\""), "{first}");
        // shown again: told what it missed
        assert_eq!(c.set_view(Some(["a".to_string(), "b".to_string()].into())), vec!["b".to_string()]);
        assert!(c.set_view(None).is_empty());
    }

    #[tokio::test]
    async fn gathers_a_burst_but_not_a_lone_update() {
        let c = Client::new("test".into());
        c.send(&json!({"t": "state", "id": "a", "state": {"big": "1"}}));
        let lone = text(c.next().await);
        assert!(lone.contains("\"state\""), "{lone}");
        // right after a write, updates arriving within the gathering window go out together
        let c2 = c.clone();
        let later = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            c2.send(&json!({"t": "state", "id": "c", "state": {"big": "3"}}));
        });
        c.send(&json!({"t": "state", "id": "b", "state": {"big": "2"}}));
        let both = text(c.next().await);
        later.await.unwrap();
        assert!(both.contains("\"batch\"") && both.contains("\"b\"") && both.contains("\"c\""), "{both}");
        // other messages are never held back
        c.send(&json!({"t": "toast", "message": "hi"}));
        assert!(text(c.next().await).contains("toast"));
    }
}
