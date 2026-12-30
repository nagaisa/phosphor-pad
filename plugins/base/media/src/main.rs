//! Now playing, cover art and transport controls.

mod covers;
mod delay;
mod live;
mod lyrics;
mod mpris;
mod radio;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};

use phosphor_sdk::{run_cmd, Action, Follow, Ctx, PluginApi, RouteResponse};
use covers::CoverLookup;
use live::LiveLookup;
use lyrics::Lyrics;
use mpris::{Hide, Levels, Mpris};
use radio::RadioLookup;

/// A fetched cover: (address, picture bytes, content type).
type Cover = (String, Vec<u8>, String);

struct Media {
    api: Arc<PluginApi>,
    mpris: Arc<Mpris>,
    covers: Arc<CoverLookup>,
    live: Arc<LiveLookup>,
    /// What the YouTube Music plugin says is playing
    ytmusic: Follow,
    radio: Arc<RadioLookup>,
    /// Live radio as it was when it was paused, by player: the station goes on, but the deck keeps what you heard.
    paused: Mutex<HashMap<String, Value>>,
    /// Measuring how late the radio is heard, by player: for which tuning in, how many tries, and when the last ended (None: busy).
    measuring: Mutex<HashMap<String, (u64, u32, Option<std::time::Instant>)>>,
}

impl Media {
    fn art_url(&self, token: &str) -> String {
        format!("{}?t={token}", self.api.url("art"))
    }

    fn info(self: &Arc<Self>, wanted: &str) -> Value {
        let me = self.clone();
        let url = move |t: &str| me.art_url(t);
        let mut i = self.mpris.info(wanted, &url);
        self.fill_from_ytmusic(&mut i);
        let stream = self.fill_from_twitch(&mut i);
        let behind = i.as_object_mut().and_then(|o| o.remove("behind")).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let measured = i.as_object_mut().and_then(|o| o.remove("measured")) == Some(json!(true));
        let tune = i.as_object_mut().and_then(|o| o.remove("tune")).unwrap_or(Value::Null);
        let radio = i["empty"] != true && i["live"] == true && i["started"].is_null();
        let player = i["player"].as_str().unwrap_or("").to_string();
        if radio && i["playing"] != true
            && let Some(v) = self.paused.lock().get_mut(&player) {
                if v["playing"] == true {
                    let at = i["at"].as_f64().unwrap_or(0.0);
                    v["position"] = json!(v["position"].as_f64().unwrap_or(0.0) + ((at - v["at"].as_f64().unwrap_or(at)) / 1000.0).max(0.0));
                    v["at"] = json!(at);
                    v["rate"] = json!(0.0);
                    v["playing"] = json!(false);
                }
                v["status"] = i["status"].clone();
                return v.clone();
            }
        if let Some(stream) = self.fill_from_station(&mut i, behind)
            && i["playing"] == true {
                self.measure_delay(&tune, i["title"].as_str().unwrap_or(""), stream);
                if behind > 0.0 {
                    i["delay"] = json!({"seconds": (behind * 10.0).round() / 10.0, "measured": measured});
                }
            }
        let lookup = self.api.settings()["cover_lookup"].as_bool() != Some(false) && !stream; // a stream is no song to look up
        // Online lookup only when the player reports no art at all (artwork, or a YouTube thumbnail).
        if i["empty"] != true && i["art"].is_null() && lookup {
            let title = i["title"].as_str().unwrap_or("").to_string();
            let (mp, w, t2) = (self.mpris.clone(), wanted.to_string(), title.clone());
            let still_needed = Box::new(move || {
                let now = mp.info(&w, &|t: &str| t.to_string());
                now["empty"] != true && now["title"] == t2.as_str() && now["art"].is_null()
            });
            if let Some(found) = self.covers.get(&title, i["artist"].as_str().unwrap_or(""), still_needed) {
                i["art"] = json!(self.art_url(&self.mpris.art_token(&found)));
            }
        }
        if radio && i["playing"] == true {
            self.paused.lock().insert(player, i.clone());
        }
        i
    }

