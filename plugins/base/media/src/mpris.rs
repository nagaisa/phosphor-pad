//! Watches MPRIS media players on the session bus (Linux).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use indexmap::IndexMap;
use parking_lot::Mutex;
use regex::Regex;
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use zbus::{Connection, OwnedVariant, Proxy, Variant};

const MPRIS: &str = "org.mpris.MediaPlayer2";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn to_json(v: &Variant) -> Value {
    match v {
        Variant::U8(x) => json!(x),
        Variant::Bool(x) => json!(x),
        Variant::I16(x) => json!(x),
        Variant::U16(x) => json!(x),
        Variant::I32(x) => json!(x),
        Variant::U32(x) => json!(x),
        Variant::I64(x) => json!(x),
        Variant::U64(x) => json!(x),
        Variant::F64(x) => json!(x),
        Variant::Str(s) => json!(s.to_string()),
        Variant::ObjectPath(p) => json!(p.to_string()),
        Variant::Variant(b) => to_json(b),
        Variant::Array(a) => Value::Array(a.inner().iter().map(to_json).collect()),
        Variant::Dict(d) => {
            let mut m = Map::new();
            for (k, v) in d.iter() {
                let key = match to_json(k) {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                m.insert(key, to_json(v));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

fn map_json(m: &HashMap<String, OwnedVariant>) -> Map<String, Value> {
    m.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()
}

pub fn youtube_id(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str().unwrap_or("");
    if host.ends_with("youtu.be") {
        let id = u.path().trim_matches('/');
        return (!id.is_empty()).then(|| id.to_string());
    }
    if host.contains("youtube.com") {
        return u.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.to_string());
    }
    None
}

fn is_youtube(url: &str, raw_title: &str) -> bool {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    host.ends_with("youtube.com") || host.ends_with("youtu.be") || Regex::new(r"YouTube( Music)?\s*$").unwrap().is_match(raw_title)
}

/// A YouTube Music tab (or web app), going by its address or its title.
fn is_ytmusic(url: &str, raw_title: &str) -> bool {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    host == "music.youtube.com" || Regex::new(r"YouTube Music\s*$").unwrap().is_match(raw_title)
}

/// Tidy browser tab titles. Browsers often report the page title rather than song details, e.g.
/// "(3) Artist - Song - YouTube" or "Song / Artist | YouTube Music"; split those into song + artist.
pub fn clean_title(title: &str, artist: &str, url: &str) -> (String, String) {
    let t = Regex::new(r"^\(\d+\)\s*").unwrap().replace(title, "").to_string();
    let mut t = Regex::new(r"\s*[-|–—•]\s*YouTube( Music)?\s*$").unwrap().replace(&t, "").trim().to_string();
    let mut artist = artist.to_string();
    if artist.is_empty() && is_youtube(url, title) {
        // YouTube Music tabs never use "Artist - Song": there a " - " is part of the song ("Song - Remastered").
        let music = is_ytmusic(url, title);
        if let Some((a, s)) = t.split_once(" - ").or_else(|| t.split_once(" – ")).filter(|_| !music) {
            (artist, t) = (a.trim().into(), s.trim().into()); // "Artist - Song" (the usual YouTube convention)
        } else if let Some((s, a)) = t.rsplit_once(" / ") {
            (t, artist) = (s.trim().into(), a.trim().into()); // "Song / Artist" (common on YouTube Music)
        } else if let Some((s, a)) = t.split_once(" • ") {
            (t, artist) = (s.trim().into(), a.trim().into());
        }
    }
    (t.trim().to_string(), artist)
}

struct Player {
    bus: String,
    identity: String,
    status: String,
    metadata: Map<String, Value>,
    position_us: i64,
    at: f64,
    rate: f64,
    last_active: f64,
    task: Option<AbortHandle>,
}

impl Player {
    fn playing(&self) -> bool {
        self.status == "Playing"
    }
    fn position_now(&self) -> f64 {
        let mut pos = self.position_us as f64 / 1e6;
        if self.playing() {
            pos += (now() - self.at) * self.rate;
        }
        pos
    }
}

pub struct Mpris {
    players: Mutex<IndexMap<String, Player>>,
    arts: Mutex<HashMap<String, String>>, // token → source url
    pub available: AtomicBool,
    pub error: Mutex<Option<String>>,
    conn: Mutex<Option<Connection>>,
    changed: watch::Sender<u64>,
    /// While music plays, a stream or video playing at the same time doesn't take over (Media plugin setting).
    pub prefer_music: AtomicBool,
}

impl Mpris {
    pub fn new() -> Arc<Self> {
        let (tx, _) = watch::channel(0);
        Arc::new(Mpris {
            players: Mutex::new(IndexMap::new()), arts: Mutex::new(HashMap::new()), available: AtomicBool::new(false),
            error: Mutex::new(None), conn: Mutex::new(None), changed: tx, prefer_music: AtomicBool::new(true),
        })
    }

    /// Something changed: every media key repaints.
    pub fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn identities(&self) -> Vec<String> {
        let mut v: Vec<String> = self.players.lock().values().map(|p| p.identity.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    fn pick<'a>(players: &'a IndexMap<String, Player>, wanted: &str, prefer_music: bool) -> Option<&'a Player> {
        let w = wanted.trim().to_lowercase();
        let cands: Vec<&Player> = players.values().filter(|p| w.is_empty() || p.identity.to_lowercase().contains(&w) || p.bus.to_lowercase().contains(&w)).collect();
        let playing: Vec<&Player> = cands.iter().copied().filter(|p| p.playing()).collect();
        let mut pool = if playing.is_empty() { cands } else { playing };
        // Music first: with Spotify and a Twitch stream both playing, the music is what the keys show and control.
        if prefer_music
            && let Some(top) = pool.iter().map(|p| music_score(p)).max() {
                pool.retain(|p| music_score(p) == top);
            }
        // Most recently active; on a tie (nothing played yet) prefer a player that has a track loaded.
        let has_title = |p: &Player| p.metadata.get("xesam:title").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
        let best = pool.iter().copied().rev().max_by(|a, b| a.last_active.total_cmp(&b.last_active).then(has_title(a).cmp(&has_title(b))))?;
        // Browsers often show up twice for one video: their own entry (just the tab title, no artist or cover)
        // and plasma-browser-integration (real artist, cover, length). Whichever resumed last would win and the
        // artist would vanish after pause → play, so for the same track always take the twin with the most details.
        let twin = pool.iter().copied().filter(|q| same_media(best, q)).max_by_key(|q| richness(q));
        Some(match twin {
            Some(t) if richness(t) > richness(best) => t,
            _ => best,
        })
    }

    pub fn art_token(&self, url: &str) -> String {
        let token = hex::encode(Sha1::digest(url.as_bytes()))[..16].to_string();
        let mut arts = self.arts.lock();
        if arts.len() > 500 {
            arts.clear();
        }
        arts.insert(token.clone(), url.to_string());
        token
    }
    pub fn art_source(&self, token: &str) -> Option<String> {
        self.arts.lock().get(token).cloned()
    }

    pub fn info(&self, wanted: &str, art_url: &dyn Fn(&str) -> String) -> Value {
        if !self.available.load(Ordering::Relaxed) {
            let reason = self.error.lock().clone().unwrap_or_else(|| "Media info needs Linux (MPRIS)".into());
            return json!({"empty": true, "reason": reason});
        }
        let players = self.players.lock();
        let Some(p) = Self::pick(&players, wanted, self.prefer_music.load(Ordering::Relaxed)) else { return json!({"empty": true, "reason": "Nothing playing"}) };
        let m = &p.metadata;
        let artist = match &m.get("xesam:artist") {
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        let url = m.get("xesam:url").and_then(Value::as_str).unwrap_or("");
        let (title, artist) = clean_title(m.get("xesam:title").and_then(Value::as_str).unwrap_or(""), &artist, url);
        let mut art = m.get("mpris:artUrl").and_then(Value::as_str).unwrap_or("").to_string();
        if art.is_empty()
            && let Some(id) = youtube_id(url) {
                art = format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg"); // no letterbox bars
            }
        let length = m.get("mpris:length").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let art = if art.is_empty() { Value::Null } else { json!(art_url(&self.art_token(&art))) };
        json!({
            "title": if title.is_empty() { "Unknown".to_string() } else { title },
            "artist": artist,
            "album": m_str(&p.metadata, "xesam:album"),
            "art": art,
            "playing": p.playing(),
            "status": p.status,
            "position": (p.position_us as f64 / 1e4).round() / 100.0,
            "length": (length / 1e4).round() / 100.0,
            "at": (p.at * 1000.0) as i64,
            "rate": if p.playing() { p.rate } else { 0.0 },
            "player": p.identity,
            "ytm": is_ytmusic(url, m.get("xesam:title").and_then(Value::as_str).unwrap_or("")),
            "twitch": super::live::twitch_login(url, m.get("xesam:title").and_then(Value::as_str).unwrap_or("")),
        })
    }

    pub async fn command(&self, wanted: &str, method: &str, offset: Option<i64>) -> Result<()> {
        let bus = { Self::pick(&self.players.lock(), wanted, self.prefer_music.load(Ordering::Relaxed)).map(|p| p.bus.clone()) }.ok_or_else(|| anyhow!("No media player found"))?;
        let conn = self.conn.lock().clone().ok_or_else(|| anyhow!("No media player found"))?;
        let proxy = Proxy::new(&conn, bus.as_str(), PATH, PLAYER_IFACE).await?;
        match offset {
            Some(o) => proxy.call_method(method, &(o,)).await?,
            None => proxy.call_method(method, &()).await?,
        };
        Ok(())
    }

    // ── internals ──

    pub async fn run(self: Arc<Self>) {
        let conn = match Connection::session().await {
            Ok(c) => c,
            Err(e) => {
                *self.error.lock() = Some(format!("Can't reach the session bus: {e}"));
                self.emit();
                return;
            }
        };
        *self.conn.lock() = Some(conn.clone());
        self.available.store(true, Ordering::Relaxed);
        let r = self.clone().watch(conn).await;
        self.available.store(false, Ordering::Relaxed);
        if let Err(e) = r {
            *self.error.lock() = Some(format!("Media watcher stopped: {e}"));
        }
        for p in self.players.lock().values() {
            if let Some(t) = &p.task {
                t.abort();
            }
        }
        self.emit();
    }

    async fn watch(self: Arc<Self>, conn: Connection) -> Result<()> {
        let dbus = Proxy::new(&conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await?;
        let mut owners = dbus.receive_signal("NameOwnerChanged").await?;
        let names: Vec<String> = dbus.call("ListNames", &()).await?;
        for n in names.into_iter().filter(|n| n.starts_with(&format!("{MPRIS}."))) {
            self.clone().add(&conn, n).await;
        }
        self.emit();
        let mut poll = tokio::time::interval(Duration::from_secs(2)); // Position is not signalled, so poll
        loop {
            tokio::select! {
                msg = owners.next() => {
                    let Some(msg) = msg else { break };
                    let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else { continue };
                    if !name.starts_with(&format!("{MPRIS}.")) { continue }
                    if new.is_empty() {
                        if let Some(p) = self.players.lock().shift_remove(&name)
                            && let Some(t) = p.task { t.abort() }
                        self.emit();
                    } else {
                        self.clone().add(&conn, name).await;
                    }
                }
                _ = poll.tick() => self.poll_positions(&conn).await,
            }
        }
        Ok(())
    }

    async fn player_proxy<'a>(conn: &Connection, bus: &str, iface: &'static str) -> Result<Proxy<'a>> {
        Ok(zbus::proxy::Builder::new(conn)
            .destination(bus.to_string())
            .path(PATH)
            .interface(iface)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?)
    }

    async fn add(self: Arc<Self>, conn: &Connection, bus: String) {
        let r: Result<()> = async {
            let player = Self::player_proxy(conn, &bus, PLAYER_IFACE).await?;
            let root = Self::player_proxy(conn, &bus, MPRIS).await?;
            let props = Self::player_proxy(conn, &bus, "org.freedesktop.DBus.Properties").await?;
            let fallback = bus.trim_start_matches(&format!("{MPRIS}.")).split('.').next().unwrap_or("").to_string();
            let identity = root.get_property::<String>("Identity").await.ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
                let mut c = fallback.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            });
            let status = player.get_property::<String>("PlaybackStatus").await.unwrap_or_else(|_| "Stopped".into());
            let metadata = player.get_property::<HashMap<String, OwnedVariant>>("Metadata").await.map(|m| map_json(&m)).unwrap_or_default();
            let position_us = player.get_property::<i64>("Position").await.unwrap_or(0);
            let rate = player.get_property::<f64>("Rate").await.unwrap_or(1.0);
            let playing = status == "Playing";
            let mut changes = props.receive_signal("PropertiesChanged").await?;
            let mut seeks = player.receive_signal("Seeked").await?;
            let me = self.clone();
            let bus2 = bus.clone();
            let conn2 = conn.clone();
            let task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        m = changes.next() => {
                            let Some(m) = m else { break };
                            let Ok((iface, vals, _inv)) = m.body().deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>() else { continue };
                            if iface != PLAYER_IFACE { continue }
                            let vals = map_json(&vals);
                            let mut refresh = false;
                            {
                                let mut players = me.players.lock();
                                let Some(p) = players.get_mut(&bus2) else { break };
                                if let Some(s) = vals.get("PlaybackStatus").and_then(Value::as_str) {
                                    p.position_us = (p.position_now() * 1e6) as i64;
                                    p.at = now();
                                    p.status = s.into();
                                }
                                if let Some(Value::Object(md)) = vals.get("Metadata") {
                                    p.metadata = md.clone();
                                    refresh = true;
                                }
                                if let Some(r) = vals.get("Rate").and_then(Value::as_f64) {
                                    p.rate = if r == 0.0 { 1.0 } else { r };
                                }
                                if p.playing() {
                                    p.last_active = now();
                                }
                            }
                            if refresh {
                                me.read_position(&conn2, &bus2).await;
                            }
                            me.emit();
                        }
                        m = seeks.next() => {
                            let Some(m) = m else { break };
                            if let Ok(pos) = m.body().deserialize::<i64>() {
                                if let Some(p) = me.players.lock().get_mut(&bus2) {
                                    p.position_us = pos;
                                    p.at = now();
                                }
                                me.emit();
                            }
                        }
                    }
                }
            })
            .abort_handle();
            let old = self.players.lock().insert(bus.clone(), Player {
                bus: bus.clone(), identity, status, metadata, position_us, at: now(), rate: if rate == 0.0 { 1.0 } else { rate },
                last_active: if playing { now() } else { 0.0 }, task: Some(task),
            });
            if let Some(t) = old.and_then(|o| o.task) {
                t.abort();
            }
            self.emit();
            Ok(())
        }
        .await;
        if let Err(e) = r {
            tracing::debug!("could not watch {bus}: {e}");
        }
    }

    async fn read_position(&self, conn: &Connection, bus: &str) {
        let pos = match Self::player_proxy(conn, bus, PLAYER_IFACE).await {
            Ok(p) => p.get_property::<i64>("Position").await.unwrap_or(0),
            Err(_) => 0,
        };
        if let Some(p) = self.players.lock().get_mut(bus) {
            p.position_us = pos;
            p.at = now();
        }
    }

    async fn poll_positions(&self, conn: &Connection) {
        let playing: Vec<(String, f64)> = self.players.lock().values().filter(|p| p.playing()).map(|p| (p.bus.clone(), p.position_now())).collect();
        let mut drift = false;
        for (bus, expected) in playing {
            self.read_position(conn, &bus).await;
            let got = self.players.lock().get(&bus).map(|p| p.position_us as f64 / 1e6).unwrap_or(expected);
            if (got - expected).abs() > 1.5 {
                drift = true;
            }
        }
        if drift {
            self.emit();
        }
    }
}

