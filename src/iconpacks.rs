//! Icon packs: sets of key images imported from a zip.
//!
//! Understands Stream Deck icon packs (.streamDeckIconPack, a zip holding `<id>.sdIconPack/`
//! with manifest.json, icons.json and an icons/ folder) and plain zips of images, where folder
//! names become tags. Loose images can also be added to a pack one by one.
//!
//! On disk: data/iconpacks/<id>/pack.json and data/iconpacks/<id>/files/<hash>.<ext>.
//! Files are named by their content, so a re-imported pack keeps the same URLs.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

const MAX_ICON: u64 = 10 << 20; // one image
const MAX_TOTAL: u64 = 600 << 20; // a whole pack, unpacked
const MAX_ICONS: usize = 20_000;
const IMAGE_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "svg"];

static WRITE: Mutex<()> = Mutex::new(());

fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("iconpacks")
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && !id.starts_with('.') && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches(|c| c == '-' || c == '.').chars().take(60).collect();
    if out.is_empty() { "pack".into() } else { out }
}

fn ext_of(path: &str) -> Option<String> {
    let e = path.rsplit_once('.')?.1.to_ascii_lowercase();
    IMAGE_EXTS.contains(&e.as_str()).then(|| if e == "jpeg" { "jpg".into() } else { e })
}

/// "my_cool-icon@2x.png" → "my cool icon"
fn nice_name(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.rsplit_once('.').map_or(file, |s| s.0);
    let stem = stem.split('@').next().unwrap_or(stem);
    stem.replace(['_', '-'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_json(bytes: &[u8]) -> Value {
    let text = String::from_utf8_lossy(bytes);
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null)
}

/// Case-insensitive field ("Name" or "name").
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)).unwrap_or(&Value::Null)
}

fn text(v: &Value, key: &str, max: usize) -> String {
    field(v, key).as_str().unwrap_or("").trim().chars().take(max).collect()
}

/// A pack's files list, read from its zip.
struct Zip {
    archive: zip::ZipArchive<std::io::Cursor<Vec<u8>>>,
    /// lower-cased path → (real path, index)
    files: HashMap<String, (String, usize)>,
    read_total: u64,
}

