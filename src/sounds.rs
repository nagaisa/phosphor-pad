//! The uploaded sounds, shared by everything that can play one (alarms, timers, alerts, the soundboard). The files
//! are named by their content, so the names they were uploaded with are kept beside them, in upload-names.json.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use crate::App;

static LOCK: Mutex<()> = Mutex::new(()); // one change of the names at a time
const TYPES: &[&str] = &["mp3", "ogg", "wav", "flac", "m4a", "webm"];

fn is_sound(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(_, e)| TYPES.contains(&e))
}

/// "/uploads/<file>" to the file itself.
pub fn file(data_dir: &Path, url: &str) -> Option<PathBuf> {
    let name = url.strip_prefix("/uploads/").filter(|n| is_sound(n) && !n.contains(['/', '\\']) && !n.contains(".."))?;
    Some(data_dir.join("uploads").join(name))
}

fn names(data_dir: &Path) -> Map<String, Value> {
    std::fs::read(data_dir.join("upload-names.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_names(data_dir: &Path, all: &Map<String, Value>) {
    let (to, tmp) = (data_dir.join("upload-names.json"), data_dir.join("upload-names.json.tmp"));
    if let Err(e) = std::fs::write(&tmp, serde_json::to_vec_pretty(all).unwrap_or_default()).and_then(|_| std::fs::rename(&tmp, &to)) {
        tracing::warn!("couldn't keep the name of a sound: {e}");
    }
}

/// Remembers what an uploaded sound was called.
pub fn remember(data_dir: &Path, file: &str, name: &str) {
    let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    if !is_sound(file) || name.trim().is_empty() {
        return;
    }
    let _l = LOCK.lock();
    let mut all = names(data_dir);
    all.insert(file.into(), json!(name.trim()));
    save_names(data_dir, &all);
}

/// The names in settings: every {url: "/uploads/…", name}.
fn named_in(v: &Value, out: &mut Map<String, Value>) {
    if let (Some(f), Some(n)) = (v["url"].as_str().and_then(|u| u.strip_prefix("/uploads/")), v["name"].as_str())
        && is_sound(f) && !n.is_empty() {
            out.entry(f).or_insert(json!(n));
        }
    match v {
        Value::Object(o) => o.values().for_each(|x| named_in(x, out)),
        Value::Array(a) => a.iter().for_each(|x| named_in(x, out)),
        _ => {}
    }
}

/// How many settings have this sound.
fn uses(v: &Value, url: &str) -> usize {
    match v {
        Value::String(s) => (s == url) as usize,
        Value::Object(o) => o.values().map(|x| uses(x, url)).sum(),
        Value::Array(a) => a.iter().map(|x| uses(x, url)).sum(),
        _ => 0,
    }
}

/// Deletes an uploaded sound. False if there's no such sound.
pub fn delete(data_dir: &Path, url: &str) -> anyhow::Result<bool> {
    let Some(f) = file(data_dir, url).filter(|f| f.is_file()) else { return Ok(false) };
    let _l = LOCK.lock();
    std::fs::remove_file(&f)?;
    let mut all = names(data_dir);
    if all.remove(url.trim_start_matches("/uploads/")).is_some() {
        save_names(data_dir, &all);
    }
    Ok(true)
}

/// Tells plugins that can play one: "phosphor/sounds", [{url, name, file}].
pub fn share(app: &Arc<App>) {
    let dir = app.data_dir.canonicalize().unwrap_or_else(|_| app.data_dir.clone()); // plugins run in their own folders
    let all: Vec<Value> = list(app).into_iter().filter_map(|s| {
        Some(json!({"file": file(&dir, s["url"].as_str()?)?, "url": s["url"], "name": s["name"]}))
    }).collect();
    app.plugins.topics.publish(app, "phosphor/sounds", json!(all));
}

/// Every uploaded sound, by name: [{url, name, used}], with how many settings use it.
pub fn list(app: &Arc<App>) -> Vec<Value> {
    let mut all = {
        let _l = LOCK.lock();
        let was = names(&app.data_dir);
        let mut all = was.clone();
        named_in(&app.store.data.lock(), &mut all); // uploaded before names were kept
        if all != was {
            save_names(&app.data_dir, &all);
        }
        all
    };
    let mut out: Vec<(String, String)> = std::fs::read_dir(app.data_dir.join("uploads")).into_iter().flatten().flatten()
        .filter_map(|e| {
            let f = e.file_name().into_string().ok().filter(|f| is_sound(f))?;
            let name = match all.remove(&f) {
                Some(Value::String(n)) => n,
                _ => {
                    let day = e.metadata().and_then(|m| m.modified()).map(|t| chrono::DateTime::<chrono::Local>::from(t).format(" from %-d %b %Y").to_string()).unwrap_or_default();
                    format!("{} sound{day}", f.rsplit('.').next().unwrap_or("").to_uppercase())
                }
            };
            Some((name, format!("/uploads/{f}")))
        }).collect();
    out.sort_by_key(|(n, u)| (n.to_lowercase(), u.clone()));
    let settings = app.store.data.lock();
    out.into_iter().map(|(name, url)| json!({"used": uses(&settings, &url), "url": url, "name": name})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uploaded_sounds() {
        let d = Path::new("/data");
        assert_eq!(file(d, "/uploads/ab12.mp3"), Some(PathBuf::from("/data/uploads/ab12.mp3")));
        for bad in ["/uploads/../config.json", "/uploads/a/b.mp3", "/uploads/..mp3", "/uploads/pic.png", "/home/x.mp3", "x.mp3"] {
            assert_eq!(file(d, bad), None, "{bad}");
        }
    }
    #[test]
    fn names_from_settings() {
        let mut out = Map::new();
        named_in(&json!({"a": [{"sound": {"url": "/uploads/1.mp3", "name": "Horn.mp3"}}], "icon": {"url": "/uploads/2.png", "name": "x"}}), &mut out);
        assert_eq!(Value::Object(out), json!({"1.mp3": "Horn.mp3"}));
    }
}
