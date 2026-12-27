//! Govee Lights: power, brightness and colour for Govee lights on the home network, gradients and the
//! music cover's colours along their segments, and Music Mirror, which shows the sound on the light the
//! way the Audio Visualizer shows it on keys (see mirror.rs). Over the LAN protocol (lan.rs): no
//! account or cloud. "LAN Control" has to be on for each light in the Govee Home app.

mod colours;
mod lan;
mod mirror;
mod music;
#[cfg(test)]
mod tests;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use phosphor_sdk::{Action, Ctx, Follow, PluginApi};
use colours::*;
use lan::{colour_data, Lan, Rgb, Status};
use mirror::{Look, Mirror, Style};
use music::Heard;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Gradient,
    Cover,
    Music,
    Test,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::Gradient => "gradient",
            Kind::Cover => "cover",
            Kind::Music => "music",
            Kind::Test => "test",
        }
    }
    fn parse(s: &str) -> Option<Kind> {
        [Kind::Gradient, Kind::Cover, Kind::Music].into_iter().find(|k| k.key() == s)
    }
}

/// Something streaming to the lights' segments, started by a key.
struct Effect {
    key: String,
    kind: Kind,
    settings: Value,
    task: AbortHandle,
    /// How the lights were before, to put back when it's stopped
    before: Vec<(IpAddr, Status)>,
}

/// What the running effect is doing, for keys and the debug panel.
#[derive(Default)]
struct Live {
    note: Option<String>,
    bands: Vec<f32>,
    level: f32,
    sent: Vec<Rgb>,
    cover: Vec<Rgb>,
    frames: u64,
    rate: f32,
}

struct Lights {
    api: Arc<PluginApi>,
    lan: Arc<Lan>,
    effect: Mutex<Option<Effect>>,
    live: Mutex<Live>,
    /// The cover the Media plugin shows now, and the colours of the last one looked at
    showing: Follow,
    cover: Mutex<Option<(String, Option<Vec<Rgb>>)>>,
    /// Keys showing the lights now (status is kept up to date while there are any)
    watchers: watch::Sender<usize>,
}

struct Watching(Arc<Lights>);
impl Drop for Watching {
    fn drop(&mut self) {
        self.0.watchers.send_modify(|n| *n = n.saturating_sub(1));
    }
}

fn lit(on: bool) -> Value {
    if on { json!(true) } else { Value::Null }
}

fn titled(ctx: &Ctx, auto: &str) -> Value {
    if ctx.key["title"].as_str().is_some_and(|t| !t.is_empty()) { Value::Null } else { json!(auto) }
}

impl Lights {
    fn segments(&self) -> usize {
        phosphor_sdk::num(&self.api.settings()["segments"]).unwrap_or(10.0).clamp(1.0, 255.0) as usize
    }

    fn rate(&self) -> f32 {
        phosphor_sdk::num(&self.api.settings()["rate"]).unwrap_or(30.0).clamp(5.0, 60.0) as f32
    }

    fn accent(&self) -> Rgb {
        hex(&self.api.status().accent).unwrap_or([0x33, 0xff, 0x66])
    }

    fn running(&self) -> Option<(String, Kind)> {
        self.effect.lock().as_ref().map(|e| (e.key.clone(), e.kind))
    }

    /// How the lights are now, as far as known.
    fn snapshot(&self) -> Vec<(IpAddr, Status)> {
        self.lan.targets().into_iter().filter_map(|ip| Some((ip, self.lan.light(ip)?.status?))).collect()
    }

    async fn turn_on(&self) -> Result<()> {
        let off = self.lan.targets().iter().any(|ip| self.lan.light(*ip).and_then(|l| l.status).is_none_or(|s| !s.on));
        if off || self.lan.targets().is_empty() {
            let sent = self.lan.send_all("turn", json!({"value": 1})).await?;
            self.lan.assume(&sent, |s| s.on = true);
        }
        Ok(())
    }

