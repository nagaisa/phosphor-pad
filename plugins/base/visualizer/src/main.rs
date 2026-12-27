//! Audio visualizer: captures what the computer is playing and draws a live spectrum on keys.
//!
//! One capture process and one FFT are shared by every visualizer key; each key then picks its own
//! number of bars, sensitivity and smoothing, and which channel it shows (mixed, left, right, or both
//! side by side). Capture pauses when no deck is open; channels no key shows aren't analysed.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::sync::watch;
use tokio::task::AbortHandle;

use phosphor_sdk::{Action, PluginApi};

const RATE: usize = 24000; // Hz; plenty for a visualizer and half the work of 48 kHz
const WINDOW: usize = 2048; // FFT size: ~11.7 Hz per bin at 24 kHz
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 11000.0;
const TILT_DB_PER_OCT: f32 = 3.0; // music has most energy in the bass; tilt so the treble shows too
const RANGE_DB: f32 = 30.0; // dynamic range shown, below the loudest recent level
const REF_FLOOR_DB: f32 = -38.0; // never amplify near-silence up to full scale

/// Channels analysed: both mixed, left, right.
const MIX: usize = 0;
const LEFT: usize = 1;
const RIGHT: usize = 2;

fn which(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

fn capture_command(source: &str) -> Result<Vec<String>> {
    if !cfg!(target_os = "linux") {
        bail!("The visualizer needs Linux with PipeWire or PulseAudio");
    }
    let parec: Vec<String> = ["parec", "-d", if source.is_empty() { "@DEFAULT_MONITOR@" } else { source }, "--raw", "--format=s16le",
        &format!("--rate={RATE}"), "--channels=2", "--latency-msec=20", "--client-name=Phosphor", "--stream-name=Visualizer"]
        .iter().map(|s| s.to_string()).collect();
    // A named source uses PulseAudio naming (pactl list short sources), which parec understands.
    if !source.is_empty() && which("parec") {
        return Ok(parec);
    }
    if which("pw-record") {
        // --raw matters: without it pw-record writes an AU file (header + big-endian samples).
        return Ok(["pw-record", "--raw", "--rate", &RATE.to_string(), "--channels", "2", "--format", "s16", "--latency", "20ms",
            "-P", "{ stream.capture.sink = true }", "-"].iter().map(|s| s.to_string()).collect());
    }
    if which("parec") {
        return Ok(parec);
    }
    bail!("Needs pw-record (pipewire-utils) or parec (pulseaudio-utils)")
}

struct Analyzer {
    api: Arc<PluginApi>,
    users: AtomicUsize,
    wants: [AtomicUsize; 3], // keys showing each channel (mix, left, right)
    task: Mutex<Option<AbortHandle>>,
    frames: watch::Sender<u64>,
    db: Mutex<Option<[Vec<f32>; 3]>>, // spectrum per channel; empty when nobody shows it
    reference: Mutex<f32>,
    error: Mutex<Option<String>>,
    fps: AtomicU32,
    /// Listeners that need audio even with no deck open (music sync on a light).
    forced: AtomicUsize,
    /// The sound itself (both channels mixed, RATE a second), for listeners that do their own analysis
    edges: Mutex<HashMap<usize, Vec<(usize, usize)>>>,
    cache: Mutex<HashMap<(usize, usize), Vec<f32>>>,
}

struct Lease(Arc<Analyzer>, Vec<usize>);
impl Drop for Lease {
    fn drop(&mut self) {
        let a = &self.0;
        for ch in &self.1 {
            a.wants[*ch].fetch_sub(1, Ordering::SeqCst);
        }
        if a.users.fetch_sub(1, Ordering::SeqCst) == 1
            && let Some(t) = a.task.lock().take() {
                t.abort();
            }
    }
}

impl Analyzer {
    /// Capture runs while at least one key holds a lease; it analyses the channels the leases ask for.
    fn acquire(self: &Arc<Self>, channels: &[usize]) -> Lease {
        for ch in channels {
            self.wants[*ch].fetch_add(1, Ordering::SeqCst);
        }
        self.users.fetch_add(1, Ordering::SeqCst);
        let mut t = self.task.lock();
        if t.as_ref().is_none_or(|h| h.is_finished()) {
            let me = self.clone();
            *t = Some(self.api.task(async move { me.run().await }));
        }
        Lease(self.clone(), channels.to_vec())
    }

    fn restart(self: &Arc<Self>) {
        let mut t = self.task.lock();
        if let Some(h) = t.take() {
            h.abort();
        }
        if self.users.load(Ordering::SeqCst) > 0 {
            let me = self.clone();
            *t = Some(self.api.task(async move { me.run().await }));
        }
    }

    fn wanted(&self) -> bool {
        self.forced.load(Ordering::Relaxed) > 0 || ({ let s = self.api.status(); s.devices > 0 && s.visualizer })
    }

    fn publish(&self, db: Option<[Vec<f32>; 3]>) {
        *self.db.lock() = db;
        self.cache.lock().clear();
        self.frames.send_modify(|n| *n += 1);
    }

    async fn run(self: Arc<Self>) {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(WINDOW);
        let hann: Vec<f32> = (0..WINDOW).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (WINDOW - 1) as f32).cos()).collect();
        let norm = 2.0 / hann.iter().sum::<f32>(); // a full-scale sine reads 0 dB
        let freqs: Vec<f32> = (0..=WINDOW / 2).map(|i| i as f32 * RATE as f32 / WINDOW as f32).collect();
        let tilt: Vec<f32> = freqs.iter().map(|f| TILT_DB_PER_OCT * (f.max(1.0) / 1000.0).log2()).collect();
        let (lo_bin, hi_bin) = (freqs.iter().position(|f| *f >= LOW_HZ).unwrap_or(0), freqs.iter().rposition(|f| *f <= HIGH_HZ).unwrap_or(WINDOW / 2));
        let mut bufs = [vec![0f32; WINDOW], vec![0f32; WINDOW], vec![0f32; WINDOW]]; // mix, left, right
        loop {
            if !self.wanted() {
                // nobody is looking (no deck open, or every deck is hidden): don't hold the audio device open
                if self.db.lock().is_some() {
                    self.publish(None);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            let fps = self.api.setting_str("fps").trim_matches('"').parse::<u32>().unwrap_or(30).clamp(10, 60);
            self.fps.store(fps, Ordering::Relaxed);
            let hop = RATE / fps as usize;
            let r: Result<()> = async {
                let cmd = capture_command(self.api.setting_str("source").trim())?;
                let mut child = phosphor_sdk::helper(&cmd[0]).args(&cmd[1..]).stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null()).stdin(std::process::Stdio::null()).kill_on_drop(true).spawn()
                    .map_err(|e| anyhow!("{}: {e}", cmd[0]))?;
                *self.error.lock() = None;
                // Audio can arrive in big chunks (PipeWire quantum up to ~85 ms), so reading and drawing
                // are separate: the reader queues samples, a steady clock consumes one hop per frame.
                // stereo: interleaved left/right 16-bit samples, 4 bytes a frame
                let pending: Arc<Mutex<VecDeque<(i16, i16)>>> = Arc::default();
                let mut out = child.stdout.take().unwrap();
                let p2 = pending.clone();
                let reader = tokio::spawn(async move {
                    let mut chunk = vec![0u8; 8192];
                    let mut bytes: Vec<u8> = Vec::with_capacity(8192 + 4);
                    loop {
                        let n = out.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&chunk[..n]);
                        let whole = bytes.len() / 4 * 4;
                        let mut q = p2.lock();
                        for f in bytes[..whole].as_chunks::<4>().0 {
                            q.push_back((i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]])));
                        }
                        bytes.drain(..whole); // keep a partial frame for the next read
                        let cap = RATE * 2;
                        while q.len() > cap {
                            q.pop_front();
                        }
                    }
                });
                let frame = Duration::from_secs_f64(1.0 / fps as f64);
                let mut next_t = Instant::now();
                let mut last_audio = Instant::now();
                let mut last_sound = Instant::now(); // anything above near-silence
                let mut spectrum = vec![Complex32::new(0.0, 0.0); WINDOW];
                let result = loop {
                    if !self.wanted() {
                        break Ok(());
                    }
                    next_t += frame;
                    let now = Instant::now();
                    if next_t > now {
                        tokio::time::sleep(next_t - now).await;
                    } else if now - next_t > Duration::from_millis(250) {
                        next_t = now; // fell far behind (suspend?): resync
                    }
                    if reader.is_finished() {
                        break Err(anyhow!("Audio capture stopped"));
                    }
                    let taken: Vec<(i16, i16)> = {
                        let mut q = pending.lock();
                        let queued = q.len();
                        // one hop, plus any backlog beyond 4 frames so latency can't build up
                        let take = if queued == 0 { 0 } else { queued.min(hop.max(queued.saturating_sub(4 * hop))) };
                        q.drain(..take).collect()
                    };
                    // Quiet for a moment (paused, nothing playing): the bars have fallen by now, so stop
                    // analysing and sending. Check for sound a few times a second and pick up when it comes.
                    if taken.iter().any(|(l, r)| l.unsigned_abs() > 3 || r.unsigned_abs() > 3) {
                        last_sound = Instant::now();
                    }
                    if last_sound.elapsed() > QUIET_AFTER {
                        if !taken.is_empty() {
                            last_audio = Instant::now();
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        next_t = Instant::now();
                        continue;
                    }
                    if !taken.is_empty() {
                        last_audio = Instant::now();
                        let t = &taken[taken.len().saturating_sub(WINDOW)..];
                        for b in bufs.iter_mut() {
                            b.drain(..t.len());
                        }
                        for (l, r) in t {
                            let (l, r) = (*l as f32 / 32768.0, *r as f32 / 32768.0);
                            bufs[MIX].push((l + r) * 0.5);
                            bufs[LEFT].push(l);
                            bufs[RIGHT].push(r);
                        }
                    } else if last_audio.elapsed() > Duration::from_millis(250) {
                        // Nothing playing: an idle output may send no data at all. Feed silence so the
                        // bars fall to zero instead of freezing (it isn't an error).
                        for b in bufs.iter_mut() {
                            b.drain(..hop.min(WINDOW));
                            b.extend(std::iter::repeat_n(0.0, hop.min(WINDOW)));
                        }
                    }
                    // only the channels some key shows
                    let mut dbs: [Vec<f32>; 3] = Default::default();
                    let mut loudest = f32::MIN;
                    for ch in [MIX, LEFT, RIGHT] {
                        if self.wants[ch].load(Ordering::Relaxed) == 0 {
                            continue;
                        }
                        for (i, s) in spectrum.iter_mut().enumerate() {
                            *s = Complex32::new(bufs[ch][i] * hann[i], 0.0);
                        }
                        fft.process(&mut spectrum);
                        let db: Vec<f32> = (0..=WINDOW / 2).map(|i| 20.0 * (spectrum[i].norm() * norm + 1e-9).log10() + tilt[i]).collect();
                        loudest = loudest.max(db[lo_bin..=hi_bin].iter().cloned().fold(f32::MIN, f32::max));
                        dbs[ch] = db;
                    }
                    {
                        // auto gain: jump up to new peaks, relax slowly (≈6 dB/s) after them
                        let mut r = self.reference.lock();
                        *r = loudest.max(*r - 6.0 / fps as f32).max(REF_FLOOR_DB);
                    }
                    self.publish(Some(dbs));
                };
                reader.abort();
                let _ = child.start_kill();
                result
            }
            .await;
            self.publish(None);
            if let Err(e) = r {
                tracing::warn!("visualizer capture: {e} (retrying)");
                *self.error.lock() = Some(e.to_string());
                self.frames.send_modify(|n| *n += 1);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }

    /// Log-spaced bands from LOW_HZ to HIGH_HZ as FFT bin ranges, at least one bin each.
    fn band_edges(&self, n: usize) -> Vec<(usize, usize)> {
        self.edges.lock().entry(n).or_insert_with(|| {
            let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / n as f32);
            let bins: Vec<usize> = (0..=n).map(|i| (LOW_HZ * ratio.powi(i as i32) * WINDOW as f32 / RATE as f32).round() as usize).collect();
            (0..n).map(|i| (bins[i], bins[i + 1].max(bins[i] + 1))).collect()
        }).clone()
    }

    /// n bar levels 0..1 for one channel's latest frame, or None when there is no audio.
    fn levels(&self, n: usize, ch: usize) -> Option<Vec<f32>> {
        if let Some(v) = self.cache.lock().get(&(n, ch)) {
            return Some(v.clone());
        }
        let db = self.db.lock().as_ref().map(|d| d[ch].clone())?;
        if db.is_empty() {
            return Some(vec![0.0; n]); // just asked for: analysed from the next frame
        }
        let floor = *self.reference.lock() - RANGE_DB;
        let v: Vec<f32> = self.band_edges(n).iter()
            .map(|(lo, hi)| {
                let m = db[(*lo).min(db.len() - 1)..(*hi).min(db.len())].iter().cloned().fold(f32::MIN, f32::max);
                ((m - floor) / RANGE_DB).clamp(0.0, 1.0)
            })
            .collect();
        self.cache.lock().insert((n, ch), v.clone());
        Some(v)
    }
}

