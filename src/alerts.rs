//! Alerts shown over the deck on every device: system warnings and finished timers.
//!
//! An alert stays until its cause clears it or someone dismisses it on any device. A dismissed
//! warning stays quiet until the problem has gone away and come back.

use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use serde_json::{json, Value};

pub use phosphor_sdk::alerts::{style, Alert, Button};

use crate::App;

/// Every look an alert can have now, the smallest first: Phosphor's own and the ones from theme packs.
/// "look" (match the look) goes last.
pub fn looks(app: &App) -> Vec<(String, String, u8)> {
    let mut all: Vec<_> = phosphor_sdk::alerts::LOOKS.iter().map(|(v, l, n)| (v.to_string(), l.to_string(), *n)).collect();
    all.extend(app.packs.alert_looks(app));
    all.sort_by_key(|(v, _, n)| (v == "look", *n));
    all
}

/// How much of the screen each look takes, for plugins that pick between two alerts.
pub fn sizes(app: &App) -> Value {
    looks(app).into_iter().map(|(v, _, n)| (v, json!(n))).collect::<serde_json::Map<_, _>>().into()
}

struct Entry {
    id: String,
    /// The plugin that raised it ("" for Phosphor itself)
    owner: String,
    alert: Value,
    dismissed: bool,
    buttons: Vec<Button>,
}

static ALERTS: LazyLock<Mutex<Vec<Entry>>> = LazyLock::new(Default::default);
/// The alerts raised lately, newest first, to look back at (a Recent Alerts key): the alert as shown,
/// with "at" (ms), and its buttons.
type Recent = std::collections::VecDeque<(Value, Vec<Button>)>;
static HISTORY: LazyLock<Mutex<Recent>> = LazyLock::new(Default::default);
const KEEP: usize = 30;
/// When the recent alerts were last looked at (ms), for the count of new ones.
static SEEN: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The alerts to show now.
pub fn list() -> Vec<Value> {
    ALERTS.lock().iter().filter(|e| !e.dismissed).map(|e| e.alert.clone()).collect()
}

/// Tells plugins that show alerts on keys: "phosphor/alerts".
pub fn share(app: &Arc<App>) {
    let last = HISTORY.lock().front().map(|(a, _)| a.clone());
    app.plugins.topics.publish(app, "phosphor/alerts", json!({"list": list(), "unseen": unseen(), "last": last}));
}

fn changed(app: &Arc<App>) {
    app.engine.broadcast(&json!({"t": "alerts", "alerts": list()}));
    share(app);
}

/// From a plugin's "alert" message.
pub fn raise_json(app: &Arc<App>, owner: &str, a: &Value) {
    let text = |k: &str| a[k].as_str().unwrap_or("");
    if text("id").is_empty() {
        tracing::warn!(target: "plugin", "[{owner}] sent an alert without an id");
        return;
    }
    raise(app, owner, Alert {
        id: text("id"), title: text("title"), detail: text("detail"), value: text("value"), level: if text("level") == "warn" { "warn" } else { "done" },
        style: text("style"), image: text("image"), sound: text("sound"), volume: a["volume"].as_f64().unwrap_or(80.0).clamp(0.0, 100.0) as u8,
        repeat: a["repeat"] == true, buttons: a["buttons"].as_array().into_iter().flatten().filter_map(Button::from_json).collect(),
    });
}

pub fn raise(app: &Arc<App>, owner: &str, a: Alert) {
    let mut alert = json!({"id": a.id, "title": a.title, "detail": a.detail, "value": a.value, "level": a.level, "style": a.style});
    if a.image.starts_with("https://") {
        alert["image"] = json!(a.image);
    }
    if !a.buttons.is_empty() {
        alert["buttons"] = json!(a.buttons.iter().map(|b| json!({"label": b.label})).collect::<Vec<_>>());
    }
    if a.sound.starts_with("/uploads/") || a.sound.starts_with("/sounds/") {
        alert["sound"] = json!(a.sound);
        alert["volume"] = json!(a.volume.min(100));
        if a.repeat {
            alert["repeat"] = json!(true);
        }
    }
    {
        let mut all = ALERTS.lock();
        if let Some(e) = all.iter_mut().find(|e| e.id == a.id) {
            if e.alert == alert {
                return;
            }
            e.alert = alert;
            e.buttons = a.buttons;
            if e.dismissed {
                return;
            }
        } else if a.id.starts_with("preview:") {
            // a preview shown on every screen: not something that happened, so not kept in Recent Alerts
            all.push(Entry { id: a.id.into(), owner: owner.into(), alert, dismissed: false, buttons: a.buttons });
        } else {
            let mut kept = alert.clone();
            kept["at"] = json!(chrono::Utc::now().timestamp_millis());
            let mut h = HISTORY.lock();
            h.push_front((kept, a.buttons.clone()));
            h.truncate(KEEP);
            drop(h);
            all.push(Entry { id: a.id.into(), owner: owner.into(), alert, dismissed: false, buttons: a.buttons });
        }
    }
    changed(app);
}

/// The alerts raised lately, newest first, each with "at" (ms).
pub fn history() -> Vec<Value> {
    HISTORY.lock().iter().map(|(a, _)| a.clone()).collect()
}

/// How many came up since the recent alerts were last looked at.
pub fn unseen() -> usize {
    let seen = SEEN.load(std::sync::atomic::Ordering::Relaxed);
    HISTORY.lock().iter().filter(|(a, _)| a["at"].as_i64().unwrap_or(0) > seen).count()
}

/// The recent alerts were looked at.
pub fn mark_seen(app: &Arc<App>) {
    SEEN.store(chrono::Utc::now().timestamp_millis(), std::sync::atomic::Ordering::Relaxed);
    share(app);
}

/// An alert's button: on one up now, or on one from the recent list (shown again later).
pub fn button(id: &str, i: usize) -> Option<Button> {
    if let Some(b) = ALERTS.lock().iter().find(|e| e.id == id).and_then(|e| e.buttons.get(i).cloned()) {
        return Some(b);
    }
    HISTORY.lock().iter().find(|(a, _)| a["id"] == id).and_then(|(_, b)| b.get(i).cloned())
}

/// The cause is gone.
pub fn clear(app: &Arc<App>, id: &str) {
    let shown = {
        let mut all = ALERTS.lock();
        let Some(i) = all.iter().position(|e| e.id == id) else { return };
        !all.remove(i).dismissed
    };
    if shown {
        changed(app);
    }
}

/// Someone tapped it away (None: all of them). Finished timers are done with; warnings stay quiet.
pub fn dismiss(app: &Arc<App>, id: Option<&str>) {
    {
        let mut all = ALERTS.lock();
        let hit = |e: &Entry| id.is_none_or(|i| i == e.id);
        all.retain(|e| {
            let done = hit(e) && e.alert["level"] == "done";
            if done && let Some(p) = app.plugins.running(&e.owner) {
                p.send(&json!({"type": "alert-gone", "id": e.id}));
            }
            !done
        });
        for e in all.iter_mut().filter(|e| hit(e)) {
            e.dismissed = true;
        }
    }
    changed(app);
}

/// A plugin stopped: nobody is left to say when what it warned about is over.
pub fn plugin_stopped(app: &Arc<App>, plugin: &str) {
    let shown = {
        let mut all = ALERTS.lock();
        let mine = |e: &Entry| e.owner == plugin && e.alert["level"] == "warn";
        let shown = all.iter().any(|e| mine(e) && !e.dismissed);
        all.retain(|e| !mine(e));
        shown
    };
    if shown {
        changed(app);
    }
}
