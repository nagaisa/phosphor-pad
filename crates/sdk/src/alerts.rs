//! Alerts over the deck, on every device.
//!
//! An alert stays until its cause clears it or someone dismisses it on any device. A dismissed
//! warning stays quiet until the problem has gone away and come back.

use std::collections::{BTreeMap, BTreeSet};

use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};

use crate::PluginApi;

/// A button on an alert that runs an action, e.g. "Open" a channel that went live. Pressing it also
/// dismisses the alert.
#[derive(Clone, Debug)]
pub struct Button {
    pub label: String,
    /// The action to run ("twitch.channel") and its settings
    pub action: String,
    pub settings: Value,
}

impl Button {
    pub fn new(label: &str, action: &str, settings: Value) -> Self {
        Button { label: label.into(), action: action.into(), settings }
    }
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Button::new(v["label"].as_str()?, v["action"].as_str()?, v["settings"].clone()))
    }
    fn to_json(&self) -> Value {
        json!({"label": self.label, "action": self.action, "settings": self.settings})
    }
}

#[derive(Default)]
pub struct Alert<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub detail: &'a str,
    /// The big readout, e.g. "96°"
    pub value: &'a str,
    /// "warn" (hazard colours) or "done" (the deck's own colour)
    pub level: &'a str,
    /// How it looks: one of LOOKS or a theme pack's (anything unknown shows full screen).
    pub style: &'a str,
    /// A picture for it, e.g. a channel's (https only)
    pub image: &'a str,
    /// A sound to play on the decks when it comes up (uploaded, "/uploads/…", or Phosphor's own, "/sounds/alarm.mp3"), at this volume (0–100).
    pub sound: &'a str,
    pub volume: u8,
    /// Play the sound over and over until the alert is dismissed or cleared.
    pub repeat: bool,
    /// Buttons beside Dismiss
    pub buttons: Vec<Button>,
}

impl Alert<'_> {
    fn to_json(&self) -> Value {
        json!({"id": self.id, "title": self.title, "detail": self.detail, "value": self.value, "level": self.level, "style": self.style,
               "image": self.image, "sound": self.sound, "volume": self.volume, "repeat": self.repeat,
               "buttons": self.buttons.iter().map(Button::to_json).collect::<Vec<_>>()})
    }
}

/// Put an alert up, or change one that is up (by id).
pub fn raise(api: &PluginApi, a: Alert) {
    api.raised.lock().insert(a.id.into());
    api.send(json!({"type": "alert", "alert": a.to_json()}));
}

/// The cause is gone.
pub fn clear(api: &PluginApi, id: &str) {
    api.raised.lock().remove(id);
    api.send(json!({"type": "alert-clear", "id": id}));
}

/// This plugin raised it and it hasn't been cleared. A dismissed warning still counts; something
/// finished ("done") that was dismissed doesn't.
pub fn raised(api: &PluginApi, id: &str) -> bool {
    api.raised.lock().contains(id)
}

/// Dismiss every alert, as if someone tapped them away.
pub fn dismiss_all(api: &PluginApi) {
    api.send(json!({"type": "alert-dismiss"}));
}

/// Keep alerts off the decks from now on, whichever plugin raises them, instead of what was hidden before
/// (nothing: show all again). Each is the start of an id and the group it's counted in, or None to show
/// those after all; the longest that fits decides. Held back ones are in Recent Alerts once they're no longer
/// hidden. "phosphor/alerts" has how many of each group were hidden.
pub fn hide(api: &PluginApi, ids: &[(&str, Option<&str>)]) {
    api.send(json!({"type": "alert-hide", "ids": ids.iter().map(|(k, g)| (k.to_string(), json!(g))).collect::<serde_json::Map<_, _>>()}));
}

/// The looks every Phosphor has, with their label in settings and how much of the screen they take:
/// 1 a strip along the top, 2 a corner or the edges (the deck stays usable), 3 the whole screen.
/// Theme packs add more (docs/THEMEPACKS.md). Every alert can use any of them. web/js/alerts.js draws
/// these. "look" is worked out on each deck from the look on screen.
pub const LOOKS: &[(&str, &str, u8)] = &[
    ("banner", "Banner across the top", 1),
    ("ticker", "Ticker: scrolls along the top", 1),
    ("notify", "Notification: drops in from the top, like on a phone", 1),
    ("card", "Pop-up card in the corner", 2),
    ("spotlight", "Full screen: spotlight, with the picture", 3),
    ("full", "Full screen: striped alarm", 3),
    ("terminal", "Terminal: typed out on a cleared screen", 3),
    ("look", "Match the look: a full-screen look that suits each screen", 3),
];

/// How much of the screen each look takes, theme packs' included, as Phosphor says.
static SIZES: RwLock<BTreeMap<String, u8>> = RwLock::new(BTreeMap::new());

pub(crate) fn set_sizes(v: &Value) {
    if let Some(o) = v.as_object() {
        *SIZES.write() = o.iter().map(|(k, n)| (k.clone(), n.as_u64().unwrap_or(3) as u8)).collect();
    }
}

/// A style from settings, or None for "off", "none" or nothing. One whose theme pack is gone still
/// counts: the alert then shows full screen instead of not at all.
pub fn style(s: Option<&str>) -> Option<&'static str> {
    static KNOWN: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let s = s.filter(|s| !matches!(*s, "" | "off" | "none") && s.len() <= 30 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))?;
    let mut known = KNOWN.lock();
    if let Some(k) = known.get(s) {
        return Some(k);
    }
    let k: &'static str = Box::leak(s.into()); // each name once: there are only a few dozen
    known.insert(k);
    Some(k)
}

/// How much of the screen a look takes (0 for none): full screen beats a corner beats a strip.
pub fn rank(s: &str) -> u8 {
    match s {
        "" | "off" | "none" => 0,
        _ => SIZES.read().get(s).copied().or_else(|| LOOKS.iter().find(|l| l.0 == s).map(|l| l.2)).unwrap_or(3),
    }
}

/// Every look's value, e.g. for a field shown only when an alert is on. Phosphor puts in the ones there are.
pub fn names() -> Vec<&'static str> {
    vec!["@alert-looks"]
}

/// Options for a "Show as" select: `first` (e.g. "off") and then every look, which Phosphor puts in.
pub fn options(first: &[(&str, &str)]) -> Value {
    Value::Array(first.iter().map(|(v, l)| json!({"value": v, "label": l})).chain([json!("@alert-looks")]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn knows_the_looks() {
        assert_eq!(style(Some("card")), Some("card"));
        assert_eq!(style(Some("off")), None);
        assert_eq!(style(None), None);
        assert_eq!(style(Some("from-a-pack")), Some("from-a-pack"));
        assert!(rank("full") > rank("card") && rank("card") > rank("banner") && rank("off") == 0 && rank("from-a-pack") == 3);
        set_sizes(&json!({"from-a-pack": 1}));
        assert_eq!(rank("from-a-pack"), 1);
        assert_eq!(options(&[("off", "No alerts")]), json!([{"value": "off", "label": "No alerts"}, "@alert-looks"]));
    }
}