/// Other plugins (music sync on lights) follow "visualizer/bands:<n>": n log-spaced levels of what the
/// computer plays, bass first (0..1), as {"bands": […]} for each frame, or {} while nothing plays. Audio is
/// captured for them even with no deck open.
async fn share(an: Arc<Analyzer>) {
    const TOPIC: &str = "bands:";
    let mut asked = an.api.followers();
    let mut rx = an.frames.subscribe();
    let topics = |f: &HashMap<String, usize>| -> Vec<(String, usize)> {
        f.keys().filter_map(|t| Some((t.clone(), t.strip_prefix(TOPIC)?.parse::<usize>().ok()?.clamp(1, 255)))).collect()
    };
    loop {
        let mut now = topics(&asked.borrow_and_update());
        if now.is_empty() {
            if asked.changed().await.is_err() { return; }
            continue;
        }
        struct Forced<'a>(&'a Analyzer);
        impl Drop for Forced<'_> {
            fn drop(&mut self) { self.0.forced.fetch_sub(1, Ordering::SeqCst); }
        }
        an.forced.fetch_add(1, Ordering::SeqCst);
        let _forced = Forced(&an);
        let _lease = an.acquire(&[MIX]);
        let mut quiet: Vec<String> = vec![];
        while !now.is_empty() {
            for (topic, n) in &now {
                match an.levels(*n, MIX) {
                    Some(l) if l.len() == *n => {
                        quiet.retain(|q| q != topic);
                        an.api.publish(topic, json!({"bands": l.iter().map(|v| (*v as f64 * 1000.0).round() / 1000.0).collect::<Vec<_>>()}));
                    }
                    _ if !quiet.contains(topic) => {
                        quiet.push(topic.clone());
                        an.api.publish(topic, json!({}));
                    }
                    _ => {}
                }
            }
            tokio::select! {
                r = rx.changed() => if r.is_err() { return },
                r = asked.changed() => {
                    if r.is_err() { return; }
                    now = topics(&asked.borrow_and_update());
                    quiet.retain(|q| now.iter().any(|(t, _)| t == q));
                }
            }
        }
    }
}