    /// A Twitch stream: browsers only pass on "Name - Twitch". Show the stream's title, the streamer's
    /// name and profile picture, the category, and how long they've been live.
    /// True for a Twitch channel.
    fn fill_from_twitch(self: &Arc<Self>, i: &mut Value) -> bool {
        let Some(login) = i.as_object_mut().and_then(|o| o.remove("twitch")).and_then(|v| v.as_str().map(str::to_string)) else { return false };
        if i["empty"] == true {
            return false;
        }
        // "Name - Twitch" → "Name", from Twitch
        if let Some(t) = i["title"].as_str().and_then(|t| t.strip_suffix("- Twitch").or_else(|| t.strip_suffix("| Twitch"))) {
            i["title"] = json!(t.trim());
            if i["artist"].as_str().is_none_or(str::is_empty) {
                i["artist"] = json!("Twitch");
            }
        }
        if self.api.settings()["twitch_lookup"].as_bool() == Some(false) {
            return true;
        }
        let Some(c) = self.live.get(&login) else { return true }; // until Twitch answers
        if c["missing"] == true {
            return true;
        }
        let name = c["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&login).to_string();
        let title = c["title"].as_str().filter(|s| !s.is_empty());
        i["title"] = json!(title.unwrap_or(&name));
        i["artist"] = json!(name);
        i["album"] = c["game"].clone();
        if let Some(img) = c["image"].as_str().filter(|s| s.starts_with("http")) {
            i["art"] = json!(self.art_url(&self.mpris.art_token(img)));
        }
        if c["live"] == true {
            i["live"] = json!(true);
            i["started"] = c["started"].clone();
            i["viewers"] = c["viewers"].clone();
            i["length"] = json!(0);
        }
        true
    }

    /// Live radio: the song's length, and how far it is, if the station says (radio.rs). Returns the station's streams.
    fn fill_from_station(&self, i: &mut Value, behind: f64) -> Option<delay::Streams> {
        let url = i.as_object_mut().and_then(|o| o.remove("url"));
        if i["empty"] == true || i["live"] != true || !i["started"].is_null() {
            return None;
        }
        let text = |k: &str| i[k].as_str().unwrap_or("").to_string();
        let at = i["at"].as_f64().unwrap_or(0.0) / 1000.0;
        let (title, station) = (text("title"), text("album"));
        let s = if i["playing"] == true { self.radio.get(&title, &station, url.as_ref().and_then(Value::as_str).unwrap_or(""), at) } else { self.radio.known(&title, &station, at) };
        let s = s?;
        let delay = phosphor_num(&self.api.settings()["radio_delay"]).unwrap_or(0.0);
        i["length"] = json!(s.length);
        i["position"] = json!(((at - s.started - behind - delay) * 100.0).round() / 100.0);
        s.streams
    }

    /// Browsers often report YouTube Music with just the song title (a Firefox web app, for one). When the
    /// YouTube Music userscript is connected and plays the same song, take the artist, album, cover and
    /// timing from it instead.
    fn fill_from_ytmusic(&self, i: &mut Value) {
        if i["empty"] == true || i["ytm"] != true {
            return;
        }
        let yt = self.ytmusic.get();
        if yt.is_null() {
            return; // no tab connected, or the plugin is off
        }
        let norm = |v: &Value| v.as_str().unwrap_or("").to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let (ours, theirs) = (norm(&i["title"]), norm(&yt["title"]));
        // The tab title may have been split into song and artist the wrong way round, so look for the
        // userscript's song anywhere in what we have.
        let both = format!("{} {}", norm(&i["artist"]), ours);
        let same = ours == theirs || ours.starts_with(&theirs) || (!theirs.is_empty() && (both.contains(&theirs) || theirs.contains(&ours)))
            || ours == "unknown" || ours == "youtube music" || ours.is_empty();
        if !same {
            return;
        }
        for k in ["title", "artist", "album"] {
            if yt[k].as_str().is_some_and(|s| !s.is_empty()) {
                i[k] = yt[k].clone();
            }
        }
        if let Some(src) = yt["art"].as_str().filter(|s| s.starts_with("https://")) {
            i["art"] = json!(self.art_url(&self.mpris.art_token(src)));
        }
        // the browser leaves out the length (and so the position) sometimes: use the page's
        if i["length"].as_f64().unwrap_or(0.0) <= 0.0
            && let (Some(d), Some(p)) = (yt["duration"].as_f64(), yt["position"].as_f64()) {
                let playing = yt["playing"] == true;
                i["length"] = json!(d);
                i["position"] = json!(p);
                i["at"] = yt["at"].clone();
                i["rate"] = json!(if playing { 1.0 } else { 0.0 });
            }
    }

    /// Measures how late this player is, once each time it tunes in (three tries).
    fn measure_delay(self: &Arc<Self>, tune: &Value, title: &str, streams: delay::Streams) {
        let (Some(bus), Some(pid), Some(n)) = (tune[0].as_str(), tune[1].as_u64().filter(|p| *p > 0), tune[2].as_u64()) else { return };
        if self.api.settings()["radio_auto_delay"] != true {
            return;
        }
        let tries = {
            let mut all = self.measuring.lock();
            let e = all.entry(bus.to_string()).or_insert((u64::MAX, 0, Some(std::time::Instant::now())));
            let Some(ended) = e.2 else { return }; // busy
            let again = e.0 == n;
            if again && (e.1 >= 3 || ended.elapsed().as_secs() < 60) {
                return;
            }
            *e = (n, if again { e.1 + 1 } else { 1 }, None);
            e.1
        };
        let (me, bus, title) = (self.clone(), bus.to_string(), title.to_string());
        self.api.task(async move {
            let guess = async {
                if let Some(d) = delay::guess(&me.api.http(), &streams).await {
                    me.mpris.set_delay(&bus, n, d, false);
                }
            };
            let found = |d: f64| {
                tracing::info!("radio delay: {d:.1} s");
                me.mpris.set_delay(&bus, n, d, true)
            };
            let (_, r) = tokio::join!(guess, delay::measure(pid as u32, &title, &streams, || me.mpris.tuned(&bus, n), found));
            let done = match &r {
                Ok(()) => true,
                Err(e) => {
                    tracing::info!("radio delay: couldn't measure it: {e:#}");
                    false
                }
            };
            me.measuring.lock().insert(bus, (n, if done { 3 } else { tries }, Some(std::time::Instant::now())));
            if !done {
                me.mpris.emit(); // it may have tuned in again meanwhile
            }
        });
    }

    /// The station's own words for what `info` says is playing.
    fn station_lyrics(&self, i: &Value) -> Option<String> {
        if i["live"] != true || !i["started"].is_null() {
            return None;
        }
        self.radio.known(i["title"].as_str()?, i["album"].as_str().unwrap_or(""), i["at"].as_f64()? / 1000.0)?.lyrics
    }

    async fn control(&self, settings: &Value, method: &str, offset: Option<i64>) -> Result<()> {
        let wanted = settings["player"].as_str().unwrap_or("");
        if self.mpris.available.load(Ordering::Relaxed) {
            return self.mpris.command(wanted, method, offset).await;
        }
        let code = match method {
            "PlayPause" => Some(179),
            "Next" => Some(176),
            "Previous" => Some(177),
            "Stop" => Some(178),
            _ => None,
        };
        if cfg!(target_os = "windows")
            && let Some(c) = code {
                run_cmd(&["powershell", "-NoProfile", "-Command", &format!("(New-Object -ComObject WScript.Shell).SendKeys([char]{c})")]).await?;
                return Ok(());
            }
        if cfg!(target_os = "macos") && code.is_some() {
            let verb = match method { "PlayPause" => "playpause", "Next" => "next track", "Previous" => "previous track", _ => "pause" };
            run_cmd(&["osascript", "-e", &format!("tell application \"Music\" to {verb}")]).await?;
            return Ok(());
        }
        Err(anyhow!(self.mpris.error.lock().clone().unwrap_or_else(|| "No media player found".into())))
    }

    /// Call paint with fresh info now and whenever a player changes, until the key goes away.
    async fn follow(self: &Arc<Self>, ctx: &Ctx, paint: impl Fn(&Value)) -> Result<()> {
        let mut rx = self.mpris.subscribe();
        let wanted = ctx.str("player");
        let mut yt = self.ytmusic.watch();
        loop {
            paint(&self.info(&wanted));
            tokio::select! {
                r = rx.changed() => if r.is_err() { std::future::pending::<()>().await },
                r = yt.changed() => if r.is_err() { std::future::pending::<()>().await },
            }
        }
    }
}

fn phosphor_num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn player_field() -> Value {
    json!({"key": "player", "label": "Player", "type": "text", "suggest": true, "placeholder": "Any (the one playing)",
           "help": "Leave empty to follow whatever is playing, or type part of a player name (spotify, firefox…)."})
}

/// What kind of picture this is, by its first bytes.
fn image_type(d: &[u8]) -> Option<&'static str> {
    match d {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'B', b'M', ..] => Some("image/bmp"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', b'f', ..] => Some("image/avif"),
        _ => None,
    }
}

