//! Loads Minecraft client assets (textures, models, item definitions, language)
//! straight out of a vanilla client jar.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::RgbaImage;
use parking_lot::Mutex;
use zip::ZipArchive;

pub struct Assets {
    pub jar_path: PathBuf,
    pub version: String,
    files: HashMap<String, Vec<u8>>,
    lang: HashMap<String, String>,
    textures: Mutex<HashMap<String, Option<std::sync::Arc<RgbaImage>>>>,
}

impl Assets {
    pub fn load(jar_path: &Path) -> Result<Self> {
        let bytes = std::fs::read(jar_path)
            .with_context(|| format!("reading {}", jar_path.display()))?;
        let mut zip = ZipArchive::new(Cursor::new(bytes)).context("opening jar as zip")?;
        let mut files = HashMap::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name()?.to_string();
            let wanted = name.starts_with("assets/minecraft/textures/block/")
                || name.starts_with("assets/minecraft/textures/item/")
                || name.starts_with("assets/minecraft/textures/entity/")
                || name.starts_with("assets/minecraft/textures/colormap/")
                || name.starts_with("assets/minecraft/models/")
                || name.starts_with("assets/minecraft/items/")
                || name == "assets/minecraft/lang/en_us.json";
            if !wanted || name.ends_with(".mcmeta") {
                continue;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            files.insert(name, buf);
        }
        if !files.keys().any(|k| k.starts_with("assets/minecraft/items/")) {
            anyhow::bail!("{} does not look like a Minecraft 1.21.4+ client jar", jar_path.display());
        }
        let lang = files
            .get("assets/minecraft/lang/en_us.json")
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        let version = jar_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok(Self {
            jar_path: jar_path.to_path_buf(),
            version,
            files,
            lang,
            textures: Mutex::new(HashMap::new()),
        })
    }

    pub fn file(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(|v| v.as_slice())
    }

    pub fn json(&self, path: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(self.file(path)?).ok()
    }

    /// Item definition (`assets/minecraft/items/<id>.json`).
    pub fn item_definition(&self, item_id: &str) -> Option<serde_json::Value> {
        let (ns, path) = split_id(item_id);
        if ns != "minecraft" {
            return None;
        }
        self.json(&format!("assets/minecraft/items/{path}.json"))
    }

    pub fn has_item(&self, item_id: &str) -> bool {
        let (ns, path) = split_id(item_id);
        ns == "minecraft" && self.files.contains_key(&format!("assets/minecraft/items/{path}.json"))
    }

    pub fn model_json(&self, model_id: &str) -> Option<serde_json::Value> {
        let (ns, path) = split_id(model_id);
        if ns != "minecraft" {
            return None;
        }
        self.json(&format!("assets/minecraft/models/{path}.json"))
    }

    /// Texture by resource id, e.g. `minecraft:block/stone` or `block/stone`.
    /// Animated strips are cropped to their first frame.
    pub fn texture(&self, tex_id: &str) -> Option<std::sync::Arc<RgbaImage>> {
        let (ns, path) = split_id(tex_id);
        let key = format!("{ns}:{path}");
        if let Some(cached) = self.textures.lock().get(&key) {
            return cached.clone();
        }
        let loaded = if ns == "minecraft" {
            let path = path.trim_end_matches(".png");
            let path = path.strip_prefix("textures/").unwrap_or(path);
            self.file(&format!("assets/minecraft/textures/{path}.png"))
                .and_then(|b| image::load_from_memory(b).ok())
                .map(|img| {
                    let mut img = img.to_rgba8();
                    let (w, h) = img.dimensions();
                    // Animated textures are vertical strips of square frames.
                    let animated_dir = path.starts_with("block/") || path.starts_with("item/");
                    if animated_dir && h > w && h % w == 0 {
                        img = image::imageops::crop_imm(&img, 0, 0, w, w).to_image();
                    }
                    std::sync::Arc::new(img)
                })
        } else {
            None
        };
        self.textures.lock().insert(key, loaded.clone());
        loaded
    }

    /// English display name for an item id.
    pub fn display_name(&self, item_id: &str) -> String {
        let (ns, path) = split_id(item_id);
        for prefix in ["block", "item"] {
            if let Some(name) = self.lang.get(&format!("{prefix}.{ns}.{path}")) {
                return name.clone();
            }
        }
        prettify(path)
    }

    /// Reverse lookup of an English display name to an item id.
    pub fn id_for_name(&self, name: &str) -> Option<String> {
        let wanted = name.trim().to_lowercase();
        for (key, value) in &self.lang {
            if value.to_lowercase() != wanted {
                continue;
            }
            for prefix in ["block.minecraft.", "item.minecraft."] {
                if let Some(path) = key.strip_prefix(prefix) {
                    if !path.contains('.') && self.has_item(path) {
                        return Some(format!("minecraft:{path}"));
                    }
                }
            }
        }
        None
    }
}

pub fn split_id(id: &str) -> (&str, &str) {
    match id.split_once(':') {
        Some((ns, path)) => (ns, path),
        None => ("minecraft", id),
    }
}

pub fn normalize_id(id: &str) -> String {
    let (ns, path) = split_id(id.trim());
    format!("{}:{}", ns.to_lowercase(), path.to_lowercase())
}

pub fn prettify(path: &str) -> String {
    path.split(['_', '/'])
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Root folders of launchers that keep a `versions/<v>/<v>.jar` layout.
pub fn launcher_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(appdata) = dirs::data_dir() {
        roots.push(appdata.join("Ember"));
        roots.push(appdata.join(".minecraft"));
        roots.push(appdata.join("PrismLauncher").join("libraries").join("com").join("mojang").join("minecraft"));
    }
    roots
}

/// Finds the best client jar: the preferred version if present, else the newest one.
pub fn find_client_jar(preferred: &str) -> Option<PathBuf> {
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for root in launcher_roots() {
        let versions = root.join("versions");
        let Ok(entries) = std::fs::read_dir(&versions) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let jar = entry.path().join(format!("{name}.jar"));
            // Only plain vanilla versions (no loader suffix) with a decent jar size.
            let is_vanilla = name.chars().all(|c| c.is_ascii_digit() || c == '.');
            if is_vanilla && jar.metadata().map(|m| m.len() > 5_000_000).unwrap_or(false) {
                if name == preferred {
                    return Some(jar);
                }
                candidates.push((name, jar));
            }
        }
    }
    candidates.sort_by(|a, b| version_key(&a.0).cmp(&version_key(&b.0)));
    candidates.pop().map(|(_, p)| p)
}

fn version_key(v: &str) -> Vec<u32> {
    let mut parts: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    // Old scheme is 1.x.y; new scheme starts at 26.x, so 1.x sorts lower naturally.
    parts.resize(3, 0);
    parts
}
