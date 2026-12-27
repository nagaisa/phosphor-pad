//! OBS Studio over obs-websocket v5: scenes, streaming, recording and source mutes.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

use phosphor_sdk::{Action, Ctx, PluginApi};

#[derive(Default)]
struct State {
    connected: bool,
    scene: Option<String>,
    streaming: bool,
    recording: bool,
    muted: HashMap<String, bool>,
    scenes: Vec<String>,
    inputs: Vec<String>,
}

struct Obs {
    api: Arc<PluginApi>,
    st: Mutex<State>,
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    ids: AtomicU64,
    changed: watch::Sender<u64>,
    health: Mutex<Health>,
    health_changed: watch::Sender<u64>,
    /// Stream Health keys on screen: OBS is only asked for its stats while there are some.
    health_keys: AtomicUsize,
}

// ── stream health ──

/// One reading of OBS's counters (they only ever go up while a stream runs).
#[derive(Clone, Copy, Default)]
struct Sample {
    t: f64,
    bytes: f64,
    dropped: f64,
    frames: f64,
    enc_skipped: f64,
    enc_total: f64,
    rend_skipped: f64,
    rend_total: f64,
}

#[derive(Clone, Default)]
struct Report {
    live: bool,
    reconnecting: bool,
    kbps: Option<f64>,
    /// Over the last half minute, in percent.
    dropped: f64,
    encoder: f64,
    render: f64,
    congestion: f64,
    cpu: f64,
    fps: f64,
    /// 0 fine, 1 worth a look, 2 bad
    level: u8,
    issue: String,
    kbps_history: Vec<f64>,
    cpu_history: Vec<f64>,
}

#[derive(Default)]
struct Health {
    samples: VecDeque<Sample>,
    zero_bitrate: u32,
    report: Report,
}

const WINDOW: f64 = 30.0;
const HISTORY: usize = 30;

fn pct(part: f64, whole: f64) -> f64 {
    if whole > 0.0 { (part / whole * 100.0).clamp(0.0, 100.0) } else { 0.0 }
}

impl Health {
    /// Takes in a new reading of GetStreamStatus and GetStats, and works out how the stream is doing.
    fn add(&mut self, t: f64, stream: &Value, stats: &Value) {
        let n = |v: &Value| v.as_f64().unwrap_or(0.0);
        let r = &mut self.report;
        r.live = stream["outputActive"] == true;
        r.reconnecting = stream["outputReconnecting"] == true;
        r.congestion = n(&stream["outputCongestion"]);
        r.cpu = n(&stats["cpuUsage"]);
        r.fps = n(&stats["activeFps"]);
        let now = Sample {
            t,
            bytes: n(&stream["outputBytes"]),
            dropped: n(&stream["outputSkippedFrames"]),
            frames: n(&stream["outputTotalFrames"]),
            enc_skipped: n(&stats["outputSkippedFrames"]),
            enc_total: n(&stats["outputTotalFrames"]),
            rend_skipped: n(&stats["renderSkippedFrames"]),
            rend_total: n(&stats["renderTotalFrames"]),
        };
        // a new stream (or OBS restarted) starts the counters again
        if self.samples.back().is_some_and(|b| now.bytes < b.bytes || now.frames < b.frames || now.rend_total < b.rend_total) || !r.live {
            self.samples.clear();
            self.zero_bitrate = 0;
            r.kbps_history.clear();
        }
        self.samples.push_back(now);
        while self.samples.front().is_some_and(|f| t - f.t > WINDOW) && self.samples.len() > 2 {
            self.samples.pop_front();
        }
        let first = self.samples.front().copied().unwrap_or(now);
        // bitrate from the last few seconds, so it follows changes quickly
        let recent = self.samples.iter().rev().find(|s| t - s.t >= 4.0).or(self.samples.front()).copied().unwrap_or(now);
        r.kbps = (r.live && t > recent.t).then(|| (now.bytes - recent.bytes) * 8.0 / 1000.0 / (t - recent.t));
        r.dropped = pct(now.dropped - first.dropped, now.frames - first.frames);
        r.encoder = pct(now.enc_skipped - first.enc_skipped, now.enc_total - first.enc_total);
        r.render = pct(now.rend_skipped - first.rend_skipped, now.rend_total - first.rend_total);
        if r.live
            && let Some(k) = r.kbps {
                r.kbps_history.push(k);
                self.zero_bitrate = if k < 1.0 { self.zero_bitrate + 1 } else { 0 };
            }
        r.cpu_history.push(r.cpu);
        for h in [&mut r.kbps_history, &mut r.cpu_history] {
            if h.len() > HISTORY {
                h.remove(0);
            }
        }
        // the worst problem wins
        let mut worst: (u8, String) = (0, String::new());
        let mut note = |level: u8, what: String| {
            if level > worst.0 {
                worst = (level, what);
            }
        };
        if r.live {
            if r.reconnecting {
                note(2, "RECONNECTING".into());
            }
            if self.zero_bitrate >= 3 {
                note(2, "NO DATA SENT".into());
            }
            for (v, what) in [(r.dropped, "DROPPING"), (r.encoder, "ENCODER LAG")] {
                if v >= 5.0 {
                    note(2, format!("{what} {v:.1}%"));
                } else if v >= 1.0 {
                    note(1, format!("{what} {v:.1}%"));
                }
            }
            if r.congestion >= 0.5 {
                note(1, "CONGESTED".into());
            }
        }
        if r.render >= 5.0 {
            note(if r.live { 2 } else { 1 }, format!("RENDER LAG {:.1}%", r.render));
        } else if r.render >= 1.0 {
            note(1, format!("RENDER LAG {:.1}%", r.render));
        }
        if r.cpu >= 90.0 {
            note(1, format!("CPU {:.0}%", r.cpu));
        }
        r.level = worst.0;
        r.issue = worst.1;
    }
}