async fn fetch_art(api: &PluginApi, src: &str) -> Result<(Vec<u8>, String)> {
    if let Some(path) = src.strip_prefix("file://") {
        let path = url::Url::parse(src).ok().and_then(|u| u.to_file_path().ok()).unwrap_or_else(|| path.into());
        let mime = mime_guess::from_path(&path).first_or_octet_stream().to_string();
        let meta = std::fs::metadata(&path)?;
        if !meta.is_file() || meta.len() > 10_000_000 {
            bail!("not an image");
        }
        let data = std::fs::read(&path)?;
        // Chromium's covers are temporary files without an extension: go by what's in them
        let mime = image_type(&data).map(String::from).or_else(|| mime.starts_with("image/").then_some(mime)).ok_or_else(|| anyhow!("not an image"))?;
        return Ok((data, mime));
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        let mut cands = vec![src.to_string()];
        if src.contains("/maxresdefault.jpg") {
            cands.push(src.replace("/maxresdefault.jpg", "/mqdefault.jpg")); // not every video has an HD thumbnail
        }
        for u in cands {
            let res = api.http().get(&u).send().await?;
            if res.status().is_success() {
                let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                if !ct.starts_with("image/") {
                    bail!("not an image");
                }
                return Ok((res.bytes().await?.to_vec(), ct));
            }
        }
    }
    bail!("no art")
}

