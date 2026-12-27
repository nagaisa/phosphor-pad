//! VTube Studio: hotkeys, expressions and models on keys, through VTube Studio's own plugin API (a
//! WebSocket, ws://localhost:8001 unless changed in its settings).
//!
//! The first time, VTube Studio asks whether to allow "Phosphor"; the token it hands over is kept, so
//! it only asks once. The link is only open while a VTube Studio key is on screen (or its settings
//! are open), and comes back by itself when VTube Studio starts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio_tungstenite::tungstenite::Message;

use phosphor_sdk::{Action, Ctx, PluginApi, RouteResponse};

const NAME: &str = "Phosphor";
const DEVELOPER: &str = "Phosphor deck";

#[derive(Default, Clone)]
struct State {
    connected: bool,
    authed: bool,
    /// Waiting for someone to press Allow in VTube Studio.
    asking: bool,
    problem: String,
    model: String,
    model_id: String,
    /// Expression file → active.
    expressions: HashMap<String, bool>,
}

struct Vts {
    api: Arc<PluginApi>,
    st: Mutex<State>,
    out: Mutex<Option<mpsc::UnboundedSender<Message>>>,
    waiting: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
    /// Keys and settings pages that want the link open.
    users: AtomicUsize,
    changed: watch::Sender<u64>,
    wake: Notify,
    /// Drop the link and start again (to be asked for permission again).
    reset: Notify,
}

