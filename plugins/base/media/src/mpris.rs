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
const ENDLESS_US: f64 = 30.0 * 86400.0 * 1e6; // a month: no song or video is that long
const RADIO_APPS: &[&str] = &["shortwave", "radiotray", "goodvibes", "radio"];

pub fn now() -> f64 {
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
    /// Live radio: the position when this song came on, for players that count from when you tuned in.
    song_from_us: i64,
    at: f64,
    rate: f64,
    last_active: f64,
    task: Option<AbortHandle>,
    buffer: Buffer,
    /// The process, for finding its sound. How often it (re)started playing a stream.
    pid: u32,
    tune: u64,
    title_at: f64,
    /// The measured delay (delay.rs), and how far the clock was ahead of the position then: when the stream
    /// stalls or jumps, that changes, and the delay with it.
    delay: Option<(f64, f64)>,
    /// It was measured, not guessed.
    measured: bool,
    /// When a whole-second position was last seen to change (0: not yet), and how often that was looked for in vain.
    ticked: f64,
    tick_tries: u32,
}

/// Some players give a live stream's length as what they have loaded so far (Chromium does after a pause), so it
/// grows every few seconds, a little ahead of the position.
#[derive(Default)]
struct Buffer {
    growing: bool,
    /// How often it grew during this song, and when it last did.
    grew: u32,
    last: f64,
    /// How far ahead of the position it was, lately: what's heard is that far behind the station.
    ahead: Vec<(f64, f64)>,
    behind: f64,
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
    /// Some players (Firefox) only give whole seconds, rounded down: up to a second late. Once the moment it changed
    /// was seen (`find_tick`), the clock goes by that, for as long as what the player says fits.
    fn set_position(&mut self, us: i64) {
        if self.ticked > 0.0 {
            let (is, clock) = (us as f64 / 1e6, self.position_now());
            if whole(us) && clock > is - 0.1 && clock < is + 1.1 {
                self.position_us = (clock * 1e6) as i64;
                self.at = now();
                return;
            }
            self.ticked = 0.0; // skipped, stalled or another song
            self.tick_tries = 0;
        }
        if us + 1_000_000 < self.song_from_us {
            self.song_from_us = 0; // it does start again for each song, a moment after the title changed
        }
        let restarted = us + 1_000_000 < self.position_us;
        let before = self.behind();
        self.position_us = us;
        self.at = now();
        if restarted {
            if self.at - self.title_at < 6.0 {
                self.delay = before.map(|d| (d, self.ahead_of_position())); // only counts each song from 0
            } else {
                self.delay = None; // tuned in again
                self.tune += 1;
            }
        }
    }
    /// Should the moment its position changes be looked for? Now and then again, as a short stall doesn't show.
    fn wants_tick(&self) -> bool {
        self.playing() && self.position_us > 0 && self.tick_tries < 3
            && if self.ticked > 0.0 { now() - self.ticked > 30.0 } else { whole(self.position_us) }
    }
    fn ahead_of_position(&self) -> f64 {
        self.at - self.position_us as f64 / 1e6
    }
    /// The measured delay as it is now.
    fn behind(&self) -> Option<f64> {
        self.delay.map(|(d, was)| (d + self.ahead_of_position() - was).max(0.0))
    }
    /// New details came in. Notices a length that keeps growing.
    fn new_metadata(&mut self, md: Map<String, Value>) {
        let raw = |m: &Map<String, Value>| m.get("mpris:length").and_then(Value::as_f64).unwrap_or(0.0);
        let same = |k: &str| { let v = m_str(&md, k); !v.is_empty() && v == m_str(&self.metadata, k) };
        let (was, is) = (raw(&self.metadata), raw(&md));
        let (same_song, same_station) = (same("xesam:title"), same("xesam:album"));
        let b = &mut self.buffer;
        if is >= ENDLESS_US {
            *b = Buffer::default();
        } else if was >= ENDLESS_US && is > 0.0 && (same_song || same_station) {
            (b.growing, b.last) = (true, now()); // the same stream, now with a length: see whether it grows
        } else if !same_song && !same_station {
            *b = Buffer::default(); // something else
        } else if is > was + 1e6 && was > 0.0 && (same_song || b.growing) {
            b.grew += 1;
            b.last = now();
            b.growing |= b.grew >= 2; // once can be a player correcting itself
        } else if !same_song && !b.growing {
            b.grew = 0;
        }
        self.metadata = md;
    }
    /// After the position was read: how far behind the station this is, and whether the length still grows.
    fn check_buffer(&mut self) {
        if !self.buffer.growing || !self.playing() {
            return;
        }
        let t = now();
        let length = self.metadata.get("mpris:length").and_then(Value::as_f64).unwrap_or(0.0);
        let b = &mut self.buffer;
        if t - b.last > 40.0 {
            *b = Buffer::default(); // it stopped: an ordinary song after all
            return;
        }
        b.ahead.retain(|(at, _)| t - at < 20.0);
        b.ahead.push((t, (length - self.position_us as f64).max(0.0) / 1e6));
        let most = b.ahead.iter().map(|a| a.1).fold(0.0, f64::max); // it grows in steps: right after one is the real distance
        if (most - b.behind).abs() > 1.5 {
            b.behind = most;
        }
    }
    /// The title changed, with the position at `before` (seconds) until then.
    fn new_song(&mut self, before: f64) {
        let kept_counting = before > 5.0 && self.position_us as f64 / 1e6 > before - 3.0;
        self.song_from_us = if is_live(self) && kept_counting { self.position_us } else { 0 };
    }
}

