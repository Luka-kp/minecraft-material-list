//! Material list loading from every supported file type.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::assets::{Assets, normalize_id};

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub count: u64,
}

#[derive(Clone, Debug)]
pub struct MaterialList {
    pub name: String,
    #[allow(dead_code)] // kept for diagnostics
    pub path: PathBuf,
    pub entries: Vec<Entry>,
}

pub const EXTENSIONS: &[&str] = &["json", "litematic", "csv", "txt"];

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .map(|e| EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn load(path: &Path, assets: Option<&Assets>) -> Result<MaterialList> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (name, counts) = match ext.as_str() {
        "litematic" => {
            let s = crate::litematic::load(path, assets)?;
            (s.name, s.counts)
        }
        "json" => load_json(path)?,
        "csv" | "txt" => load_table(path, assets)?,
        other => bail!("unsupported file type .{other}"),
    };
    let mut entries: Vec<Entry> = counts
        .into_iter()
        .filter(|(_, c)| *c > 0)
        .map(|(id, count)| Entry { id, count })
        .collect();
    entries.sort_by(|a, b| b.count.cmp(&a.count).then(a.id.cmp(&b.id)));
    Ok(MaterialList { name, path: path.to_path_buf(), entries })
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn add(counts: &mut HashMap<String, u64>, id: &str, n: u64) {
    *counts.entry(normalize_id(id)).or_default() += n;
}

/// `{ "name": ..., "items": [ { "id": ..., "count": ... } ] }` and close variants.
fn load_json(path: &Path) -> Result<(String, HashMap<String, u64>)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).context("parsing JSON")?;
    let name = v
        .get("name")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty())
        .map(String::from)
        .unwrap_or_else(|| file_stem(path));
    let items = v.get("items").or_else(|| v.get("materials")).unwrap_or(&v);
    let mut counts = HashMap::new();
    match items {
        serde_json::Value::Array(arr) => {
            for it in arr {
                let id = it.get("id").or_else(|| it.get("item")).and_then(|x| x.as_str());
                let n = it
                    .get("count")
                    .or_else(|| it.get("total"))
                    .or_else(|| it.get("amount"))
                    .and_then(|x| x.as_u64());
                if let (Some(id), Some(n)) = (id, n) {
                    add(&mut counts, id, n);
                }
            }
        }
        serde_json::Value::Object(map) => {
            for (id, n) in map {
                if let Some(n) = n.as_u64() {
                    add(&mut counts, id, n);
                }
            }
        }
        _ => {}
    }
    if counts.is_empty() {
        bail!("no items found in {}", path.display());
    }
    Ok((name, counts))
}

/// Litematica "write to file" exports (.txt table or .csv): Item, Total, Missing, Available.
fn load_table(path: &Path, assets: Option<&Assets>) -> Result<(String, HashMap<String, u64>)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut counts = HashMap::new();
    let mut name = file_stem(path);
    for line in text.lines() {
        let cells: Vec<String> = if line.contains('|') {
            line.split('|').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
        } else {
            line.split(',').map(|c| c.trim().trim_matches('"').to_string()).collect()
        };
        if cells.len() < 2 {
            if let Some(n) = line.trim().strip_prefix("Material List for schematic").or_else(|| line.trim().strip_prefix("Material List for placement")) {
                name = n.trim().trim_matches(['\'', '"', ':']).trim().to_string();
            }
            continue;
        }
        let item = &cells[0];
        let Ok(total) = cells[1].replace([',', ' '], "").parse::<u64>() else { continue };
        let id = if item.contains(':') {
            Some(item.clone())
        } else {
            assets.and_then(|a| a.id_for_name(item))
        };
        let id = id.unwrap_or_else(|| item.to_lowercase().replace(' ', "_"));
        add(&mut counts, &id, total);
    }
    if counts.is_empty() {
        bail!("no items found in {}", path.display());
    }
    Ok((name, counts))
}
