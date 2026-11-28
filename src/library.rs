//! The app's own library: every list you open is copied into
//! `%APPDATA%\mc-material-list\library\` and remembered with its progress,
//! so it survives restarts even if the original file is moved or deleted.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::storage::{self, Progress};

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct LibEntry {
    pub id: String,
    /// Display name (the original file name without extension).
    pub name: String,
    /// Name stored inside the file (e.g. the litematic's metadata name).
    pub schematic_name: String,
    /// Where the list was originally opened from.
    pub source: PathBuf,
    /// Modification time of `source` when it was last copied (unix seconds).
    pub source_mtime: u64,
    /// File name of the copy inside the library folder.
    pub file: String,
    pub added: u64,
    pub last_opened: u64,
    // Cached stats for the sidebar.
    pub total: u64,
    pub remaining: u64,
    pub entries: usize,
    pub done_entries: usize,
    /// Item shown as the list's picture in the sidebar (what's needed most).
    pub thumb: String,
}

impl LibEntry {
    pub fn path(&self) -> PathBuf {
        dir().join(&self.file)
    }

    pub fn progress_key(&self) -> String {
        format!("lib:{}", self.id)
    }

    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { 1.0 - self.remaining as f32 / self.total as f32 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Library {
    pub entries: Vec<LibEntry>,
    pub last_open: Option<String>,
}

pub fn dir() -> PathBuf {
    storage::config_dir().join("library")
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn mtime(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn same_file(a: &Path, b: &Path) -> bool {
    storage::list_key(a) == storage::list_key(b)
}

impl Library {
    pub fn load() -> Self {
        let parsed: Option<Library> = std::fs::read(storage::config_dir().join("library.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        match parsed {
            Some(lib) => {
                // Only tidy up when the library file was read correctly.
                lib.remove_stray_files();
                lib
            }
            None => Library::default(),
        }
    }

    /// Deletes copies in the library folder that no entry refers to.
    fn remove_stray_files(&self) {
        let Ok(files) = std::fs::read_dir(dir()) else { return };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !self.entries.iter().any(|e| e.file == name) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    pub fn save(&self) {
        storage::write_json("library.json", self);
    }

    pub fn get(&self, id: &str) -> Option<&LibEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut LibEntry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    pub fn find_by_source(&self, src: &Path) -> Option<&LibEntry> {
        self.entries.iter().find(|e| same_file(&e.source, src))
    }

    /// Adds a file to the library (or refreshes its copy if it is already there
    /// and the original changed). Returns the entry id.
    pub fn import(&mut self, src: &Path, progress: &mut Progress) -> Result<String> {
        // A file from inside the library folder itself maps back to its entry.
        if let Some(e) = self.entries.iter().find(|e| same_file(&e.path(), src)) {
            return Ok(e.id.clone());
        }
        std::fs::create_dir_all(dir()).context("creating library folder")?;
        let src_mtime = mtime(src).unwrap_or(0);
        if let Some(existing) = self.find_by_source(src).map(|e| e.id.clone()) {
            let e = self.get_mut(&existing).unwrap();
            if e.source_mtime != src_mtime || !e.path().exists() {
                std::fs::copy(src, e.path()).with_context(|| format!("copying {}", src.display()))?;
                e.source_mtime = src_mtime;
            }
            return Ok(existing);
        }
        let ext = src
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_else(|| "json".into());
        let t = now();
        let id = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            storage::list_key(src).hash(&mut h);
            SystemTime::now().hash(&mut h);
            format!("{:016x}", h.finish())
        };
        let file = format!("{id}.{ext}");
        std::fs::copy(src, dir().join(&file)).with_context(|| format!("copying {}", src.display()))?;
        let name = src.file_stem().map(|s| s.to_string_lossy().trim().to_string()).unwrap_or_default();
        let entry = LibEntry {
            id: id.clone(),
            name,
            source: src.to_path_buf(),
            source_mtime: src_mtime,
            file,
            added: t,
            last_opened: t,
            ..Default::default()
        };
        // Carry over progress saved before the library existed (keyed by path).
        if let Some(old) = progress.lists.remove(&storage::list_key(src)) {
            progress.lists.insert(entry.progress_key(), old);
        }
        self.entries.push(entry);
        Ok(id)
    }

    /// Removes an entry, its copy and its progress.
    pub fn remove(&mut self, id: &str, progress: &mut Progress) {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let e = self.entries.remove(pos);
            let _ = std::fs::remove_file(e.path());
            progress.lists.remove(&e.progress_key());
        }
        if self.last_open.as_deref() == Some(id) {
            self.last_open = None;
        }
    }

    /// Entries, most recently opened first.
    pub fn sorted(&self) -> Vec<&LibEntry> {
        let mut v: Vec<&LibEntry> = self.entries.iter().collect();
        v.sort_by(|a, b| b.last_opened.cmp(&a.last_opened).then(a.name.cmp(&b.name)));
        v
    }
}