impl Vts {
    fn emit(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    fn url(&self) -> String {
        let a = self.api.setting_str("address");
        let a = a.trim();
        if a.is_empty() { "ws://127.0.0.1:8001".into() } else if a.contains("://") { a.into() } else { format!("ws://{a}") }
    }

    /// One request; the answer's data (an APIError becomes an error).
    async fn request(&self, kind: &str, data: Value) -> Result<Value> {
        let out = self.out.lock().clone().ok_or_else(|| anyhow!("VTube Studio isn't running, or its API is off (VTube Studio settings → Start API)"))?;
        let id = format!("ph{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().insert(id.clone(), tx);
        let msg = json!({"apiName": "VTubeStudioPublicAPI", "apiVersion": "1.0", "requestID": id, "messageType": kind, "data": data});
        out.send(Message::Text(msg.to_string().into())).map_err(|_| anyhow!("Lost the link to VTube Studio"))?;
        // asking for permission waits on a person; everything else is quick
        let wait = if kind == "AuthenticationTokenRequest" { 120 } else { 8 };
        let v = tokio::time::timeout(Duration::from_secs(wait), rx).await.map_err(|_| {
            self.waiting.lock().remove(&id);
            anyhow!("VTube Studio didn't answer")
        })?.map_err(|_| anyhow!("Lost the link to VTube Studio"))?;
        if v["messageType"] == "APIError" {
            bail!("VTube Studio: {}", v["data"]["message"].as_str().unwrap_or("error"));
        }
        Ok(v["data"].clone())
    }

    /// Signs in with the kept token, or asks VTube Studio for one (it shows Allow / Deny).
    async fn authenticate(&self) -> Result<()> {
        for _ in 0..2 {
            let token = self.api.storage.get("token").as_str().map(String::from);
            let token = match token {
                Some(t) => t,
                None => {
                    self.st.lock().asking = true;
                    self.emit();
                    let r = self.request("AuthenticationTokenRequest", json!({"pluginName": NAME, "pluginDeveloper": DEVELOPER})).await;
                    self.st.lock().asking = false;
                    let t = r?["authenticationToken"].as_str().map(String::from).ok_or_else(|| anyhow!("VTube Studio sent no token"))?;
                    self.api.storage.set("token", json!(t));
                    self.api.storage.flush();
                    t
                }
            };
            let v = self.request("AuthenticationRequest", json!({"pluginName": NAME, "pluginDeveloper": DEVELOPER, "authenticationToken": token})).await?;
            if v["authenticated"] == true {
                return Ok(());
            }
            // the token was revoked in VTube Studio: ask for a new one
            self.api.storage.set("token", Value::Null);
            self.api.storage.flush();
        }
        bail!("VTube Studio didn't accept Phosphor")
    }

    /// The current model and which expressions are on.
    async fn refresh(&self) -> Result<()> {
        let m = self.request("CurrentModelRequest", json!({})).await?;
        let e = self.request("ExpressionStateRequest", json!({"details": false})).await.unwrap_or_default();
        let mut st = self.st.lock();
        st.model = if m["modelLoaded"] == true { m["modelName"].as_str().unwrap_or("").into() } else { String::new() };
        st.model_id = m["modelID"].as_str().unwrap_or("").into();
        st.expressions = e["expressions"].as_array().into_iter().flatten()
            .filter_map(|x| Some((x["file"].as_str()?.to_string(), x["active"] == true))).collect();
        drop(st);
        self.emit();
        Ok(())
    }

    /// Keeps the link open while anything wants it, reconnecting every few seconds.
    async fn run(self: Arc<Self>) {
        loop {
            if self.users.load(Ordering::Relaxed) == 0 {
                self.wake.notified().await;
                continue;
            }
            if let Err(e) = self.session().await {
                let mut st = self.st.lock();
                st.problem = format!("{e:#}");
                st.connected = false;
                st.authed = false;
                drop(st);
                self.emit();
            }
            *self.out.lock() = None;
            self.waiting.lock().clear();
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    async fn session(self: &Arc<Self>) -> Result<()> {
        let (ws, _) = tokio::time::timeout(Duration::from_secs(5), tokio_tungstenite::connect_async(self.url().as_str())).await
            .map_err(|_| anyhow!("VTube Studio didn't answer"))?
            .map_err(|_| anyhow!("VTube Studio isn't running, or its API is off (VTube Studio settings → Start API)"))?;
        let (mut tx, mut rx) = ws.split();
        let (otx, mut orx) = mpsc::unbounded_channel::<Message>();
        *self.out.lock() = Some(otx);
        {
            let mut st = self.st.lock();
            st.connected = true;
            st.problem.clear();
        }
        self.emit();
        tracing::info!("connected to VTube Studio");
        let me = self.clone();
        let reader = async move {
            while let Some(m) = rx.next().await {
                let Ok(Message::Text(t)) = m else {
                    if matches!(m, Ok(Message::Close(_)) | Err(_)) { break; }
                    continue;
                };
                let v: Value = serde_json::from_str(&t).unwrap_or_default();
                if let Some(id) = v["requestID"].as_str()
                    && let Some(w) = me.waiting.lock().remove(id) {
                        let _ = w.send(v);
                    }
            }
        };
        let writer = async move {
            while let Some(m) = orx.recv().await {
                if tx.send(m).await.is_err() { break; }
            }
        };
        let me = self.clone();
        let work = async move {
            me.authenticate().await?;
            me.st.lock().authed = true;
            me.emit();
            // keep the keys current while anyone is looking
            loop {
                me.refresh().await?;
                tokio::time::sleep(Duration::from_secs(3)).await;
                me.api.rest().await;
                if me.users.load(Ordering::Relaxed) == 0 {
                    bail!("not needed");
                }
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        let r = tokio::select! {
            _ = reader => Err(anyhow!("VTube Studio closed the link")),
            _ = writer => Err(anyhow!("VTube Studio closed the link")),
            r = work => r,
            _ = self.reset.notified() => Err(anyhow!("asking VTube Studio again")),
        };
        tracing::info!("disconnected from VTube Studio");
        let mut st = self.st.lock();
        st.connected = false;
        st.authed = false;
        r.map_err(|e| if format!("{e}") == "not needed" { anyhow!("") } else { e })
    }

    /// While a key is mounted: the link stays open, and the key repaints on changes.
    async fn watch(self: &Arc<Self>, ctx: &Ctx, paint: impl Fn(&State, &Ctx) -> Value) -> Result<()> {
        struct Using(Arc<Vts>);
        impl Drop for Using {
            fn drop(&mut self) {
                self.0.users.fetch_sub(1, Ordering::Relaxed);
            }
        }
        self.users.fetch_add(1, Ordering::Relaxed);
        let _using = Using(self.clone());
        self.wake.notify_one();
        let mut rx = self.changed.subscribe();
        loop {
            let st = self.st.lock().clone();
            let patch = if !st.connected {
                json!({"sub": "VTS OFF", "dim": true, "active": null, "alert": null})
            } else if st.asking {
                json!({"sub": "ALLOW IN VTS", "alert": true, "dim": null})
            } else if !st.authed {
                json!({"sub": "CONNECTING", "dim": true, "alert": null})
            } else {
                let mut p = paint(&st, ctx);
                p["dim"] = p.get("dim").cloned().unwrap_or(Value::Null);
                p["alert"] = Value::Null;
                p
            };
            ctx.set(patch);
            if rx.changed().await.is_err() {
                return Ok(());
            }
        }
    }

    async fn ready(&self) -> Result<()> {
        let st = self.st.lock().clone();
        if !st.connected {
            bail!("VTube Studio isn't running, or its API is off (VTube Studio settings → Start API)");
        }
        if !st.authed {
            bail!("Allow Phosphor in VTube Studio first");
        }
        Ok(())
    }
}

fn reply(v: &Value) -> Result<RouteResponse> {
    Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(v)?, cache: None })
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let vts = Arc::new(Vts { api: api.clone(), st: Mutex::default(), out: Mutex::new(None), waiting: Mutex::default(), next: AtomicU64::new(1),
                             users: AtomicUsize::new(0), changed: tx, wake: Notify::new(), reset: Notify::new() });
    api.task(vts.clone().run());
    let v = vts.clone();
    api.route("status", move |_q: HashMap<String, String>| {
        let v = v.clone();
        async move {
            // looking at the settings opens the link for a minute
            v.users.fetch_add(1, Ordering::Relaxed);
            v.wake.notify_one();
            let v2 = v.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                v2.users.fetch_sub(1, Ordering::Relaxed);
            });
            tokio::time::sleep(Duration::from_millis(700)).await;
            let st = v.st.lock().clone();
            let (status, ok, wait) = if st.authed {
                (format!("Connected{}", if st.model.is_empty() { String::new() } else { format!(" · model: {}", st.model) }), true, false)
            } else if st.asking {
                ("VTube Studio is asking whether to allow Phosphor: press Allow there".into(), false, true)
            } else if st.connected {
                ("Connecting…".into(), false, true)
            } else {
                (if st.problem.is_empty() { "Connecting…".to_string() } else { st.problem.clone() }, false, true)
            };
            reply(&json!({"status": status, "ok": ok, "wait": wait}))
        }
    });
    let v = vts.clone();
    api.route("forget", move |_q: HashMap<String, String>| {
        let v = v.clone();
        async move {
            v.api.storage.set("token", Value::Null);
            v.api.storage.flush();
            v.reset.notify_one(); // drop the link: it reconnects and asks
            v.users.fetch_add(1, Ordering::Relaxed);
            let v2 = v.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                v2.users.fetch_sub(1, Ordering::Relaxed);
            });
            v.wake.notify_one();
            reply(&json!({"ok": true, "message": "VTube Studio will ask about Phosphor again"}))
        }
    });