/// How much a player tells about its track: an artist matters most, then cover art, then the length.
fn richness(p: &Player) -> u8 {
    let has = |k: &str| match p.metadata.get(k) {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => a.iter().any(|x| x.as_str().is_some_and(|s| !s.is_empty())),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n > 0.0),
        _ => false,
    };
    has("xesam:artist") as u8 * 4 + has("mpris:artUrl") as u8 * 2 + has("mpris:length") as u8
}

/// How much a player looks like music: 2 a music app, music site or audio file, 1 a track with an album,
/// 0 can't tell, -1 a live stream, a video call or a recording app.
fn music_score(p: &Player) -> i8 {
    let who = format!("{} {}", p.identity, p.bus).to_lowercase();
    let url = m_str(&p.metadata, "xesam:url");
    let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_lowercase)).unwrap_or_default();
    let title = m_str(&p.metadata, "xesam:title").to_lowercase();
    let on = |h: &str| host == h || host.ends_with(&format!(".{h}"));
    if ["twitch.tv", "kick.com", "trovo.live"].iter().any(|h| on(h)) || title.ends_with("- twitch") || title.ends_with("| kick")
        || ["obs", "discord", "vesktop", "zoom", "teams", "chatterino", "streamlink"].iter().any(|a| who.contains(a))
    {
        return -1;
    }
    // a YouTube video with no length is a live stream
    let length = p.metadata.get("mpris:length").and_then(Value::as_i64).unwrap_or(0);
    if (on("youtube.com") || on("youtu.be")) && host != "music.youtube.com" && length <= 0 && !url.is_empty() {
        return -1;
    }
    const APPS: &[&str] = &["spotify", "music", "rhythmbox", "elisa", "strawberry", "clementine", "amarok", "lollypop", "audacious",
        "cmus", "mpd", "quodlibet", "tidal", "deezer", "cider", "tauon", "feishin", "sonixd", "supersonic", "harmonoid", "amberol", "g4music", "gapless"];
    const SITES: &[&str] = &["music.youtube.com", "open.spotify.com", "soundcloud.com", "bandcamp.com", "tidal.com", "deezer.com", "music.apple.com", "music.amazon.com"];
    let audio_file = url.starts_with("file://")
        && [".mp3", ".flac", ".ogg", ".oga", ".opus", ".m4a", ".aac", ".wav", ".wma", ".alac", ".aiff"].iter().any(|e| url.to_lowercase().ends_with(e));
    if audio_file || APPS.iter().any(|a| who.contains(a)) || SITES.iter().any(|h| on(h)) || is_ytmusic(&url, &m_str(&p.metadata, "xesam:title")) {
        return 2;
    }
    if !m_str(&p.metadata, "xesam:album").is_empty() {
        return 1;
    }
    0
}

