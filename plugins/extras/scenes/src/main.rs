//! Scenes: one key that puts everything in place. A scene is a list of ordinary steps, like a Multi Action,
//! but a step that fails doesn't stop the rest, and the list can be filled in from how things are right now:
//! every plugin with something worth keeping describes it through `PluginApi::on_capture`.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::bail;
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::{Action, PluginApi, RouteResponse};

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let a = api.clone();
    api.route("capture", move |_q: HashMap<String, String>| {
        let api = a.clone();
        async move {
            let parts = api.capture_all().await;
            Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&json!({"parts": parts}))?, cache: Some("no-store".into()) })
        }
    });
    // (the key being set up, the scene used last)
    let now = watch::channel((String::new(), api.storage.get("last").as_str().unwrap_or("").to_string())).0;
    let now = Arc::new(now);
    let (n1, n2, api1) = (now.clone(), now, api.clone());
    vec![
        Action::new("scene", "Scene").icon("i:star").size(1, 1)
            .desc("Sets up everything at once. Use “Capture current setup” to fill it in from how things are now, then change any step. Lights up on the scene used last.")
            .fields(json!([{"key": "steps", "label": "What it does", "type": "steps", "capture": true}]))
            .on_press(move |ctx| {
                let (now, api) = (n1.clone(), api1.clone());
                async move {
                    let steps = ctx.settings["steps"].as_array().cloned().unwrap_or_default();
                    if steps.is_empty() {
                        bail!("This scene is empty. Open its settings and press “Capture current setup”.");
                    }
                    if !ctx.quiet {
                        if now.borrow().0 == ctx.key_id {
                            return Ok(()); // still at it
                        }
                        now.send_modify(|n| n.0 = ctx.key_id.clone());
                    }
                    let mut failed = vec![];
                    for step in &steps {
                        if let Err(e) = ctx.run_step(step).await {
                            let id = step["action"].as_str().unwrap_or("");
                            let name = ctx.plugin.action_name(id).await;
                            failed.push(format!("{name}: {e:#}"));
                        }
                    }
                    if !ctx.quiet {
                        api.storage.set("last", json!(ctx.key_id));
                        now.send_modify(|n| *n = (String::new(), ctx.key_id.clone()));
                    }
                    if !failed.is_empty() {
                        let n = failed.len();
                        failed.dedup();
                        bail!("{n} of {} steps didn't work. {}", steps.len(), failed.join(" · "));
                    }
                    Ok(())
                }
            })
            .on_mount(move |ctx| {
                let mut now = n2.subscribe();
                async move {
                    loop {
                        {
                            let n = now.borrow_and_update();
                            let busy = n.0 == ctx.key_id;
                            ctx.set(json!({"active": if busy || n.1 == ctx.key_id { json!(true) } else { Value::Null }, "sub": if busy { json!("SETTING UP") } else { Value::Null }}));
                        }
                        now.changed().await?;
                    }
                }
            }),
        Action::new("look", "Switch Look").icon("i:palette").desc("Changes the deck to one of your saved looks. Lights up while it's on.")
            .fields(json!([{"key": "look", "label": "Look", "type": "look"}]))
            .on_press(|ctx| async move {
                let look = ctx.str("look");
                if look.is_empty() {
                    bail!("Pick a look in the key's settings");
                }
                let kept = ctx.plugin.switch_look(&look).await?;
                if kept {
                    ctx.toast("The look you had wasn't saved, so it's kept as “Unsaved changes”", "info");
                }
                Ok(())
            })
            .on_mount(|ctx| async move {
                let look = ctx.str("look");
                let mut now = ctx.plugin.follow("phosphor/look");
                loop {
                    let on = !look.is_empty() && now.get() == look.as_str();
                    ctx.set(json!({"active": if on { json!(true) } else { Value::Null }}));
                    now.next().await;
                }
            }),
    ]
}
