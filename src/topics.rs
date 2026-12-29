//! Values plugins share: one publishes "ytmusic/now", others follow it. The latest value is kept for
//! whoever follows later. Phosphor publishes a few itself ("phosphor/alerts", "phosphor/look", "phosphor/sounds").

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::process::Process;
use crate::App;

#[derive(Default)]
struct Topic {
    value: Value,
    followers: Vec<Arc<Process>>,
}

#[derive(Default)]
pub struct Topics(Mutex<HashMap<String, Topic>>);

fn owner(topic: &str) -> &str {
    topic.split('/').next().unwrap_or("")
}

impl Topics {
    pub fn publish(&self, _app: &Arc<App>, topic: &str, value: Value) {
        let mut all = self.0.lock();
        let t = all.entry(topic.into()).or_default();
        let msg = json!({"type": "topic", "topic": topic, "value": value});
        for f in &t.followers {
            f.send(&msg);
        }
        t.value = value;
    }

    pub fn follow(&self, app: &Arc<App>, who: &Arc<Process>, topic: &str) {
        let count = {
            let mut all = self.0.lock();
            let t = all.entry(topic.into()).or_default();
            if t.followers.iter().any(|f| Arc::ptr_eq(f, who)) {
                return;
            }
            t.followers.push(who.clone());
            if !t.value.is_null() {
                who.send(&json!({"type": "topic", "topic": topic, "value": t.value}));
            }
            t.followers.len()
        };
        tell_owner(app, topic, count);
    }

    pub fn unfollow(&self, app: &Arc<App>, who: &Arc<Process>, topic: &str) {
        let count = {
            let mut all = self.0.lock();
            let Some(t) = all.get_mut(topic) else { return };
            t.followers.retain(|f| !Arc::ptr_eq(f, who));
            t.followers.len()
        };
        tell_owner(app, topic, count);
    }

    /// A plugin that just started hears who already follows it.
    pub fn started(&self, who: &Arc<Process>) {
        for (topic, t) in self.0.lock().iter().filter(|(k, t)| owner(k) == who.id && !t.followers.is_empty()) {
            who.send(&followers(topic, t.followers.len()));
        }
    }

    /// A plugin stopped: it follows nothing any more, and what it shared is gone.
    pub fn stopped(&self, app: &Arc<App>, who: &Arc<Process>) {
        let mut left = vec![];
        self.0.lock().retain(|topic, t| {
            let n = t.followers.len();
            t.followers.retain(|f| !Arc::ptr_eq(f, who));
            if t.followers.len() != n {
                left.push((topic.clone(), t.followers.len()));
            }
            if owner(topic) == who.id && !t.value.is_null() {
                t.value = Value::Null;
                for f in &t.followers {
                    f.send(&json!({"type": "topic", "topic": topic, "value": null}));
                }
            }
            !t.followers.is_empty() || !t.value.is_null()
        });
        for (topic, n) in left {
            tell_owner(app, &topic, n);
        }
    }
}

fn followers(topic: &str, n: usize) -> Value {
    json!({"type": "followers", "topic": topic.split_once('/').map_or("", |t| t.1), "count": n})
}

fn tell_owner(app: &Arc<App>, topic: &str, n: usize) {
    if let Some(p) = app.plugins.running(owner(topic)) {
        p.send(&followers(topic, n));
    }
}
