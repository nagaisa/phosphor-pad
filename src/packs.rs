//! Theme packs: looks and the styles they are made of. A pack is a folder with `pack.toml` and, if it
//! needs them, `style.css`, `pack.js` and pictures (docs/THEMEPACKS.md).
//!
//! The ones that come with Phosphor are in themepacks/<group>/<id>/; ones you add are in data/themepacks/<id>/. One of
//! those with the same id as a pack that came with Phosphor is used instead of it. The server only reads
//! pack.toml and hands out the files: everything else happens in the deck (web/js/packs.js).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::plugin::{bundled, folders_with, unzip, valid_id};
use crate::App;

/// What a pack can add styles for. The same list is in web/js/packs.js.
const KINDS: &[&str] = &["keyStyle", "bgStyle", "frame", "readout", "faderStyle", "pressFx", "bootStyle", "alert", "idle", "dancer"];

struct Pack {
    manifest: Value,
    /// "builtin" (came with Phosphor) or "installed"
    source: &'static str,
    dir: PathBuf,
}

pub struct Packs {
    /// The packs that come with Phosphor
    own_dir: PathBuf,
    user_dir: PathBuf,
    tmp: PathBuf,
    all: Mutex<IndexMap<String, Pack>>,
    /// Folders whose pack.toml couldn't be used, and why
    broken: Mutex<Vec<(String, String)>>,
}