    /// Stops what's streaming; puts the lights back how they were before it if `restore`.
    async fn stop(&self, restore: bool) {
        let Some(e) = self.effect.lock().take() else { return };
        e.task.abort();
        self.api.storage.set("effect", Value::Null);
        self.lan.stream(false).await;
        if restore {
            for (ip, st) in e.before {
                if !st.on {
                    let _ = self.lan.send(ip, "turn", json!({"value": 0})).await;
                    continue;
                }
                let _ = self.lan.send(ip, "colorwc", colour_data((!st.white()).then_some(st.rgb), st.kelvin)).await;
                let _ = self.lan.send(ip, "brightness", json!({"value": st.brightness.max(1)})).await;
            }
            self.lan.ask().await;
        }
        *self.live.lock() = Live::default();
        self.lan.bump();
    }

    /// Starts an effect for a key (replacing one running: the lights go back to how they were before that).
    async fn start(self: &Arc<Self>, key: &str, kind: Kind, settings: Value, before: Option<Vec<(IpAddr, Status)>>) -> Result<()> {
        let earlier = self.effect.lock().as_ref().map(|e| e.before.clone());
        self.stop(false).await;
        if self.lan.targets().is_empty() {
            self.lan.scan().await;
            tokio::time::sleep(Duration::from_millis(900)).await;
            if self.lan.targets().is_empty() {
                bail!("No Govee light found. Turn on LAN Control for it in the Govee Home app");
            }
        }
        let before = before.or(earlier).unwrap_or_else(|| self.snapshot());
        self.turn_on().await?;
        if settings["boost"] == true {
            let sent = self.lan.send_all("brightness", json!({"value": 100})).await?;
            self.lan.assume(&sent, |s| s.brightness = 100);
        }
        self.lan.stream(true).await;
        let me = self.clone();
        let s = settings.clone();
        let task = self.api.task(async move {
            match kind {
                Kind::Music => me.run_music(s).await,
                Kind::Test => me.run_test().await,
                _ => me.run_colours(kind, s).await,
            }
        });
        *self.live.lock() = Live::default();
        if kind != Kind::Test {
            let saved = before.iter().map(|(ip, st)| json!({"ip": ip.to_string(), "on": st.on, "brightness": st.brightness, "rgb": st.rgb, "kelvin": st.kelvin})).collect::<Vec<_>>();
            self.api.storage.set("effect", json!({"key": key, "kind": kind.key(), "settings": settings, "before": saved}));
        }
        *self.effect.lock() = Some(Effect { key: key.into(), kind, settings, task, before });
        self.lan.bump();
        Ok(())
    }

    /// The cover's colours now (Media plugin), if there's a cover with colour.
    async fn cover(&self) -> Option<Vec<Rgb>> {
        let token = self.showing.get();
        let token = token.as_str()?;
        if let Some((t, c)) = &*self.cover.lock() && t == token {
            return c.clone();
        }
        let art = self.api.fetch("media", "art", json!({"t": token})).await.ok().filter(|r| r.status == 200)?;
        let colours = tokio::task::spawn_blocking(move || cover_colours(&art.body)).await.ok().flatten();
        *self.cover.lock() = Some((token.into(), colours.clone()));
        colours
    }

    fn note(&self, n: Option<&str>) {
        let mut l = self.live.lock();
        if l.note.as_deref() != n {
            l.note = n.map(String::from);
            drop(l);
            self.lan.bump();
        }
    }

    /// Sends a frame, counting it for the debug panel.
    async fn show(&self, colours: Vec<Rgb>, woken: &mut Instant) {
        if woken.elapsed() > Duration::from_secs(10) {
            // now and then, in case the light dropped out of streaming mode (unplugged, an app)
            *woken = Instant::now();
            self.lan.stream(true).await;
        }
        {
            let mut l = self.live.lock();
            l.sent = colours.clone();
            l.frames += 1;
        }
        self.lan.frame(colours).await;
    }

