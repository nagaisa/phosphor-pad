//! Alerts shown over the deck on every device: system warnings and finished timers.
//!
//! An alert stays until its cause clears it or someone dismisses it on any device. A dismissed
//! warning stays quiet until the problem has gone away and come back.

use std::collections::HashMap;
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

/// Alerts a plugin asked to keep off the decks (Do Not Disturb), and the ones held back since.
#[derive(Default)]
struct Hiding {
    owner: String,
    /// The start of an id → the group it's counted in, or None to show it. The longest that fits decides.
    rules: HashMap<String, Option<String>>,
    held: Vec<(Value, Vec<Button>)>,
    counts: HashMap<String, usize>,
}
static HIDING: LazyLock<Mutex<Hiding>> = LazyLock::new(Default::default);

impl Hiding {
    fn group(&self, id: &str) -> Option<&String> {
        self.rules.iter().filter(|(k, _)| id.starts_with(k.as_str())).max_by_key(|(k, _)| k.len()).and_then(|(_, g)| g.as_ref())
    }
}

/// From a plugin's "alert-hide" message: hide just these from now on, instead of what was hidden before.
/// Ones that are up go away. What was held back and isn't hidden any more moves to the recent alerts,
/// without coming up.
pub fn hide(app: &Arc<App>, owner: &str, ids: &Value) {
    let rules: HashMap<String, Option<String>> = ids.as_object().into_iter().flatten().map(|(k, g)| (k.clone(), g.as_str().map(String::from))).collect();
    let gone: Vec<(String, String)> = {
        let mut q = HIDING.lock();
        if q.rules == rules {
            return;
        }
        (q.owner, q.rules) = (owner.into(), rules);
        let (stay, back): (Vec<_>, Vec<_>) = std::mem::take(&mut q.held).into_iter().partition(|(a, _)| q.group(a["id"].as_str().unwrap_or("")).is_some());
        q.held = stay;
        let groups: Vec<String> = q.rules.values().flatten().cloned().collect();
        q.counts.retain(|g, _| groups.contains(g));
        {
            let mut h = HISTORY.lock();
            h.extend(back);
            h.make_contiguous().sort_by_key(|(a, _)| std::cmp::Reverse(a["at"].as_i64()));
            h.truncate(KEEP);
        }
        let mut all = ALERTS.lock();
        let gone = all.iter().filter(|e| q.group(&e.id).is_some()).map(|e| (e.owner.clone(), e.id.clone())).collect();
        all.retain(|e| q.group(&e.id).is_none());
        gone
    };
    for (owner, id) in gone {
        tell_gone(app, &owner, &id);
    }
    changed(app);
}

/// The plugin that raised it hears that it's no longer up.
fn tell_gone(app: &Arc<App>, owner: &str, id: &str) {
    if let Some(p) = app.plugins.running(owner) {
        p.send(&json!({"type": "alert-gone", "id": id}));
    }
}

/// The alerts to show now.
pub fn list() -> Vec<Value> {
    ALERTS.lock().iter().filter(|e| !e.dismissed).map(|e| e.alert.clone()).collect()
}

/// Tells plugins that show alerts on keys: "phosphor/alerts".
pub fn share(app: &Arc<App>) {
    let last = HISTORY.lock().front().map(|(a, _)| a.clone());
    let hidden = HIDING.lock().counts.clone();
    app.plugins.topics.publish(app, "phosphor/alerts", json!({"list": list(), "unseen": unseen(), "last": last, "hidden": hidden}));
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
        let mut q = HIDING.lock();
        if let Some(group) = q.group(a.id).cloned() {
            alert["at"] = json!(chrono::Utc::now().timestamp_millis());
            q.held.retain(|(h, _)| h["id"] != a.id); // the newest from the same place
            q.held.push((alert, a.buttons));
            if q.held.len() > KEEP {
                q.held.remove(0);
            }
            *q.counts.entry(group).or_default() += 1;
            drop(q);
            tell_gone(app, owner, a.id);
            share(app);
            return;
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
            if done {
                tell_gone(app, &e.owner, &e.id);
            }
            !done
        });
        for e in all.iter_mut().filter(|e| hit(e)) {
            e.dismissed = true;
        }
    }
    changed(app);
}

/// A plugin stopped: nobody is left to say when what it warned about is over, and what it hid shows again.
pub fn plugin_stopped(app: &Arc<App>, plugin: &str) {
    if HIDING.lock().owner == plugin {
        hide(app, "", &json!({}));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_longest_start_that_fits_decides() {
        let some = |s: &str| Some(s.to_string());
        let q = Hiding { rules: HashMap::from([("twitch:".into(), some("events")), ("twitch:live:".into(), some("live")), ("twitch:signed-out".into(), None)]), ..Default::default() };
        assert_eq!(q.group("twitch:raid:17"), some("events").as_ref());
        assert_eq!(q.group("twitch:live:someone"), some("live").as_ref());
        for id in ["twitch:signed-out", "timer:set:key:a", "preview:x:twitch:raid", ""] {
            assert_eq!(q.group(id), None, "{id}");
        }
    }
}