impl Zip {
    fn open(data: Vec<u8>) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|_| anyhow!("That file isn't a zip or icon pack"))?;
        let mut files = HashMap::new();
        for i in 0..archive.len() {
            let f = archive.by_index(i)?;
            if f.is_dir() {
                continue;
            }
            let Some(p) = f.enclosed_name() else { continue }; // unsafe paths are ignored
            let p = p.to_string_lossy().replace('\\', "/");
            if p.split('/').any(|part| part.starts_with('.') || part == "__MACOSX") {
                continue;
            }
            files.insert(p.to_lowercase(), (p, i));
        }
        Ok(Zip { archive, files, read_total: 0 })
    }

    fn find(&self, path: &str) -> Option<usize> {
        self.files.get(&path.trim_start_matches("./").to_lowercase()).map(|f| f.1)
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>> {
        let f = self.archive.by_index(index)?;
        let mut buf = Vec::new();
        f.take(MAX_ICON + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_ICON {
            bail!("an image in the pack is larger than 10 MB");
        }
        self.read_total += buf.len() as u64;
        if self.read_total > MAX_TOTAL {
            bail!("the pack is larger than 600 MB unpacked");
        }
        Ok(buf)
    }
}

struct Found {
    index: usize,
    ext: String,
    name: String,
    tags: Vec<String>,
}

/// Imports a zip: a Stream Deck icon pack, or any zip with images in it.
/// `file_name` (the zip's name) names the pack when nothing inside does.
pub fn import_zip(data_dir: &Path, data: Vec<u8>, file_name: &str) -> Result<Value> {
    let hash = hex::encode(Sha1::digest(&data));
    let mut zip = Zip::open(data)?;

    // Stream Deck: <id>.sdIconPack/icons.json (shortest path wins if there are several)
    let mut index_files: Vec<&String> = zip.files.keys().filter(|p| p.rsplit('/').next() == Some("icons.json")).collect();
    index_files.sort_by_key(|p| p.len());
    let base = index_files.first().map(|p| p.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/")));
    // the folder holding the pack (a lone top folder in a plain zip)
    let base = base.unwrap_or_else(|| {
        let tops: std::collections::HashSet<&str> = zip.files.keys().map(|p| p.split('/').next().unwrap_or("")).collect();
        let lone = tops.len() == 1 && zip.files.keys().all(|p| p.contains('/'));
        if lone { format!("{}/", tops.into_iter().next().unwrap_or("")) } else { String::new() }
    });
    let real_base = zip.files.iter().find(|(k, _)| k.starts_with(&base)).map(|(_, (p, _))| p[..base.len()].to_string()).unwrap_or_default();
    let folder = real_base.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    let sd_folder = folder.to_lowercase().ends_with(".sdiconpack").then(|| folder[..folder.len() - ".sdiconpack".len()].to_string());

    let manifest = match zip.find(&format!("{base}manifest.json")) {
        Some(i) => parse_json(&zip.read(i)?),
        None => Value::Null,
    };

    let mut found: Vec<Found> = Vec::new();
    let index = match zip.find(&format!("{base}icons.json")) {
        Some(i) => parse_json(&zip.read(i)?),
        None => Value::Null,
    };
    if let Some(list) = index.as_array() {
        for item in list {
            let Some(path) = field(item, "path").as_str() else { continue };
            let Some(ext) = ext_of(path) else { continue };
            let Some(i) = zip.find(&format!("{base}icons/{path}")).or_else(|| zip.find(&format!("{base}{path}"))) else { continue };
            let name = field(item, "name").as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| nice_name(path));
            let tags = field(item, "tags").as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).take(30).collect();
            found.push(Found { index: i, ext, name, tags });
        }
    }
    if found.is_empty() {
        // any images, except previews and the pack's own cover
        let cover = text(&manifest, "icon", 300).to_lowercase();
        let mut paths: Vec<(String, usize)> = zip.files.iter()
            .filter(|(k, _)| k.starts_with(&base) && ext_of(k).is_some())
            .filter(|(k, _)| { let rel = &k[base.len()..]; !rel.starts_with("previews/") && !rel.contains("/previews/") && (cover.is_empty() || rel != cover) })
            .map(|(_, (p, i))| (p.clone(), *i)).collect();
        paths.sort_by_key(|(p, _)| p.to_lowercase());
        for (p, i) in paths {
            let rel = &p[base.len().min(p.len())..];
            let mut dirs: Vec<String> = rel.split('/').map(String::from).collect();
            dirs.pop();
            dirs.retain(|d| !d.eq_ignore_ascii_case("icons"));
            found.push(Found { index: i, ext: ext_of(&p).unwrap(), name: nice_name(&p), tags: dirs });
        }
    }
    if found.is_empty() {
        bail!("No images found in that file");
    }
    if found.len() > MAX_ICONS {
        bail!("That pack has {} images; the limit is {MAX_ICONS}", found.len());
    }

    let stem = file_name.rsplit(['/', '\\']).next().unwrap_or("").split('.').next().unwrap_or("").to_string();
    let name = [text(&manifest, "name", 80), sd_folder.clone().map(|f| nice_name(&format!("{f}.x"))).unwrap_or_default(), folder.clone(), nice_name(&format!("{stem}.x"))]
        .into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "Icon pack".into());
    // the same Stream Deck pack (or the same zip) replaces its earlier import
    let id = match &sd_folder {
        Some(f) => slug(f),
        None => format!("{}-{}", slug(&name), &hash[..6]),
    };

    let _w = WRITE.lock();
    let packs = root(data_dir);
    std::fs::create_dir_all(&packs)?;
    let tmp = packs.join(format!(".import-{}", crate::store::uid("")));
    let files_dir = tmp.join("files");
    std::fs::create_dir_all(&files_dir)?;
    let result = (|| -> Result<Value> {
        let mut icons = Vec::with_capacity(found.len());
        for f in &found {
            let bytes = zip.read(f.index)?;
            let file = format!("{}.{}", &hex::encode(Sha1::digest(&bytes))[..16], f.ext);
            let out = files_dir.join(&file);
            if !out.exists() {
                std::fs::write(&out, &bytes)?;
            }
            icons.push(json!({"file": file, "name": f.name.chars().take(80).collect::<String>(), "tags": f.tags}));
        }
        let cover = match zip.find(&format!("{base}{}", text(&manifest, "icon", 300))).filter(|_| !text(&manifest, "icon", 1).is_empty()) {
            Some(i) => {
                let p = zip.files.values().find(|(_, j)| *j == i).map(|(p, _)| p.clone()).unwrap_or_default();
                match ext_of(&p) {
                    Some(ext) => {
                        let bytes = zip.read(i)?;
                        let file = format!("{}.{ext}", &hex::encode(Sha1::digest(&bytes))[..16]);
                        std::fs::write(files_dir.join(&file), &bytes)?;
                        Some(file)
                    }
                    None => None,
                }
            }
            None => None,
        };
        let pack = json!({
            "id": id, "name": name,
            "author": text(&manifest, "author", 80), "version": text(&manifest, "version", 30),
            "description": text(&manifest, "description", 400), "url": text(&manifest, "url", 300),
            "kind": if sd_folder.is_some() || !index.is_null() { "streamdeck" } else { "images" },
            "cover": cover, "icons": icons,
        });
        std::fs::write(tmp.join("pack.json"), serde_json::to_string(&pack)?)?;
        let dest = packs.join(&id);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&tmp, &dest)?;
        Ok(summary(&pack))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result
}