    /// Gradient and Cover Colours: colours along the light, still or flowing.
    async fn run_colours(self: Arc<Self>, kind: Kind, s: Value) {
        let flow = s["motion"] == "flow";
        let speed = phosphor_sdk::num(&s["speed"]).unwrap_or(3.0) as f32 / 40.0; // times round a second
        let custom = [s["bottom"].as_str(), s["middle"].as_str(), s["top"].as_str()].map(|c| c.and_then(hex));
        let t0 = Instant::now();
        let mut woken = Instant::now();
        let mut cover: Option<Vec<Rgb>> = None;
        let mut looked: Option<Instant> = None;
        loop {
            let stops = if kind == Kind::Cover {
                if looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                    looked = Some(Instant::now());
                    if let Some(c) = self.cover().await {
                        cover = Some(c);
                    }
                    self.note(cover.is_none().then_some("NO COVER"));
                    self.live.lock().cover = cover.clone().unwrap_or_default();
                }
                let c = cover.clone().unwrap_or_else(|| vec![self.accent()]);
                if s["look"] == "main" { vec![c[0]] } else { c }
            } else {
                match s["preset"].as_str().unwrap_or("phosphor") {
                    "custom" => custom.iter().map(|c| c.unwrap_or(self.accent())).collect(),
                    p => theme(p, self.accent(), None, self.accent()),
                }
            };
            let shift = if flow { t0.elapsed().as_secs_f32() * speed } else { 0.0 };
            let frame = gradient(&stops, self.segments(), shift);
            self.show(frame, &mut woken).await;
            tokio::time::sleep(if flow { Duration::from_millis(50) } else { Duration::from_millis(700) }).await;
        }
    }

    /// Music Mirror: each visualizer frame straight onto the light.
    async fn run_music(self: Arc<Self>, s: Value) {
        let mut mirror = Mirror::new(Look::from(&s));
        let theme_name = s["colours"].as_str().unwrap_or("phosphor").to_string();
        let custom = s["custom"].as_str().and_then(hex).unwrap_or(self.accent());
        let mut woken = Instant::now();
        let mut last = Instant::now();
        let mut sent_at = Instant::now() - Duration::from_secs(1);
        let mut counted = (Instant::now(), 0u32);
        let mut cover: Option<Vec<Rgb>> = None;
        let mut cover_job: Option<tokio::task::JoinHandle<Option<Vec<Rgb>>>> = None;
        let mut looked: Option<Instant> = None;
        loop {
            let n = mirror.look.bands(self.segments());
            let Some(mut music) = music::listen(&self.api, n).await else {
                self.note(Some("Turn on the Audio Visualizer plugin: Music Mirror listens through it"));
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            self.note(None);
            loop {
                let heard = music.next(Duration::from_millis(120)).await;
                let n = self.segments();
                let bands = match heard {
                    Heard::Gone => break,
                    Heard::Quiet => vec![0.0; mirror.look.bands(n)],
                    Heard::Sound(b) if b.len() == mirror.look.bands(n) => b,
                    Heard::Sound(_) => break, // the light has other segments now: listen again
                };
                if theme_name == "cover" {
                    if cover_job.as_ref().is_some_and(|j| j.is_finished())
                        && let Some(j) = cover_job.take()
                        && let Ok(Some(c)) = j.await {
                            cover = Some(c);
                        }
                    if cover_job.is_none() && looked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                        looked = Some(Instant::now());
                        let me = self.clone();
                        cover_job = Some(tokio::spawn(async move { me.cover().await }));
                    }
                }
                let stops = theme(&theme_name, self.accent(), cover.as_deref(), custom);
                let dt = last.elapsed().as_secs_f32().clamp(0.001, 0.25);
                last = Instant::now();
                let frame = mirror.frame(&bands, n, dt, &stops);
                {
                    let mut l = self.live.lock();
                    l.bands = bands;
                    l.level = mirror.level;
                    l.cover = cover.clone().unwrap_or_default();
                }
                // no faster than the update rate (the visualizer may run faster)
                if sent_at.elapsed().as_secs_f32() < 0.9 / self.rate() {
                    continue;
                }
                sent_at = Instant::now();
                self.show(frame, &mut woken).await;
                counted.1 += 1;
                if counted.0.elapsed() > Duration::from_secs(1) {
                    self.live.lock().rate = counted.1 as f32 / counted.0.elapsed().as_secs_f32();
                    counted = (Instant::now(), 0);
                    self.lan.bump();
                }
            }
        }
    }

    /// Segment test: a white segment climbs the light, one segment at a time, twice.
    async fn run_test(self: Arc<Self>) {
        let mut woken = Instant::now();
        let n = self.segments();
        for step in 0..n * 2 {
            let i = step % n;
            let frame = (0..n).map(|k| if k == i { [255, 255, 255] } else if k < i { [0, 0, 60] } else { [0, 0, 0] }).collect();
            self.show(frame, &mut woken).await;
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        let me = self.clone();
        tokio::spawn(async move { me.stop(true).await });
    }

    // ── keys ──

    async fn live(self: Arc<Self>, ctx: Ctx, paint: fn(&Lights, &Ctx) -> Value) -> Result<()> {
        let mut rx = self.lan.changed.subscribe();
        self.watchers.send_modify(|n| *n += 1);
        let _w = Watching(self.clone());
        if self.lan.first().is_none_or(|(_, st)| st.is_none()) {
            let lan = self.lan.clone();
            tokio::spawn(async move {
                if lan.targets().is_empty() && lan.searched.lock().is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                    lan.scan().await;
                }
                lan.ask().await;
            });
        }
        loop {
            ctx.set(paint(&self, &ctx));
            rx.changed().await?;
        }
    }

    fn status(&self) -> Option<Status> {
        self.lan.first().and_then(|(_, s)| s)
    }

    fn paint_power(&self, ctx: &Ctx) -> Value {
        let st = self.status();
        let sub = match (self.lan.missing(), st) {
            (Some(m), _) => m.to_string(),
            (_, Some(s)) if s.on => format!("{}%", s.brightness),
            _ => "OFF".into(),
        };
        json!({"title": titled(ctx, "Lamp"), "icon": "i:bulb", "sub": sub, "active": lit(st.is_some_and(|s| s.on))})
    }

    fn paint_brightness(&self, ctx: &Ctx) -> Value {
        let v = self.status().map_or(0, |s| if s.on { s.brightness } else { 0 });
        let sub = self.lan.missing().map(String::from).unwrap_or_else(|| if v == 0 { "OFF".into() } else { format!("{v}%") });
        json!({"title": titled(ctx, "Brightness"), "icon": "i:sun", "value": v, "sub": sub})
    }

    fn paint_colour(&self, ctx: &Ctx) -> Value {
        let st = self.status();
        let streaming = self.running().is_some();
        let (want_rgb, want_k) = colour_of(&ctx.settings);
        let on = !streaming && st.is_some_and(|s| s.on && match want_rgb {
            Some(c) => !s.white() && s.rgb == c,
            None => s.white() && s.kelvin.abs_diff(want_k) < 60,
        });
        let sub = self.lan.missing().map(String::from).unwrap_or_else(|| match want_rgb {
            Some(c) => to_hex(c).to_uppercase(),
            None => format!("{want_k}K"),
        });
        json!({"title": titled(ctx, "Colour"), "icon": "i:palette", "sub": sub, "active": lit(on)})
    }

    fn paint_effect(&self, ctx: &Ctx, kind: Kind, title: &str, icon: &str) -> Value {
        let mine = self.running().is_some_and(|(k, _)| k == ctx.key_id);
        let sub = if mine {
            let l = self.live.lock();
            match &l.note {
                Some(n) if n.len() < 14 => n.clone(),
                Some(_) => "CHECK SETTINGS".into(),
                None if kind == Kind::Music => Style::parse(ctx.settings["style"].as_str().unwrap_or("")).name().to_uppercase(),
                None => "ON".into(),
            }
        } else {
            self.lan.missing().map(String::from).unwrap_or_else(|| "OFF".into())
        };
        json!({"title": titled(ctx, title), "icon": icon, "sub": sub, "active": lit(mine)})
    }

    async fn toggle_effect(self: &Arc<Self>, ctx: &Ctx, kind: Kind) -> Result<()> {
        if self.running().is_some_and(|(k, _)| k == ctx.key_id) {
            self.stop(ctx.settings["after"] != "stay").await;
            return Ok(());
        }
        self.start(&ctx.key_id, kind, ctx.settings.clone(), None).await
    }

    fn debug_json(&self) -> Value {
        let l = self.live.lock();
        let lights: Vec<Value> = self.lan.lights.lock().iter().map(|x| json!({
            "ip": x.ip.to_string(), "sku": x.sku,
            "status": x.status.map(|s| json!({"on": s.on, "brightness": s.brightness, "colour": to_hex(s.rgb), "kelvin": s.kelvin})),
            "heard": x.heard.map(|t| (t.elapsed().as_secs_f32() * 10.0).round() / 10.0),
        })).collect();
        let effect = self.effect.lock().as_ref().map(|e| json!({"key": e.key, "kind": e.kind.key(), "style": e.settings["style"], "colours": e.settings["colours"]}));
        json!({
            "lights": lights, "listed": self.lan.listed().iter().map(|i| i.to_string()).collect::<Vec<_>>(),
            "listening": self.lan.listening.load(std::sync::atomic::Ordering::SeqCst), "port": lan::ports().1,
            "segments": self.segments(), "rate": self.rate(), "effect": effect, "note": l.note,
            "bands": l.bands.iter().map(|b| (b * 100.0).round() / 100.0).collect::<Vec<_>>(), "level": l.level,
            "sent": l.sent.iter().map(|c| to_hex(*c)).collect::<Vec<_>>(), "cover": l.cover.iter().map(|c| to_hex(*c)).collect::<Vec<_>>(),
            "frames": l.frames, "sentRate": (l.rate * 10.0).round() / 10.0,
            "errors": self.lan.errors.load(std::sync::atomic::Ordering::Relaxed), "lastError": *self.lan.last_error.lock(),
            "log": self.lan.log.lock().iter().rev().collect::<Vec<_>>(),
        })
    }
}

