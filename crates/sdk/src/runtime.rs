//! Reads Phosphor's messages and runs the plugin's handlers.

use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tracing_subscriber::{prelude::*, reload, EnvFilter, Registry};

use crate::action::{Action, Ctx, Device};
use crate::api::{PluginApi, Status, END};

/// Run the plugin: `setup` starts its background work and returns its actions. Ends when Phosphor
/// says so or goes away.
pub fn run(setup: impl FnOnce(&Arc<PluginApi>) -> Vec<Action>) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
    rt.block_on(serve(setup));
    // blocking work still under way (a slow disk, a name lookup) mustn't hold up the exit
    rt.shutdown_timeout(Duration::from_millis(200));
}

/// Live keys running now: key id → (mount number, action, task).
type Mounts = Arc<Mutex<HashMap<String, (u64, String, AbortHandle)>>>;

async fn serve(setup: impl FnOnce(&Arc<PluginApi>) -> Vec<Action>) {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let start = loop {
        match lines.next_line().await {
            Ok(Some(l)) => match serde_json::from_str::<Value>(&l) {
                Ok(v) if v["type"] == "start" => break v,
                _ => continue,
            },
            _ => {
                eprintln!("This is a Phosphor plugin: Phosphor starts it by itself (see docs/PLUGINS.md).");
                return;
            }
        }
    };
    crate::alerts::set_sizes(&start["alertLooks"]);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    log_to_phosphor(tx.clone(), start["debug"] == true);
    // Its own thread: a write that waits for Phosphor to catch up doesn't hold up the plugin
    let writer = std::thread::spawn(move || {
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        while let Some(line) = rx.blocking_recv() {
            let mut line = Some(line);
            while let Some(l) = line {
                if l == END {
                    let _ = out.flush();
                    return;
                }
                if out.write_all(l.as_bytes()).and_then(|_| out.write_all(b"\n")).is_err() {
                    return; // Phosphor is gone
                }
                line = rx.try_recv().ok(); // write a burst at once
            }
            if out.flush().is_err() {
                return;
            }
        }
    });

    let api = PluginApi::new(&start, tx);
    set_keys(&api, &start["keys"]);
    let actions: Arc<HashMap<String, Action>> = {
        let list = setup(&api);
        let names = |m: &HashMap<String, _>| { let mut v: Vec<String> = m.keys().cloned().collect(); v.sort(); v };
        api.send(json!({
            "type": "ready", "actions": list.iter().map(Action::describe).collect::<Vec<_>>(),
            "routes": names(&api.routes.read()), "publicRoutes": names(&api.public_routes.read()),
            "capture": api.capture.read().is_some(), "timeout": 0, "wants": ["status", "keys"],
        }));
        Arc::new(list.into_iter().map(|a| (a.id.clone(), a)).collect())
    };
    let mounts: Mounts = Arc::default();

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        if m["type"] == "stop" {
            break;
        }
        handle(&api, &actions, &mounts, m);
    }

    // Tidy up: stopping the tasks runs their drop guards, which may need a moment (a D-Bus call, a helper program)
    for (_, (_, _, h)) in mounts.lock().drain() {
        h.abort();
    }
    api.shutdown();
    drop(actions);
    tokio::time::sleep(Duration::from_millis(150)).await;
    // what's left in the queue (a last alert cleared) still goes out, if Phosphor is there to read it
    api.finish();
    for _ in 0..40 {
        if writer.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn handle(api: &Arc<PluginApi>, actions: &Arc<HashMap<String, Action>>, mounts: &Mounts, m: Value) {
    let action = || m["action"].as_str().and_then(|a| actions.get(a)).cloned();
    match m["type"].as_str().unwrap_or("") {
        kind @ ("press" | "value") => {
            let id = m["id"].clone();
            let ctx = context(api, &m, None);
            let f = action().and_then(|a| if kind == "value" { a.value } else { a.press });
            let api = api.clone();
            tokio::spawn(async move {
                let r = match f {
                    // in a task of its own, so a panic is an error on the key instead of silence
                    Some(f) => tokio::spawn(f(ctx)).await.unwrap_or_else(|_| Err(anyhow::anyhow!("the plugin hit a bug (see the log)"))),
                    None => Ok(()),
                };
                let mut done = json!({"type": "done", "id": id});
                if let Err(e) = r {
                    done["error"] = json!(format!("{e:#}"));
                }
                api.send(done);
            });
        }
        "mount" => {
            let Some(a) = action() else { return };
            let Some(f) = a.mount.clone() else { return };
            let n = m["mount"].as_u64().unwrap_or(0);
            let ctx = context(api, &m, Some(n));
            let key = ctx.key_id.clone();
            unmount(api, mounts, &key, None);
            *api.mounted.lock().entry(a.id.clone()).or_default() += 1;
            let id = a.id.clone();
            let task = tokio::spawn(async move {
                let c = ctx.clone();
                if let Err(e) = f(ctx).await {
                    tracing::error!("live key {id} ({}) failed: {e:#}", c.key_id);
                    c.set(json!({"sub": "ERROR"}));
                }
            });
            mounts.lock().insert(key, (n, a.id, task.abort_handle()));
        }
        "unmount" => unmount(api, mounts, m["key"].as_str().unwrap_or(""), m["mount"].as_u64()),
        "suggest" => {
            let id = m["id"].clone();
            let f = action().and_then(|a| a.suggest);
            let (field, settings, api) = (m["field"].as_str().unwrap_or("").to_string(), m["settings"].clone(), api.clone());
            tokio::spawn(async move {
                let options = match f { Some(f) => f(field, settings).await, None => vec![] };
                api.send(json!({"type": "options", "id": id, "options": options}));
            });
        }
        "settings" => { api.settings.send_replace(m["settings"].clone()); }
        "status" => {
            let s = Status::from_json(&m["status"]);
            api.status.send_if_modified(|old| std::mem::replace(old, s.clone()) != s);
        }
        "keys" => set_keys(api, &m["keys"]),
        "alert-looks" => crate::alerts::set_sizes(&m["looks"]),
        "debug" => {
            if let Some(h) = FILTER.get() {
                let _ = h.modify(|f| *f = filter(m["on"] == true));
            }
        }
        "route" => {
            let id = m["id"].clone();
            let path = m["path"].as_str().unwrap_or("").to_string();
            let f = if m["public"] == true { api.public_routes.read().get(&path).cloned() } else { api.routes.read().get(&path).cloned() };
            let query = m["query"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), String::from))).collect();
            let body = base64::engine::general_purpose::STANDARD.decode(m["body"].as_str().unwrap_or("")).unwrap_or_default();
            let api = api.clone();
            tokio::spawn(async move {
                let r = match f { Some(f) => f(query, body).await, None => Err(anyhow::anyhow!("no such address")) };
                api.send(match r {
                    Ok(r) => json!({"type": "response", "id": id, "status": r.status, "contentType": r.content_type, "cache": r.cache,
                                    "body": base64::engine::general_purpose::STANDARD.encode(&r.body)}),
                    Err(e) => json!({"type": "response", "id": id, "error": format!("{e:#}")}),
                });
            });
        }
        "capture" => {
            let id = m["id"].clone();
            let f = api.capture.read().clone();
            let api = api.clone();
            tokio::spawn(async move {
                let parts = match f { Some(f) => f().await, None => vec![] };
                api.send(json!({"type": "options", "id": id, "options": parts}));
            });
        }
        "topic" => {
            if let Some((tx, _)) = api.topics.lock().get(m["topic"].as_str().unwrap_or("")) {
                tx.send_replace(m["value"].clone());
            }
        }
        "alert-gone" => { api.raised.lock().remove(m["id"].as_str().unwrap_or("")); }
        "followers" => {
            let (t, n) = (m["topic"].as_str().unwrap_or("").to_string(), m["count"].as_u64().unwrap_or(0) as usize);
            api.followers.send_modify(|f| { if n == 0 { f.remove(&t); } else { f.insert(t, n); } });
        }
        "result" => {
            if let Some(tx) = m["id"].as_u64().and_then(|id| api.pending.lock().remove(&id)) {
                let _ = tx.send(m);
            }
        }
        _ => {} // from a newer Phosphor
    }
}