/// A new, empty pack (for adding loose images to).
pub fn create(data_dir: &Path, name: &str) -> Result<Value> {
    let name: String = name.trim().chars().take(80).collect();
    let name = if name.is_empty() { "My icons".to_string() } else { name };
    let id = format!("{}-{}", slug(&name), &crate::store::uid("")[..6]);
    let dir = root(data_dir).join(&id);
    std::fs::create_dir_all(dir.join("files"))?;
    let pack = json!({"id": id, "name": name, "author": "", "version": "", "description": "", "url": "", "kind": "images", "cover": null, "icons": []});
    std::fs::write(dir.join("pack.json"), serde_json::to_string(&pack)?)?;
    Ok(summary(&pack))
}

/// Adds one image to a pack.
pub fn add_image(data_dir: &Path, id: &str, file_name: &str, bytes: &[u8]) -> Result<Value> {
    let ext = ext_of(file_name).ok_or_else(|| anyhow!("{file_name}: only PNG, JPEG, GIF, WebP and SVG images can be icons"))?;
    if bytes.len() as u64 > MAX_ICON {
        bail!("{file_name} is larger than 10 MB");
    }
    let _w = WRITE.lock();
    let mut pack = read(data_dir, id)?;
    let file = format!("{}.{ext}", &hex::encode(Sha1::digest(bytes))[..16]);
    let dir = root(data_dir).join(id);
    std::fs::write(dir.join("files").join(&file), bytes)?;
    let icon = json!({"file": file, "name": nice_name(file_name), "tags": []});
    let icons = pack["icons"].as_array_mut().ok_or_else(|| anyhow!("broken pack"))?;
    if icons.len() >= MAX_ICONS {
        bail!("That pack is full");
    }
    if !icons.iter().any(|i| i["file"] == icon["file"]) {
        icons.push(icon.clone());
    }
    std::fs::write(dir.join("pack.json"), serde_json::to_string(&pack)?)?;
    Ok(with_url(id, &icon))
}

pub fn rename(data_dir: &Path, id: &str, name: &str) -> Result<()> {
    let _w = WRITE.lock();
    let mut pack = read(data_dir, id)?;
    let name: String = name.trim().chars().take(80).collect();
    if !name.is_empty() {
        pack["name"] = json!(name);
        std::fs::write(root(data_dir).join(id).join("pack.json"), serde_json::to_string(&pack)?)?;
    }
    Ok(())
}

pub fn delete(data_dir: &Path, id: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("No such icon pack");
    }
    let _w = WRITE.lock();
    std::fs::remove_dir_all(root(data_dir).join(id)).map_err(|_| anyhow!("No such icon pack"))
}

fn read(data_dir: &Path, id: &str) -> Result<Value> {
    if !valid_id(id) {
        bail!("No such icon pack");
    }
    let t = std::fs::read_to_string(root(data_dir).join(id).join("pack.json")).map_err(|_| anyhow!("No such icon pack"))?;
    Ok(serde_json::from_str(&t)?)
}

fn url(id: &str, file: &str) -> String {
    format!("/iconpacks/{id}/{file}")
}

fn with_url(id: &str, icon: &Value) -> Value {
    json!({"url": url(id, icon["file"].as_str().unwrap_or("")), "name": icon["name"], "tags": icon["tags"]})
}

fn summary(pack: &Value) -> Value {
    let id = pack["id"].as_str().unwrap_or("");
    let icons = pack["icons"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let cover = pack["cover"].as_str().or_else(|| icons.first().and_then(|i| i["file"].as_str())).map(|f| url(id, f));
    json!({"id": id, "name": pack["name"], "author": pack["author"], "version": pack["version"], "description": pack["description"],
           "url": pack["url"], "kind": pack["kind"], "count": icons.len(), "cover": cover})
}

/// All packs, by name.
pub fn list(data_dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(root(data_dir)).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|id| valid_id(id))
        .filter_map(|id| read(data_dir, &id).ok())
        .map(|p| summary(&p))
        .collect();
    out.sort_by_key(|p| p["name"].as_str().unwrap_or("").to_lowercase());
    out
}