/// How long sound has to be gone before the visualizer stops analysing (bars and peak markers have fallen to zero by then).
const QUIET_AFTER: Duration = Duration::from_millis(3500);

/// The id decks use for the music pulse (not a key).
const BEAT: &str = "__beat";

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let an = Arc::new(Analyzer {
        api: api.clone(), users: AtomicUsize::new(0), wants: Default::default(), task: Mutex::new(None), frames: tx, db: Mutex::new(None),
        reference: Mutex::new(REF_FLOOR_DB), error: Mutex::new(None), fps: AtomicU32::new(30), forced: AtomicUsize::new(0),
        edges: Mutex::new(HashMap::new()), cache: Mutex::new(HashMap::new()),
    });
    api.task(share(an.clone()));
    {
        let (an, mut rx) = (an.clone(), api.watch_settings());
        api.task(async move {
            while rx.changed().await.is_ok() {
                an.restart();
            }
        });
    }
    {
        // "Pulse with the music" (Settings → Look): a deck asks for BEAT in its view and gets
        // three levels (bass, middle, treble) as frames, without a visualizer key on screen.
        let (an, api) = (an.clone(), api.clone());
        api.clone().task(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                if !api.status().beat {
                    continue;
                }
                let _lease = an.acquire(&[MIX]);
                let mut rx = an.frames.subscribe();
                let mut cur = [0f32; 3];
                let mut idle = Instant::now();
                loop {
                    let tick = tokio::time::timeout(Duration::from_millis(1000), rx.changed()).await;
                    if matches!(tick, Ok(Err(_))) || !api.status().beat {
                        break;
                    }
                    if tick.is_err() {
                        continue; // no audio frames this second
                    }
                    let Some(lv) = an.levels(3, MIX) else { continue };
                    let dt = 1.0 / an.fps.load(Ordering::Relaxed) as f32;
                    for (i, c) in cur.iter_mut().enumerate() {
                        let v = lv.get(i).copied().unwrap_or(0.0);
                        *c = if v > *c { v } else { (*c - 2.5 * dt).max(v) };
                    }
                    // skip sending silence over and over
                    if cur.iter().all(|v| *v < 0.01) {
                        if idle.elapsed() > Duration::from_secs(1) {
                            continue;
                        }
                    } else {
                        idle = Instant::now();
                    }
                    let b: Vec<u8> = cur.iter().map(|v| (v * 255.0).round() as u8).collect();
                    api.send_frame(BEAT, &b, None);
                }
            }
        });
    }
    let an2 = an.clone();
    vec![Action::new("spectrum", "Visualizer").icon("i:wave").size(4, 1)
        .desc("Live spectrum of what's playing. Looks best wide (4×1, 8×1) or big (2×2, 4×2).")
        .fields(json!([
            {"key": "style", "label": "Style", "type": "select", "default": "bars", "options": [
                {"value": "bars", "label": "Bars"}, {"value": "mirror", "label": "Mirrored"},
                {"value": "led", "label": "LED meter"}, {"value": "ascii", "label": "ASCII blocks"},
                {"value": "dots", "label": "Dot matrix"}, {"value": "outline", "label": "Hollow bars"},
                {"value": "line", "label": "Line (a glowing curve)"}, {"value": "mountain", "label": "Mountains (a filled curve)"},
                {"value": "circle", "label": "Circle (spokes round a ring; best on square keys)"},
                {"value": "vu", "label": "VU meters (needles on cream faces; two side by side on wide keys)"},
                {"value": "scope", "label": "Oscilloscope (a trace on a grid)"}]},
            {"key": "color", "label": "Colour", "type": "select", "default": "accent", "options": [
                {"value": "accent", "label": "Phosphor (accent)"}, {"value": "heat", "label": "Heat (green → red)"},
                {"value": "spectrum", "label": "Rainbow"}, {"value": "custom", "label": "Custom"}]},
            {"key": "custom", "label": "Custom colour", "type": "color", "default": "#4cc9f0", "help": "Used when Colour is Custom."},
            {"key": "channel", "label": "Channel", "type": "select", "default": "mix", "options": [
                {"value": "mix", "label": "Both (mixed)"}, {"value": "left", "label": "Left"}, {"value": "right", "label": "Right"},
                {"value": "stereo", "label": "Stereo: left | right (bass in the middle)"},
                {"value": "stereo-lr", "label": "Stereo: left | right (bass on the outside)"}],
             "help": "Use two keys set to Left and Right for a pair, or Stereo to show both on one key."},
            {"key": "bars", "label": "Bars", "type": "range", "min": 0, "max": 64, "step": 1, "default": 0, "help": "0 = automatic (6 per key)."},
            {"key": "sensitivity", "label": "Sensitivity", "type": "range", "min": 50, "max": 300, "step": 10, "default": 100,
             "help": "Raise it if the bars stay low."},
            {"key": "smooth", "label": "Fall speed", "type": "select", "default": "normal", "options": [
                {"value": "fast", "label": "Fast (punchy)"}, {"value": "normal", "label": "Normal"}, {"value": "slow", "label": "Slow (smooth)"}]},
            {"key": "peaks", "label": "Peak markers", "type": "toggle", "default": true},
            {"key": "on_press", "label": "When pressed", "type": "select", "default": "play_pause", "options": [
                {"value": "play_pause", "label": "Play / pause"}, {"value": "none", "label": "Nothing"}]},
        ]))
        .on_press(|ctx| async move {
            if ctx.str("on_press") != "none" {
                ctx.run("media.play-pause", json!({})).await?;
            }
            Ok(())
        })
        .on_mount(move |ctx| {
            let an = an2.clone();
            async move {
                let (w, h) = ctx.size();
                let n = match ctx.f64("bars", 0.0) as usize {
                    0 => (6 * w.max(h) as usize).clamp(6, 64),
                    b => b.min(64),
                };
                let gain = (ctx.f64("sensitivity", 100.0) / 100.0) as f32;
                let fall = match ctx.str("smooth").as_str() { "fast" => 2.4, "slow" => 0.8, _ => 1.4 }; // full height per second
                let style = ctx.str("style");
                let peaks_on = ctx.bool("peaks", true) && !matches!(style.as_str(), "mirror" | "line" | "mountain" | "circle" | "vu" | "scope");
                // The look is sent once as key state; the levels then stream as small binary frames.
                let look = json!({"view": "bars", "barStyle": if style.is_empty() { "bars".into() } else { style.clone() },
                                  "barColor": ctx.str("color"), "barCustom": ctx.str("custom"), "peaks": peaks_on,
                                  "icon": null, "sub": null, "bars": null});
                let (mut cur, mut peak, mut held) = (vec![0f32; n], vec![0f32; n], vec![Instant::now(); n]);
                let channel = ctx.str("channel");
                let stereo = channel.starts_with("stereo");
                let one = match channel.as_str() { "left" => LEFT, "right" => RIGHT, _ => MIX };
                let _lease = an.acquire(if stereo { &[LEFT, RIGHT] } else { std::slice::from_ref(&one) });
                // stereo: left on the left half, right on the right half
                let (half_l, half_r) = (n / 2, n - n / 2);
                let bass_middle = channel == "stereo";
                let read = || -> Option<Vec<f32>> {
                    if !stereo {
                        return an.levels(n, one);
                    }
                    let mut l = an.levels(half_l, LEFT)?;
                    let mut r = an.levels(half_r, RIGHT)?;
                    if bass_middle { l.reverse() } else { r.reverse() }
                    l.extend(r);
                    Some(l)
                };
                let mut rx = an.frames.subscribe();
                ctx.set(look.clone());
                let mut showing_error = false;
                let (mut lv8, mut pk8, mut sent_once) = (vec![0u8; n], vec![0u8; n], false);
                loop {
                    if rx.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                    let Some(lv) = read() else {
                        if an.error.lock().is_some() && !showing_error {
                            showing_error = true;
                            ctx.set(json!({"view": null, "peaks": null, "icon": "i:wave", "sub": "NO AUDIO"}));
                        }
                        continue;
                    };
                    if showing_error {
                        showing_error = false;
                        ctx.set(look.clone());
                    }
                    let dt = 1.0 / an.fps.load(Ordering::Relaxed) as f32;
                    let now = Instant::now();
                    for (i, v) in lv.iter().enumerate() {
                        let v = (v * gain).min(1.0);
                        // rise quickly, fall at a steady speed (like a real meter)
                        cur[i] = if v > cur[i] { cur[i] + (v - cur[i]) * 0.7 } else { v.max(cur[i] - fall * dt) };
                        if cur[i] >= peak[i] {
                            peak[i] = cur[i];
                            held[i] = now;
                        } else if now - held[i] > Duration::from_millis(600) {
                            peak[i] = cur[i].max(peak[i] - 0.5 * dt);
                        }
                    }
                    let (lv_new, pk_new): (Vec<u8>, Vec<u8>) = cur.iter().zip(&peak).map(|(c, p)| ((c * 255.0).round() as u8, (p * 255.0).round() as u8)).unzip();
                    // the same picture again (e.g. bars resting at zero): nothing to send
                    if lv_new == lv8 && (!peaks_on || pk_new == pk8) && sent_once {
                        continue;
                    }
                    (lv8, pk8, sent_once) = (lv_new, pk_new, true);
                    ctx.frame(&lv8, if peaks_on { Some(&pk8) } else { None });
                }
            }
        })]
}
