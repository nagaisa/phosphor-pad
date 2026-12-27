//! A small persistent key/value store (storage.json in the plugin's data folder).

use std::path::PathBuf;

use parking_lot::Mutex;
use serde_json::{Map, Value};

pub struct Storage {
    file: PathBuf,
    data: Mutex<Map<String, Value>>,
}

impl Storage {
    pub fn open(file: PathBuf) -> Self {
        let data = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Storage { file, data: Mutex::new(data) }
    }
    pub fn get(&self, k: &str) -> Value {
        self.data.lock().get(k).cloned().unwrap_or(Value::Null)
    }
    pub fn set(&self, k: &str, v: Value) {
        self.data.lock().insert(k.into(), v);
        self.flush();
    }
    pub fn flush(&self) {
        let data = self.data.lock(); // held while writing, so two writers can't mix up the temporary file
        if data.is_empty() && !self.file.exists() {
            return;
        }
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_string(&*data).unwrap_or_default();
        let tmp = self.file.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &self.file)) {
            tracing::warn!("could not save {}: {e}", self.file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remembers() {
        let dir = std::env::temp_dir().join(crate::uid("phosphor-storage-"));
        let file = dir.join("storage.json");
        Storage::open(file.clone()).flush();
        assert!(!file.exists(), "nothing to keep, nothing written");
        Storage::open(file.clone()).set("a", serde_json::json!(1));
        assert_eq!(Storage::open(file).get("a"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