/// A Colour key's colour, or (None, temperature) for white.
fn colour_of(s: &Value) -> (Option<Rgb>, u32) {
    let k = phosphor_sdk::num(&s["kelvin"]).unwrap_or(3000.0).clamp(2000.0, 9000.0) as u32;
    if s["kind"] == "white" { (None, k) } else { (Some(s["color"].as_str().and_then(hex).unwrap_or([255, 120, 40])), k) }
}

fn theme_options(with_cover: bool) -> Value {
    let mut o = vec![
        json!({"value": "phosphor", "label": "The phosphor colour"}), json!({"value": "sunset", "label": "Sunset"}),
        json!({"value": "ocean", "label": "Ocean"}), json!({"value": "aurora", "label": "Aurora"}), json!({"value": "fire", "label": "Fire"}),
        json!({"value": "candy", "label": "Candy"}), json!({"value": "teto", "label": "Teto (crimson to pink)"}),
        json!({"value": "rainbow", "label": "Rainbow"}),
    ];
    if with_cover {
        o.push(json!({"value": "cover", "label": "The music cover's colours"}));
        o.push(json!({"value": "custom", "label": "One colour"}));
    }
    Value::Array(o)
}

fn after_field() -> Value {
    json!({"key": "after", "label": "When stopped", "type": "select", "default": "restore", "options": [
        {"value": "restore", "label": "Put the light back how it was"}, {"value": "stay", "label": "Leave it as it is"}]})
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let alive = Arc::new(());
    let lan = Arc::new(Lan::new(api.clone(), &alive));
    let me = Arc::new(Lights { api: api.clone(), lan: lan.clone(), effect: Mutex::new(None), live: Mutex::new(Live::default()), showing: api.follow("media/cover"), cover: Mutex::new(None), watchers: watch::channel(0).0 });
    {
        let (lan, rx) = (lan.clone(), me.watchers.subscribe());
        api.task(async move {
            let _alive = alive;
            lan.keep_up(rx).await;
        });
    }
    {
        // other lights listed: look for them now
        let (lan, mut rx) = (lan.clone(), api.watch_settings());
        api.task(async move {
            let mut was = lan.listed();
            while rx.changed().await.is_ok() {
                let now = lan.listed();
                if now != was {
                    was = now;
                    lan.scan().await;
                    lan.ask().await;
                }
                lan.bump();
            }
        });
    }
    {
        // what was running carries on after a restart
        let saved = api.storage.get("effect");
        if let (Some(key), Some(kind)) = (saved["key"].as_str().map(String::from), saved["kind"].as_str().and_then(Kind::parse)) {
            let before: Vec<(IpAddr, Status)> = saved["before"].as_array().into_iter().flatten().filter_map(|b| {
                let rgb = b["rgb"].as_array()?.iter().map(|v| v.as_u64().unwrap_or(0) as u8).collect::<Vec<_>>();
                Some((b["ip"].as_str()?.parse().ok()?, Status { on: b["on"] == true, brightness: b["brightness"].as_u64()? as u8, rgb: [*rgb.first()?, *rgb.get(1)?, *rgb.get(2)?], kelvin: b["kelvin"].as_u64().unwrap_or(0) as u32 }))
            }).collect();
            let (m, settings) = (me.clone(), saved["settings"].clone());
            api.task(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Err(e) = m.start(&key, kind, settings, Some(before)).await {
                    tracing::warn!("lights: couldn't carry on after the restart: {e}");
                }
            });
        }
    }
    {
        let m = me.clone();
        api.route("debug", move |_q| {
            let m = m.clone();
            async move {
                Ok(phosphor_sdk::RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&m.debug_json())?, cache: Some("no-store".into()) })
            }
        });
    }
    {
        let m = me.clone();
        api.route("do", move |q| {
            let m = m.clone();
            async move {
                match q.get("what").map(String::as_str) {
                    Some("look") => {
                        m.lan.scan().await;
                        m.lan.ask().await;
                    }
                    Some("segments") => m.start("debug", Kind::Test, json!({}), None).await?,
                    Some("stop") => m.stop(true).await,
                    _ => bail!("Unknown"),
                }
                Ok(phosphor_sdk::RouteResponse { status: 200, content_type: "application/json".into(), body: b"{\"ok\":true}".to_vec(), cache: Some("no-store".into()) })
            }
        });
    }

    let m = |me: &Arc<Lights>| me.clone();
    let (m1, m2, m3, m4, m5, m6, m7, m8, m9, m10) = (m(&me), m(&me), m(&me), m(&me), m(&me), m(&me), m(&me), m(&me), m(&me), m(&me));
    let gradient_options = {
        let mut o = theme_options(false).as_array().cloned().unwrap_or_default();
        o.push(json!({"value": "custom", "label": "Three of my own"}));
        o
    };
    let styles: Vec<Value> = Style::ALL.iter().map(|s| json!({"value": s.key(), "label": match s {
        Style::Spectrum => "Spectrum: bass at the bottom, treble at the top",
        Style::Center => "Center: the spectrum out from the middle",
        Style::Meter => "Meter: fills up with the loudness",
        Style::CenterMeter => "Center Meter: grows out from the middle with the loudness",
        Style::CenterLayers => "Center Layers: bass, mids and treble out from the middle, each its own colour",
        Style::Glow => "Glow: the whole light, colour by bass or treble",
        Style::Bass => "Bass: the whole light pulses with the bass",
    }})).collect();
    vec![
        Action::new("power", "Light Power").icon("i:bulb")
            .desc("Turns the Govee lights on or off; shows whether they're on and how bright.")
            .on_mount(move |ctx| m1.clone().live(ctx, Lights::paint_power))
            .on_press(move |_ctx| {
                let me = m2.clone();
                async move {
                    let on = !me.status().is_some_and(|s| s.on);
                    if !on {
                        me.stop(false).await;
                    }
                    let sent = me.lan.send_all("turn", json!({"value": on as u8})).await?;
                    me.lan.assume(&sent, |s| s.on = on);
                    Ok(())
                }
            }),
        Action::new("brightness", "Light Brightness").icon("i:sun").size(1, 2)
            .desc("A fader for the lights' brightness; all the way down turns them off.")
            .on_mount(move |ctx| m3.clone().live(ctx, Lights::paint_brightness))
            .on_release_only()
            .on_value(move |ctx| {
                let me = m4.clone();
                async move {
                    let v = ctx.value.unwrap_or(0.0).round().clamp(0.0, 100.0) as u8;
                    if v == 0 {
                        me.stop(false).await;
                        let sent = me.lan.send_all("turn", json!({"value": 0})).await?;
                        me.lan.assume(&sent, |s| s.on = false);
                        return Ok(());
                    }
                    me.turn_on().await?;
                    let sent = me.lan.send_all("brightness", json!({"value": v})).await?;
                    me.lan.assume(&sent, |s| s.brightness = v);
                    if me.running().is_some() {
                        me.lan.stream(true).await;
                    }
                    Ok(())
                }
            }),
        Action::new("colour", "Light Colour").icon("i:palette")
            .desc("Sets the lights to a colour or a white (by colour temperature), and a brightness if wanted. Lit while they show it.")
            .fields(json!([
                {"key": "kind", "label": "Show", "type": "select", "default": "colour", "options": [
                    {"value": "colour", "label": "A colour"}, {"value": "white", "label": "White"}]},
                {"key": "color", "label": "Colour", "type": "color", "default": "#ff7828", "only": {"kind": ["colour"]}},
                {"key": "kelvin", "label": "Colour temperature", "type": "range", "min": 2000, "max": 9000, "step": 100, "default": 3000, "unit": "K", "only": {"kind": ["white"]}},
                {"key": "brightness", "label": "Brightness (0: leave it)", "type": "range", "min": 0, "max": 100, "step": 5, "default": 0, "unit": "%"}]))
            .on_mount(move |ctx| m5.clone().live(ctx, Lights::paint_colour))
            .on_press(move |ctx| {
                let me = m6.clone();
                async move {
                    me.stop(false).await;
                    me.turn_on().await?;
                    let (rgb, k) = colour_of(&ctx.settings);
                    let sent = me.lan.send_all("colorwc", colour_data(rgb, k)).await?;
                    me.lan.assume(&sent, |s| match rgb {
                        Some(c) => (s.rgb, s.kelvin) = (c, 0),
                        None => (s.rgb, s.kelvin) = ([0, 0, 0], k),
                    });
                    let b = ctx.f64("brightness", 0.0).round() as u8;
                    if b > 0 {
                        let sent = me.lan.send_all("brightness", json!({"value": b.min(100)})).await?;
                        me.lan.assume(&sent, |s| s.brightness = b.min(100));
                    }
                    Ok(())
                }
            }),
        Action::new("gradient", "Gradient").icon("i:layers")
            .desc("Colours along the light's segments, bottom to top, still or flowing. Press again to stop.")
            .fields(json!([
                {"key": "preset", "label": "Colours", "type": "select", "default": "sunset", "options": gradient_options},
                {"key": "bottom", "label": "Bottom", "type": "color", "default": "#ff3c00", "only": {"preset": ["custom"]}},
                {"key": "middle", "label": "Middle", "type": "color", "default": "#ff005a", "only": {"preset": ["custom"]}},
                {"key": "top", "label": "Top", "type": "color", "default": "#7800ff", "only": {"preset": ["custom"]}},
                {"key": "motion", "label": "Motion", "type": "select", "default": "still", "options": [
                    {"value": "still", "label": "Still"}, {"value": "flow", "label": "Flowing"}]},
                {"key": "speed", "label": "Flow speed", "type": "range", "min": 1, "max": 10, "step": 1, "default": 3, "only": {"motion": ["flow"]}},
                after_field()]))
            .on_mount(move |ctx| m7.clone().live(ctx, |me, ctx| me.paint_effect(ctx, Kind::Gradient, "Gradient", "i:layers")))
            .on_press(move |ctx| { let me = m8.clone(); async move { me.toggle_effect(&ctx, Kind::Gradient).await } }),
        Action::new("cover", "Cover Colours").icon("i:image")
            .desc("The light takes the colours of the music cover playing now (Media plugin), and changes with each song. Press again to stop.")
            .fields(json!([
                {"key": "look", "label": "Look", "type": "select", "default": "along", "options": [
                    {"value": "along", "label": "The cover's colours along the light"}, {"value": "main", "label": "Only its main colour"}]},
                {"key": "motion", "label": "Motion", "type": "select", "default": "still", "options": [
                    {"value": "still", "label": "Still"}, {"value": "flow", "label": "Flowing"}]},
                {"key": "speed", "label": "Flow speed", "type": "range", "min": 1, "max": 10, "step": 1, "default": 3, "only": {"motion": ["flow"]}},
                after_field()]))
            .on_mount(move |ctx| m9.clone().live(ctx, |me, ctx| me.paint_effect(ctx, Kind::Cover, "Cover", "i:image")))
            .on_press(move |ctx| { let me = m10.clone(); async move { me.toggle_effect(&ctx, Kind::Cover).await } }),
        music_action(&me, styles),
    ]
}

