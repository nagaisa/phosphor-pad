//! Plugins: everything a key can do comes from one. A plugin is a folder with `plugin.toml` and a
//! program that talks to Phosphor (process.rs, docs/PLUGINS.md).
//!
//! The ones that come with Phosphor are in plugins/; ones you install are in data/plugins/<id>/ and can
//! be installed, updated, reloaded and removed while Phosphor runs. One of those with the same id as a
//! plugin that came with Phosphor is used instead of it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use indexmap::IndexMap;
use parking_lot::{Mutex, RwLock};
use serde_json::{json, Map, Value};

use crate::process::{self, Process};
use crate::topics::Topics;
use crate::App;

/// Something a key can do.
pub struct Action {
    pub id: String,
    pub plugin: String,
    pub category: String,
    pub name: String,
    pub icon: String,
    pub description: String,
    pub fields: Value,
    pub size: (i64, i64),
    pub fader: bool,
    /// A fader that only sends where it was let go, for things that shouldn't follow every step of a drag.
    pub release: bool,
    pub pressable: bool,
    /// Keeps its key up to date for as long as it's on a layout someone looks at
    pub live: bool,
    /// Stays live while no deck shows the key (it raises alerts or feeds the whole screen).
    pub background: bool,
    pub suggest: bool,
    /// A toggle setting that, when on, makes the deck tell a long press from a tap on this action's keys
    /// (with no long-press action of their own); the press arrives with `_press: "hold"` in its settings.
    pub holds: Option<String>,
    /// Its keys tell when they're let go too: true, or the toggle setting that turns it on. They then send
    /// `_press: "down"` and `_press: "up"` instead of one press (see Action::momentary in the SDK).
    pub momentary: Value,
    pub process: Arc<Process>,
}

impl Action {
    pub fn full_id(&self) -> String {
        format!("{}.{}", self.plugin, self.id)
    }

    /// Defaults from the fields' "default" values.
    pub fn defaults(&self) -> Map<String, Value> {
        defaults(&self.fields)
    }

    fn describe(&self, fill: &Fill) -> Value {
        json!({
            "id": self.full_id(), "plugin": self.plugin, "category": self.category, "name": self.name,
            "icon": self.icon, "description": self.description, "fields": fill.filled(&self.fields), "defaults": {},
            "size": [self.size.0, self.size.1], "fader": self.fader, "release": self.release,
            "pressable": self.pressable, "live": self.live, "suggest": self.suggest, "holds": self.holds, "momentary": self.momentary,
        })
    }
}

fn defaults(fields: &Value) -> Map<String, Value> {
    fields.as_array().into_iter().flatten().filter_map(|f| Some((f["key"].as_str()?.to_string(), f.get("default")?.clone()))).collect()
}

struct Record {
    manifest: Value,
    /// "builtin" (came with Phosphor) or "installed"
    source: &'static str,
    dir: PathBuf,
    overrides_builtin: bool,
    status: String,
    error: Option<String>,
    process: Option<Arc<Process>>,
    update: Option<Value>,
    update_error: Option<String>,
}

pub struct PluginManager {
    /// The plugins that come with Phosphor
    own_dir: PathBuf,
    user_dir: PathBuf,
    data_dir: PathBuf,
    records: Mutex<IndexMap<String, Record>>,
    pub actions: RwLock<IndexMap<String, Arc<Action>>>,
    pub topics: Topics,
}

/// The folders in `root` that have this file in them: installed plugins (plugin.toml) or theme packs (pack.toml).
pub fn folders_with(root: &Path, file: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.join(file).is_file()).collect();
    dirs.sort();
    dirs
}

/// The same for what comes with Phosphor, which can be sorted into folders (plugins/base, themepacks/classic).
pub fn bundled(root: &Path, file: &str) -> Vec<PathBuf> {
    let mut dirs = folders_with(root, file);
    let mut groups: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.is_dir() && !p.join(file).is_file()).collect();
    groups.sort();
    dirs.extend(groups.iter().flat_map(|g| folders_with(g, file)));
    dirs
}

pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

/// Read and check a plugin.toml, filling in defaults.
pub fn read_manifest(dir: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).map_err(|e| anyhow!("plugin.toml: {e}"))?;
    let t: toml::Value = toml::from_str(&text).map_err(|e| anyhow!("plugin.toml: {e}"))?;
    let mut m = serde_json::to_value(t)?;
    let id = m["id"].as_str().unwrap_or("").to_string();
    if !valid_id(&id) {
        bail!("invalid plugin id \"{id}\" (lowercase letters, numbers, - and _)");
    }
    let o = m.as_object_mut().unwrap();
    o.entry("name").or_insert(json!(id));
    o.entry("version").or_insert(json!("0.0.0"));
    o.entry("description").or_insert(json!(""));
    o.entry("author").or_insert(json!(""));
    let name = o["name"].clone();
    o.entry("category").or_insert(name);
    o.entry("settings").or_insert(json!([]));
    o.entry("actions").or_insert(json!([]));
    Ok(m)
}