/// One pack with its icons.
pub fn get(data_dir: &Path, id: &str) -> Result<Value> {
    let pack = read(data_dir, id)?;
    let mut s = summary(&pack);
    s["icons"] = pack["icons"].as_array().into_iter().flatten().map(|i| with_url(id, i)).collect();
    Ok(s)
}

/// The file behind /iconpacks/<id>/<file>, if it exists.
pub fn file(data_dir: &Path, id: &str, file: &str) -> Option<PathBuf> {
    let ok = valid_id(id) && !file.contains('/') && !file.contains("..") && ext_of(file).is_some();
    let p = root(data_dir).join(id).join("files").join(file);
    (ok && p.is_file()).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(crate::store::uid("phosphor-test-"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn imports_stream_deck_pack() {
        let dir = tmp();
        let z = make_zip(&[
            ("com.example.neon.sdIconPack/manifest.json", "\u{feff}{\"Name\": \"Neon\", \"Author\": \"Ex\", \"Version\": \"1.2\", \"Icon\": \"icon.png\"}".as_bytes()),
            ("com.example.neon.sdIconPack/icons.json", br#"[{"path": "mic.png", "name": "Mic", "tags": ["audio", "voice"]}, {"path": "gone.png"}, {"path": "Cam.SVG", "tags": []}]"#),
            ("com.example.neon.sdIconPack/icons/mic.png", b"PNG1"),
            ("com.example.neon.sdIconPack/icons/Cam.SVG", b"<svg/>"),
            ("com.example.neon.sdIconPack/icon.png", b"COVER"),
            ("com.example.neon.sdIconPack/previews/1.png", b"PREVIEW"),
        ]);
        let s = import_zip(&dir, z.clone(), "Neon.streamDeckIconPack").unwrap();
        assert_eq!((s["id"].as_str(), s["name"].as_str(), s["count"].as_u64(), s["kind"].as_str()), (Some("com.example.neon"), Some("Neon"), Some(2), Some("streamdeck")));
        let p = get(&dir, "com.example.neon").unwrap();
        assert_eq!(p["icons"][0]["name"], "Mic");
        assert_eq!(p["icons"][0]["tags"], json!(["audio", "voice"]));
        assert_eq!(p["icons"][1]["name"], "Cam");
        assert!(p["cover"].as_str().unwrap().starts_with("/iconpacks/com.example.neon/"));
        let f = p["icons"][0]["url"].as_str().unwrap().rsplit('/').next().unwrap().to_string();
        assert_eq!(std::fs::read(file(&dir, "com.example.neon", &f).unwrap()).unwrap(), b"PNG1");
        // importing again replaces it
        import_zip(&dir, z, "x").unwrap();
        assert_eq!(list(&dir).len(), 1);
        delete(&dir, "com.example.neon").unwrap();
        assert!(list(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_plain_image_zip() {
        let dir = tmp();
        let z = make_zip(&[
            ("Game Icons/weapons/big_sword.png", b"A"),
            ("Game Icons/potion-red@2x.webp", b"B"),
            ("Game Icons/readme.txt", b"hi"),
            ("__MACOSX/Game Icons/._big_sword.png", b"junk"),
            ("../evil.png", b"nope"),
        ]);
        let s = import_zip(&dir, z, "game-icons.zip").unwrap();
        assert_eq!((s["name"].as_str(), s["count"].as_u64(), s["kind"].as_str()), (Some("Game Icons"), Some(2), Some("images")));
        let id = s["id"].as_str().unwrap().to_string();
        let p = get(&dir, &id).unwrap();
        let names: Vec<&str> = p["icons"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["potion red", "big sword"]);
        assert_eq!(p["icons"][1]["tags"], json!(["weapons"]));
        // loose images go into a pack of their own
        let mine = create(&dir, "Mine").unwrap();
        let mid = mine["id"].as_str().unwrap();
        add_image(&dir, mid, "Logo.png", b"L").unwrap();
        assert!(add_image(&dir, mid, "notes.txt", b"x").is_err());
        assert_eq!(get(&dir, mid).unwrap()["count"], 1);
        assert!(import_zip(&dir, make_zip(&[("a.txt", b"x")]), "a.zip").is_err());
        assert!(get(&dir, "../etc").is_err() && file(&dir, &id, "../pack.json").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