fn whole(us: i64) -> bool {
    us % 1_000_000 == 0
}

/// How long the song is, in microseconds: 0 when it isn't known, or never ends.
fn length_us(p: &Player) -> f64 {
    let l = p.metadata.get("mpris:length").and_then(Value::as_f64).unwrap_or(0.0);
    if l >= ENDLESS_US || p.buffer.growing { 0.0 } else { l.max(0.0) }
}

/// Live radio, or another stream with no end. Chromium gives those the longest length there is. Players that
/// open a web address themselves (VLC, mpv) give none; for a browser that only means it isn't known.
fn is_live(p: &Player) -> bool {
    if p.buffer.growing || p.metadata.get("mpris:length").and_then(Value::as_f64).unwrap_or(0.0) >= ENDLESS_US {
        return true;
    }
    let who = format!("{} {}", p.identity, p.bus).to_lowercase();
    let url = m_str(&p.metadata, "xesam:url");
    let has_title = !m_str(&p.metadata, "xesam:title").is_empty();
    length_us(p) == 0.0 && has_title && (RADIO_APPS.iter().any(|a| who.contains(a))
        || (url.starts_with("http") && ["vlc", "mpv", "celluloid", "audacious", "strawberry", "clementine", "rhythmbox", "elisa", "mpd"].iter().any(|a| who.contains(a))))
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
        // All paused: the one that played last, not another that looks more like music.
        let paused = playing.is_empty() && cands.iter().any(|p| p.last_active > 0.0);
        let mut pool = if playing.is_empty() { cands } else { playing };
        // Music first: with Spotify and a Twitch stream both playing, the music is what the keys show and control.
        if prefer_music && !paused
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
        let (mut title, mut artist) = clean_title(m.get("xesam:title").and_then(Value::as_str).unwrap_or(""), &artist, url);
        let live = is_live(p);
        // stations send the song as one line, "Artist - Song"
        if live && artist.is_empty() && !is_youtube(url, &m_str(m, "xesam:title"))
            && let Some((a, s)) = title.split_once(" - ").filter(|(a, s)| !a.trim().is_empty() && !s.trim().is_empty() && *s != "Twitch") {
                (artist, title) = (a.trim().to_string(), s.trim().to_string());
            }
        let mut art = m.get("mpris:artUrl").and_then(Value::as_str).unwrap_or("").to_string();
        if art.is_empty()
            && let Some(id) = youtube_id(url) {
                art = format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg"); // no letterbox bars
            }
        let position = if p.position_us >= p.song_from_us { p.position_us - p.song_from_us } else { p.position_us };
        let art = if art.is_empty() { Value::Null } else { json!(art_url(&self.art_token(&art))) };
        json!({
            "title": if title.is_empty() { "Unknown".to_string() } else { title },
            "artist": artist,
            "album": m_str(&p.metadata, "xesam:album"),
            "art": art,
            "playing": p.playing(),
            "status": p.status,
            "position": (position as f64 / 1e4).round() / 100.0,
            "length": (length_us(p) / 1e4).round() / 100.0,
            "live": live,
            "behind": p.behind().unwrap_or(p.buffer.behind),
            "measured": p.delay.is_some() && p.measured,
            "tune": [p.bus, p.pid, p.tune],
            "url": if live { url } else { "" },
            "at": (p.at * 1000.0) as i64,
            "rate": if p.playing() { p.rate } else { 0.0 },
            "player": p.identity,
            "ytm": is_ytmusic(url, m.get("xesam:title").and_then(Value::as_str).unwrap_or("")),
            "twitch": super::live::twitch_login(url, m.get("xesam:title").and_then(Value::as_str).unwrap_or("")),
        })
    }

    /// Still playing since it last tuned in?
    pub fn tuned(&self, bus: &str, tune: u64) -> bool {
        self.players.lock().get(bus).is_some_and(|p| p.tune == tune && p.playing())
    }
    /// A delay was measured (or guessed, which gives way to anything better) for this player, unless it tuned in anew meanwhile.
    pub fn set_delay(&self, bus: &str, tune: u64, delay: f64, measured: bool) -> bool {
        let mut players = self.players.lock();
        let Some(p) = players.get_mut(bus).filter(|p| p.tune == tune && p.playing()) else { return false };
        if !measured && (p.delay.is_some() || p.buffer.behind > 0.0) {
            return true;
        }
        p.delay = Some((delay, p.ahead_of_position()));
        p.measured = measured;
        drop(players);
        self.emit();
        true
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
            let dbus = Proxy::new(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await?;
            let pid = dbus.call::<_, _, u32>("GetConnectionUnixProcessID", &(bus.as_str(),)).await.unwrap_or(0);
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
                            let (mut refresh, mut before) = (false, None);
                            {
                                let mut players = me.players.lock();
                                let Some(p) = players.get_mut(&bus2) else { break };
                                if let Some(s) = vals.get("PlaybackStatus").and_then(Value::as_str) {
                                    p.position_us = (p.position_now() * 1e6) as i64;
                                    p.at = now();
                                    if p.playing() {
                                        p.last_active = now(); // until now
                                    }
                                    if s == "Playing" && !p.playing() {
                                        p.tune += 1;
                                        (p.ticked, p.tick_tries) = (0.0, 0);
                                    }
                                    p.status = s.into();
                                }
                                if let Some(Value::Object(md)) = vals.get("Metadata") {
                                    if m_str(md, "xesam:title") != m_str(&p.metadata, "xesam:title") {
                                        before = Some(p.position_now());
                                        p.title_at = now();
                                    }
                                    p.new_metadata(md.clone());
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
                            if let Some(b) = before && let Some(p) = me.players.lock().get_mut(&bus2) {
                                p.new_song(b);
                            }
                            me.emit();
                        }
                        m = seeks.next() => {
                            let Some(m) = m else { break };
                            if let Ok(pos) = m.body().deserialize::<i64>() {
                                if let Some(p) = me.players.lock().get_mut(&bus2) {
                                    p.set_position(pos);
                                }
                                me.emit();
                            }
                        }
                    }
                }
            })
            .abort_handle();
            let old = self.players.lock().insert(bus.clone(), Player {
                bus: bus.clone(), identity, status, metadata, position_us, song_from_us: 0, at: now(), rate: if rate == 0.0 { 1.0 } else { rate },
                last_active: if playing { now() } else { 0.0 }, task: Some(task), buffer: Buffer::default(), pid, tune: 0, title_at: 0.0, delay: None, measured: false, ticked: 0.0, tick_tries: 0,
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

    async fn read_position(self: &Arc<Self>, conn: &Connection, bus: &str) {
        let pos = match Self::player_proxy(conn, bus, PLAYER_IFACE).await {
            Ok(p) => p.get_property::<i64>("Position").await.unwrap_or(0),
            Err(_) => 0,
        };
        if let Some(p) = self.players.lock().get_mut(bus) {
            p.set_position(pos);
            p.check_buffer();
            if p.wants_tick() {
                p.tick_tries += 1;
                let (me, conn, bus) = (self.clone(), conn.clone(), bus.to_string());
                tokio::spawn(async move { me.find_tick(&conn, &bus).await });
            }
        }
    }

    /// Watches a whole-second position closely until it goes on by one: then it's exact.
    async fn find_tick(&self, conn: &Connection, bus: &str) {
        let Ok(player) = Self::player_proxy(conn, bus, PLAYER_IFACE).await else { return };
        let mut last = None;
        for _ in 0..30 {
            let Ok(pos) = player.get_property::<i64>("Position").await else { return };
            if !whole(pos) {
                return;
            }
            if last.is_some_and(|l| pos == l + 1_000_000) {
                let mut players = self.players.lock();
                let Some(p) = players.get_mut(bus).filter(|p| p.playing()) else { return };
                let off = (p.position_now() - pos as f64 / 1e6).abs();
                p.position_us = pos;
                p.at = now();
                (p.ticked, p.tick_tries) = (p.at, 0);
                drop(players);
                if off > 0.1 {
                    self.emit();
                }
                return;
            }
            last = Some(pos);
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    async fn poll_positions(self: &Arc<Self>, conn: &Connection) {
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
    has("xesam:artist") as u8 * 4 + has("mpris:artUrl") as u8 * 2 + (length_us(p) > 0.0) as u8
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
    if (on("youtube.com") || on("youtu.be")) && host != "music.youtube.com" && length_us(p) == 0.0 && !url.is_empty() {
        return -1;
    }
    const APPS: &[&str] = &["spotify", "music", "rhythmbox", "elisa", "strawberry", "clementine", "amarok", "lollypop", "audacious",
        "cmus", "mpd", "quodlibet", "tidal", "deezer", "cider", "tauon", "feishin", "sonixd", "supersonic", "harmonoid", "amberol", "g4music", "gapless"];
    const SITES: &[&str] = &["music.youtube.com", "open.spotify.com", "soundcloud.com", "bandcamp.com", "tidal.com", "deezer.com", "music.apple.com", "music.amazon.com"];
    let audio_file = url.starts_with("file://")
        && [".mp3", ".flac", ".ogg", ".oga", ".opus", ".m4a", ".aac", ".wav", ".wma", ".alac", ".aiff"].iter().any(|e| url.to_lowercase().ends_with(e));
    if audio_file || RADIO_APPS.iter().any(|a| who.contains(a)) || APPS.iter().any(|a| who.contains(a)) || SITES.iter().any(|h| on(h)) || is_ytmusic(&url, &m_str(&p.metadata, "xesam:title")) {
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
                 position_us: 0, song_from_us: 0, at: 0.0, rate: 1.0, last_active: active, task: None, buffer: Buffer::default(), pid: 0, tune: 0, title_at: 0.0, delay: None, measured: false, ticked: 0.0, tick_tries: 0 }
    }

    #[test]
    fn a_growing_length_is_live() {
        let md = |t: &str, len: i64| json!({"xesam:title": t, "xesam:album": "Station", "mpris:length": len}).as_object().unwrap().clone();
        let s = 1_000_000;
        // endless, then (after a pause) what's loaded so far
        let mut p = player("org.mpris.MediaPlayer2.chromium.instance1", 1.0, json!(md("A", i64::MAX)));
        p.new_metadata(md("A", 110 * s));
        p.set_position(100 * s);
        p.check_buffer();
        assert!(is_live(&p) && length_us(&p) == 0.0 && p.buffer.behind == 10.0);
        p.new_metadata(md("B", 118 * s));
        assert!(is_live(&p)); // the next song on the station
        p.buffer.last -= 60.0;
        p.check_buffer();
        assert!(!is_live(&p) && length_us(&p) == 118e6); // it stopped growing
        // seen from the start: one correction is fine, more isn't a song
        let mut p = player("org.mpris.MediaPlayer2.chromium.instance1", 1.0, json!(md("A", 100 * s)));
        p.new_metadata(md("A", 104 * s));
        assert!(!is_live(&p));
        p.new_metadata(md("A", 108 * s));
        assert!(is_live(&p));
        // songs of an album, each longer than the last
        let mut p = player("org.mpris.MediaPlayer2.spotify", 1.0, json!(md("A", 100 * s)));
        for (t, l) in [("B", 200), ("C", 300), ("D", 400)] {
            p.new_metadata(md(t, l * s));
            assert!(!is_live(&p));
        }
    }

    #[test]
    fn a_measured_delay_follows_the_stream() {
        let mut p = player("org.mpris.MediaPlayer2.chromium.instance1", 1.0, json!({"xesam:title": "A", "mpris:length": i64::MAX}));
        let near = |p: &Player, d: f64| p.behind().is_some_and(|b| (b - d).abs() < 0.05);
        p.set_position(100_000_000);
        p.delay = Some((10.0, p.ahead_of_position()));
        assert!(near(&p, 10.0));
        p.position_us -= 0; p.at += 3.0; // three seconds went by without sound
        assert!(near(&p, 13.0));
        p.set_position(105_000_000); // jumped ahead
        assert!(near(&p, 5.0));
        p.title_at = now();
        p.set_position(0); // counts each song from 0
        assert!(near(&p, 5.0) && p.tune == 0);
        p.set_position(60_000_000);
        p.title_at = 0.0;
        p.set_position(0); // tuned in again
        assert!(p.behind().is_none() && p.tune == 1);
    }

    #[test]
    fn whole_seconds_keep_the_exact_clock() {
        let mut p = player("org.mpris.MediaPlayer2.firefox.instance1", 1.0, json!({"xesam:title": "A", "mpris:length": 200_000_000}));
        p.set_position(10_000_000);
        assert!(p.wants_tick());
        // it changed to 10 just 0.9 s ago
        (p.at, p.ticked) = (now() - 0.9, now());
        p.set_position(10_000_000);
        assert!((p.position_now() - 10.9).abs() < 0.05 && !p.wants_tick());
        p.set_position(60_000_000); // skipped: look again
        assert!((p.position_now() - 60.0).abs() < 0.05 && p.wants_tick());
        p.set_position(61_234_000); // a player that is exact by itself
        assert!(!p.wants_tick());
    }

    #[test]
    fn paused_keeps_the_last_one() {
        let mut ps = IndexMap::new();
        ps.insert("radio".into(), player("org.mpris.MediaPlayer2.chromium.instance1", 30.0, json!({"xesam:title": "Song", "xesam:album": "Station"})));
        ps.insert("ytm".into(), player("org.mpris.MediaPlayer2.firefox.instance1", 0.0, json!({"xesam:title": "YouTube Music", "xesam:url": "https://music.youtube.com/watch?v=x"})));
        for p in ps.values_mut() {
            p.status = "Paused".into();
        }
        assert_eq!(Mpris::pick(&ps, "", true).unwrap().bus, "org.mpris.MediaPlayer2.chromium.instance1");
    }

    #[test]
    fn live_radio() {
        let chrome = |len: Value| player("org.mpris.MediaPlayer2.chromium.instance1", 1.0, json!({"xesam:title": "Song", "xesam:artist": ["Band"], "mpris:length": len}));
        assert!(is_live(&chrome(json!(i64::MAX))) && length_us(&chrome(json!(i64::MAX))) == 0.0);
        assert!(!is_live(&chrome(json!(200_000_000))) && length_us(&chrome(json!(200_000_000))) == 2e8);
        let mut p = player("org.mpris.MediaPlayer2.vlc", 1.0, json!({"xesam:title": "Band - Song", "xesam:url": "http://radio.example/stream"}));
        assert!(is_live(&p));
        assert!(!is_live(&player("org.mpris.MediaPlayer2.vlc", 1.0, json!({"xesam:title": "Film", "xesam:url": "file:///film.mkv"}))));
        assert!(!is_live(&player("org.mpris.MediaPlayer2.firefox.instance1", 1.0, json!({"xesam:title": "Page", "xesam:url": "https://example.com"}))));
        // counts from when you tuned in: this song started at 300 s
        p.set_position(300_000_000);
        p.new_song(299.0);
        assert_eq!(p.song_from_us, 300_000_000);
        // starts again for each song: right away, or just after the title changed
        p.set_position(2_000_000);
        assert_eq!(p.song_from_us, 0);
        p.new_song(300.0);
        assert_eq!(p.song_from_us, 0);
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