/// Theme packs add alert looks and dancers, so a field that offers them says "@alert-looks" or "@dancers"
/// in its options, and "@alert-looks" (as plain names) in an `only` that shows a field when one is picked.
/// This puts in the ones there are now.
pub struct Fill {
    looks: Vec<Value>,
    names: Vec<Value>,
    dancers: Vec<Value>,
}

impl Fill {
    pub fn new(app: &App) -> Self {
        let looks = crate::alerts::looks(app);
        Fill {
            names: looks.iter().map(|l| json!(l.0)).collect(),
            looks: looks.iter().map(|(v, l, _)| json!({"value": v, "label": l})).collect(),
            dancers: app.packs.styles(app, "dancer").iter().map(|s| json!({"value": s["value"], "label": s["label"]})).collect(),
        }
    }

    fn fill(&self, v: &mut Value, options: bool) {
        match v {
            Value::Object(o) => o.iter_mut().for_each(|(k, v)| self.fill(v, k == "options")),
            Value::Array(a) => {
                for (tag, list) in [("@alert-looks", if options { &self.looks } else { &self.names }), ("@dancers", &self.dancers)] {
                    if let Some(i) = a.iter().position(|x| x == tag) {
                        a.splice(i..=i, list.iter().cloned());
                    }
                }
                a.iter_mut().for_each(|v| self.fill(v, false));
            }
            _ => {}
        }
    }

    fn filled(&self, v: &Value) -> Value {
        let mut v = v.clone();
        self.fill(&mut v, false);
        v
    }
}

pub async fn download(app: &App, url: &str) -> Result<Vec<u8>> {
    let res = app.http.get(url).send().await?;
    if !res.status().is_success() {
        bail!("download failed: HTTP {}", res.status().as_u16());
    }
    Ok(res.bytes().await?.to_vec())
}

pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<i64> { v.split(['.', '+', '-']).map(|x| x.parse().unwrap_or(0)).collect() };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let d = pa.get(i).unwrap_or(&0).cmp(pb.get(i).unwrap_or(&0));
        if d.is_ne() {
            return d;
        }
    }
    std::cmp::Ordering::Equal
}

/// Unpacks a zip into `work` and finds the folder with `manifest` in it: the top one, or one inside it.
pub fn unzip(data: Vec<u8>, work: &Path, manifest: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|_| anyhow!("That file is not a valid .zip"))?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let out = work.join(f.enclosed_name().ok_or_else(|| anyhow!("unsafe path in zip"))?);
        if f.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::io::copy(&mut f, &mut std::fs::File::create(&out)?)?;
        #[cfg(unix)]
        if let Some(mode) = f.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o755));
        }
    }
    if work.join(manifest).is_file() {
        return Ok(work.into());
    }
    std::fs::read_dir(work)?.flatten().map(|e| e.path()).find(|p| p.join(manifest).is_file()).ok_or_else(|| anyhow!("no {manifest} found in the zip"))
}

impl PluginManager {
    pub fn new(own_dir: PathBuf, data_dir: PathBuf) -> Self {
        let user_dir = data_dir.join("plugins");
        let _ = std::fs::create_dir_all(&user_dir);
        PluginManager { own_dir, user_dir, data_dir, records: Mutex::default(), actions: RwLock::default(), topics: Topics::default() }
    }

