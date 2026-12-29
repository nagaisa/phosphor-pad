//! Lyrics for the playing song from LRCLIB (free, no account). Only the title and artist are sent,
//! and only while a Lyrics key is on the deck.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use regex::Regex;
use serde_json::{json, Value};

use phosphor_sdk::PluginApi;

enum Entry {
    Loading,
    Ready(Value), // {status: "synced" | "plain" | "instrumental" | "none", lines: [[seconds, text]] | [text]}
    Failed(Instant),
}

pub struct Lyrics {
    api: Arc<PluginApi>,
    cache: Mutex<HashMap<String, Entry>>,
    done: Arc<dyn Fn() + Send + Sync>,
}

/// "[01:02.50]Words" lines → [[62.5, "Words"], …], in order. One line may carry several times.
fn parse_lrc(text: &str) -> Vec<(f64, String)> {
    let stamp = Regex::new(r"^\s*\[(\d+):(\d+(?:[.:]\d+)?)\]").unwrap();
    let mut out = vec![];
    for line in text.lines() {
        let (mut rest, mut times) = (line, vec![]);
        while let Some(c) = stamp.captures(rest) {
            let secs: f64 = c[2].replace(':', ".").parse().unwrap_or(0.0);
            times.push(c[1].parse::<f64>().unwrap_or(0.0) * 60.0 + secs);
            rest = &rest[c[0].len()..];
        }
        out.extend(times.into_iter().map(|t| (t, rest.trim().to_string())));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// Letters and digits only, without "(feat. …)", "[Official Video]" or "- Remastered 2011".
fn plain_name(s: &str) -> String {
    let s = Regex::new(r"(?i)\s*[\(\[][^\)\]]*[\)\]]|\s+-\s+(\d{4}\s+)?(remaster|live|single|radio|mono|stereo).*$|\s+(feat|ft)\.?\s.*$").unwrap().replace_all(s, "").to_string();
    s.trim().to_string()
}
pub fn norm(s: &str) -> String {
    plain_name(s).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The artists in "A, B & C feat. D", for comparing.
fn artists(s: &str) -> Vec<String> {
    Regex::new(r"(?i)[,;&/]|\s(?:feat|ft|featuring|with|x|and)\.?\s").unwrap().split(s)
        .map(|a| norm(a.trim().trim_start_matches("The ").trim_start_matches("the "))).filter(|a| !a.is_empty()).collect()
}

/// The best search result: the same song, of about the same length, with timed lines if possible.
fn choose<'a>(found: &'a [Value], title: &str, artist: &str, length: f64) -> Option<&'a Value> {
    let (t, a) = (norm(title), artists(artist));
    found.iter().filter(|r| {
        let (rt, ra) = (norm(r["trackName"].as_str().unwrap_or("")), artists(r["artistName"].as_str().unwrap_or("")));
        let off = (r["duration"].as_f64().unwrap_or(0.0) - length).abs();
        let artist_ok = if a.is_empty() { length > 0.0 && off <= 3.0 } else { ra.iter().any(|x| a.contains(x)) };
        !t.is_empty() && rt == t && artist_ok
    }).min_by_key(|r| {
        let off = if length > 0.0 { (r["duration"].as_f64().unwrap_or(0.0) - length).abs() } else { 0.0 };
        let synced = r["syncedLyrics"].as_str().is_some_and(|s| !s.is_empty());
        (off > 8.0, !synced, (off * 10.0) as i64) // another edit's timing would drift
    })
}

/// By title alone, whoever sings it (covers, a station's own artist names): one that has words, the closest in length.
fn choose_by_title<'a>(found: &'a [Value], title: &str, length: f64) -> Option<&'a Value> {
    let t = norm(title);
    let has = |r: &Value, k: &str| r[k].as_str().is_some_and(|s| !s.trim().is_empty());
    found.iter().filter(|r| !t.is_empty() && norm(r["trackName"].as_str().unwrap_or("")) == t && (has(r, "syncedLyrics") || has(r, "plainLyrics")))
        .min_by_key(|r| {
            let off = if length > 0.0 { (r["duration"].as_f64().unwrap_or(0.0) - length).abs() } else { 0.0 };
            (off > 8.0, !has(r, "syncedLyrics"), (off * 10.0) as i64)
        })
}

fn shape(r: Option<&Value>, length: f64) -> Value {
    let Some(r) = r else { return json!({"status": "none", "lines": []}) };
    let text = |k: &str| r[k].as_str().filter(|s| !s.trim().is_empty());
    let fits = length <= 0.0 || (r["duration"].as_f64().unwrap_or(length) - length).abs() <= 8.0;
    if let Some(lines) = text("syncedLyrics").map(parse_lrc).filter(|l| !l.is_empty() && fits) {
        return json!({"status": "synced", "lines": lines});
    }
    if let Some(t) = text("plainLyrics") {
        return json!({"status": "plain", "lines": t.lines().map(str::trim).collect::<Vec<_>>(), "length": r["duration"]});
    }
    json!({"status": if r["instrumental"] == true { "instrumental" } else { "none" }, "lines": []})
}