    let c = |x: &Arc<Vts>| x.clone();
    let (h1, h2, h3, e1, e2, e3, m1, m2, m3, s1) = (c(&vts), c(&vts), c(&vts), c(&vts), c(&vts), c(&vts), c(&vts), c(&vts), c(&vts), c(&vts));
    vec![
        Action::new("hotkey", "VTS Hotkey").icon("i:zap")
            .desc("Triggers one of your model's hotkeys in VTube Studio: an animation, an expression, a background, anything set up there.")
            .fields(json!([{"key": "hotkey", "label": "Hotkey", "type": "text", "default": "", "suggest": true,
                            "help": "Its name in VTube Studio, as shown in the list (VTube Studio has to be running to list them)."}]))
            .on_suggest_async(move |f, _| {
                let v = h1.clone();
                async move {
                    if f != "hotkey" || v.ready().await.is_err() { return vec![]; }
                    v.request("HotkeysInCurrentModelRequest", json!({})).await.map(|d| d["availableHotkeys"].as_array().into_iter().flatten()
                        .filter_map(|k| k["name"].as_str().filter(|n| !n.is_empty()).map(|n| json!(n))).collect()).unwrap_or_default()
                }
            })
            .on_press(move |ctx| {
                let v = h2.clone();
                async move {
                    v.ready().await?;
                    let name = ctx.str("hotkey");
                    if name.trim().is_empty() { bail!("Pick a hotkey for this key"); }
                    // by name; VTube Studio also takes its id
                    let list = v.request("HotkeysInCurrentModelRequest", json!({})).await?;
                    let id = list["availableHotkeys"].as_array().into_iter().flatten()
                        .find(|k| k["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name.trim())) || k["hotkeyID"] == name.trim())
                        .and_then(|k| k["hotkeyID"].as_str().map(String::from))
                        .ok_or_else(|| anyhow!("This model has no hotkey called {}", name.trim()))?;
                    v.request("HotkeyTriggerRequest", json!({"hotkeyID": id})).await?;
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let v = h3.clone();
                async move { v.watch(&ctx, |_, _| json!({"sub": null, "active": null})).await }
            }),
        Action::new("expression", "VTS Expression").icon("i:smile")
            .desc("Turns an expression on your model on or off. Lit while it's on.")
            .fields(json!([
                {"key": "expression", "label": "Expression", "type": "text", "default": "", "suggest": true, "help": "Its file name, e.g. smile.exp3.json."},
                {"key": "mode", "label": "Pressing it", "type": "select", "default": "toggle",
                 "options": [{"value": "toggle", "label": "Turns it on / off"}, {"value": "on", "label": "Turns it on"}, {"value": "off", "label": "Turns it off"}]},
            ]))
            .on_suggest_async(move |f, _| {
                let v = e1.clone();
                async move {
                    if f != "expression" || v.ready().await.is_err() { return vec![]; }
                    v.request("ExpressionStateRequest", json!({"details": false})).await.map(|d| d["expressions"].as_array().into_iter().flatten()
                        .filter_map(|x| x["file"].as_str().map(|n| json!(n))).collect()).unwrap_or_default()
                }
            })
            .on_press(move |ctx| {
                let v = e2.clone();
                async move {
                    v.ready().await?;
                    let file = ctx.str("expression").trim().to_string();
                    if file.is_empty() { bail!("Pick an expression for this key"); }
                    let on_now = v.st.lock().expressions.get(&file).copied().unwrap_or(false);
                    let on = match ctx.str("mode").as_str() { "on" => true, "off" => false, _ => !on_now };
                    v.request("ExpressionActivationRequest", json!({"expressionFile": file, "active": on})).await?;
                    v.refresh().await.ok();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let v = e3.clone();
                async move {
                    v.watch(&ctx, |st, ctx| {
                        let file = ctx.str("expression");
                        match st.expressions.get(file.trim()) {
                            Some(on) => json!({"active": if *on { json!(true) } else { Value::Null }, "sub": if *on { json!("ON") } else { Value::Null }}),
                            None => json!({"active": null, "sub": "NOT ON THIS MODEL", "dim": true}),
                        }
                    }).await
                }
            }),
        Action::new("model", "VTS Model").icon("i:user")
            .desc("Switches VTube Studio to one of your models. Lit while it's the one loaded.")
            .fields(json!([{"key": "model", "label": "Model", "type": "text", "default": "", "suggest": true}]))
            .on_suggest_async(move |f, _| {
                let v = m1.clone();
                async move {
                    if f != "model" || v.ready().await.is_err() { return vec![]; }
                    v.request("AvailableModelsRequest", json!({})).await.map(|d| d["availableModels"].as_array().into_iter().flatten()
                        .filter_map(|m| m["modelName"].as_str().map(|n| json!(n))).collect()).unwrap_or_default()
                }
            })
            .on_press(move |ctx| {
                let v = m2.clone();
                async move {
                    v.ready().await?;
                    let name = ctx.str("model");
                    let list = v.request("AvailableModelsRequest", json!({})).await?;
                    let id = list["availableModels"].as_array().into_iter().flatten()
                        .find(|m| m["modelName"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name.trim())))
                        .and_then(|m| m["modelID"].as_str().map(String::from))
                        .ok_or_else(|| anyhow!("No model called {}", name.trim()))?;
                    v.request("ModelLoadRequest", json!({"modelID": id})).await?;
                    v.refresh().await.ok();
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let v = m3.clone();
                async move {
                    v.watch(&ctx, |st, ctx| {
                        let on = !st.model.is_empty() && st.model.eq_ignore_ascii_case(ctx.str("model").trim());
                        json!({"active": if on { json!(true) } else { Value::Null }, "sub": if on { json!("LOADED") } else { Value::Null }})
                    }).await
                }
            }),
        Action::new("status", "VTS Status").icon("i:activity")
            .desc("Whether VTube Studio is running and connected, with the model loaded.")
            .on_mount(move |ctx| {
                let v = s1.clone();
                async move {
                    v.watch(&ctx, |st, _| json!({"view": "text", "big": "VTS", "sub": if st.model.is_empty() { "NO MODEL".to_string() } else { st.model.to_uppercase() }, "active": true})).await
                }
            }),
    ]
}