/// Two players showing the same track (same page / video, or the same tidied title).
fn same_media(a: &Player, b: &Player) -> bool {
    if a.bus == b.bus || a.playing() != b.playing() {
        return false;
    }
    let (ua, ub) = (m_str(&a.metadata, "xesam:url"), m_str(&b.metadata, "xesam:url"));
    if !ua.is_empty() && !ub.is_empty() {
        return match (youtube_id(&ua), youtube_id(&ub)) {
            (Some(x), Some(y)) => x == y,
            _ => ua == ub,
        };
    }
    let title = |p: &Player, u: &str| clean_title(&m_str(&p.metadata, "xesam:title"), "", u).0.to_lowercase();
    let (ta, tb) = (title(a, &ua), title(b, &ub));
    !ta.is_empty() && ta == tb
}

fn m_str(m: &Map<String, Value>, k: &str) -> String {
    m.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn titles() {
        assert_eq!(clean_title("THE PUNCHLINE IS YOU / Kasane Teto | YouTube Music", "", ""), ("THE PUNCHLINE IS YOU".into(), "Kasane Teto".into()));
        assert_eq!(clean_title("(3) Daft Punk - Get Lucky - YouTube", "", "https://www.youtube.com/watch?v=abc"), ("Get Lucky".into(), "Daft Punk".into()));
        assert_eq!(clean_title("Song", "Artist", ""), ("Song".into(), "Artist".into()));
        // a dash on YouTube Music belongs to the song, not an "Artist - Song" split
        assert_eq!(clean_title("Over You - Remastered | YouTube Music", "", "https://music.youtube.com/watch?v=x"), ("Over You - Remastered".into(), "".into()));
        assert_eq!(clean_title("Last Christmas - Slowed / Kasane Teto | YouTube Music", "", ""), ("Last Christmas - Slowed".into(), "Kasane Teto".into()));
        assert_eq!(youtube_id("https://www.youtube.com/watch?v=abc&t=3").as_deref(), Some("abc"));
        assert_eq!(youtube_id("https://youtu.be/xyz").as_deref(), Some("xyz"));
    }

    fn player(bus: &str, active: f64, md: Value) -> Player {
        Player { bus: bus.into(), identity: bus.into(), status: "Playing".into(), metadata: md.as_object().unwrap().clone(),
                 position_us: 0, at: 0.0, rate: 1.0, last_active: active, task: None }
    }

    #[test]
    fn music_wins_over_streams_and_videos() {
        let mut ps = IndexMap::new();
        ps.insert("twitch".into(), player("org.mpris.MediaPlayer2.firefox.instance1", 30.0,
            json!({"xesam:title": "Some Streamer - Twitch", "xesam:url": "https://www.twitch.tv/somestreamer"})));
        ps.insert("spotify".into(), player("org.mpris.MediaPlayer2.spotify", 10.0,
            json!({"xesam:title": "Song", "xesam:artist": ["Band"], "xesam:album": "Album", "mpris:length": 200000000})));
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "org.mpris.MediaPlayer2.spotify");
        assert_eq!(Mpris::pick(&ps, "", false).unwrap().bus, "org.mpris.MediaPlayer2.firefox.instance1"); // the old way: most recent
        // music paused: the stream that's playing shows
        ps.get_mut("spotify").unwrap().status = "Paused".into();
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "org.mpris.MediaPlayer2.firefox.instance1");
        // a live YouTube video (no length) vs YouTube Music in another tab
        let mut ps = IndexMap::new();
        ps.insert("live".into(), player("org.mpris.MediaPlayer2.chromium.instance2", 50.0,
            json!({"xesam:title": "Live now", "xesam:url": "https://www.youtube.com/watch?v=live1"})));
        ps.insert("ytm".into(), player("org.mpris.MediaPlayer2.chromium.instance3", 5.0,
            json!({"xesam:title": "Track", "xesam:url": "https://music.youtube.com/watch?v=abc"})));
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "org.mpris.MediaPlayer2.chromium.instance3");
        // a plain video with a length stays in the running and the newest still wins among equals
        let mut ps = IndexMap::new();
        ps.insert("a".into(), player("org.mpris.MediaPlayer2.vlc", 5.0, json!({"xesam:title": "Film"})));
        ps.insert("b".into(), player("org.mpris.MediaPlayer2.mpv", 9.0, json!({"xesam:title": "Clip"})));
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "org.mpris.MediaPlayer2.mpv");
    }

    #[test]
    fn prefers_the_richer_twin() {
        let url = "https://music.youtube.com/watch?v=XkCYJwDAy-4&list=RD";
        let mut ps = IndexMap::new();
        // Firefox's own entry resumed last (most recently active), but only has the tab title
        ps.insert("ff".into(), player("ff", 20.0, serde_json::json!({"xesam:title": "Corpse Astronomy | YouTube Music", "xesam:artist": [""], "xesam:url": url})));
        ps.insert("pbi".into(), player("pbi", 10.0, serde_json::json!({"xesam:title": "Corpse Astronomy", "xesam:artist": ["mekaloton"], "mpris:artUrl": "x", "mpris:length": 137000000, "xesam:url": url})));
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "pbi");
        // a different track that is also playing: recency still decides
        ps.insert("vlc".into(), player("vlc", 30.0, serde_json::json!({"xesam:title": "Other", "xesam:url": "file:///a.mp3"})));
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "vlc");
        // asking for firefox by name still gets the browser's own entry when it's the only match
        assert_eq!(Mpris::pick(&ps, "ff", true).unwrap().bus, "ff");
    }
}