/// A cover's picture, from the cache or fetched (and kept) now.
async fn cover_bytes(m: &Media, cache: &Mutex<VecDeque<Cover>>, token: &str) -> Result<(Vec<u8>, String)> {
    if let Some(h) = cache.lock().iter().find(|(t, ..)| t == token).map(|(_, d, c)| (d.clone(), c.clone())) {
        return Ok(h);
    }
    let src = m.mpris.art_source(token).ok_or_else(|| anyhow!("unknown"))?;
    let (d, c) = fetch_art(&m.api, &src).await?;
    let mut cache = cache.lock();
    cache.push_back((token.to_string(), d.clone(), c.clone()));
    if cache.len() > 40 {
        cache.pop_front();
    }
    Ok((d, c))
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let mpris = Mpris::new();
    if cfg!(target_os = "linux") {
        api.task(mpris.clone().run());
    } else {
        *mpris.error.lock() = Some("Media info is Linux-only for now (controls still work)".into());
    }
    {
        let (mp, api2, mut rx) = (mpris.clone(), api.clone(), api.watch_settings());
        *mp.levels.lock() = Levels::from_settings(&api.settings());
        *mp.hide.lock() = Hide::from_settings(&api.settings());
        api.task(async move {
            while rx.changed().await.is_ok() {
                *mp.levels.lock() = Levels::from_settings(&api2.settings());
                *mp.hide.lock() = Hide::from_settings(&api2.settings());
                mp.emit();
            }
        });
    }
    let mp = mpris.clone();
    let covers = CoverLookup::new(api.clone(), Arc::new(move || mp.emit())); // repaint every media key once a cover arrives
    let mp = mpris.clone();
    let live = LiveLookup::new(api.clone(), Arc::new(move || mp.emit())); // and once Twitch says who's streaming
    let mp = mpris.clone();
    let radio = RadioLookup::new(api.clone(), Arc::new(move || mp.emit())); // and once a station says what's on
    let media = Arc::new(Media { api: api.clone(), mpris: mpris.clone(), covers, live, ytmusic: api.follow("ytmusic/now"), radio, paused: Mutex::default(), measuring: Mutex::default() });

    // Cover art, fetched by Phosphor so decks on other devices can show local files too.
    let cache: Arc<Mutex<VecDeque<Cover>>> = Arc::default();
    {
        // Which cover is showing (what media keys show by default), for lights that match it. The picture is at art?t=<this>.
        let (m, mut rx, mut asked) = (media.clone(), mpris.subscribe(), api.followers());
        api.task(async move {
            let mut last = None;
            loop {
                let now = if asked.borrow_and_update().contains_key("cover") {
                    let info = m.info("");
                    if info["empty"] == true { Value::Null } else { info["art"].as_str().and_then(|a| a.split("t=").nth(1)).map_or(Value::Null, |t| json!(t)) }
                } else {
                    Value::Null
                };
                if last.as_ref() != Some(&now) {
                    m.api.publish("cover", now.clone());
                    last = Some(now);
                }
                tokio::select! {
                    r = rx.changed() => if r.is_err() { return },
                    r = asked.changed() => if r.is_err() { return },
                }
            }
        });
    }
    {
        let (m, cache) = (media.clone(), cache.clone());
        api.route("art", move |q: HashMap<String, String>| {
            let (m, cache) = (m.clone(), cache.clone());
            async move {
                let token = q.get("t").cloned().unwrap_or_default();
                let (data, ct) = cover_bytes(&m, &cache, &token).await?;
                Ok(RouteResponse { status: 200, content_type: ct, body: data, cache: Some("private, max-age=86400".into()) })
            }
        });
    }

    {
        let mp = mpris.clone();
        api.route("sources", move |_: HashMap<String, String>| {
            let mp = mp.clone();
            async move {
                Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&json!({"sources": mp.sources()}))?, cache: None })
            }
        });
    }

    let mp = mpris.clone();
    let lyrics = Lyrics::new(api.clone(), Arc::new(move || mp.emit()));
    {
        let l = lyrics.clone();
        api.route("lyrics", move |q: HashMap<String, String>| {
            let l = l.clone();
            async move {
                let v = l.lines(q.get("id").map(String::as_str).unwrap_or(""));
                Ok(RouteResponse { status: if v.is_some() { 200 } else { 404 }, content_type: "application/json".into(),
                                   body: serde_json::to_vec(&v.unwrap_or(Value::Null))?, cache: None })
            }
        });
    }

    let suggest = {
        let mp = mpris.clone();
        move |field: &str, _s: &Value| -> Vec<Value> {
            if field == "player" { mp.identities().into_iter().map(Value::String).collect() } else { vec![] }
        }
    };

    let (m1, m2, m3, m4) = (media.clone(), media.clone(), media.clone(), media.clone());
    let mut actions = vec![
        Action::new("now-playing", "Now Playing").icon("i:music").size(2, 2)
            .desc("Cover art, title, artist and progress. Works at any size: 1×1, 2×2, wide…")
            .fields(json!([player_field(),
                {"key": "on_press", "label": "When pressed", "type": "select", "default": "play_pause",
                 "options": [{"value": "play_pause", "label": "Play / pause"}, {"value": "next", "label": "Next track"}, {"value": "none", "label": "Nothing"}]},
                {"key": "layout", "label": "Layout", "type": "select", "default": "auto", "help": "Auto picks the best layout for the key's shape.",
                 "options": [{"value": "auto", "label": "Auto"}, {"value": "cover", "label": "Cover with text over it"},
                             {"value": "card", "label": "Cover beside text"}, {"value": "stack", "label": "Cover above text"},
                             {"value": "text", "label": "Text only (cover as backdrop)"}, {"value": "art", "label": "Cover only"},
                             {"value": "terminal", "label": "Terminal readout"}, {"value": "hifi", "label": "Hi-fi display (big time counter)"},
                             {"value": "ticker", "label": "Ticker (one scrolling line, good for half keys)"},
                             {"value": "vinyl", "label": "Vinyl record (spins while playing)"},
                             {"value": "cassette", "label": "Cassette tape (reels turn while playing)"},
                             {"value": "polaroid", "label": "Polaroid (a crooked photo print, the song written under it)"},
                             {"value": "cd", "label": "CD (the cover printed on a spinning disc)"},
                             {"value": "radio", "label": "Radio tuner (the needle crosses the dial as the song plays)"}]},
                {"key": "indicator", "label": "Playing indicator", "type": "select", "default": "wave",
                 "options": [{"value": "wave", "label": "Wave"}, {"value": "dot", "label": "Blinking cursor"},
                             {"value": "icon", "label": "Play / pause icon"}, {"value": "none", "label": "None"}]},
                {"key": "time", "label": "Time", "type": "select", "default": "both",
                 "options": [{"value": "both", "label": "Elapsed and length"}, {"value": "remaining", "label": "Time left"}, {"value": "none", "label": "Hide"}]},
                {"key": "progress", "label": "Progress bar", "type": "toggle", "default": true},
                {"key": "progressLayout", "label": "Progress bar position", "type": "select", "default": "above",
                 "options": [{"value": "above", "label": "Above the times"}, {"value": "between", "label": "Between the times (1:23 ▬▬▬ 3:45)"}]},
                {"key": "textFit", "label": "Long titles", "type": "select", "default": "scroll",
                 "options": [{"value": "scroll", "label": "Scroll (rolling text)"}, {"value": "shrink", "label": "Shrink to fit"},
                             {"value": "wrap", "label": "Wrap onto two lines"}]},
                {"key": "scrollSpeed", "label": "Scroll speed", "type": "select", "default": "1",
                 "help": "How fast long titles roll on this key. Settings → Look → Scroll speed still scales every key.",
                 "options": [{"value": "0.4", "label": "Very slow"}, {"value": "0.65", "label": "Slow"}, {"value": "1", "label": "Normal"},
                             {"value": "1.6", "label": "Fast"}, {"value": "2.5", "label": "Very fast"}]},
                {"key": "scrollStyle", "label": "Scroll style", "type": "select", "default": "loop",
                 "options": [{"value": "loop", "label": "Loop (marquee)"}, {"value": "bounce", "label": "Back and forth"}]}]))
            .on_suggest(suggest.clone())
            .on_press(move |ctx| {
                let m = m1.clone();
                async move {
                    match ctx.str("on_press").as_str() {
                        "none" => Ok(()),
                        "next" => m.control(&ctx.settings, "Next", None).await,
                        _ => m.control(&ctx.settings, "PlayPause", None).await,
                    }
                }
            })
            .on_mount(move |ctx| {
                let m = m2.clone();
                async move { m.follow(&ctx, |i| ctx.set(json!({"view": "media", "media": i}))).await }
            })
            .background(), // what's playing also drives the art background, status line and idle screen
        Action::new("play-pause", "Play / Pause").icon("i:play").desc("Toggles playback. Shows the cover behind the icon.")
            .fields(json!([player_field(), {"key": "show_art", "label": "Cover art background", "type": "toggle", "default": true}]))
            .on_suggest(suggest.clone())
            .on_press(move |ctx| {
                let m = m3.clone();
                async move { m.control(&ctx.settings, "PlayPause", None).await }
            })
            .on_mount(move |ctx| {
                let m = m4.clone();
                async move {
                    let show = ctx.bool("show_art", true);
                    m.follow(&ctx, |i| {
                        let playing = i["playing"] == true;
                        let art = if show && i["empty"] != true { i["art"].clone() } else { Value::Null };
                        ctx.set(json!({"icon": if playing { "i:pause" } else { "i:play" }, "image": art.clone(),
                                       "dim": if art.is_null() { Value::Null } else { json!(true) }}));
                    }).await
                }
            }),
    ];
    for (id, name, icon, method, desc) in [
        ("next", "Next Track", "i:skip-forward", "Next", "Skips to the next track."),
        ("previous", "Previous Track", "i:skip-back", "Previous", "Goes back a track."),
        ("stop", "Stop", "i:stop", "Stop", "Stops playback."),
    ] {
        let m = media.clone();
        actions.push(Action::new(id, name).icon(icon).desc(desc).fields(json!([player_field()])).on_suggest(suggest.clone())
            .on_press(move |ctx| {
                let m = m.clone();
                async move { m.control(&ctx.settings, method, None).await }
            }));
    }
    let (ml1, ml2) = (media.clone(), media.clone());
    actions.push(Action::new("lyrics", "Lyrics").icon("i:mic").size(4, 2)
        .desc("The words of the playing song, scrolling in time. Press for a full-screen view. Found on LRCLIB: only the title and artist are sent.")
        .fields(json!([
            {"key": "on_press", "label": "When pressed", "type": "select", "default": "full",
             "options": [{"value": "full", "label": "Full-screen lyrics"}, {"value": "play_pause", "label": "Play / pause"}, {"value": "none", "label": "Nothing"}]},
            {"key": "size", "label": "Text size", "type": "select", "default": "m",
             "options": [{"value": "s", "label": "Small (more lines)"}, {"value": "m", "label": "Medium"}, {"value": "l", "label": "Large"}]},
            {"key": "align", "label": "Align", "type": "select", "default": "center", "options": [{"value": "center", "label": "Centre"}, {"value": "left", "label": "Left"}]},
            {"key": "offset", "label": "Timing (seconds)", "type": "number", "default": 0, "min": -10, "max": 10, "step": 0.1, "help": "Higher shows each line earlier; below 0 shows it later."},
            {"key": "toggle", "label": "Buttons in the corners", "type": "toggle", "default": true, "help": "The clock moves the words earlier or later, for this song. The microphone turns them off (the song's name shows instead), on that device only. On radio stations with their own words, the other one changes between those and LRCLIB's."},
            {"key": "empty", "label": "When there are no lyrics", "type": "select", "default": "text",
             "options": [{"value": "text", "label": "Just say so"}, {"value": "dancer", "label": "A little dancer"}, {"value": "gif", "label": "Your picture or GIF"}],
             "help": "Also while nothing plays, and for instrumentals. Dancers dance while music plays and doze while it doesn't."},
            {"key": "dancer", "label": "Dancer", "type": "select", "default": "blob", "only": {"empty": ["dancer"]},
             "options": [{"value": "blob", "label": "Blob"}, {"value": "bot", "label": "Robot"}, {"value": "ghost", "label": "Ghost"}, "@dancers"]},
            {"key": "gif", "label": "Picture or GIF", "type": "image", "default": "", "only": {"empty": ["gif"]}},
            {"key": "gif_style", "label": "Picture style", "type": "select", "default": "theme", "only": {"empty": ["gif"]},
             "options": [{"value": "theme", "label": "Like album art (Look → Album art)"}, {"value": "dither", "label": "Colour pixels"}, {"value": "mono", "label": "Phosphor pixels"},
                         {"value": "tint", "label": "Tinted"}, {"value": "color", "label": "Full colour"}],
             "help": "A GIF pauses while a song is paused, and keeps moving when nothing is playing."},
            player_field()]))
        .on_suggest(suggest.clone())
        .on_press(move |ctx| {
            let m = ml1.clone();
            async move {
                match ctx.str("on_press").as_str() {
                    "none" => {}
                    "play_pause" => m.control(&ctx.settings, "PlayPause", None).await?,
                    _ => if let Some(c) = &ctx.client { c.send(&json!({"t": "lyrics", "id": ctx.key_id})); },
                }
                Ok(())
            }
        })
        .on_mount(move |ctx| {
            let (m, l) = (ml2.clone(), lyrics.clone());
            async move {
                m.follow(&ctx, |i| {
                    let ly = if i["empty"] == true { json!({"status": "idle"}) }
                        else if let Some(mut v) = m.station_lyrics(i).and_then(|t| l.given(&t)) {
                            // the station has words: they or the usual ones, as chosen (the button on the key)
                            let usual = m.api.settings()["radio_lyrics"] == "search";
                            if usual {
                                v = l.get(i["title"].as_str().unwrap_or(""), i["artist"].as_str().unwrap_or(""), i["length"].as_f64().unwrap_or(0.0));
                            }
                            v["source"] = json!(if usual { "search" } else { "station" });
                            v
                        }
                        else if i["live"] == true && m.radio.pending(i["title"].as_str().unwrap_or("")) { json!({"status": "loading"}) }
                        else { l.get(i["title"].as_str().unwrap_or(""), i["artist"].as_str().unwrap_or(""), i["length"].as_f64().unwrap_or(0.0)) };
                    ctx.set(json!({"view": "lyrics", "media": i, "lyrics": ly}));
                }).await
            }
        })
        .background()); // carries what's playing, like Now Playing
    let m5 = media.clone();
    actions.push(Action::new("seek", "Seek").icon("i:fast-forward").desc("Jumps forward or back by some seconds.")
        .fields(json!([{"key": "seconds", "label": "Seconds (negative goes back)", "type": "number", "default": 10}, player_field()]))
        .on_suggest(suggest.clone())
        .on_press(move |ctx| {
            let m = m5.clone();
            async move { m.control(&ctx.settings, "Seek", Some((ctx.f64("seconds", 10.0) * 1e6) as i64)).await }
        })
        .on_mount(|ctx| async move {
            let s = ctx.f64("seconds", 10.0);
            let sub = format!("{}{}S", if s >= 0.0 { "+" } else { "−" }, trim_num(s.abs()));
            ctx.set(json!({"icon": if s >= 0.0 { "i:fast-forward" } else { "i:rewind" }, "sub": sub}));
            std::future::pending::<()>().await;
            Ok(())
        }));
    let (m6, m7) = (media.clone(), media.clone());
    actions.push(Action::new("position", "Song Position").icon("i:music").size(1, 1).desc("Shows how far the song is. Drag to jump to another part; it jumps when you let go.")
        .fields(json!([player_field()]))
        .on_suggest(suggest)
        .on_value(move |ctx| {
            let m = m6.clone();
            async move {
                let i = m.info(&ctx.str("player"));
                let length = i["length"].as_f64().unwrap_or(0.0);
                if length <= 0.0 || i["live"] == true {
                    return Err(anyhow!("{}", if i["empty"] == true { "Nothing is playing" } else { "This can't be skipped through" }));
                }
                // the very end would go to the next song
                let to = (ctx.value.unwrap_or(0.0) / 100.0 * length).min(length - 1.0);
                m.control(&ctx.settings, "Seek", Some(((to - position(&i)) * 1e6) as i64)).await
            }
        })
        .on_release_only()
        .on_mount(move |ctx| {
            let m = m7.clone();
            async move {
                loop {
                    let i = m.info(&ctx.str("player"));
                    let length = i["length"].as_f64().unwrap_or(0.0);
                    let at = position(&i);
                    let clock = |s: f64| { let s = s.max(0.0) as i64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } };
                    let playing = i["empty"] != true;
                    ctx.set(json!({"value": if length > 0.0 { (at / length * 100.0).round().clamp(0.0, 100.0) } else { 0.0 }, "length": if length > 0.0 { json!(length) } else { Value::Null },
                                   "sub": if !playing { "–".to_string() } else if length > 0.0 { clock(at.min(length)) } else { "LIVE".into() }}));
                    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                }
            }
        }));
    actions
}

/// Where the song is now, in seconds: players only say it now and then.
fn position(i: &Value) -> f64 {
    let f = |k: &str| i[k].as_f64().unwrap_or(0.0);
    f("position") + (phosphor_sdk::now_secs() - f("at") / 1000.0).max(0.0) * f("rate")
}

fn trim_num(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") }
}
