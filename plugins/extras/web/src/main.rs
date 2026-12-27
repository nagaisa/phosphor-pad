//! HTTP requests / webhooks.

use std::sync::Arc;

use anyhow::bail;
use serde_json::json;

use phosphor_sdk::{Action, Ctx, PluginApi};

async fn send(ctx: Ctx) -> anyhow::Result<()> {
    let url = ctx.str("url");
    if url.trim().is_empty() {
        bail!("No URL set");
    }
    let value = ctx.value.map(|v| v.round().to_string()).unwrap_or_default();
    let fill = |t: &str| t.replace("{{value}}", &value);
    let method = match ctx.str("method").to_uppercase().as_str() {
        "" => reqwest::Method::POST,
        m => reqwest::Method::from_bytes(m.as_bytes())?,
    };
    let mut req = ctx.plugin.http().request(method.clone(), fill(url.trim()));
    for line in ctx.str("headers").lines() {
        if let Some((k, v)) = line.split_once(':') {
            req = req.header(k.trim(), fill(v.trim()));
        }
    }
    let body = ctx.str("body");
    if !body.is_empty() && method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        req = req.body(fill(&body));
    }
    let res = req.send().await?;
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    if status >= 400 {
        bail!("HTTP {status}: {}", text.chars().take(200).collect::<String>());
    }
    if ctx.bool("show", false) {
        let t: String = text.chars().take(400).collect();
        ctx.toast(&if t.is_empty() { format!("HTTP {status}") } else { t }, "success");
    }
    Ok(())
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(_api: &Arc<PluginApi>) -> Vec<Action> {
    vec![Action::new("request", "Webhook").icon("i:send").desc("Sends an HTTP request. On a fader, {{value}} becomes 0–100.")
        .fields(json!([
            {"key": "method", "label": "Method", "type": "select", "default": "POST", "options": ["GET", "POST", "PUT", "PATCH", "DELETE"]},
            {"key": "url", "label": "URL", "type": "text", "placeholder": "https://…"},
            {"key": "headers", "label": "Headers", "type": "textarea", "placeholder": "Authorization: Bearer …\nContent-Type: application/json"},
            {"key": "body", "label": "Body", "type": "textarea", "placeholder": "{\"brightness\": {{value}}}"},
            {"key": "show", "label": "Show the reply", "type": "toggle", "default": false},
        ]))
        .on_press(send)
        .on_value(send)]
}