fn bitrate(kbps: f64) -> String {
    if kbps >= 1000.0 { format!("{:.1} Mb/s", kbps / 1000.0) } else { format!("{kbps:.0} kb/s") }
}

/// How a Stream Health key looks, showing one of: bitrate, dropped, cpu, fps.
fn health_patch(r: &Report, show: &str) -> Value {
    let led = match r.level { 2 => "red", 1 => "amber", _ => "green" };
    if !r.live {
        let sub = if r.issue.is_empty() { format!("CPU {:.0}% · {:.0} FPS", r.cpu, r.fps) } else { r.issue.clone() };
        return json!({"view": "text", "big": "OFF AIR", "sub": sub, "dim": true, "led": if r.level > 0 { json!(led) } else { Value::Null },
                      "alert": null, "active": null, "value": null, "history": null});
    }
    let scale = |h: &[f64]| {
        let top = h.iter().cloned().fold(1.0, f64::max) * 1.1;
        h.iter().map(|v| (v / top * 100.0).round()).collect::<Vec<_>>()
    };
    let (big, value, history) = match show {
        "dropped" => (format!("{:.1}%", r.dropped), (r.dropped * 10.0).min(100.0), json!(null)),
        "cpu" => (format!("{:.0}%", r.cpu), r.cpu, json!(r.cpu_history.iter().map(|v| v.round()).collect::<Vec<_>>())),
        "fps" => (format!("{:.0}", r.fps), (r.fps / 60.0 * 100.0).min(100.0), json!(null)),
        _ => {
            let k = r.kbps.unwrap_or(0.0);
            let top = r.kbps_history.iter().cloned().fold(1.0, f64::max) * 1.1;
            (bitrate(k), k / top * 100.0, json!(scale(&r.kbps_history)))
        }
    };
    let sub = if !r.issue.is_empty() {
        r.issue.clone()
    } else {
        match show {
            "dropped" => "DROPPED · LAST 30S".to_string(),
            "cpu" => "OBS CPU".to_string(),
            "fps" => "FPS".to_string(),
            _ => format!("HEALTHY · {:.1}% DROP", r.dropped),
        }
    };
    json!({"view": "meter", "big": big, "sub": sub, "value": value.round(), "history": history, "led": led,
           "alert": if r.level == 2 { json!(true) } else { Value::Null }, "dim": null, "active": null})
}