impl Lyrics {
    pub fn new(api: Arc<PluginApi>, done: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Lyrics { api, cache: Mutex::default(), done })
    }

    async fn fetch(&self, title: &str, artist: &str, length: f64) -> anyhow::Result<Value> {
        let first = artist.split([',', '&', ';']).next().unwrap_or("").trim().to_string();
        let mut tries = vec![(title.to_string(), artist.to_string()), (plain_name(title), first)];
        tries.dedup();
        for (t, a) in tries {
            let found = self.search(&t, &a).await?;
            if let Some(v) = choose(&found, &t, &a, length).map(|r| shape(Some(r), length)).filter(|v| v["status"] != "none") {
                return Ok(v);
            }
        }
        // nothing for this artist: the title alone (without an artist, that's what was just tried)
        if !artist.trim().is_empty() {
            let mut titles = vec![title.to_string(), plain_name(title)];
            titles.dedup();
            for t in titles.into_iter().filter(|t| !t.is_empty()) {
                let found = self.search(&t, "").await?;
                if let Some(r) = choose_by_title(&found, &t, length) {
                    return Ok(shape(Some(r), length));
                }
            }
        }
        Ok(shape(None, 0.0))
    }

    async fn search(&self, title: &str, artist: &str) -> anyhow::Result<Vec<Value>> {
        let mut q = vec![("track_name", title)];
        if !artist.is_empty() {
            q.push(("artist_name", artist));
        }
        Ok(self.api.http().get(format!("{}/api/search", std::env::var("PHOSPHOR_LRCLIB").unwrap_or_else(|_| "https://lrclib.net".into()))).query(&q).timeout(Duration::from_secs(15)).send().await?.error_for_status()?.json().await?)
    }

    /// Timed words that came with the song (from a radio station): {id, status} for them. None if they aren't timed.
    pub fn given(&self, lrc: &str) -> Option<Value> {
        let mut h = DefaultHasher::new();
        lrc.hash(&mut h);
        let id = format!("s{:016x}", h.finish());
        let mut cache = self.cache.lock();
        if !cache.contains_key(&id) {
            let lines = parse_lrc(lrc);
            if lines.is_empty() {
                return None;
            }
            cache.insert(id.clone(), Entry::Ready(json!({"status": "synced", "lines": lines})));
        }
        Some(json!({"id": id, "status": "synced"}))
    }

    /// {id, status} for a song, looking it up in the background the first time.
    pub fn get(self: &Arc<Self>, title: &str, artist: &str, length: f64) -> Value {
        let mut h = DefaultHasher::new();
        (title, artist, length.round() as i64).hash(&mut h); // browsers may report the length a moment later: look again then
        let id = format!("{:016x}", h.finish());
        let mut cache = self.cache.lock();
        match cache.get(&id) {
            Some(Entry::Ready(v)) => return json!({"id": id, "status": v["status"]}),
            Some(Entry::Loading) => return json!({"id": id, "status": "loading"}),
            Some(Entry::Failed(at)) if at.elapsed() < Duration::from_secs(60) => return json!({"id": id, "status": "offline"}),
            _ => {}
        }
        if cache.len() > 200 {
            cache.retain(|_, e| matches!(e, Entry::Loading));
        }
        cache.insert(id.clone(), Entry::Loading);
        drop(cache);
        let (me, key, title, artist) = (self.clone(), id.clone(), title.to_string(), artist.to_string());
        self.api.task(async move {
            let entry = match me.fetch(&title, &artist, length).await {
                Ok(v) => Entry::Ready(v),
                Err(e) => {
                    tracing::info!("lyrics: {e:#}");
                    Entry::Failed(Instant::now())
                }
            };
            me.cache.lock().insert(key, entry);
            (me.done)();
        });
        json!({"id": id, "status": "loading"})
    }

    pub fn lines(&self, id: &str) -> Option<Value> {
        match self.cache.lock().get(id) {
            Some(Entry::Ready(v)) => Some(v.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_timed_lines() {
        let l = parse_lrc("[ar:Someone]\n[00:10.50]One\n[01:02.00][00:05.00] Twice \n[00:12.00]");
        assert_eq!(l, [(5.0, "Twice".into()), (10.5, "One".into()), (12.0, "".into()), (62.0, "Twice".into())]);
    }
    #[test]
    fn chooses_the_same_song() {
        let r = |t: &str, a: &str, d: f64, s: &str| json!({"trackName": t, "artistName": a, "duration": d, "syncedLyrics": s});
        let found = [r("Song", "Other Band", 200.0, "x"), r("Song (Live)", "Band", 260.0, "x"), r("Song", "Band", 201.0, ""), r("Song", "Band", 203.0, "x")];
        assert_eq!(choose(&found, "Song - 2011 Remaster", "Band", 200.0).unwrap()["duration"], 203.0);
        assert!(choose(&found, "Song", "Nobody", 200.0).is_none());
        assert!(choose(&found, "Song", "", 0.0).is_none()); // no artist and no length: too much of a guess
    }
    #[test]
    fn falls_back_to_the_title() {
        let r = |t: &str, a: &str, d: f64, s: &str| json!({"trackName": t, "artistName": a, "duration": d, "syncedLyrics": s});
        let found = [r("Song", "A", 200.0, ""), r("Other Song", "B", 200.0, "x"), r("Song", "C", 260.0, "x"), r("Song", "D", 203.0, "x")];
        assert!(choose(&found, "Song", "Cover Singer", 200.0).is_none());
        assert_eq!(choose_by_title(&found, "Song (Cover)", 200.0).unwrap()["artistName"], "D");
        assert_eq!(choose_by_title(&found, "Song", 0.0).unwrap()["artistName"], "C"); // radio: no length to go by
        assert!(choose_by_title(&found, "Songs", 200.0).is_none());
    }
}
