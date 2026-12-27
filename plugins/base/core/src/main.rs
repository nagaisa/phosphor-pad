//! Navigation, folders, multi-actions and other basics.

use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use serde_json::{json, Value};

use phosphor_sdk::open_on_computer;
use phosphor_sdk::{Action, PluginApi};

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let api2 = api.clone();
    vec![
        Action::new("folder", "Folder").icon("i:folder")
            .desc("Opens a sub-page. Dropping it on a key creates the page with a Back key.")
            .fields(json!([{"key": "page", "label": "Opens page", "type": "page"}]))
            .on_press(|ctx| async move {
                let page = ctx.str("page");
                if page.is_empty() {
                    bail!("This folder has no page. Pick one in the key settings.");
                }
                ctx.navigate(&page);
                Ok(())
            }),
        Action::new("page", "Switch Page").icon("i:layers").desc("Jumps to any page or layout.")
            .fields(json!([{"key": "page", "label": "Page", "type": "page"}]))
            .on_press(|ctx| async move {
                let page = ctx.str("page");
                if page.is_empty() {
                    bail!("Pick a page for this key");
                }
                ctx.navigate(&page);
                Ok(())
            }),
        Action::new("back", "Back").icon("i:back").desc("Returns to the previous page.")
            .on_press(|ctx| async move { ctx.back(); Ok(()) }),
        Action::new("home", "Home Page").icon("i:home").desc("Goes to the home page.")
            .on_press(|ctx| async move { ctx.home(); Ok(()) }),
        Action::new("multi", "Multi Action").icon("i:list").desc("Runs several actions in order with one press.")
            .fields(json!([{"key": "steps", "label": "Steps", "type": "steps"}]))
            .on_press(|ctx| async move {
                let steps = ctx.settings["steps"].as_array().cloned().unwrap_or_default();
                if steps.is_empty() {
                    bail!("This Multi Action has no steps yet");
                }
                for step in steps {
                    ctx.run_step(&step).await?;
                }
                Ok(())
            }),
        Action::new("delay", "Delay").icon("i:timer").desc("Waits before the next step (use inside Multi Action).")
            .fields(json!([{"key": "ms", "label": "Milliseconds", "type": "number", "default": 500, "min": 0, "max": 60000}]))
            .on_press(|ctx| async move {
                tokio::time::sleep(Duration::from_millis(ctx.f64("ms", 500.0).clamp(0.0, 60000.0) as u64)).await;
                Ok(())
            }),
        Action::new("open-url", "Website").icon("i:globe").desc("Opens a web address.")
            .fields(json!([
                {"key": "url", "label": "URL", "type": "text", "placeholder": "https://…"},
                {"key": "where", "label": "Open on", "type": "select", "default": "computer",
                 "options": [{"value": "computer", "label": "The host computer"}, {"value": "device", "label": "The deck device"}]},
            ]))
            .on_press(|ctx| async move {
                let mut url = ctx.str("url").trim().to_string();
                if url.is_empty() {
                    bail!("No URL set");
                }
                if !url.contains("://") {
                    url = format!("https://{url}");
                }
                if ctx.str("where") == "device" {
                    ctx.open_on_device(&url);
                } else {
                    open_on_computer(&url)?;
                }
                Ok(())
            }),
        Action::new("reload", "Reload Page").icon("i:refresh")
            .desc("Reloads the deck page with fresh files, for a home-screen web app with no reload button. Works even while Phosphor can't be reached.")
            .fields(json!([{"key": "where", "label": "Reloads", "type": "select", "default": "this",
                            "options": [{"value": "this", "label": "This device"}, {"value": "all", "label": "Every device showing the deck"}]}]))
            .on_press(|ctx| async move {
                // a plain tap on "this device" reloads in the page itself; this is for long-press,
                // double-tap, Multi Actions and "every device"
                if ctx.str("where") == "all" {
                    ctx.plugin.broadcast(&json!({"t": "reload"}));
                } else if let Some(c) = &ctx.client {
                    c.send(&json!({"t": "reload"}));
                }
                Ok(())
            }),
        Action::new("restart", "Restart Phosphor").icon("i:repeat").desc("Stops Phosphor and starts it again, and loads the new version after an update. How long it pauses in between is in Settings → Device.")
            .on_press(|ctx| async move { ctx.plugin.restart_phosphor().await }),
        Action::new("toast", "Message").icon("i:message").desc("Pops up a message on every deck.")
            .fields(json!([
                {"key": "message", "label": "Message", "type": "text"},
                {"key": "level", "label": "Style", "type": "select", "default": "info", "options": ["info", "success", "warn", "error"]},
            ]))
            .on_press(move |ctx| {
                let api = api2.clone();
                async move {
                    let msg = ctx.str("message");
                    let level = match ctx.settings["level"] { Value::String(ref s) => s.clone(), _ => "info".into() };
                    api.notify(if msg.is_empty() { "…" } else { &msg }, &level);
                    Ok(())
                }
            }),
    ]
}