fn sha(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(s.as_bytes()))
}

impl Obs {
    fn emit(&self) {
        // for the Stream Starter
        let now = { let s = self.st.lock(); json!({"connected": s.connected, "streaming": s.streaming}) };
        self.api.publish("state", now);
        self.changed.send_modify(|n| *n += 1);
    }

    /// Reads OBS's stream stats every 2 seconds while a Stream Health key is on a visible deck.
    async fn health_loop(self: Arc<Self>) {
        let start = std::time::Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if self.health_keys.load(Ordering::Relaxed) == 0 || !self.st.lock().connected {
                continue;
            }
            self.api.rest().await;
            let (stream, stats) = tokio::join!(self.request("GetStreamStatus", json!({})), self.request("GetStats", json!({})));
            let (Ok(stream), Ok(stats)) = (stream, stats) else { continue };
            self.health.lock().add(start.elapsed().as_secs_f64(), &stream, &stats);
            self.health_changed.send_modify(|n| *n += 1);
        }
    }

    async fn request(&self, rtype: &str, data: Value) -> Result<Value> {
        let out = self.out.lock().clone().filter(|_| self.st.lock().connected)
            .ok_or_else(|| anyhow!("Not connected to OBS. Check the OBS plugin settings."))?;
        let rid = self.ids.fetch_add(1, Ordering::Relaxed).to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(rid.clone(), tx);
        let _ = out.send(json!({"op": 6, "d": {"requestType": rtype, "requestId": rid, "requestData": data}}).to_string());
        let r = tokio::time::timeout(Duration::from_secs(5), rx).await;
        self.pending.lock().remove(&rid);
        match r {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(anyhow!(e)),
            _ => Err(anyhow!("OBS did not answer")),
        }
    }

    async fn load_state(self: Arc<Self>) -> Result<()> {
        let scene = self.request("GetCurrentProgramScene", json!({})).await?;
        let stream = self.request("GetStreamStatus", json!({})).await?;
        let rec = self.request("GetRecordStatus", json!({})).await?;
        let scenes = self.request("GetSceneList", json!({})).await?;
        let inputs = self.request("GetInputList", json!({})).await?;
        let input_names: Vec<String> = inputs["inputs"].as_array().into_iter().flatten().filter_map(|i| i["inputName"].as_str().map(String::from)).collect();
        {
            let mut st = self.st.lock();
            st.scene = scene["currentProgramSceneName"].as_str().or(scene["sceneName"].as_str()).map(String::from);
            st.streaming = stream["outputActive"] == true;
            st.recording = rec["outputActive"] == true;
            st.scenes = scenes["scenes"].as_array().into_iter().flatten().rev().filter_map(|s| s["sceneName"].as_str().map(String::from)).collect();
            st.inputs = input_names.clone();
        }
        for name in input_names {
            if let Ok(r) = self.request("GetInputMute", json!({"inputName": name})).await {
                self.st.lock().muted.insert(name, r["inputMuted"] == true);
            }
        }
        self.emit();
        Ok(())
    }

    async fn connection(self: Arc<Self>) {
        loop {
            let s = self.api.settings();
            let host = s["host"].as_str().filter(|h| !h.is_empty()).unwrap_or("127.0.0.1").to_string();
            let port = phosphor_sdk::num(&s["port"]).unwrap_or(4455.0) as u16;
            let password = s["password"].as_str().unwrap_or("").to_string();
            if let Ok(Ok((ws, _))) = tokio::time::timeout(Duration::from_secs(5), tokio_tungstenite::connect_async(format!("ws://{host}:{port}"))).await {
                let (mut sink, mut stream) = ws.split();
                let (tx, mut rx) = mpsc::unbounded_channel::<String>();
                *self.out.lock() = Some(tx.clone());
                let writer = tokio::spawn(async move {
                    while let Some(m) = rx.recv().await {
                        if sink.send(Message::text(m)).await.is_err() {
                            break;
                        }
                    }
                });
                while let Some(Ok(msg)) = stream.next().await {
                    let Message::Text(text) = msg else { continue };
                    let Ok(m) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                    let d = &m["d"];
                    match m["op"].as_i64() {
                        Some(0) => {
                            let mut ident = json!({"rpcVersion": 1, "eventSubscriptions": 4 | 8 | 64});
                            if let Some(a) = d.get("authentication") {
                                let secret = sha(&format!("{password}{}", a["salt"].as_str().unwrap_or("")));
                                ident["authentication"] = json!(sha(&format!("{secret}{}", a["challenge"].as_str().unwrap_or(""))));
                            }
                            let _ = tx.send(json!({"op": 1, "d": ident}).to_string());
                        }
                        Some(2) => {
                            self.st.lock().connected = true;
                            tracing::info!("connected to OBS");
                            let me = self.clone();
                            tokio::spawn(async move {
                                let _ = me.load_state().await;
                            });
                        }
                        Some(7) => {
                            let rid = d["requestId"].as_str().unwrap_or("").to_string();
                            if let Some(tx) = self.pending.lock().remove(&rid) {
                                let status = &d["requestStatus"];
                                let _ = tx.send(if status["result"] == true {
                                    Ok(d.get("responseData").cloned().unwrap_or(json!({})))
                                } else {
                                    Err(status["comment"].as_str().map(String::from).unwrap_or_else(|| format!("OBS error {}", status["code"])))
                                });
                            }
                        }
                        Some(5) => {
                            let e = &d["eventData"];
                            {
                                let mut st = self.st.lock();
                                match d["eventType"].as_str().unwrap_or("") {
                                    "CurrentProgramSceneChanged" => st.scene = e["sceneName"].as_str().map(String::from),
                                    "StreamStateChanged" => {
                                        st.streaming = e["outputActive"] == true;
                                    }
                                    "RecordStateChanged" => st.recording = e["outputActive"] == true,
                                    "InputMuteStateChanged" => {
                                        st.muted.insert(e["inputName"].as_str().unwrap_or("").into(), e["inputMuted"] == true);
                                    }
                                    "SceneListChanged" => {
                                        st.scenes = e["scenes"].as_array().into_iter().flatten().rev().filter_map(|s| s["sceneName"].as_str().map(String::from)).collect()
                                    }
                                    _ => continue,
                                }
                            }
                            self.emit();
                        }
                        _ => {}
                    }
                }
                writer.abort();
                if self.st.lock().connected {
                    tracing::info!("disconnected from OBS");
                }
            }
            self.st.lock().connected = false;
            *self.out.lock() = None;
            self.pending.lock().clear();
            self.emit();
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    /// Repaint a key whenever OBS changes, until the key goes away.
    async fn watch(&self, ctx: &Ctx, paint: impl Fn(&State) -> Value) -> Result<()> {
        let mut rx = self.changed.subscribe();
        loop {
            let patch = {
                let st = self.st.lock();
                if st.connected { paint(&st) } else { json!({"active": null, "alert": null, "sub": "OFFLINE"}) }
            };
            ctx.set(patch);
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

fn opt(b: bool) -> Value {
    if b { json!(true) } else { Value::Null }
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let (htx, _) = watch::channel(0);
    let obs = Arc::new(Obs { api: api.clone(), st: Mutex::default(), out: Mutex::new(None), pending: Mutex::default(), ids: AtomicU64::new(1), changed: tx,
                             health: Mutex::default(), health_changed: htx, health_keys: AtomicUsize::new(0) });
    api.task(obs.clone().health_loop());
    {
        let (o, mut rx) = (obs.clone(), api.watch_settings());
        api.task(async move {
            loop {
                let conn = tokio::spawn(o.clone().connection());
                let _ = rx.changed().await;
                conn.abort(); // settings changed: reconnect with the new ones
                o.st.lock().connected = false;
            }
        });
    }
    let mode = |opts: &[&str]| json!([{"key": "mode", "label": "Do", "type": "select", "default": "toggle", "options": opts}]);
    let o = |x: &Arc<Obs>| x.clone();
    let (s1, s2, s3, t1, t2, r1, r2, m1, m2, m3) = (o(&obs), o(&obs), o(&obs), o(&obs), o(&obs), o(&obs), o(&obs), o(&obs), o(&obs), o(&obs));
    let (h1, h2) = (o(&obs), o(&obs));
    vec![
        Action::new("scene", "Scene").icon("i:clapper").desc("Switches to a scene. Lights up while it's live.")
            .fields(json!([{"key": "scene", "label": "Scene", "type": "text", "suggest": true}]))
            .on_suggest(move |f, _| if f == "scene" { s1.st.lock().scenes.iter().map(|s| json!(s)).collect() } else { vec![] })
            .on_press(move |ctx| {
                let o = s2.clone();
                async move { o.request("SetCurrentProgramScene", json!({"sceneName": ctx.str("scene")})).await.map(|_| ()) }
            })
            .on_mount(move |ctx| {
                let o = s3.clone();
                async move {
                    let want = ctx.str("scene");
                    o.watch(&ctx, |st| json!({"active": opt(st.scene.as_deref() == Some(want.as_str())), "sub": null})).await
                }
            }),
        Action::new("stream", "Stream").icon("i:radio").desc("Start / stop streaming. Red while live.")
            .fields(mode(&["toggle", "start", "stop"]))
            .on_press(move |ctx| {
                let o = t1.clone();
                async move {
                    let r = match ctx.str("mode").as_str() { "start" => "StartStream", "stop" => "StopStream", _ => "ToggleStream" };
                    o.request(r, json!({})).await.map(|_| ())
                }
            })
            .on_mount(move |ctx| {
                let o = t2.clone();
                async move { o.watch(&ctx, |st| json!({"alert": opt(st.streaming), "sub": if st.streaming { json!("LIVE") } else { Value::Null }})).await }
            }),
        Action::new("record", "Record").icon("i:record").desc("Start / stop recording. Red while recording.")
            .fields(mode(&["toggle", "start", "stop", "pause"]))
            .on_press(move |ctx| {
                let o = r1.clone();
                async move {
                    let r = match ctx.str("mode").as_str() { "start" => "StartRecord", "stop" => "StopRecord", "pause" => "ToggleRecordPause", _ => "ToggleRecord" };
                    o.request(r, json!({})).await.map(|_| ())
                }
            })
            .on_mount(move |ctx| {
                let o = r2.clone();
                async move { o.watch(&ctx, |st| json!({"alert": opt(st.recording), "sub": if st.recording { json!("REC") } else { Value::Null }})).await }
            }),
        Action::new("health", "Stream Health").icon("i:activity")
            .desc("How the stream is doing: bitrate, dropped frames, encoder and render lag, CPU. The light turns amber when something's worth a look and the key goes red when the stream is in trouble. Press to switch what the big number shows.")
            .fields(json!([{"key": "show", "label": "Show", "type": "select", "default": "bitrate", "options": [
                {"value": "bitrate", "label": "Bitrate"}, {"value": "dropped", "label": "Dropped frames"},
                {"value": "cpu", "label": "CPU"}, {"value": "fps", "label": "Frame rate"}]}]))
            .on_press(move |ctx| {
                let o = h1.clone();
                async move {
                    const ORDER: [&str; 4] = ["bitrate", "dropped", "cpu", "fps"];
                    let mut s = o.api.storage.get("health_show");
                    if !s.is_object() { s = json!({}); }
                    let cur = s[&ctx.key_id].as_str().map(String::from).unwrap_or_else(|| ctx.str("show"));
                    let i = ORDER.iter().position(|x| *x == cur).unwrap_or(0);
                    s[&ctx.key_id] = json!(ORDER[(i + 1) % ORDER.len()]);
                    o.api.storage.set("health_show", s);
                    o.health_changed.send_modify(|n| *n += 1);
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let o = h2.clone();
                async move {
                    struct Count(Arc<Obs>);
                    impl Drop for Count {
                        fn drop(&mut self) { self.0.health_keys.fetch_sub(1, Ordering::Relaxed); }
                    }
                    o.health_keys.fetch_add(1, Ordering::Relaxed);
                    let _count = Count(o.clone());
                    let (mut rx, mut conn) = (o.health_changed.subscribe(), o.changed.subscribe());
                    loop {
                        let patch = if !o.st.lock().connected {
                            json!({"view": "text", "big": "OBS", "sub": "OFFLINE", "dim": true, "led": null, "alert": null, "value": null, "history": null})
                        } else {
                            let show = o.api.storage.get("health_show")[&ctx.key_id].as_str().map(String::from).unwrap_or_else(|| ctx.str("show"));
                            health_patch(&o.health.lock().report, &show)
                        };
                        ctx.set(patch);
                        tokio::select! {
                            r = rx.changed() => if r.is_err() { return Ok(()) },
                            r = conn.changed() => if r.is_err() { return Ok(()) },
                        }
                    }
                }
            }),
        Action::new("mute", "Mute Source").icon("i:volume-x").desc("Mutes / unmutes an audio source. Red while muted.")
            .fields(json!([{"key": "input", "label": "Source", "type": "text", "suggest": true}]))
            .on_suggest(move |f, _| {
                if f != "input" { return vec![] }
                let st = m1.st.lock();
                st.inputs.iter().filter(|n| st.muted.contains_key(*n)).map(|n| json!(n)).collect()
            })
            .on_press(move |ctx| {
                let o = m2.clone();
                async move { o.request("ToggleInputMute", json!({"inputName": ctx.str("input")})).await.map(|_| ()) }
            })
            .on_mount(move |ctx| {
                let o = m3.clone();
                async move {
                    let input = ctx.str("input");
                    o.watch(&ctx, |st| {
                        let m = st.muted.get(&input).copied().unwrap_or(false);
                        json!({"alert": opt(m), "sub": if m { json!("MUTED") } else { Value::Null }})
                    }).await
                }
            }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(h: &mut Health, t: f64, bytes: f64, dropped: f64, frames: f64) {
        h.add(t, &json!({"outputActive": true, "outputBytes": bytes, "outputSkippedFrames": dropped, "outputTotalFrames": frames}),
              &json!({"cpuUsage": 20.0, "activeFps": 60.0, "renderTotalFrames": frames, "outputTotalFrames": frames}));
    }

    #[test]
    fn reads_bitrate_and_drops() {
        let mut h = Health::default();
        // 6000 kb/s = 750 000 bytes a second, 60 frames a second
        for i in 0..10 {
            let t = i as f64 * 2.0;
            feed(&mut h, t, 750_000.0 * t, 0.0, 60.0 * t);
        }
        let r = &h.report;
        assert!((r.kbps.unwrap() - 6000.0).abs() < 1.0, "{:?}", r.kbps);
        assert_eq!(r.level, 0);
        // now 10% of frames drop
        for i in 10..20 {
            let t = i as f64 * 2.0;
            feed(&mut h, t, 750_000.0 * t, 6.0 * (t - 18.0), 60.0 * t);
        }
        assert_eq!(h.report.level, 2, "{}", h.report.issue);
        assert!(h.report.issue.starts_with("DROPPING"));
        assert_eq!(health_patch(&h.report, "bitrate")["alert"], true);
    }

    #[test]
    fn notices_a_stalled_stream_and_a_restart() {
        let mut h = Health::default();
        for i in 0..5 {
            feed(&mut h, i as f64 * 2.0, 1000.0 * i as f64, 0.0, 120.0 * i as f64);
        }
        for i in 5..9 {
            feed(&mut h, i as f64 * 2.0, 4000.0, 0.0, 120.0 * i as f64);
        }
        assert_eq!(h.report.issue, "NO DATA SENT");
        // a new stream: counters start from zero, and the old readings are forgotten
        feed(&mut h, 20.0, 0.0, 0.0, 0.0);
        assert_eq!(h.samples.len(), 1);
        assert_eq!(h.report.level, 0);
    }
}
