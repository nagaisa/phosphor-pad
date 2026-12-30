//! Do Not Disturb: a key that keeps Discord and Twitch alerts off the decks while it's on. Each key chooses
//! what it hides. Several can be on at once; keys that hide the same things light up and turn off together.
//! What was hidden is waiting in Recent Alerts afterwards.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tokio::sync::watch;

use phosphor_sdk::{alerts, Action, PluginApi};

/// Kinds of alert it can hide, and how their ids start.
const KINDS: [(&str, &str); 5] = [("discord_dm", "discord:dm:"), ("discord_mention", "discord:mention:"), ("discord_server", "discord:server:"),
    ("twitch_live", "twitch:live:"), ("twitch_events", "twitch:")];
const SIGNED_OUT: &str = "twitch:signed-out"; // a warning, not a notification

/// What a key with these settings hides. Anything not set is as its field's default.
fn hides(s: &Value) -> HashSet<&'static str> {
    let on = |k: &str| s[k] != false;
    let mut out = HashSet::new();
    for (group, kinds) in [("discord", &KINDS[..3]), ("twitch", &KINDS[3..])] {
        if on(group) {
            out.extend(kinds.iter().map(|k| k.0).filter(|k| on(k)));
        }
    }
    if on("discord") {
        out.insert("desktop_discord");
    }
    if s["desktop"] == true {
        out.insert("desktop");
    }
    out
}

struct Dnd {
    api: Arc<PluginApi>,
    /// Keys that are on, with their settings then (a Multi Action's step has no key of its own to look at).
    on: Mutex<Map<String, Value>>,
    /// What's hidden now. (Phosphor shows everything again when this plugin stops.)
    hiding: Mutex<HashSet<&'static str>>,
    changed: watch::Sender<u64>,
}

impl Dnd {
    /// Hides what the keys that are on say now: their settings may have changed, or the key been deleted.
    fn apply(&self) {
        let all: HashSet<&'static str> = {
            let mut on = self.on.lock();
            if !on.is_empty() {
                let keys = self.api.keys_using("dnd");
                let before = on.len();
                on.retain(|id, s| match keys.iter().find(|(_, k)| k["id"] == id.as_str()) {
                    Some((_, k)) => { *s = k["settings"].clone(); true }
                    None => id.starts_with("step:"),
                });
                if on.len() != before {
                    self.api.storage.set("dnd", Value::Object(on.clone()));
                }
            }
            on.values().flat_map(hides).collect()
        };
        if std::mem::replace(&mut *self.hiding.lock(), all.clone()) == all {
            return;
        }
        // the notifications plugin follows this
        self.api.publish("dnd", json!({"desktop": all.contains("desktop"), "discord": all.contains("desktop_discord")}));
        let ids: Vec<(&str, Option<&str>)> = KINDS.iter().map(|(k, id)| (*id, all.contains(k).then_some(*k))).chain([(SIGNED_OUT, None)]).collect();
        alerts::hide(&self.api, if all.is_empty() { &[] } else { &ids });
    }

    /// On itself, or by another key that hides just the same.
    fn lit(&self, id: &str, settings: &Value) -> bool {
        let on = self.on.lock();
        on.contains_key(id) || on.values().any(|s| hides(s) == hides(settings))
    }

    /// `all`: turning off also ends keys that hide any of the same things, not just exactly the same.
    fn turn(&self, id: String, settings: &Value, to: bool, all: bool) {
        {
            let mut on = self.on.lock();
            if to {
                on.insert(id, settings.clone());
            } else {
                let mine = hides(settings);
                on.retain(|k, s| *k != id && hides(s) != mine && !(all && !hides(s).is_disjoint(&mine)));
            }
            self.api.storage.set("dnd", Value::Object(on.clone()));
        }
        self.apply();
        self.changed.send_modify(|n| *n += 1); // what's hidden may be the same, but which keys are lit isn't
    }
}

pub fn action(api: &Arc<PluginApi>) -> Action {
    let on = api.storage.get("dnd").as_object().cloned().unwrap_or_default();
    let dnd = Arc::new(Dnd { api: api.clone(), on: Mutex::new(on), hiding: Mutex::default(), changed: watch::channel(0).0 });
    let d = dnd.clone();
    api.task(async move {
        loop {
            d.apply();
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let toggle = |key: &str, label: &str, default: bool, only: Value| json!({"key": key, "label": label, "type": "toggle", "default": default, "only": only});
    let (discord, twitch) = (json!({"discord": [true]}), json!({"twitch": [true]}));
    let mut fields = vec![
        json!({"key": "mode", "label": "Do", "type": "select", "default": "toggle",
               "options": [{"value": "toggle", "label": "Toggle"}, {"value": "on", "label": "Turn on"}, {"value": "off", "label": "Turn off"}]}),
        toggle("discord", "Hide Discord", true, json!({})),
        toggle("discord_dm", "Discord: direct messages", true, discord.clone()),
        toggle("discord_mention", "Discord: mentions of you", true, discord.clone()),
        toggle("discord_server", "Discord: messages in chosen servers", true, discord),
        toggle("twitch", "Hide Twitch", true, json!({})),
        toggle("twitch_live", "Twitch: channels going live", true, twitch.clone()),
        toggle("twitch_events", "Twitch: follows, subs, raids and other events", true, twitch),
        toggle("desktop", "Hide other desktop notifications", false, json!({})),
    ];
    fields[1]["help"] = json!("Also keeps Discord's desktop notifications off the status line and the Last Notification key.");
    fields[8]["help"] = json!("From every app, on the status line and the Last Notification key. Your desktop still shows its own.");
    let d = dnd.clone();
    Action::new("dnd", "Do Not Disturb").icon("i:moon")
        .desc("While it's on, Discord and Twitch alerts stay off every deck, sounds included. Choose what it hides. They wait in Recent Alerts, and the key counts them. Timers, alarms and system warnings still show.")
        .fields(Value::Array(fields))
        .on_press(move |ctx| {
            let d = d.clone();
            async move {
                let to = match ctx.str("mode").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => !d.lit(&ctx.key_id, &ctx.settings),
                };
                let id = if ctx.quiet { format!("step:{}", ctx.key_id) } else { ctx.key_id.clone() };
                d.turn(id, &ctx.settings, to, ctx.str("mode") == "off");
                Ok(())
            }
        })
        .on_mount(move |ctx| {
            let d = dnd.clone();
            async move {
                d.apply(); // its settings may have just changed
                let mut rx = d.changed.subscribe();
                let mut all = ctx.plugin.follow("phosphor/alerts");
                loop {
                    let lit = d.lit(&ctx.key_id, &ctx.settings);
                    let counts = all.get()["hidden"].clone();
                    let n: u64 = hides(&ctx.settings).into_iter().filter_map(|k| counts[k].as_u64()).sum();
                    ctx.set(json!({"active": if lit { json!(true) } else { Value::Null },
                                   "sub": match (lit, n) { (false, _) => "OFF".to_string(), (true, 0) => "ON".into(), (true, n) => format!("{n} HIDDEN") }}));
                    tokio::select! {
                        r = rx.changed() => if r.is_err() { return Ok(()); },
                        _ = all.next() => {}
                    }
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_kind_can_be_left_out() {
        assert_eq!(hides(&json!({})).len(), 6);
        assert!(!hides(&json!({"discord_dm": false})).contains("discord_dm"));
        let only_twitch = hides(&json!({"discord": false, "discord_dm": true}));
        assert_eq!(only_twitch, HashSet::from(["twitch_live", "twitch_events"]));
        assert!(hides(&json!({"desktop": true})).contains("desktop"));
    }
}