fn context(api: &Arc<PluginApi>, m: &Value, mount: Option<u64>) -> Ctx {
    let mut key = m["keyData"].clone();
    if !key.is_object() {
        key = json!({"id": m["key"], "w": m["size"][0], "h": m["size"][1]});
    }
    Ctx {
        plugin: api.clone(), key, key_id: m["key"].as_str().unwrap_or("").into(), settings: m["settings"].clone(),
        client: m["device"].as_str().map(|d| Device { id: d.into(), api: api.clone() }),
        value: m["value"].as_f64(), quiet: m["quiet"] == true, mount,
    }
}

fn unmount(api: &PluginApi, mounts: &Mounts, key: &str, only: Option<u64>) {
    let mut all = mounts.lock();
    if all.get(key).is_none_or(|(n, _, _)| only.is_some_and(|o| o != *n)) {
        return; // a newer one has taken its place
    }
    if let Some((_, action, h)) = all.remove(key) {
        h.abort();
        let mut on = api.mounted.lock();
        if let Some(n) = on.get_mut(&action) {
            *n -= 1;
            if *n == 0 {
                on.remove(&action);
            }
        }
    }
}

fn set_keys(api: &PluginApi, keys: &Value) {
    *api.keys.write() = keys.as_array().into_iter().flatten().map(|e| (e["page"].clone(), e["key"].clone())).collect();
}

static FILTER: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

fn filter(debug: bool) -> EnvFilter {
    EnvFilter::new(if debug { "debug,hyper=info,hyper_util=info,zbus=info,reqwest=info,tungstenite=info,tokio_tungstenite=info" } else { "info,zbus=warn" })
}

/// `tracing` messages go to Phosphor's log, with their level.
fn log_to_phosphor(tx: mpsc::UnboundedSender<String>, debug: bool) {
    struct Layer(mpsc::UnboundedSender<String>);
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Layer {
        fn on_event(&self, e: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
            struct Text(String);
            impl tracing::field::Visit for Text {
                fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
                    use std::fmt::Write;
                    if f.name() == "message" {
                        self.0.insert_str(0, &format!("{v:?}"));
                    } else {
                        let _ = write!(self.0, " {}={v:?}", f.name());
                    }
                }
            }
            let mut t = Text(String::new());
            e.record(&mut t);
            let level = e.metadata().level().as_str().to_lowercase();
            let _ = self.0.send(json!({"type": "log", "level": level, "message": t.0}).to_string());
        }
    }
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| filter(debug));
    let (filter, handle) = reload::Layer::new(filter);
    let _ = FILTER.set(handle);
    let _ = tracing_subscriber::registry().with(filter).with(Layer(tx)).try_init();
}
