//! Saved profiler reports (web/js/profiler.js): a snapshot of one moment, or a recording with a sample
//! every few seconds. Each is a file in data/profiles/<id>.json, so they can be read later, on the
//! deck (Settings → Device → Debugging) or straight from disk. A recording is saved again as it grows,
//! under the same id.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

const DIR: &str = "profiles";
const MAX_FILES: usize = 50;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn path_of(data_dir: &Path, id: &str) -> Result<PathBuf> {
    if !valid_id(id) {
        bail!("Not a profile id");
    }
    Ok(dir(data_dir).join(format!("{id}.json")))
}

/// Newest first, without the samples.
pub fn list(data_dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(dir(data_dir)).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let v: Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
            let id = e.path().file_stem()?.to_str()?.to_string();
            let samples = v["samples"].as_array().map_or(0, Vec::len);
            Some(json!({"id": id, "kind": v["kind"], "device": v["device"], "at": v["at"], "until": v["until"],
                        "samples": samples, "recording": v["recording"] == true, "bytes": e.metadata().map(|m| m.len()).unwrap_or(0)}))
        })
        .collect();
    out.sort_by(|a, b| b["at"].as_str().unwrap_or("").cmp(a["at"].as_str().unwrap_or("")));
    out
}

pub fn get(data_dir: &Path, id: &str) -> Result<Value> {
    let bytes = std::fs::read(path_of(data_dir, id)?).map_err(|_| anyhow!("That profile is gone"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Save a report. With an id (a recording saved again), it replaces that file. Returns the id.
pub fn save(data_dir: &Path, id: Option<&str>, profile: &Value) -> Result<String> {
    if !profile.is_object() || !matches!(profile["kind"].as_str(), Some("snapshot" | "recording")) {
        bail!("That isn't a profiler report");
    }
    let text = serde_json::to_vec_pretty(profile)?;
    if text.len() > MAX_BYTES {
        bail!("That report is too big to keep");
    }
    let id = match id {
        Some(id) if valid_id(id) => id.to_string(),
        Some(_) => bail!("Not a profile id"),
        None => format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), crate::store::uid("").chars().take(4).collect::<String>()),
    };
    std::fs::create_dir_all(dir(data_dir))?;
    let path = path_of(data_dir, &id)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)?;
    // keep the newest ones
    for old in list(data_dir).iter().skip(MAX_FILES) {
        if let Some(o) = old["id"].as_str() {
            let _ = std::fs::remove_file(path_of(data_dir, o)?);
        }
    }
    Ok(id)
}

pub fn delete(data_dir: &Path, id: &str) -> Result<()> {
    std::fs::remove_file(path_of(data_dir, id)?).map_err(|_| anyhow!("That profile is gone"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_lists_and_replaces_profiles() {
        let d = std::env::temp_dir().join(format!("phosphor-prof-{}", crate::store::uid("")));
        std::fs::create_dir_all(&d).unwrap();
        assert!(save(&d, None, &json!({"kind": "other"})).is_err());
        assert!(save(&d, Some("../x"), &json!({"kind": "snapshot"})).is_err());
        let id = save(&d, None, &json!({"kind": "recording", "at": "2026-12-20T10:00:00Z", "samples": [1], "recording": true})).unwrap();
        save(&d, Some(&id), &json!({"kind": "recording", "at": "2026-12-20T10:00:00Z", "samples": [1, 2, 3]})).unwrap();
        let l = list(&d);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["samples"], 3);
        assert_eq!(get(&d, &id).unwrap()["samples"], json!([1, 2, 3]));
        delete(&d, &id).unwrap();
        assert!(list(&d).is_empty());
        assert!(get(&d, "../config").is_err());
    }
}
