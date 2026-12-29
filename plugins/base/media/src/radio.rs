//! What a radio station itself says is on: when the song started, how long it is, and its timed words.
//! Players only pass on the title, and the position counts from when you tuned in.
//!
//! Works with stations run on AzuraCast (common for small stations), which publish this at /api/nowplaying.
//! Asked only while live radio plays, and then only when the song changes.
//!
//! Which site that is: from the stream's address when the player gives it (VLC, mpv), or else by the station's name in
//! radio-browser.info, a free public directory. Only that name is sent.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Value;

use super::delay::Streams;
use super::lyrics::norm;
use phosphor_sdk::PluginApi;

const TRIES: u32 = 6;
const BETWEEN: Duration = Duration::from_secs(6); // the station's page and the player don't change at the same moment
const GIVE_UP: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    station: String,
    title: String,
    /// When it started, in seconds since 1970, and how long it is.
    pub started: f64,
    pub length: f64,
    pub lyrics: Option<String>,
    /// The station's public streams, if any.
    pub streams: Option<Streams>,
}

#[derive(Default)]
struct Site {
    songs: Vec<Song>,
    asking: bool,
    /// Asked at least twice for the title that's wanted: it may well not be this station.
    doubtful: bool,
    /// The title being looked for, and when that was last given up on.
    wanted: String,
    gave_up: Option<(String, Instant)>,
}

pub struct RadioLookup {
    api: Arc<PluginApi>,
    sites: Mutex<HashMap<String, Site>>,
    /// Station name → its sites from the directory, and until when to go by that. None: being looked up.
    found: Mutex<HashMap<String, Option<(Vec<String>, Instant)>>>,
    on_found: Arc<dyn Fn() + Send + Sync>,
}

fn directory() -> String {
    std::env::var("PHOSPHOR_RADIO_DIRECTORY").unwrap_or_else(|_| "https://all.api.radio-browser.info".into())
}

/// What to look a station up by: its name, and that without "Station", "Radio" and the like around it.
fn queries(station: &str) -> Vec<String> {
    let extra = |w: &str| ["station", "radio", "fm", "live", "stream", "the", "online", "-", "|"].contains(&w.to_lowercase().as_str());
    let full: Vec<&str> = station.split_whitespace().collect();
    let mut words = full.as_slice();
    while let [rest @ .., last] = words && extra(last) {
        words = rest;
    }
    while let [first, rest @ ..] = words && extra(first) {
        words = rest;
    }
    let mut out = vec![full.join(" "), words.join(" ")];
    out.dedup();
    out.retain(|q| q.chars().filter(|c| c.is_alphanumeric()).count() >= 3); // shorter would find anything
    out
}

/// The sites of the stations a search found, best name first. Three at most: they're asked what's on.
fn sites_in(found: &Value, query: &str) -> Vec<String> {
    let q = norm(query);
    let mut all: Vec<(bool, String)> = found.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|s| {
        let site = ["url_resolved", "url"].iter().find_map(|k| site_of(s[*k].as_str()?))?;
        Some((norm(s["name"].as_str().unwrap_or("")) != q, site))
    }).collect();
    all.sort_by_key(|s| s.0);
    let mut out: Vec<String> = vec![];
    for (_, s) in all {
        if !out.contains(&s) && out.len() < 3 {
            out.push(s);
        }
    }
    out
}

/// The site of a stream address like https://radio.example/listen/station/radio.mp3 (AzuraCast's own form).
fn site_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let first = u.path_segments()?.next()?;
    matches!(first, "listen" | "hls" | "public").then(|| u.origin().ascii_serialization())
}

fn web(v: &Value) -> Option<String> {
    v.as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(String::from)
}

fn parse(d: &Value) -> Vec<Song> {
    d.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|s| {
        let n = &s["now_playing"];
        let mounts = s["station"]["mounts"].as_array().into_iter().flatten().filter(|m| m["url"].is_string());
        let plain = mounts.min_by_key(|m| m["bitrate"].as_u64().unwrap_or(999)).map(|m| &m["url"]).unwrap_or(&s["station"]["listen_url"]);
        let started = n["played_at"].as_f64().filter(|t| *t > 0.0)?;
        Some(Song {
            station: s["station"]["name"].as_str().unwrap_or("").into(),
            title: n["song"]["title"].as_str().filter(|t| !t.trim().is_empty())?.into(),
            started,
            length: n["duration"].as_f64().unwrap_or(0.0),
            lyrics: n["song"]["lyrics"].as_str().filter(|l| !l.trim().is_empty()).map(String::from),
            streams: web(plain).map(|plain| Streams { plain, hls: web(&s["station"]["hls_url"]), hls_first: s["station"]["hls_is_default"] == true }),
        })
    }).collect()
}