    /// Find plugins: the ones that come with Phosphor, then the installed ones (used instead of one
    /// with the same id).
    pub fn discover(&self) {
        let mut recs = self.records.lock();
        for (root, source) in [(&self.own_dir, "builtin"), (&self.user_dir, "installed")] {
            let dirs = if source == "builtin" { bundled(root, "plugin.toml") } else { folders_with(root, "plugin.toml") };
            for dir in dirs {
                // programs run in this folder, so its address mustn't depend on where Phosphor was started
                let dir = dir.canonicalize().unwrap_or(dir);
                let manifest = match read_manifest(&dir) {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("skipping {}: {e}", dir.display());
                        continue;
                    }
                };
                let id = manifest["id"].as_str().unwrap().to_string();
                let known = recs.get(&id).map(|r| (r.source, r.dir == dir));
                match known {
                    Some((_, true)) => continue,
                    Some(("installed", _)) if source == "builtin" => continue,
                    Some((s, _)) if s == source => {
                        tracing::warn!("two plugins use the id {id}; ignoring {}", dir.display());
                        continue;
                    }
                    _ => {}
                }
                recs.insert(id, Record {
                    manifest, source, dir, overrides_builtin: known.is_some(),
                    status: "inactive".into(), error: None, process: None, update: None, update_error: None,
                });
            }
        }
        // `order` in plugin.toml says where one goes in lists; without it, after the others
        recs.sort_by_cached_key(|_, r| r.manifest["order"].as_i64().unwrap_or(i64::MAX));
    }

    pub fn ids(&self) -> Vec<String> {
        self.records.lock().keys().cloned().collect()
    }

    pub fn enabled(&self, app: &Arc<App>, pid: &str) -> bool {
        app.store.plugin_config(pid)["enabled"].as_bool() != Some(false)
    }

    fn merged_settings(&self, app: &Arc<App>, manifest: &Value, pid: &str) -> Value {
        let mut m = defaults(&manifest["settings"]);
        if let Some(s) = app.store.plugin_config(pid)["settings"].as_object() {
            for (k, v) in s {
                m.insert(k.clone(), v.clone());
            }
        }
        Value::Object(m)
    }

    pub async fn load_all(&self, app: &Arc<App>) {
        self.discover();
        // all at once: each is a program that needs a moment to start
        futures_util::future::join_all(self.ids().into_iter().map(|pid| async move {
            if self.enabled(app, &pid) {
                let _ = self.activate(app, &pid).await;
            } else {
                self.set_status(&pid, "disabled", None);
            }
        })).await;
    }

    fn set_status(&self, pid: &str, status: &str, error: Option<String>) {
        if let Some(r) = self.records.lock().get_mut(pid) {
            r.status = status.into();
            r.error = error;
        }
    }

    pub async fn activate(&self, app: &Arc<App>, pid: &str) -> Result<()> {
        self.deactivate(app, pid, "inactive").await;
        let (manifest, dir) = {
            let recs = self.records.lock();
            let r = recs.get(pid).ok_or_else(|| anyhow!("Unknown plugin {pid}"))?;
            (r.manifest.clone(), r.dir.clone())
        };
        let settings = self.merged_settings(app, &manifest, pid);
        let data_dir = self.data_dir.join("plugin-data").join(pid);
        match process::start(app, &manifest, &dir, settings, &data_dir).await {
            Ok(p) => {
                self.list_actions(&p, &manifest);
                if let Some(r) = self.records.lock().get_mut(pid) {
                    r.process = Some(p.clone());
                    r.status = "active".into();
                    r.error = None;
                }
                self.topics.started(&p);
                tracing::info!("plugin {pid} active");
                Ok(())
            }
            Err(e) => {
                tracing::error!("plugin {pid} failed to start: {e:#}");
                self.set_status(pid, "error", Some(format!("{e:#}")));
                Err(e)
            }
        }
    }

    /// The actions it says it has, or else the ones in its plugin.toml.
    fn list_actions(&self, p: &Arc<Process>, manifest: &Value) {
        let category = manifest["category"].as_str().unwrap_or(&p.id);
        let list = p.said().actions.unwrap_or_else(|| manifest["actions"].as_array().cloned().unwrap_or_default());
        let mut all = self.actions.write();
        all.retain(|_, a| a.plugin != p.id);
        all.extend(list.iter().filter_map(|a| process::action_from(p, category, a)).map(|a| (a.full_id(), Arc::new(a))));
    }

    /// A running plugin's actions changed.
    pub fn said_again(&self, app: &Arc<App>, p: &Arc<Process>) {
        let Some(manifest) = self.records.lock().get(&p.id).filter(|r| r.process.as_ref().is_some_and(|x| Arc::ptr_eq(x, p))).map(|r| r.manifest.clone()) else { return };
        self.list_actions(p, &manifest);
        app.plugins_changed();
    }

    /// Its keys, alerts and what it shared go away.
    fn forget(&self, app: &Arc<App>, p: &Arc<Process>) {
        self.topics.stopped(app, p);
        crate::alerts::plugin_stopped(app, &p.id);
    }

    pub async fn deactivate(&self, app: &Arc<App>, pid: &str, status: &str) {
        app.engine.unmount_plugin(pid);
        self.actions.write().retain(|_, a| a.plugin != pid);
        let process = {
            let mut recs = self.records.lock();
            let Some(r) = recs.get_mut(pid) else { return };
            r.status = status.into();
            r.error = None;
            r.process.take()
        };
        if let Some(p) = process {
            p.stop().await;
            self.forget(app, &p);
        }
    }

    /// A plugin's program ended by itself. One that had been fine for a while gets another go.
    pub fn crashed(&self, app: &Arc<App>, p: &Arc<Process>, why: String) {
        {
            let mut recs = self.records.lock();
            let Some(r) = recs.get_mut(&p.id).filter(|r| r.process.as_ref().is_some_and(|x| Arc::ptr_eq(x, p))) else { return };
            r.status = "error".into();
            r.error = Some(why);
            r.process = None;
        }
        app.engine.unmount_plugin(&p.id);
        self.actions.write().retain(|_, a| a.plugin != p.id);
        self.forget(app, p);
        app.plugins_changed();
        if p.started.elapsed() > Duration::from_secs(60) {
            let (app, id) = (app.clone(), p.id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let still = app.plugins.records.lock().get(&id).is_some_and(|r| r.status == "error");
                if still && app.plugins.activate(&app, &id).await.is_ok() {
                    tracing::info!("plugin {id} started again");
                    app.plugins_changed();
                }
            });
        }
    }

    pub async fn reload(&self, app: &Arc<App>, pid: &str) -> Result<()> {
        {
            let mut recs = self.records.lock();
            let r = recs.get_mut(pid).ok_or_else(|| anyhow!("Unknown: {pid}"))?;
            r.manifest = read_manifest(&r.dir)?;
        }
        let r = self.activate(app, pid).await;
        app.plugins_changed();
        r
    }

    pub async fn rescan(&self, app: &Arc<App>) {
        let before: Vec<String> = self.ids();
        self.discover();
        for pid in self.ids() {
            let fresh = !before.contains(&pid);
            let inactive = self.records.lock().get(&pid).is_some_and(|r| r.status == "inactive");
            if (fresh || inactive) && self.enabled(app, &pid) {
                let _ = self.activate(app, &pid).await;
            }
        }
        app.plugins_changed();
    }

    pub async fn set_enabled(&self, app: &Arc<App>, pid: &str, on: bool) -> Result<()> {
        if !self.records.lock().contains_key(pid) {
            bail!("Unknown: {pid}");
        }
        app.store.update_plugin_config(pid, |pc| pc["enabled"] = json!(on));
        if on {
            let _ = self.activate(app, pid).await;
        } else {
            self.deactivate(app, pid, "disabled").await;
        }
        app.plugins_changed();
        Ok(())
    }

    pub async fn set_settings(&self, app: &Arc<App>, pid: &str, settings: &Value) -> Result<()> {
        let manifest = self.records.lock().get(pid).map(|r| r.manifest.clone()).ok_or_else(|| anyhow!("Unknown: {pid}"))?;
        app.store.update_plugin_config(pid, |pc| {
            for (k, v) in settings.as_object().into_iter().flatten() {
                pc["settings"][k] = v.clone();
            }
        });
        let merged = self.merged_settings(app, &manifest, pid);
        if let Some(p) = self.running(pid) {
            p.send(&json!({"type": "settings", "settings": merged}));
        }
        app.plugins_changed();
        Ok(())
    }

    pub fn running(&self, pid: &str) -> Option<Arc<Process>> {
        self.records.lock().get(pid).and_then(|r| r.process.clone())
    }
    pub fn all_running(&self) -> Vec<Arc<Process>> {
        self.records.lock().values().filter_map(|r| r.process.clone()).collect()
    }

    /// The current setup of everything that can be part of a scene.
    pub async fn capture(&self) -> Vec<Value> {
        let all = self.all_running();
        futures_util::future::join_all(all.iter().map(|p| p.capture())).await.into_iter().flatten().collect()
    }

    // ── install / update / remove ──

    pub async fn install_zip(&self, app: &Arc<App>, data: Vec<u8>) -> Result<Value> {
        let work = self.data_dir.join("tmp").join(crate::store::uid("unzip_"));
        let res = unzip(data, &work, "plugin.toml");
        let result = async {
            let root = res?;
            let m = read_manifest(&root)?;
            let pid = m["id"].as_str().unwrap().to_string();
            self.deactivate(app, &pid, "inactive").await;
            let dest = self.user_dir.join(&pid);
            let _ = std::fs::remove_dir_all(&dest);
            std::fs::rename(&root, &dest)?;
            self.records.lock().shift_remove(&pid);
            self.discover();
            app.store.update_plugin_config(&pid, |pc| pc["enabled"] = json!(true));
            let _ = self.activate(app, &pid).await;
            let (status, error) = self.records.lock().get(&pid).map(|r| (r.status.clone(), r.error.clone())).unwrap_or_default();
            app.plugins_changed();
            Ok(json!({"id": pid, "version": m["version"], "status": status, "error": error}))
        }
        .await;
        let _ = std::fs::remove_dir_all(&work);
        result
    }

    /// A plugin can set update_url in plugin.toml to a JSON file:
    /// {"version": "1.2.0", "download": "https://…/plugin.zip", "notes": "…"}
    pub async fn check_updates(&self, app: &Arc<App>) -> Vec<Value> {
        let list: Vec<(String, String, String)> = self.records.lock().iter()
            .filter_map(|(id, r)| r.manifest["update_url"].as_str().map(|u| (id.clone(), u.to_string(), r.manifest["version"].as_str().unwrap_or("0").to_string())))
            .collect();
        let mut out = vec![];
        for (pid, url, version) in list {
            let got: Result<Option<Value>> = async {
                let info: Value = app.http.get(&url).send().await?.error_for_status()?.json().await?;
                let v = info["version"].as_str().unwrap_or("0");
                if compare_versions(v, &version).is_gt() {
                    let base = url::Url::parse(&url)?;
                    let dl = base.join(info["download"].as_str().unwrap_or(""))?;
                    Ok(Some(json!({"version": v, "download": dl.as_str(), "notes": info["notes"].as_str().unwrap_or("")})))
                } else {
                    Ok(None)
                }
            }
            .await;
            let mut recs = self.records.lock();
            if let Some(r) = recs.get_mut(&pid) {
                match got {
                    Ok(u) => {
                        r.update = u;
                        r.update_error = None;
                    }
                    Err(e) => r.update_error = Some(e.to_string()),
                }
                out.push(json!({"id": pid, "update": r.update, "error": r.update_error}));
            }
        }
        app.plugins_changed();
        out
    }

    pub async fn update(&self, app: &Arc<App>, pid: &str) -> Result<Value> {
        let has = |m: &Self| m.records.lock().get(pid).and_then(|r| r.update.clone());
        if has(self).is_none() {
            self.check_updates(app).await;
        }
        let u = has(self).ok_or_else(|| anyhow!("no update available"))?;
        self.install_zip(app, download(app, u["download"].as_str().unwrap_or("")).await?).await
    }

    pub async fn uninstall(&self, app: &Arc<App>, pid: &str) -> Result<()> {
        let (source, dir) = self.records.lock().get(pid).map(|r| (r.source, r.dir.clone())).ok_or_else(|| anyhow!("Unknown: {pid}"))?;
        if source != "installed" {
            bail!("plugins that come with Phosphor can be turned off but not removed");
        }
        self.deactivate(app, pid, "inactive").await;
        let _ = std::fs::remove_dir_all(dir);
        self.records.lock().shift_remove(pid);
        self.discover(); // one that came with Phosphor and has the same id comes back
        if self.records.lock().contains_key(pid) && self.enabled(app, pid) {
            let _ = self.activate(app, pid).await;
        }
        app.plugins_changed();
        Ok(())
    }

    pub async fn shutdown(&self, app: &Arc<App>) {
        futures_util::future::join_all(self.ids().into_iter().map(|pid| async move { self.deactivate(app, &pid, "inactive").await })).await;
    }

    // ── views ──

    pub fn catalog(&self, app: &App) -> Value {
        let fill = Fill::new(app);
        let ids = self.ids();
        let mut all: Vec<Arc<Action>> = self.actions.read().values().cloned().collect();
        all.sort_by_key(|a| ids.iter().position(|i| *i == a.plugin)); // plugins start in any order
        Value::Array(all.iter().map(|a| a.describe(&fill)).collect())
    }

    pub fn listing(&self, app: &Arc<App>) -> Value {
        let fill = Fill::new(app);
        let actions = self.actions.read();
        let recs = self.records.lock();
        Value::Array(recs.iter().map(|(id, r)| {
            let m = &r.manifest;
            json!({
                "id": id, "name": m["name"], "version": m["version"], "description": m["description"], "author": m["author"],
                "source": r.source,
                "overridesBuiltin": r.overrides_builtin, "status": r.status, "error": r.error,
                "settingsSchema": fill.filled(&m["settings"]), "settings": self.merged_settings(app, m, id),
                "actionCount": actions.values().filter(|a| &a.plugin == id).count(),
                "updateUrl": m.get("update_url"), "update": r.update, "updateError": r.update_error,
            })
        }).collect())
    }
}
