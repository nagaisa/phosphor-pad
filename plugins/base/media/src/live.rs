//! Live streams on Twitch: the streamer's name and profile picture, the stream's title and category,
//! viewers, and when it went live, for the Now Playing keys. Browsers only pass on the tab title.
//!
//! Asked of Twitch's public web API (the one twitch.tv itself uses), so it works without signing in to the
//! Twitch plugin. Only the channel name is sent. Answers are kept a minute (ten for channels that aren't live).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::PluginApi;

/// The web player's public client id (what twitch.tv sends; no account involved).
const WEB_CLIENT: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const FRESH_LIVE: Duration = Duration::from_secs(60);
const FRESH_OFFLINE: Duration = Duration::from_secs(600);

fn gql_url() -> String {
    std::env::var("PHOSPHOR_TWITCH_GQL").unwrap_or_else(|_| "https://gql.twitch.tv/gql".into())
}

/// Paths on twitch.tv that aren't channels.
const NOT_CHANNELS: &[&str] = &["directory", "videos", "settings", "search", "downloads", "subscriptions", "inventory", "wallet",
    "drops", "friends", "messages", "payments", "prime", "turbo", "jobs", "p", "store", "u", "user", "login", "signup", "following", "clip"];

/// The channel a Twitch tab is watching live: twitch.tv/<login>, its pop-out player or chat, or else the
/// "<name> - Twitch" tab title. None for videos, clips and Twitch's own pages.
pub fn twitch_login(url: &str, title: &str) -> Option<String> {
    let ok = |l: &str| (3..=25).contains(&l.len()) && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if let Ok(u) = url::Url::parse(url) {
        let host = u.host_str().unwrap_or("").to_lowercase();
        if host == "twitch.tv" || host.ends_with(".twitch.tv") {
            if host == "clips.twitch.tv" {
                return None;
            }
            if let Some((_, c)) = u.query_pairs().find(|(k, _)| k == "channel") {
                let login = c.to_lowercase();
                return ok(&login).then_some(login); // the embedded player
            }
            let segs: Vec<String> = u.path_segments().into_iter().flatten().filter(|s| !s.is_empty()).map(str::to_lowercase).collect();
            let login = match segs.as_slice() {
                [l] => l.clone(),
                [p, l, ..] if p == "popout" || p == "embed" => l.clone(),
                [l, rest] if rest == "chat" => l.clone(),
                _ => return None, // a video, clip, or one of Twitch's pages
            };
            return (ok(&login) && !NOT_CHANNELS.contains(&login.as_str())).then_some(login);
        }
        if !host.is_empty() {
            return None;
        }
    }
    // No address: "Name - Twitch" (the browser's tab title)
    let name = title.trim().strip_suffix("- Twitch").or_else(|| title.trim().strip_suffix("| Twitch"))?.trim();
    let login = name.to_lowercase();
    (ok(&login) && !NOT_CHANNELS.contains(&login.as_str())).then_some(login)
}

pub struct LiveLookup {
    api: Arc<PluginApi>,
    cache: Mutex<HashMap<String, (Value, Instant)>>,
    pending: Mutex<HashSet<String>>,
    on_found: Arc<dyn Fn() + Send + Sync>,
}

impl LiveLookup {
    pub fn new(api: Arc<PluginApi>, on_found: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(LiveLookup { api, cache: Mutex::default(), pending: Mutex::default(), on_found })
    }

    /// What's known about a channel (asking again in the background when it's getting old):
    /// {name, image, live, started (ms), viewers, title, game}. None until Twitch first answers.
    pub fn get(self: &Arc<Self>, login: &str) -> Option<Value> {
        let hit = self.cache.lock().get(login).cloned();
        let stale = hit.as_ref().is_none_or(|(v, at)| at.elapsed() > if v["live"] == true { FRESH_LIVE } else { FRESH_OFFLINE });
        if stale && self.pending.lock().insert(login.to_string()) {
            let (me, login) = (self.clone(), login.to_string());
            self.api.task(async move {
                let r = tokio::time::timeout(Duration::from_secs(8), me.fetch(&login)).await;
                me.pending.lock().remove(&login);
                match r {
                    Ok(Ok(v)) => {
                        let changed = me.cache.lock().insert(login.clone(), (v.clone(), Instant::now())).is_none_or(|(old, _)| old != v);
                        if changed {
                            (me.on_found)();
                        }
                    }
                    Ok(Err(e)) => tracing::debug!("twitch channel {login}: {e}"),
                    Err(_) => tracing::debug!("twitch channel {login}: no answer"),
                }
            });
        }
        hit.map(|(v, _)| v)
    }

    async fn fetch(&self, login: &str) -> anyhow::Result<Value> {
        let q = "query($l:String!){user(login:$l){displayName profileImageURL(width:300) stream{createdAt viewersCount title game{displayName}}}}";
        let d: Value = self.api.http().post(gql_url()).header("Client-Id", WEB_CLIENT)
            .json(&json!({"query": q, "variables": {"l": login}}))
            .send().await?.error_for_status()?.json().await?;
        Ok(parse(&d["data"]["user"]))
    }
}

fn parse(u: &Value) -> Value {
    if !u.is_object() {
        return json!({"live": false, "missing": true});
    }
    let st = &u["stream"];
    let started = st["createdAt"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis());
    json!({
        "name": u["displayName"],
        "image": u["profileImageURL"],
        "live": st.is_object(),
        "started": started,
        "viewers": st["viewersCount"],
        "title": st["title"],
        "game": st["game"]["displayName"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins() {
        assert_eq!(twitch_login("https://www.twitch.tv/SomeStreamer", ""), Some("somestreamer".into()));
        assert_eq!(twitch_login("https://player.twitch.tv/?channel=Abc_123&parent=x", ""), Some("abc_123".into()));
        assert_eq!(twitch_login("https://www.twitch.tv/popout/abc_123/chat", ""), Some("abc_123".into()));
        assert_eq!(twitch_login("https://www.twitch.tv/abc_123/chat", ""), Some("abc_123".into()));
        assert_eq!(twitch_login("https://www.twitch.tv/videos/123456", ""), None);
        assert_eq!(twitch_login("https://www.twitch.tv/someone/clip/Funny", ""), None);
        assert_eq!(twitch_login("https://www.twitch.tv/directory/all", ""), None);
        assert_eq!(twitch_login("https://clips.twitch.tv/Funny", ""), None);
        assert_eq!(twitch_login("https://www.youtube.com/watch?v=x", "abc - Twitch"), None);
        assert_eq!(twitch_login("", "SomeStreamer - Twitch"), Some("somestreamer".into()));
        assert_eq!(twitch_login("", "A song"), None);
    }

    #[test]
    fn answers() {
        let live = parse(&json!({"displayName": "Name", "profileImageURL": "https://x/p.png",
            "stream": {"createdAt": "2026-12-26T17:00:00Z", "viewersCount": 12, "title": "Hi", "game": {"displayName": "Chess"}}}));
        assert_eq!(live["live"], true);
        assert_eq!(live["started"], 1798304400000i64);
        assert_eq!(live["game"], "Chess");
        let off = parse(&json!({"displayName": "Name", "profileImageURL": "https://x/p.png", "stream": null}));
        assert_eq!(off["live"], false);
        assert_eq!(off["image"], "https://x/p.png");
        assert_eq!(parse(&Value::Null)["missing"], true);
    }
}