fn valid_value(v: &str) -> bool {
    !v.is_empty() && v.len() <= 30 && v.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// Read and check a pack.toml, filling in defaults.
fn read_manifest(dir: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(dir.join("pack.toml")).map_err(|e| anyhow!("pack.toml: {e}"))?;
    parse(&text)
}

fn parse(text: &str) -> Result<Value> {
    let t: toml::Value = toml::from_str(text).map_err(|e| anyhow!("pack.toml: {e}"))?;
    let mut m = serde_json::to_value(t)?;
    let id = m["id"].as_str().unwrap_or("").to_string();
    if !valid_id(&id) {
        bail!("invalid theme pack id \"{id}\" (lowercase letters, numbers, - and _)");
    }
    for (kind, list) in m["styles"].as_object().into_iter().flatten() {
        if !KINDS.contains(&kind.as_str()) {
            bail!("pack.toml: there are no \"{kind}\" styles (there are {})", KINDS.join(", "));
        }
        for s in list.as_array().ok_or_else(|| anyhow!("pack.toml: styles.{kind} should be a list"))? {
            let v = s["value"].as_str().unwrap_or("");
            if !valid_value(v) {
                bail!("pack.toml: \"{v}\" can't be the value of a {kind} (lowercase letters, numbers and -, 30 at most)");
            }
        }
    }
    let o = m.as_object_mut().unwrap();
    for (k, v) in [("name", json!(id)), ("version", json!("0.0.0")), ("description", json!("")), ("author", json!("")),
        ("looks", json!([])), ("styles", json!({})), ("match", json!([]))] {
        o.entry(k).or_insert(v);
    }
    Ok(m)
}

impl Packs {
    pub fn new(own_dir: PathBuf, data_dir: &Path) -> Self {
        let packs = Packs { own_dir, user_dir: data_dir.join("themepacks"), tmp: data_dir.join("tmp"), all: Mutex::default(), broken: Mutex::default() };
        let _ = std::fs::create_dir_all(&packs.user_dir);
        packs.discover();
        packs
    }

    pub fn discover(&self) {
        let mut all: IndexMap<String, Pack> = IndexMap::new();
        let mut broken = vec![];
        for (root, source) in [(&self.own_dir, "builtin"), (&self.user_dir, "installed")] {
            let dirs = if source == "builtin" { bundled(root, "pack.toml") } else { folders_with(root, "pack.toml") };
            for dir in dirs {
                let dir = dir.canonicalize().unwrap_or(dir);
                match read_manifest(&dir) {
                    Ok(manifest) => {
                        all.insert(manifest["id"].as_str().unwrap().into(), Pack { manifest, source, dir });
                    }
                    Err(e) => {
                        let name = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
                        tracing::warn!("theme pack {name}: {e:#}");
                        broken.push((name, format!("{e:#}")));
                    }
                }
            }
        }
        all.sort_by_cached_key(|_, p| p.manifest["order"].as_i64().unwrap_or(i64::MAX));
        *self.all.lock() = all;
        *self.broken.lock() = broken;
    }

    fn off(app: &App) -> Vec<String> {
        app.store.data.lock()["themepacksOff"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
    }

    /// Every pack, with what's in it and where its files are.
    pub fn listing(&self, app: &App) -> Value {
        let off = Self::off(app);
        let mut out: Vec<Value> = self.all.lock().iter().map(|(id, p)| {
            let mut v = p.manifest.clone();
            v["source"] = json!(p.source);
            v["enabled"] = json!(!off.contains(id));
            v["base"] = json!(base(id, &p.dir));
            v["css"] = json!(p.dir.join("style.css").is_file());
            v["js"] = json!(p.dir.join("pack.js").is_file());
            v
        }).collect();
        out.extend(self.broken.lock().iter().map(|(name, e)| json!({"id": name, "name": name, "error": e, "enabled": false, "looks": [], "styles": {}, "match": []})));
        Value::Array(out)
    }

    /// Where the style sheets and scripts of the packs in use are, for the start page.
    pub fn links(&self, app: &App) -> Vec<(String, Option<String>, Option<String>)> {
        self.listing(app).as_array().into_iter().flatten().filter(|p| p["enabled"] == true).map(|p| {
            let at = |on: &str, f: &str| (p[on] == true).then(|| format!("{}{f}", p["base"].as_str().unwrap_or("")));
            (p["id"].as_str().unwrap_or("").to_string(), at("css", "style.css"), at("js", "pack.js"))
        }).collect()
    }

    /// The alert looks the packs in use add: value, label, and how much of the screen they take (1 to 3).
    pub fn alert_looks(&self, app: &App) -> Vec<(String, String, u8)> {
        self.styles(app, "alert").into_iter().map(|s| {
            let size = s["size"].as_u64().filter(|n| (1..=3).contains(n)).unwrap_or(3) as u8;
            (s["value"].as_str().unwrap_or("").into(), s["label"].as_str().or(s["value"].as_str()).unwrap_or("").into(), size)
        }).collect()
    }

    /// The styles of one kind that the packs in use add.
    pub fn styles(&self, app: &App, kind: &str) -> Vec<Value> {
        let off = Self::off(app);
        self.all.lock().iter().filter(|(id, _)| !off.contains(id))
            .flat_map(|(_, p)| p.manifest["styles"][kind].as_array().cloned().unwrap_or_default()).collect()
    }

    /// The file behind /themepacks/<id>@<build>/<file>, and whether that's the build there is now.
    pub fn file(&self, name: &str, file: &str) -> Option<(PathBuf, bool)> {
        let (id, build) = name.split_once('@').unwrap_or((name, ""));
        let dir = self.all.lock().get(id)?.dir.clone();
        let f = dir.join(file).canonicalize().ok()?;
        (f.starts_with(&dir) && f.is_file()).then(|| (f, build == crate::server::web_build(&dir)))
    }

    pub fn set_enabled(&self, app: &Arc<App>, id: &str, on: bool) -> Result<()> {
        if !self.all.lock().contains_key(id) {
            bail!("Unknown theme pack {id}");
        }
        let mut off = Self::off(app);
        off.retain(|x| x != id);
        if !on {
            off.push(id.into());
        }
        app.store.data.lock()["themepacksOff"] = json!(off);
        app.store.save();
        app.packs_changed();
        Ok(())
    }

    pub fn install_zip(&self, app: &Arc<App>, data: Vec<u8>) -> Result<Value> {
        let work = self.tmp.join(crate::store::uid("unzip_"));
        let result = (|| {
            let root = unzip(data, &work, "pack.toml")?;
            let m = read_manifest(&root)?;
            let id = m["id"].as_str().unwrap();
            let dest = self.user_dir.join(id);
            let _ = std::fs::remove_dir_all(&dest);
            std::fs::rename(&root, &dest)?;
            self.discover();
            self.set_enabled(app, id, true)?;
            Ok(json!({"id": id, "name": m["name"], "version": m["version"]}))
        })();
        let _ = std::fs::remove_dir_all(&work);
        result
    }

    pub fn uninstall(&self, app: &Arc<App>, id: &str) -> Result<()> {
        let (source, dir) = self.all.lock().get(id).map(|p| (p.source, p.dir.clone())).ok_or_else(|| anyhow!("Unknown theme pack {id}"))?;
        if source != "installed" {
            bail!("theme packs that come with Phosphor can be turned off but not removed");
        }
        std::fs::remove_dir_all(dir)?;
        self.discover(); // one that came with Phosphor and has the same id comes back
        app.packs_changed();
        Ok(())
    }
}

/// A pack's address. It has the version of its files in it, so a browser can keep them for good.
fn base(id: &str, dir: &Path) -> String {
    format!("/themepacks/{id}@{}/", crate::server::web_build(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_a_pack() {
        let p = parse("id = \"x\"\n[styles]\nkeyStyle = [{ value = \"hex\", label = \"Hexagon\" }]").unwrap();
        assert_eq!(p["name"], "x");
        assert_eq!(p["styles"]["keyStyle"][0]["value"], "hex");
        assert!(parse("id = \"../x\"").is_err());
        assert!(parse("id = \"x\"\n[styles]\nnope = []").is_err());
        assert!(parse("id = \"x\"\n[styles]\nframe = [{ value = \"a b\" }]").is_err());
    }

    /// The packs that come with Phosphor all load, and no two add the same style.
    #[test]
    fn own_packs_are_fine() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("themepacks");
        let mut seen = std::collections::HashSet::new();
        let dirs = bundled(&root, "pack.toml");
        assert!(dirs.len() > 50);
        for dir in dirs {
            let m = read_manifest(&dir).unwrap();
            assert_eq!(m["id"].as_str().unwrap(), dir.file_name().unwrap().to_string_lossy());
            assert!(seen.insert(format!("id/{}", m["id"])), "two packs are called {}", m["id"]);
            assert!(m["group"].is_string(), "{} has no group", m["id"]);
            for (kind, list) in m["styles"].as_object().unwrap() {
                for s in list.as_array().unwrap() {
                    assert!(seen.insert(format!("{kind}/{}", s["value"])), "{kind} {} is in two packs", s["value"]);
                }
            }
        }
    }
}