/// The station's song with this title that was on at `now`, not one that ended a while before (`grace` seconds).
fn find<'a>(songs: &'a [Song], title: &str, station: &str, now: f64, grace: f64) -> Option<&'a Song> {
    let t = norm(title);
    let on = |s: &&Song| !t.is_empty() && norm(&s.title) == t && (s.length <= 0.0 || now < s.started + s.length + grace);
    songs.iter().filter(on).max_by(|a, b| (a.station == station).cmp(&(b.station == station)).then(a.started.total_cmp(&b.started)))
}
const ON_NOW: f64 = 45.0;
const JUST_WAS: f64 = 600.0; // the player still says so: good enough until the station has news

impl RadioLookup {
    pub fn new(api: Arc<PluginApi>, on_found: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(RadioLookup { api, sites: Mutex::default(), found: Mutex::default(), on_found })
    }

    /// What the station says about this song. `url` is the stream's address if the player gives it, `station` its name.
    /// None until it answers, or when no known station is playing it.
    /// `now` is when the player last said so.
    pub fn get(self: &Arc<Self>, title: &str, station: &str, url: &str, now: f64) -> Option<Song> {
        if self.api.settings()["radio_lookup"] == false {
            return None;
        }
        let names = match site_of(url) {
            Some(s) => vec![s],
            None => self.sites_for(station),
        };
        let mut sites = self.sites.lock();
        // (any site that has it on: players may show another station name for a moment)
        if let Some(s) = sites.values().find_map(|s| find(&s.songs, title, station, now, ON_NOW)) {
            return Some(s.clone());
        }
        let was = names.iter().find_map(|n| sites.get(n).and_then(|s| find(&s.songs, title, station, now, JUST_WAS)).cloned());
        for n in names {
            let site = sites.entry(n.clone()).or_default();
            if site.wanted != title {
                site.wanted = title.to_string();
                site.doubtful = false;
            }
            if site.asking || site.gave_up.as_ref().is_some_and(|(t, at)| t == title && at.elapsed() < GIVE_UP) {
                continue;
            }
            site.asking = true;
            let (me, station) = (self.clone(), station.to_string());
            self.api.task(async move { me.ask(n, station).await });
        }
        was
    }

    /// The sites a station by this name may be on. Looks it up in the background the first time.
    fn sites_for(self: &Arc<Self>, station: &str) -> Vec<String> {
        if queries(station).is_empty() {
            return vec![];
        }
        let mut found = self.found.lock();
        match found.get(station) {
            Some(None) => return vec![],
            Some(Some((sites, until))) if Instant::now() < *until => return sites.clone(),
            _ => {}
        }
        found.insert(station.to_string(), None);
        drop(found);
        let (me, station) = (self.clone(), station.to_string());
        self.api.task(async move {
            let r = me.search(&station).await;
            let hours = |h: u64| Duration::from_secs(h * 3600);
            let (sites, good_for) = match r {
                Ok(s) if s.is_empty() => (s, hours(6)),
                Ok(s) => (s, hours(72)),
                Err(e) => {
                    tracing::debug!("radio directory: {e:#}");
                    (vec![], GIVE_UP)
                }
            };
            tracing::debug!("radio station {station}: {sites:?}");
            me.found.lock().insert(station, Some((sites, Instant::now() + good_for)));
            (me.on_found)();
        });
        vec![]
    }

    async fn search(&self, station: &str) -> anyhow::Result<Vec<String>> {
        for q in queries(station) {
            let found: Value = self.api.http().get(format!("{}/json/stations/search", directory())).query(&[("name", q.as_str()), ("limit", "50"), ("hidebroken", "true"), ("order", "clickcount"), ("reverse", "true")])
                .timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json().await?;
            let sites = sites_in(&found, &q);
            if !sites.is_empty() {
                return Ok(sites);
            }
        }
        Ok(vec![])
    }

