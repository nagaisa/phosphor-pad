//! Actions (things a key can do) and what their handlers are given.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};

use crate::{num, PluginApi};

pub(crate) type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub(crate) type Handler = Arc<dyn Fn(Ctx) -> BoxFut<Result<()>> + Send + Sync>;
pub(crate) type SuggestFn = Arc<dyn Fn(String, Value) -> BoxFut<Vec<Value>> + Send + Sync>;

/// Something a key can do.
#[derive(Clone)]
pub struct Action {
    pub(crate) id: String,
    name: String,
    icon: String,
    description: String,
    fields: Value,
    size: (i64, i64),
    release: bool,
    background: bool,
    holds: Option<String>,
    momentary: Value,
    pub(crate) press: Option<Handler>,
    pub(crate) mount: Option<Handler>,
    pub(crate) value: Option<Handler>,
    pub(crate) suggest: Option<SuggestFn>,
}

impl Action {
    /// `id` is short ("dice"); keys see it as "<plugin>.dice".
    pub fn new(id: &str, name: &str) -> Self {
        Action {
            id: id.into(), name: name.into(), icon: String::new(), description: String::new(), fields: json!([]), size: (1, 1),
            release: false, background: false, holds: None, momentary: Value::Null, press: None, mount: None, value: None, suggest: None,
        }
    }
    /// An emoji, or "i:<glyph>" from web/js/icons.js.
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = icon.into();
        self
    }
    pub fn desc(mut self, d: &str) -> Self {
        self.description = d.into();
        self
    }
    /// The key's settings, as in plugin.toml.
    pub fn fields(mut self, f: Value) -> Self {
        self.fields = f;
        self
    }
    /// Size when it's dropped on the deck.
    pub fn size(mut self, w: i64, h: i64) -> Self {
        self.size = (w, h);
        self
    }
    pub fn on_press<F, Fut>(mut self, f: F) -> Self
    where F: Fn(Ctx) -> Fut + Send + Sync + 'static, Fut: Future<Output = Result<()>> + Send + 'static {
        self.press = Some(Arc::new(move |c| Box::pin(f(c))));
        self
    }
    /// Runs for as long as a key uses this action (cancelled when the key goes away or changes).
    pub fn on_mount<F, Fut>(mut self, f: F) -> Self
    where F: Fn(Ctx) -> Fut + Send + Sync + 'static, Fut: Future<Output = Result<()>> + Send + 'static {
        self.mount = Some(Arc::new(move |c| Box::pin(f(c))));
        self
    }
    /// Keep this key's mount running while it's on a layout nobody is looking at.
    pub fn background(mut self) -> Self {
        self.background = true;
        self
    }
    /// Called with ctx.value (0–100) when a fader moves. Makes the key a fader.
    pub fn on_value<F, Fut>(mut self, f: F) -> Self
    where F: Fn(Ctx) -> Fut + Send + Sync + 'static, Fut: Future<Output = Result<()>> + Send + 'static {
        self.value = Some(Arc::new(move |c| Box::pin(f(c))));
        self
    }
    /// A fader that only sends where it was let go, for things that shouldn't follow every step of a drag.
    pub fn on_release_only(mut self) -> Self {
        self.release = true;
        self
    }
    /// Keys with the toggle setting `key` on tell a long press from a tap even with no long-press action
    /// of their own: the press arrives with `_press: "hold"` in its settings.
    pub fn holds_when(mut self, key: &str) -> Self {
        self.holds = Some(key.into());
        self
    }
    /// Its keys tell when they're let go too: instead of one press, `_press: "down"` when a finger lands and
    /// `_press: "up"` when it lifts (or the deck goes away). A plain press, without `_press`, still comes from
    /// a Multi Action, a scene, the keyboard, and keys with a long-press, double-tap or toggle of their own.
    pub fn momentary(mut self) -> Self {
        self.momentary = json!(true);
        self
    }
    /// The same, only for keys with the toggle setting `key` on.
    pub fn momentary_when(mut self, key: &str) -> Self {
        self.momentary = json!(key);
        self
    }
    /// Options for a field with `"suggest": true`: gets the field's key and the key's settings so far.
    pub fn on_suggest<F>(self, f: F) -> Self
    where F: Fn(&str, &Value) -> Vec<Value> + Send + Sync + 'static {
        let f = Arc::new(f);
        self.on_suggest_async(move |field, settings| {
            let f = f.clone();
            async move { f(&field, &settings) }
        })
    }
    /// Like on_suggest, for suggestions that need to look something up (e.g. place names online).
    pub fn on_suggest_async<F, Fut>(mut self, f: F) -> Self
    where F: Fn(String, Value) -> Fut + Send + Sync + 'static, Fut: Future<Output = Vec<Value>> + Send + 'static {
        self.suggest = Some(Arc::new(move |field, settings| Box::pin(f(field, settings))));
        self
    }

    /// The action as Phosphor (and plugin.toml) describes it.
    pub fn describe(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "icon": self.icon, "description": self.description, "fields": self.fields,
            "size": [self.size.0, self.size.1], "pressable": self.press.is_some(), "live": self.mount.is_some(), "fader": self.value.is_some(),
            "release": self.release, "background": self.background, "suggest": self.suggest.is_some(), "holds": self.holds, "momentary": self.momentary,
        })
    }
}

