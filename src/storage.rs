//! Auto-saved settings and per-list progress (JSON files in the config dir).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum View {
    #[default]
    List,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Sort {
    #[default]
    CountDesc,
    CountAsc,
    Name,
    Remaining,
    DoneLast,
}

impl Sort {
    pub const ALL: [Sort; 5] = [Sort::CountDesc, Sort::CountAsc, Sort::Name, Sort::Remaining, Sort::DoneLast];
    pub fn label(self) -> &'static str {
        match self {
            Sort::CountDesc => "Most needed first",
            Sort::CountAsc => "Least needed first",
            Sort::Name => "Name (A–Z)",
            Sort::Remaining => "Most remaining first",
            Sort::DoneLast => "Done items last",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Settings {
    pub view: View,
    pub sort: Sort,
    pub hide_completed: bool,
    pub count_down: bool,
    pub show_stacks: bool,
    pub show_shulkers: bool,
    pub show_double_chests: bool,
    pub overlay_visible: bool,
    pub overlay_pos: Option<[f32; 2]>,
    pub overlay_max_items: usize,
    pub overlay_opacity: f32,
    pub overlay_click_through: bool,
    pub hotkey: String,
    pub last_file: Option<PathBuf>,
    pub jar_override: Option<PathBuf>,
    pub preferred_version: String,
    pub sidebar_open: bool,
    pub extra_folders: Vec<PathBuf>,
    /// Main window geometry (normal, not maximized), in points.
    pub window_size: Option<[f32; 2]>,
    pub window_pos: Option<[f32; 2]>,
    pub window_maximized: bool,
    /// Size of the monitor the window was last on (points), to keep it on screen.
    pub monitor_size: Option<[f32; 2]>,
    /// Phone access (local web server) is on; it stays on between runs.
    pub phone_enabled: bool,
    /// Random key in the phone link, kept so a saved bookmark keeps working.
    pub phone_token: String,
    /// Download new versions in the background and install them on close.
    pub auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            view: View::List,
            sort: Sort::CountDesc,
            hide_completed: false,
            count_down: true,
            show_stacks: true,
            show_shulkers: true,
            show_double_chests: true,
            overlay_visible: false,
            overlay_pos: None,
            overlay_max_items: 12,
            overlay_opacity: 0.85,
            overlay_click_through: false,
            hotkey: "F8".into(),
            last_file: None,
            jar_override: None,
            preferred_version: "26.3".into(),
            sidebar_open: true,
            extra_folders: Vec::new(),
            window_size: None,
            window_pos: None,
            window_maximized: false,
            monitor_size: None,
            phone_enabled: false,
            phone_token: String::new(),
            auto_update: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct ListProgress {
    pub checked: HashSet<String>,
    pub have: HashMap<String, u64>,
}

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct Progress {
    pub lists: HashMap<String, ListProgress>,
}

pub fn config_dir() -> PathBuf {
    // Developer test runs point this somewhere else so they never touch real data.
    if let Some(dir) = std::env::var_os("MCML_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("mc-material-list")
}

fn read<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    std::fs::read(config_dir().join(name))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn write_json<T: Serialize>(name: &str, value: &T) {
    let dir = config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_vec_pretty(value) {
        // Write to a temp file then rename, so a crash never leaves a half-written file.
        let tmp = dir.join(format!("{name}.tmp"));
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(name));
        }
    }
}

pub fn load_settings() -> Settings {
    read("settings.json")
}

pub fn save_settings(s: &Settings) {
    write_json("settings.json", s);
}

pub fn load_progress() -> Progress {
    read("progress.json")
}

pub fn save_progress(p: &Progress) {
    write_json("progress.json", p);
}

/// Stable key for a list file's progress.
pub fn list_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}
