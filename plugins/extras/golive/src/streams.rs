//! What the OBS and Twitch plugins say about the stream.

use std::sync::{Arc, OnceLock};

use phosphor_sdk::{json, Follow, PluginApi, Value};

static NOW: OnceLock<(Follow, Follow)> = OnceLock::new();

pub fn follow(api: &Arc<PluginApi>) {
    let _ = NOW.set((api.follow("obs/state"), api.follow("twitch/stream")));
}

fn twitch() -> Value {
    NOW.get().map(|n| n.1.get()).unwrap_or_default()
}

/// Whether Phosphor is connected to OBS, and whether OBS is streaming.
pub fn obs() -> (bool, bool) {
    let o = NOW.get().map(|n| n.0.get()).unwrap_or_default();
    (o["connected"] == true, o["streaming"] == true)
}

/// Whether Twitch shows you live (None before Twitch has been asked).
pub fn live() -> Option<bool> {
    twitch()["live"].as_bool()
}

/// The stream's title and category.
pub fn info() -> (String, String) {
    let t = twitch();
    (t["title"].as_str().unwrap_or("").into(), t["category"].as_str().unwrap_or("").into())
}

/// Your Twitch login ("" when not signed in).
pub fn login() -> String {
    twitch()["login"].as_str().unwrap_or("").into()
}

/// Ask Twitch about the stream again now.
pub fn check_soon(api: &PluginApi) {
    api.send(json!({"type": "fetch", "id": 0, "plugin": "twitch", "path": "check", "query": {}}));
}