    /// What was already found for this song, without asking.
    pub fn known(&self, title: &str, station: &str, now: f64) -> Option<Song> {
        self.sites.lock().values().find_map(|s| find(&s.songs, title, station, now, JUST_WAS).cloned())
    }
    /// A station was just asked about this song and may still know it.
    pub fn pending(&self, title: &str) -> bool {
        self.found.lock().values().any(Option::is_none) || self.sites.lock().values().any(|s| s.asking && !s.doubtful && s.wanted == title)
    }

    /// Asks until the station has the song that's wanted (which may change meanwhile), or a few times.
    async fn ask(self: Arc<Self>, name: String, station: String) {
        let (mut i, mut wanted) = (0, String::new());
        while i < TRIES {
            if i > 0 {
                tokio::time::sleep(BETWEEN).await;
            }
            i += 1;
            let doubt = {
                let mut sites = self.sites.lock();
                let site = sites.entry(name.clone()).or_default();
                if site.wanted != wanted {
                    (i, wanted) = (1, site.wanted.clone()); // another song meanwhile: start over
                }
                i == 2 && !std::mem::replace(&mut site.doubtful, true)
            };
            if doubt {
                (self.on_found)(); // others may look for its words now
            }
            let songs = match self.fetch(&name).await {
                Ok(s) => s,
                Err(e) => {
                    tracing::debug!("radio station {name}: {e:#}");
                    continue;
                }
            };
            let mut sites = self.sites.lock();
            let site = sites.entry(name.clone()).or_default();
            // keep the ones before: paused, the player stays on one that's over
            site.songs.retain(|s| !songs.iter().any(|n| n.station == s.station && n.started == s.started));
            site.songs.extend(songs);
            let extra = site.songs.len().saturating_sub(40);
            site.songs.drain(..extra);
            if find(&site.songs, &site.wanted, &station, super::mpris::now(), ON_NOW).is_some() {
                site.asking = false;
                drop(sites);
                (self.on_found)();
                return;
            }
        }
        let mut sites = self.sites.lock();
        let site = sites.entry(name).or_default();
        site.asking = false;
        site.gave_up = Some((site.wanted.clone(), Instant::now()));
    }

    async fn fetch(&self, name: &str) -> anyhow::Result<Vec<Song>> {
        let d: Value = self.api.http().get(format!("{name}/api/nowplaying")).timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json().await?;
        Ok(parse(&d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn finds_the_song() {
        let st = |name: &str, title: &str, at: i64| json!({"station": {"name": name}, "now_playing": {"played_at": at, "duration": 200, "song": {"title": title, "lyrics": "[00:01.00]La"}}});
        let songs = parse(&json!([st("One", "Song (Cover)", 1000), st("Two", "Song", 1100), st("Three", "Other", 1100)]));
        assert_eq!(find(&songs, "Song", "Two", 1150.0, ON_NOW).unwrap().started, 1100.0);
        assert_eq!(find(&songs, "Song", "One", 1150.0, ON_NOW).unwrap().started, 1000.0);
        assert!(find(&songs, "Song", "One", 1400.0, ON_NOW).is_none()); // that was the last time it was on
        assert!(find(&songs, "Nothing", "One", 1150.0, ON_NOW).is_none());
        assert!(parse(&json!({"error": 1})).is_empty());
    }
    #[test]
    fn looks_stations_up() {
        assert_eq!(queries("Wave 21 Station"), ["Wave 21 Station", "Wave 21"]);
        assert_eq!(queries("Radio Paradise"), ["Radio Paradise", "Paradise"]);
        assert_eq!(queries("Lofi"), ["Lofi"]);
        assert!(queries("").is_empty() && queries("FM").is_empty());
        let s = |name: &str, url: &str| json!({"name": name, "url_resolved": url});
        let found = json!([s("Wave 21 Fans", "https://b.example/listen/x/radio.mp3"), s("Wave 21", "https://a.example/listen/n/radio.mp3"),
            s("Wave 21 HD", "https://a.example/listen/n/hd.mp3"), s("Wave 21", "https://other.example/stream")]);
        assert_eq!(sites_in(&found, "Wave 21"), ["https://a.example", "https://b.example"]);
    }
    #[test]
    fn knows_the_site() {
        assert_eq!(site_of("https://radio.example:8443/listen/one/radio.mp3").as_deref(), Some("https://radio.example:8443"));
        assert_eq!(site_of("https://example.com/watch"), None);
        assert_eq!(site_of("file:///listen/x.mp3"), None);
    }
}