/// The deck that pressed a key.
#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub(crate) api: Arc<PluginApi>,
}

impl Device {
    /// Send a message to this deck's page (see docs/PLUGINS.md, "device").
    pub fn send(&self, msg: &Value) {
        self.api.send(json!({"type": "device", "device": self.id, "message": msg}));
    }
}

/// What an action's press / mount / value handler receives.
#[derive(Clone)]
pub struct Ctx {
    pub plugin: Arc<PluginApi>,
    /// The key as saved in the deck: id, title, w, h, style…
    pub key: Value,
    pub key_id: String,
    /// The key's settings, with the fields' defaults filled in
    pub settings: Value,
    pub client: Option<Device>,
    pub value: Option<f64>,
    /// Running as one step of something bigger (a scene, a Multi Action): the key isn't this action's to paint.
    pub quiet: bool,
    pub(crate) mount: Option<u64>,
}

impl Ctx {
    /// Send a fast-changing row of levels and peaks (0–255) to a `bars` key. Much lighter than `set`:
    /// binary, and each device receives frames at the rate it asked for.
    pub fn frame(&self, levels: &[u8], peaks: Option<&[u8]>) {
        self.plugin.send_frame(&self.key_id, levels, peaks);
    }
    pub fn size(&self) -> (i64, i64) {
        (self.key["w"].as_i64().unwrap_or(1), self.key["h"].as_i64().unwrap_or(1))
    }
    pub fn str(&self, k: &str) -> String {
        match &self.settings[k] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            v => v.to_string(),
        }
    }
    pub fn f64(&self, k: &str, default: f64) -> f64 {
        num(&self.settings[k]).unwrap_or(default)
    }
    pub fn bool(&self, k: &str, default: bool) -> bool {
        self.settings[k].as_bool().unwrap_or(default)
    }
    /// Change how this key looks right now. A null value removes that field.
    pub fn set(&self, patch: Value) {
        if !self.quiet {
            self.plugin.send(json!({"type": "set", "key": self.key_id, "state": patch, "mount": self.mount}));
        }
    }
    /// A message on the deck that pressed (or on every deck, if it wasn't pressed on one).
    pub fn toast(&self, message: &str, level: &str) {
        match &self.client {
            Some(c) => c.send(&json!({"t": "toast", "message": message, "level": level})),
            None => self.plugin.notify(message, level),
        }
    }
    pub fn navigate(&self, page: &str) {
        if let Some(c) = &self.client {
            c.send(&json!({"t": "navigate", "page": page}));
        }
    }
    pub fn back(&self) {
        if let Some(c) = &self.client {
            c.send(&json!({"t": "navigate", "back": true}));
        }
    }
    pub fn home(&self) {
        self.navigate(&self.plugin.status().home);
    }
    pub fn open_on_device(&self, url: &str) {
        if let Some(c) = &self.client {
            c.send(&json!({"t": "open-url", "url": url}));
        }
    }
    /// Run another plugin's action ("media.play-pause") as if this key had it.
    pub async fn run(&self, action_id: &str, settings: Value) -> Result<()> {
        self.run_step(&json!({"action": action_id, "settings": settings})).await
    }
    /// Run a step of a Multi Action or scene: {action, settings, value (for faders)}.
    pub async fn run_step(&self, step: &Value) -> Result<()> {
        if step["action"].as_str().is_none_or(str::is_empty) {
            return Ok(());
        }
        let msg = json!({"type": "run", "step": step, "key": self.key_id, "device": self.client.as_ref().map(|c| &c.id)});
        self.plugin.request(msg, None).await.map(|_| ())
    }
    /// See [`PluginApi::rest`].
    pub async fn rest(&self) {
        self.plugin.rest().await;
    }
    /// Wait `every`, then until a deck is visible: for loops that keep a key's display fresh.
    pub async fn pause(&self, every: Duration) {
        tokio::time::sleep(every).await;
        self.rest().await;
    }
}
