//! Saved layouts: a whole layout (its keys, its folder pages, its grid size and the look it wears) kept
//! in a library to add again later, on this deck or another. Stored in data/layouts.json, apart from the
//! deck, so the deck itself stays small. The deck keeps working without this file.

use std::path::Path;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};

use crate::store::{normalize_deck, uid, LOOK_KEYS};

const FILE: &str = "layouts.json";
const MAX_LAYOUTS: usize = 100;
const MAX_BYTES: usize = 2 * 1024 * 1024;

fn read(data_dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(data_dir.join(FILE)).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["layouts"].as_array().cloned())
        .unwrap_or_default()
}

fn write(data_dir: &Path, list: &[Value]) -> Result<()> {
    let tmp = data_dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&json!({"layouts": list}))?)?;
    std::fs::rename(tmp, data_dir.join(FILE))?;
    Ok(())
}

/// The library, newest first, without the keys (just what the list shows).
pub fn list(data_dir: &Path) -> Vec<Value> {
    read(data_dir).iter().map(|l| {
        let b = &l["bundle"];
        let pages = b["pages"].as_object();
        let keys: usize = pages.map(|p| p.values().map(|pg| pg["keys"].as_array().map_or(0, Vec::len)).sum()).unwrap_or(0);
        json!({"id": l["id"], "name": l["name"], "saved": l["saved"], "cols": b["cols"], "rows": b["rows"],
               "pages": pages.map_or(0, Map::len), "keys": keys, "look": b["look"]["name"],
               // the first page's key boxes, for a small picture of it
               "boxes": b["pages"][b["root"].as_str().unwrap_or("")]["keys"].as_array().map(|ks| ks.iter()
                   .map(|k| json!([k["x"], k["y"], k["w"], k["h"], k["half"]])).collect::<Vec<_>>()).unwrap_or_default()})
    }).collect()
}

pub fn get(data_dir: &Path, id: &str) -> Result<Value> {
    read(data_dir).into_iter().find(|l| l["id"] == id).map(|l| l["bundle"].clone()).ok_or_else(|| anyhow!("That saved layout is gone"))
}

/// Check a layout someone sends (from this deck, or a file from anywhere) and keep only what a deck accepts.
pub fn clean(bundle: &Value) -> Result<Value> {
    let root = bundle["root"].as_str().ok_or_else(|| anyhow!("That isn't a Phosphor layout"))?.to_string();
    let pages = bundle["pages"].as_object().ok_or_else(|| anyhow!("That isn't a Phosphor layout"))?;
    if !pages.get(&root).is_some_and(|p| p["parent"].is_null()) {
        bail!("That layout has no first page");
    }
    let cols = bundle["cols"].as_i64().unwrap_or(8).clamp(1, 16);
    let rows = bundle["rows"].as_i64().unwrap_or(4).clamp(1, 12);
    // The deck's own rules tidy the pages and keys; then keep only the layout's pages.
    let mut raw = pages.clone();
    if let Some(p) = raw.get_mut(&root) {
        p["cols"] = json!(cols);
        p["rows"] = json!(rows);
    }
    let deck = normalize_deck(&json!({"cols": cols, "rows": rows, "home": root, "pages": raw}));
    let all = deck["pages"].as_object().cloned().unwrap_or_default();
    let mut keep = Map::new();
    let mut grew = true;
    keep.insert(root.clone(), all.get(&root).cloned().ok_or_else(|| anyhow!("That layout has no first page"))?);
    while grew {
        grew = false;
        for (id, p) in &all {
            if !keep.contains_key(id) && p["parent"].as_str().is_some_and(|par| keep.contains_key(par)) {
                keep.insert(id.clone(), p.clone());
                grew = true;
            }
        }
    }
    for p in keep.values_mut() {
        p["look"] = Value::Null;
    }
    let look = bundle["look"]["theme"].as_object().map(|t| {
        let theme: Map<String, Value> = LOOK_KEYS.iter().filter_map(|k| t.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        json!({"name": bundle["look"]["name"].as_str().unwrap_or("Look").chars().take(40).collect::<String>(), "theme": theme})
    });
    let name: String = bundle["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("Layout").trim().chars().take(60).collect();
    Ok(json!({"phosphor": "layout", "version": 1, "name": name, "cols": cols, "rows": rows, "root": root, "pages": keep, "look": look}))
}

/// Add a layout to the library (or replace one with the same name). Returns its id.
pub fn save(data_dir: &Path, bundle: &Value) -> Result<String> {
    let b = clean(bundle)?;
    if serde_json::to_vec(&b)?.len() > MAX_BYTES {
        bail!("That layout is too big to save (over 2 MB)");
    }
    let mut list = read(data_dir);
    let name = b["name"].as_str().unwrap_or("Layout").to_string();
    let id = list.iter().find(|l| l["name"] == name.as_str()).and_then(|l| l["id"].as_str().map(String::from)).unwrap_or_else(|| uid("lay_"));
    list.retain(|l| l["id"] != id.as_str());
    if list.len() >= MAX_LAYOUTS {
        bail!("The library is full ({MAX_LAYOUTS} layouts). Delete one first.");
    }
    list.insert(0, json!({"id": id, "name": name, "saved": chrono::Utc::now().timestamp(), "bundle": b}));
    write(data_dir, &list)?;
    Ok(id)
}

pub fn delete(data_dir: &Path, id: &str) -> Result<()> {
    let mut list = read(data_dir);
    let n = list.len();
    list.retain(|l| l["id"] != id);
    if list.len() == n {
        bail!("That saved layout is gone");
    }
    write(data_dir, &list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_cleans_and_lists_layouts() {
        let dir = std::env::temp_dir().join(format!("phosphor-layouts-{}", uid("")));
        std::fs::create_dir_all(&dir).unwrap();
        let bundle = json!({"name": "Music", "cols": 4, "rows": 2, "root": "a", "look": {"name": "Red", "theme": {"accent": "#f00", "junk": 1}},
            "pages": {"a": {"name": "Music", "parent": null, "look": "x", "keys": [{"id": "k1", "x": 0, "y": 0, "action": "media.play-pause"}, {"id": "k2", "x": 9, "y": 9}]},
                      "b": {"name": "More", "parent": "a", "keys": []}, "c": {"name": "Stray", "parent": null, "keys": []}}});
        let id = save(&dir, &bundle).unwrap();
        let got = get(&dir, &id).unwrap();
        assert_eq!(got["pages"].as_object().unwrap().len(), 2); // the stray top page isn't part of it
        assert_eq!((&got["pages"]["a"]["keys"][1]["x"], &got["pages"]["a"]["keys"][1]["y"]), (&json!(3), &json!(1))); // pulled onto the 4×2 grid
        assert_eq!(got["look"], json!({"name": "Red", "theme": {"accent": "#f00"}}));
        assert_eq!(got["pages"]["a"]["look"], Value::Null);
        // same name: replaced, not added twice
        save(&dir, &bundle).unwrap();
        let l = list(&dir);
        assert_eq!((l.len(), &l[0]["keys"], &l[0]["pages"]), (1, &json!(2), &json!(2)));
        assert!(clean(&json!({"pages": {}})).is_err());
        delete(&dir, &id).unwrap();
        assert!(list(&dir).is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
