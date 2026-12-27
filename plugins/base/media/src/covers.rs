//! Online cover lookup for tracks whose player gives no artwork (e.g. YouTube Music in Firefox).
//!
//! Searches iTunes, then Deezer (neither needs an account or key) and only accepts a result whose
//! title, and artist when known, really match the track. A wrong cover is worse than none, so
//! anything doubtful is rejected. Results are cached, misses included, so each song is looked up
//! once. Only the song title and artist are sent, and only when a track has no artwork of its own.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use regex::Regex;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use phosphor_sdk::PluginApi;

const GENERIC: &[&str] = &["youtube", "youtube music", "spotify", "soundcloud", "twitch", "netflix", "mozilla firefox", "firefox",
                           "chromium", "google chrome", "vlc media player", "new tab", "unknown", ""];
/// Players often send a new track's title first and its artwork a moment later. Wait this long,
/// then only search if the player still reports no art for the same track.
const GRACE: Duration = Duration::from_millis(2500);
const RETRY_MISS_AFTER: f64 = 3.0 * 24.0 * 3600.0;
const MAX_CACHE: usize = 400;

pub fn norm(s: &str) -> String {
    let s: String = s.nfkc().collect::<String>().to_lowercase();
    let noise = Regex::new(r"[\(\[【][^\)\]】]*(official|video|audio|lyric|mv|m/v|visuali[sz]er|hd|4k|remaster)[^\)\]】]*[\)\]】]").unwrap();
    let s = noise.replace_all(&s, " ");
    let s = Regex::new(r"\b(feat|ft)\.?\s").unwrap().replace_all(&s, " ");
    let s = Regex::new(r"[^\w\s]").unwrap().replace_all(&s, " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tokens(s: &str) -> HashSet<String> {
    norm(s).split(' ').filter(|t| !t.is_empty()).map(String::from).collect()
}

fn overlap(a: &str, b: &str) -> f64 {
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    ta.intersection(&tb).count() as f64 / ta.len() as f64
}

/// Whole words only: "home" is not in "homecoming".
fn within(x: &str, y: &str) -> bool {
    format!(" {y} ").contains(&format!(" {x} "))
}

pub fn title_matches(want: &str, got: &str) -> bool {
    let (w, g) = (norm(want), norm(got));
    if w.is_empty() || g.is_empty() {
        return false;
    }
    w == g || (w.chars().count() >= 4 && within(&w, &g)) || (g.chars().count() >= 4 && within(&g, &w)) || overlap(want, got) >= 0.75
}

fn artist_matches(want: &str, r: &Value) -> bool {
    if want.is_empty() {
        return true;
    }
    // The artist we have may really be a featured singer, so look in every name the result has.
    let hay = format!("{} {} {}", r["artist"].as_str().unwrap_or(""), r["title"].as_str().unwrap_or(""), r["album"].as_str().unwrap_or(""));
    norm(&hay).contains(&norm(want)) || overlap(want, &hay) >= 0.5
}

/// Long enough that an exact title match alone is trustworthy ("Home" is not, a 4-word title is).
fn distinctive(title: &str) -> bool {
    let t = norm(title);
    t.split(' ').count() >= 4 || t.chars().count() >= 18
}

fn pick(title: &str, artist: &str, results: &[Value]) -> Option<String> {
    for r in results {
        let art = r["art"].as_str().unwrap_or("");
        let got = r["title"].as_str().unwrap_or("");
        if art.is_empty() || !title_matches(title, got) {
            continue;
        }
        if artist_matches(artist, r) || (norm(title) == norm(got) && distinctive(title)) {
            return Some(art.to_string());
        }
    }
    None
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub struct CoverLookup {
    api: Arc<PluginApi>,
    pending: Mutex<HashSet<String>>,
    on_found: Arc<dyn Fn() + Send + Sync>,
}

impl CoverLookup {
    pub fn new(api: Arc<PluginApi>, on_found: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(CoverLookup { api, pending: Mutex::new(HashSet::new()), on_found })
    }

    fn key(title: &str, artist: &str) -> String {
        format!("{}|{}", norm(title), norm(artist))
    }

    /// Cover URL if known; otherwise start a lookup (once) and return None for now. `still_needed()`
    /// is asked again after a grace period: the lookup only goes ahead if the player still reports
    /// no artwork for this track by then.
    pub fn get(self: &Arc<Self>, title: &str, artist: &str, still_needed: Box<dyn Fn() -> bool + Send + Sync>) -> Option<String> {
        let n = norm(title);
        if GENERIC.contains(&n.as_str()) || n.chars().count() < 2 {
            return None;
        }
        let k = Self::key(title, artist);
        let hit = self.api.storage.get("covers")[&k].clone();
        if let Some(arr) = hit.as_array() {
            let url = arr.first().and_then(Value::as_str).unwrap_or("");
            let at = arr.get(1).and_then(Value::as_f64).unwrap_or(0.0);
            if !url.is_empty() {
                return Some(url.to_string());
            }
            if now() - at < RETRY_MISS_AFTER {
                return None;
            }
        }
        if self.pending.lock().insert(k.clone()) {
            let me = self.clone();
            let (title, artist) = (title.to_string(), artist.to_string());
            self.api.task(async move {
                me.lookup(k, title, artist, still_needed).await;
            });
        }
        None
    }

    async fn lookup(&self, k: String, title: String, artist: String, still_needed: Box<dyn Fn() -> bool + Send + Sync>) {
        tokio::time::sleep(GRACE).await;
        if !still_needed() {
            self.pending.lock().remove(&k); // the player reported art after all: nothing sent, nothing cached
            return;
        }
        let mut url = None;
        for source in ["itunes", "deezer"] {
            let r = tokio::time::timeout(Duration::from_secs(8), self.search(source, &title, &artist)).await;
            match r {
                Ok(Ok(Some(u))) => {
                    url = Some(u);
                    break;
                }
                Ok(Err(e)) => tracing::debug!("cover lookup via {source} failed: {e}"),
                _ => {}
            }
        }
        self.pending.lock().remove(&k);
        let mut covers = self.api.storage.get("covers");
        if !covers.is_object() {
            covers = json!({});
        }
        covers[&k] = json!([url.clone().unwrap_or_default(), now()]);
        let obj = covers.as_object_mut().unwrap();
        while obj.len() > MAX_CACHE {
            let first = obj.keys().next().cloned().unwrap();
            obj.shift_remove(&first);
        }
        self.api.storage.set("covers", covers);
        tracing::info!("cover for {title:?}: {}", if url.is_some() { "found" } else { "not found" });
        if url.is_some() {
            (self.on_found)();
        }
    }

    async fn search(&self, source: &str, title: &str, artist: &str) -> anyhow::Result<Option<String>> {
        let term = format!("{title} {artist}");
        let http = self.api.http();
        let results: Vec<Value> = if source == "itunes" {
            let d: Value = http.get("https://itunes.apple.com/search")
                .query(&[("term", term.trim()), ("media", "music"), ("entity", "song"), ("limit", "10")])
                .send().await?.error_for_status()?.json().await?;
            d["results"].as_array().into_iter().flatten().map(|r| json!({
                "title": r["trackName"], "artist": r["artistName"], "album": r["collectionName"],
                "art": r["artworkUrl100"].as_str().unwrap_or("").replace("100x100bb", "600x600bb"),
            })).collect()
        } else {
            let d: Value = http.get("https://api.deezer.com/search").query(&[("q", term.trim()), ("limit", "10")])
                .send().await?.error_for_status()?.json().await?;
            d["data"].as_array().into_iter().flatten().map(|r| json!({
                "title": r["title"], "artist": r["artist"]["name"], "album": r["album"]["title"], "art": r["album"]["cover_xl"],
            })).collect()
        };
        Ok(pick(title, artist, &results))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching() {
        assert!(title_matches("Get Lucky", "Get Lucky (feat. Pharrell Williams)"));
        assert!(!title_matches("Home", "Homecoming"));
        assert!(title_matches("Bohemian Rhapsody", "Bohemian Rhapsody - Remastered 2011"));
        let r = json!({"title": "Get Lucky", "artist": "Daft Punk", "album": "RAM", "art": "x"});
        assert_eq!(pick("Get Lucky", "Daft Punk", std::slice::from_ref(&r)), Some("x".into()));
        assert_eq!(pick("Get Lucky", "Someone Else", &[r]), None);
    }
}