fn music_action(me: &Arc<Lights>, styles: Vec<Value>) -> Action {
    let (m1, m2) = (me.clone(), me.clone());
    Action::new("music", "Music Mirror").icon("i:activity")
        .desc("Shows what the host computer plays on the light as it plays, like the Audio Visualizer's bars: no beat guessing, so it follows any music straight away. Keeps going with no deck open. Press again to stop.")
        .fields(json!([
            {"key": "style", "label": "Style", "type": "select", "default": "spectrum", "options": styles},
            {"key": "colours", "label": "Colours", "type": "select", "default": "phosphor", "options": theme_options(true)},
            {"key": "custom", "label": "Colour", "type": "color", "default": "#ff3c00", "only": {"colours": ["custom"]}},
            {"key": "sensitivity", "label": "Sensitivity", "type": "range", "min": 50, "max": 300, "step": 10, "default": 100, "unit": "%",
             "help": "Higher: more of the light lights up for the same sound."},
            {"key": "headroom", "label": "Harder to max out", "type": "range", "min": 0, "max": 100, "step": 5, "default": 50, "unit": "%",
             "only": {"style": ["meter", "center_meter", "center_layers", "glow", "bass"]},
             "help": "Higher: only the loudest parts fill the light or reach full brightness; 0 maxes out on any loud sound."},
            {"key": "fall", "label": "Falls back", "type": "select", "default": "normal", "options": [
                {"value": "snappy", "label": "Snappy: straight back down after each sound"}, {"value": "normal", "label": "Normal"},
                {"value": "smooth", "label": "Smooth: slowly, for a calmer light"}]},
            {"key": "floor", "label": "Lowest brightness", "type": "range", "min": 0, "max": 50, "step": 2, "default": 8, "unit": "%",
             "help": "Never darker than this, so the light doesn't go out in quiet moments."},
            {"key": "max", "label": "Highest brightness", "type": "range", "min": 5, "max": 100, "step": 5, "default": 100, "unit": "%"},
            {"key": "base", "label": "Base colour", "type": "toggle", "default": false,
             "help": "Keeps the whole light on in a steady colour, with the music on top, so it flashes less."},
            {"key": "base_colours", "label": "Base", "type": "select", "default": "colours", "only": {"base": [true]}, "options": [
                {"value": "colours", "label": "The same colours, dimmer"}, {"value": "custom", "label": "One colour"}]},
            {"key": "base_colour", "label": "Base colour", "type": "color", "default": "#ff7828", "only": {"base": [true], "base_colours": ["custom"]}},
            {"key": "base_level", "label": "Base brightness", "type": "range", "min": 5, "max": 80, "step": 5, "default": 25, "unit": "%",
             "only": {"base": [true]}, "help": "Higher: calmer, the music stands out less."},
            {"key": "motion", "label": "Colours move along the light", "type": "range", "min": 0, "max": 30, "step": 1, "default": 4,
             "help": "Times round a minute; 0 keeps them still."},
            {"key": "auto_level", "label": "Auto level", "type": "toggle", "default": true,
             "help": "Fits quiet and loud songs to the light's whole range."},
            {"key": "boost", "label": "Full brightness while it runs", "type": "toggle", "default": true},
            after_field()]))
        .on_mount(move |ctx| m1.clone().live(ctx, |me, ctx| me.paint_effect(ctx, Kind::Music, "Music", "i:activity")))
        .on_press(move |ctx| { let me = m2.clone(); async move { me.toggle_effect(&ctx, Kind::Music).await } })
}
