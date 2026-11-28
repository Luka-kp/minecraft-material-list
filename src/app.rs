//! The egui application: list/grid views, totals bar, schematic browser,
//! settings and the always-on-top overlay.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::assets::{self, Assets};
use crate::library::{self, Library};
use crate::list::{self, MaterialList};
use crate::phone;
use crate::stacks;
use crate::update::{self, Updater};
use crate::storage::{self, ListProgress, Progress, Settings, Sort, View};

// ---------- palette ----------
const BG: Color32 = Color32::from_rgb(0x17, 0x19, 0x1d);
const PANEL: Color32 = Color32::from_rgb(0x1e, 0x21, 0x26);
const ROW: Color32 = Color32::from_rgb(0x25, 0x29, 0x2f);
const ROW_HOVER: Color32 = Color32::from_rgb(0x2d, 0x32, 0x39);
const SLOT: Color32 = Color32::from_rgb(0x2a, 0x2e, 0x35);
const BORDER: Color32 = Color32::from_rgb(0x34, 0x39, 0x41);
const TEXT: Color32 = Color32::from_rgb(0xe8, 0xea, 0xed);
const WEAK: Color32 = Color32::from_rgb(0x9a, 0xa1, 0xab);
const ACCENT: Color32 = Color32::from_rgb(0x6c, 0xc3, 0x49); // Minecraft green
const ACCENT_DARK: Color32 = Color32::from_rgb(0x3c, 0x85, 0x27);
const ROW_DONE: Color32 = Color32::from_rgb(0x20, 0x24, 0x29);
const BORDER_HI: Color32 = Color32::from_rgb(0x45, 0x4c, 0x56);
const SELECTED: Color32 = Color32::from_rgb(0x26, 0x36, 0x23);

pub const MIN_WINDOW: [f32; 2] = [900.0, 600.0];
pub const DEFAULT_WINDOW: [f32; 2] = [1200.0, 800.0];

pub const HOTKEYS: &[&str] = &["F6", "F7", "F8", "F9", "F10", "F12", "Ctrl+Shift+M", "Ctrl+Shift+L", "Alt+M"];

struct Row {
    idx: usize,
    id: String,
    name: String,
    count: u64,
    stack: u64,
    have: u64,
    checked: bool,
}

impl Row {
    fn done(&self) -> bool {
        self.checked || self.have >= self.count
    }
    fn gathered(&self) -> u64 {
        if self.done() { self.count } else { self.have.min(self.count) }
    }
    fn remaining(&self) -> u64 {
        self.count - self.gathered()
    }
    fn fraction(&self) -> f32 {
        if self.count == 0 { 1.0 } else { self.gathered() as f32 / self.count as f32 }
    }
}

struct Totals {
    items: u64,
    remaining: u64,
    remaining_slots: u64,
    remaining_shulkers: f64,
    remaining_dcs: f64,
    total_slots: u64,
    done_entries: usize,
    entries: usize,
}

struct SchemGroup {
    title: String,
    files: Vec<PathBuf>,
}

enum Action {
    Toggle(usize),
    SetHave(usize, u64),
}

pub struct App {
    assets: Option<Arc<Assets>>,
    assets_rx: Option<Receiver<anyhow::Result<Assets>>>,
    assets_error: Option<String>,
    icons: HashMap<(String, u32), TextureHandle>,
    icon_budget: usize,
    window_icon_set: bool,

    list: Option<MaterialList>,
    /// Library entry currently shown.
    current: Option<String>,
    pending_open: Option<PathBuf>,
    pending_entry: Option<String>,
    load_error: Option<String>,
    library: Library,
    dirty_library: bool,
    confirm_remove: Option<String>,
    ipc_rx: Option<Receiver<String>>,

    settings: Settings,
    progress: Progress,
    dirty_settings: bool,
    dirty_progress: bool,
    last_save: Instant,

    search: String,
    confirm_reset: bool,
    toast: Option<(String, Instant)>,

    groups: Vec<SchemGroup>,
    last_scan: Instant,

    hotkey_manager: Option<GlobalHotKeyManager>,
    hotkey: Option<HotKey>,
    hotkey_error: Option<String>,
    hotkey_rx: Receiver<GlobalHotKeyEvent>,
    overlay_spawn_pos: Option<Pos2>,
    frames: u64,
    window_frames: u32,
    overlay_height: f32,
    paint_while_hidden: u32,

    ctx: egui::Context,
    /// Phone access web server, while it is on.
    phone: Option<phone::Server>,
    phone_dialog: bool,
    phone_error: Option<String>,
    phone_qr: Option<(String, TextureHandle)>,
    phone_published: Instant,
    phone_firewall: Option<Receiver<Result<(), String>>>,

    updater: Updater,
    /// The app is closing because setup.exe is replacing it.
    closing_for_setup: bool,
    /// Scroll the item list to this offset next frame ("more below" button).
    scroll_jump: Option<f32>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, open_arg: Option<PathBuf>, ipc_rx: Option<Receiver<String>>) -> Self {
        setup_style(&cc.egui_ctx);
        let settings = storage::load_settings();
        let progress = storage::load_progress();

        // Load the game jar in the background.
        let (tx, rx) = channel();
        let jar = settings
            .jar_override
            .clone()
            .filter(|p| p.exists())
            .or_else(|| assets::find_client_jar(&settings.preferred_version));
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let res = match jar {
                Some(j) => Assets::load(&j),
                None => Err(anyhow::anyhow!(
                    "No Minecraft client jar found. Pick one in Settings → Game textures."
                )),
            };
            let _ = tx.send(res);
            ctx.request_repaint();
        });

        // Global hotkey events wake the UI even while it is minimized.
        let (hk_tx, hk_rx): (Sender<GlobalHotKeyEvent>, _) = channel();
        let ctx = cc.egui_ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let _ = hk_tx.send(e);
            ctx.request_repaint();
        }));

        let library = Library::load();
        // Start with: a file passed on the command line, else the last opened
        // library entry, else (first run after upgrading) the old last file.
        let pending_entry = if open_arg.is_none() {
            library.last_open.clone().filter(|id| library.get(id).is_some())
        } else {
            None
        };
        let pending_open = open_arg.or_else(|| {
            if pending_entry.is_some() {
                None
            } else {
                settings.last_file.clone().filter(|p| p.exists())
            }
        });
        let mut app = Self {
            assets: None,
            assets_rx: Some(rx),
            assets_error: None,
            icons: HashMap::new(),
            icon_budget: 0,
            window_icon_set: false,
            list: None,
            current: None,
            pending_open,
            pending_entry,
            load_error: None,
            library,
            dirty_library: false,
            confirm_remove: None,
            ipc_rx,
            settings,
            progress,
            dirty_settings: false,
            dirty_progress: false,
            last_save: Instant::now(),
            search: String::new(),
            confirm_reset: false,
            toast: None,
            groups: Vec::new(),
            last_scan: Instant::now() - Duration::from_secs(60),
            hotkey_manager: GlobalHotKeyManager::new().ok(),
            hotkey: None,
            hotkey_error: None,
            hotkey_rx: hk_rx,
            overlay_spawn_pos: None,
            frames: 0,
            window_frames: 0,
            overlay_height: 200.0,
            paint_while_hidden: 0,
            ctx: cc.egui_ctx.clone(),
            phone: None,
            phone_dialog: false,
            phone_error: None,
            phone_qr: None,
            phone_published: Instant::now(),
            phone_firewall: None,
            updater: Updater::new(),
            closing_for_setup: false,
            scroll_jump: None,
        };
        if let Some(msg) = update::take_last_result() {
            if msg.starts_with("updated to ") {
                app.toast(&format!("Material List was updated to version {}", update::current_version()));
            } else {
                app.load_error = Some(msg);
            }
        }
        app.register_hotkey();
        if app.settings.phone_enabled && std::env::var_os("MCML_SCREENSHOT").is_none() {
            app.phone_start();
        }
        app
    }

    // ---------- hotkey ----------

    fn register_hotkey(&mut self) {
        self.hotkey_error = None;
        let Some(manager) = &self.hotkey_manager else {
            self.hotkey_error = Some("Global hotkeys are unavailable on this system.".into());
            return;
        };
        if let Some(old) = self.hotkey.take() {
            let _ = manager.unregister(old);
        }
        let Some(hk) = parse_hotkey(&self.settings.hotkey) else {
            self.hotkey_error = Some(format!("Unknown hotkey {}", self.settings.hotkey));
            return;
        };
        match manager.register(hk) {
            Ok(()) => self.hotkey = Some(hk),
            Err(e) => self.hotkey_error = Some(format!("{} is taken by another app ({e})", self.settings.hotkey)),
        }
    }

    // ---------- loading ----------

    fn poll_assets(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.assets_rx {
            if let Ok(res) = rx.try_recv() {
                self.assets_rx = None;
                match res {
                    Ok(a) => {
                        self.assets = Some(Arc::new(a));
                        self.icons.clear();
                    }
                    Err(e) => self.assets_error = Some(format!("{e:#}")),
                }
                // Re-load an open list so names/ids resolve with the game data.
                if self.pending_open.is_none() && self.pending_entry.is_none() {
                    self.pending_entry = self.current.clone();
                }
                ctx.request_repaint();
            }
        }
        let ready = self.assets_rx.is_none();
        if ready {
            if let Some(path) = self.pending_open.take() {
                self.open(&path);
            } else if let Some(id) = self.pending_entry.take() {
                self.open_entry(&id);
            }
        }
        if !self.window_icon_set {
            if let Some(a) = self.assets.clone() {
                let img = crate::render::render(&crate::itemdef::item_layers(&a, "minecraft:chest"), 64);
                let (w, h) = img.dimensions();
                ctx.send_viewport_cmd(ViewportCommand::Icon(Some(Arc::new(egui::IconData {
                    rgba: img.into_raw(),
                    width: w,
                    height: h,
                }))));
                self.window_icon_set = true;
            }
        }
    }

    fn reload_assets(&mut self, jar: PathBuf) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(Assets::load(&jar));
        });
        self.assets_rx = Some(rx);
        self.assets_error = None;
        self.window_icon_set = false;
    }

    /// Opens any list file: it is copied into the library first, so it is
    /// remembered (with its progress) even if the original goes away.
    fn open(&mut self, path: &Path) {
        if self.assets_rx.is_some() {
            self.pending_open = Some(path.to_path_buf());
            return;
        }
        // Make sure the file parses before adding it to the library.
        if let Err(e) = list::load(path, self.assets.as_deref()) {
            self.load_error = Some(format!("Could not open {}: {e:#}", path.display()));
            self.toast(&format!("Could not open {}", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
            return;
        }
        let known = self.library.find_by_source(path).is_some();
        match self.library.import(path, &mut self.progress) {
            Ok(id) => {
                self.dirty_library = true;
                self.dirty_progress = true;
                if !known {
                    self.toast("Added to your library");
                }
                self.open_entry(&id);
            }
            Err(e) => self.load_error = Some(format!("Could not add {} to the library: {e:#}", path.display())),
        }
    }

    fn open_entry(&mut self, id: &str) {
        if self.assets_rx.is_some() {
            self.pending_entry = Some(id.to_string());
            return;
        }
        let Some(entry) = self.library.get(id).cloned() else { return };
        let mut file = entry.path();
        if !file.exists() && entry.source.exists() {
            file = entry.source.clone();
        }
        match list::load(&file, self.assets.as_deref()) {
            Ok(l) => {
                let e = self.library.get_mut(id).unwrap();
                e.last_opened = library::now();
                if l.name.trim() != "Unnamed" {
                    e.schematic_name = l.name.trim().to_string();
                }
                self.library.last_open = Some(id.to_string());
                self.dirty_library = true;
                self.list = Some(l);
                self.current = Some(id.to_string());
                self.load_error = None;
                self.settings.last_file = Some(entry.source.clone());
                self.dirty_settings = true;
            }
            Err(e) => self.load_error = Some(format!("Could not open {}: {e:#}", entry.name)),
        }
    }

    fn current_entry(&self) -> Option<&library::LibEntry> {
        self.current.as_deref().and_then(|id| self.library.get(id))
    }

    fn scan_schematics(&mut self) {
        let mut groups: Vec<SchemGroup> = Vec::new();
        let mut collect = |title: String, dir: PathBuf| {
            let mut files = Vec::new();
            walk_dir(&dir, 0, &mut files);
            files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
            if !files.is_empty() {
                groups.push(SchemGroup { title, files });
            }
        };
        if let Some(data) = dirs::data_dir() {
            let instances = data.join("Ember").join("instances");
            if let Ok(entries) = std::fs::read_dir(&instances) {
                let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
                dirs.sort();
                for inst in dirs {
                    let title = inst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    collect(title, inst.join("schematics"));
                }
            }
            collect(".minecraft".into(), data.join(".minecraft").join("schematics"));
        }
        for extra in self.settings.extra_folders.clone() {
            let title = extra.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            collect(title, extra);
        }
        self.groups = groups;
        self.last_scan = Instant::now();

        // Re-read the open list when its original file changes (e.g. re-exported).
        if let Some(e) = self.current_entry() {
            if let Some(m) = library::mtime(&e.source) {
                if m != e.source_mtime {
                    let src = e.source.clone();
                    self.open(&src);
                    self.toast("List file changed on disk \u{2014} reloaded");
                }
            }
        }
    }

    /// Display title: the file name (what you named it), falling back to the schematic name.
    fn title(&self) -> String {
        match (self.current_entry(), &self.list) {
            (Some(e), _) if !e.name.is_empty() => e.name.clone(),
            (_, Some(l)) => l.name.clone(),
            _ => "Material list".into(),
        }
    }

    fn toast(&mut self, msg: &str) {
        self.toast = Some((msg.to_string(), Instant::now()));
    }

    // ---------- progress ----------

    fn key(&self) -> Option<String> {
        self.current_entry().map(|e| e.progress_key())
    }

    fn list_progress(&self) -> ListProgress {
        self.key().and_then(|k| self.progress.lists.get(&k).cloned()).unwrap_or_default()
    }

    fn rows(&self) -> Vec<Row> {
        let Some(l) = &self.list else { return vec![] };
        let p = self.list_progress();
        l.entries
            .iter()
            .enumerate()
            .map(|(idx, e)| Row {
                idx,
                id: e.id.clone(),
                name: self
                    .assets
                    .as_ref()
                    .map(|a| a.display_name(&e.id))
                    .unwrap_or_else(|| assets::prettify(assets::split_id(&e.id).1)),
                count: e.count,
                stack: stacks::max_stack(&e.id),
                have: p.have.get(&e.id).copied().unwrap_or(0),
                checked: p.checked.contains(&e.id),
            })
            .collect()
    }

    fn totals(rows: &[Row]) -> Totals {
        let mut t = Totals {
            items: 0,
            remaining: 0,
            remaining_slots: 0,
            remaining_shulkers: 0.0,
            remaining_dcs: 0.0,
            total_slots: 0,
            done_entries: 0,
            entries: rows.len(),
        };
        for r in rows {
            t.items += r.count;
            t.remaining += r.remaining();
            t.remaining_slots += stacks::slots(r.remaining(), r.stack);
            t.total_slots += stacks::slots(r.count, r.stack);
            if r.done() {
                t.done_entries += 1;
            }
        }
        t.remaining_shulkers = t.remaining_slots as f64 / stacks::SHULKER_SLOTS as f64;
        t.remaining_dcs = t.remaining_slots as f64 / stacks::DOUBLE_CHEST_SLOTS as f64;
        t
    }

    fn apply(&mut self, action: Action) {
        let Some(key) = self.key() else { return };
        let Some(l) = &self.list else { return };
        let p = self.progress.lists.entry(key).or_default();
        match action {
            Action::Toggle(idx) => {
                let e = &l.entries[idx];
                let have = p.have.get(&e.id).copied().unwrap_or(0);
                let done = p.checked.contains(&e.id) || have >= e.count;
                if done {
                    p.checked.remove(&e.id);
                    if have >= e.count {
                        p.have.remove(&e.id);
                    }
                } else {
                    p.checked.insert(e.id.clone());
                }
            }
            Action::SetHave(idx, n) => {
                let e = &l.entries[idx];
                if n == 0 {
                    p.have.remove(&e.id);
                } else {
                    p.have.insert(e.id.clone(), n);
                }
                if n < e.count {
                    p.checked.remove(&e.id);
                }
            }
        }
        self.dirty_progress = true;
    }

    fn reset_progress(&mut self) {
        if let Some(k) = self.key() {
            self.progress.lists.remove(&k);
            self.dirty_progress = true;
        }
    }

    fn save_if_needed(&mut self, force: bool) {
        if !force && self.last_save.elapsed() < Duration::from_millis(800) {
            return;
        }
        if std::env::var_os("MCML_SCREENSHOT").is_some() {
            return; // developer screenshot runs never touch saved data
        }
        if self.dirty_progress {
            storage::save_progress(&self.progress);
            self.dirty_progress = false;
        }
        if self.dirty_settings {
            storage::save_settings(&self.settings);
            self.dirty_settings = false;
        }
        if self.dirty_library {
            self.library.save();
            self.dirty_library = false;
        }
        self.last_save = Instant::now();
    }

    fn remaining_text(&self, rows: &[Row]) -> String {
        let name = self.title();
        let mut out = format!("{name} — remaining materials\n");
        let mut any = false;
        for r in rows.iter().filter(|r| !r.done()) {
            any = true;
            out.push_str(&format!(
                "- {} {} ({})\n",
                stacks::group(r.remaining()),
                r.name,
                stacks::stacks_text(r.remaining(), r.stack)
            ));
        }
        if !any {
            out.push_str("Everything is gathered!\n");
        } else {
            let t = Self::totals(rows);
            out.push_str(&format!(
                "Total: {} items · {} stacks · {} shulker boxes\n",
                stacks::group(t.remaining),
                stacks::group(t.remaining_slots),
                stacks::fmt_boxes(t.remaining_shulkers)
            ));
        }
        out
    }

    // ---------- icons ----------

    fn icon(&mut self, ctx: &egui::Context, id: &str, size_pts: f32) -> Option<egui::TextureId> {
        let assets = self.assets.clone()?;
        let px = ((size_pts * ctx.pixels_per_point()).round() as u32).clamp(8, 256);
        let key = (id.to_string(), px);
        if let Some(t) = self.icons.get(&key) {
            return Some(t.id());
        }
        if self.icon_budget == 0 {
            ctx.request_repaint();
            return None;
        }
        self.icon_budget -= 1;
        let img = crate::render::render(&crate::itemdef::item_layers(&assets, id), px);
        let color = egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], img.as_raw());
        let tex = ctx.load_texture(format!("icon:{id}:{px}"), color, TextureOptions::LINEAR);
        let tid = tex.id();
        self.icons.insert(key, tex);
        Some(tid)
    }

    fn paint_icon(&mut self, ui: &mut egui::Ui, rect: Rect, id: &str, dim: bool) {
        let tint = if dim { Color32::from_white_alpha(110) } else { Color32::WHITE };
        if let Some(tid) = self.icon(ui.ctx(), id, rect.width()) {
            ui.painter().image(tid, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), tint);
        } else {
            ui.painter().rect_filled(rect.shrink(rect.width() * 0.2), CornerRadius::same(3), BORDER);
        }
    }

    // ---------- small text ----------

    fn detail_text(&self, r: &Row) -> String {
        let s = &self.settings;
        let show_left = s.count_down && r.have > 0 && !r.done();
        let n = if s.count_down { r.remaining() } else { r.count };
        let mut parts: Vec<String> = Vec::new();
        if r.done() {
            parts.push(format!("Done · {}", stacks::group(r.count)));
        } else if show_left {
            parts.push(format!("{} left of {}", stacks::group(n), stacks::group(r.count)));
        } else {
            parts.push(stacks::group(n));
        }
        let n = if r.done() { r.count } else { n };
        if s.show_stacks && r.stack > 1 && n >= r.stack {
            parts.push(stacks::stacks_text(n, r.stack));
        } else if s.show_stacks && r.stack == 1 {
            parts.push("unstackable".into());
        } else if s.show_stacks && r.stack != 64 {
            parts.push(format!("stacks to {}", r.stack));
        }
        if s.show_shulkers {
            parts.push(format!("{} shulker", stacks::fmt_boxes(stacks::shulkers(n, r.stack))));
        }
        if s.show_double_chests {
            parts.push(format!("{} double chest", stacks::fmt_boxes(stacks::double_chests(n, r.stack))));
        }
        parts.join("  ·  ")
    }

    // ---------- UI sections ----------

    fn header(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        // Buttons are laid out first (from the right), so the title only gets the
        // space that is left and is shortened with "…" instead of running under them.
        let row = Vec2::new(ui.available_width(), 46.0);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            self.settings_menu(ui);
            let overlay_label = format!("\u{25A3}  Overlay  {}", self.settings.hotkey);
            let resp = ui.add(toolbar_button(&overlay_label, self.settings.overlay_visible));
            if resp.on_hover_text("Small always-on-top window for playing. Toggle it in game with the hotkey.").clicked() {
                self.settings.overlay_visible = !self.settings.overlay_visible;
                self.dirty_settings = true;
            }
            let phone_label = if self.phone.is_some() { "\u{1F4F1}  Phone  \u{25CF}" } else { "\u{1F4F1}  Phone" };
            if ui
                .add(toolbar_button(phone_label, self.phone.is_some()))
                .on_hover_text("Check items off on your phone (same Wi-Fi). Works on iPhone and Android, no app needed.")
                .clicked()
            {
                self.phone_dialog = true;
            }
            ui.add_space(10.0);
            segmented(
                ui,
                &mut self.settings.view,
                &[(View::List, "\u{2630}  List"), (View::Grid, "\u{25A6}  Grid")],
                &mut self.dirty_settings,
            );
            ui.add_space(16.0);

            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let title = self.title();
                let title_resp = ui.add(
                    egui::Label::new(RichText::new(title.clone()).font(bold(22.0)).color(TextColor::text())).truncate(),
                );
                let mut sub_parts: Vec<String> = Vec::new();
                if let Some(e) = self.current_entry() {
                    title_resp.on_hover_text(e.source.display().to_string());
                    if e.schematic_name != title && !e.schematic_name.is_empty() {
                        sub_parts.push(e.schematic_name.clone());
                    }
                    sub_parts.push(e.source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
                }
                if !rows.is_empty() {
                    let t = Self::totals(rows);
                    sub_parts.push(format!(
                        "{} {}  \u{b7}  {} items",
                        rows.len(),
                        if rows.len() == 1 { "kind" } else { "kinds" },
                        stacks::group(t.items)
                    ));
                }
                if !sub_parts.is_empty() {
                    ui.add(egui::Label::new(RichText::new(sub_parts.join("   \u{b7}   ")).size(12.0).color(WEAK)).truncate());
                }
            });
        });
        ui.add_space(8.0);
        // Right-hand buttons first, then the search/sort/filter controls share
        // whatever width is left, shrinking instead of overlapping.
        let row = Vec2::new(ui.available_width(), 32.0);
        let narrow = row.x < 720.0;
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            let enabled = self.list.is_some();
            if ui
                .add_enabled(enabled, egui::Button::new("\u{21BA}  Reset").min_size(Vec2::new(0.0, 30.0)))
                .on_hover_text("Clear all checkmarks and counts for this list")
                .clicked()
            {
                self.confirm_reset = true;
            }
            let copy_label = if narrow { "\u{1F4CB}" } else { "\u{1F4CB}  Copy remaining" };
            if ui
                .add_enabled(enabled, egui::Button::new(copy_label).min_size(Vec2::new(0.0, 30.0)))
                .on_hover_text("Copy what's still missing as text")
                .clicked()
            {
                let text = self.remaining_text(rows);
                ui.ctx().copy_text(text);
                self.toast("Remaining materials copied to clipboard");
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let avail = ui.available_width();
                let sort_w = if avail < 470.0 { 130.0 } else { 170.0 };
                let hide_w = if avail < 420.0 { 0.0 } else { 130.0 };
                let search_w = (avail - sort_w - hide_w - 60.0).clamp(90.0, 280.0);
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("\u{1F50D}  Search items\u{2026}")
                        .desired_width(search_w)
                        .margin(Margin::symmetric(10, 6)),
                );
                if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                    search.request_focus();
                }
                if !self.search.is_empty() && ui.small_button("\u{2716}").on_hover_text("Clear search").clicked() {
                    self.search.clear();
                }
                ui.add_space(4.0);
                let before = self.settings.sort;
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(format!("\u{21C5}  {}", self.settings.sort.label()))
                    .width(sort_w)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for s in Sort::ALL {
                            ui.selectable_value(&mut self.settings.sort, s, s.label());
                        }
                    });
                if before != self.settings.sort {
                    self.dirty_settings = true;
                }
                let hide_label = if hide_w == 0.0 { "Hide done" } else { "Hide completed" };
                if ui
                    .add(toolbar_button(hide_label, self.settings.hide_completed))
                    .on_hover_text("Hide items you have already gathered")
                    .clicked()
                {
                    self.settings.hide_completed = !self.settings.hide_completed;
                    self.dirty_settings = true;
                }
            });
        });
    }

    fn settings_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("\u{2699}  Settings", |ui| {
            ui.set_min_width(300.0);
            ui.label(RichText::new("Small text").strong());
            let s = &mut self.settings;
            let mut changed = false;
            changed |= ui.checkbox(&mut s.count_down, "Count down what's still missing").changed();
            changed |= ui.checkbox(&mut s.show_stacks, "Show stacks + leftover").changed();
            changed |= ui.checkbox(&mut s.show_shulkers, "Show shulker boxes").changed();
            changed |= ui.checkbox(&mut s.show_double_chests, "Show double chests").changed();
            ui.separator();
            ui.label(RichText::new("Overlay").strong());
            let before = s.hotkey.clone();
            egui::ComboBox::from_label("Toggle hotkey").selected_text(s.hotkey.clone()).show_ui(ui, |ui| {
                for hk in HOTKEYS {
                    ui.selectable_value(&mut s.hotkey, hk.to_string(), *hk);
                }
            });
            changed |= ui.add(egui::Slider::new(&mut s.overlay_max_items, 3..=40).text("items shown")).changed();
            changed |= ui.add(egui::Slider::new(&mut s.overlay_opacity, 0.3..=1.0).text("background opacity")).changed();
            changed |= ui
                .checkbox(&mut s.overlay_click_through, "Click-through (mouse passes to the game)")
                .on_hover_text("When on, you can't drag the overlay. Turn it off to move it.")
                .changed();
            let hotkey_changed = before != s.hotkey;
            if changed || hotkey_changed {
                self.dirty_settings = true;
            }
            if hotkey_changed {
                self.register_hotkey();
            }
            if let Some(e) = &self.hotkey_error {
                ui.colored_label(Color32::from_rgb(0xff, 0x8a, 0x80), e);
            }
            ui.label(
                RichText::new("Tip: run Minecraft windowed or borderless (not exclusive fullscreen) so the overlay can show on top.")
                    .size(11.0)
                    .color(WEAK),
            );
            ui.separator();
            ui.label(RichText::new("Game textures").strong());
            match (&self.assets, &self.assets_error, self.assets_rx.is_some()) {
                (_, _, true) => {
                    ui.label("Loading…");
                }
                (Some(a), _, _) => {
                    ui.label(format!("Minecraft {}", a.version));
                    ui.label(RichText::new(a.jar_path.display().to_string()).size(11.0).color(WEAK));
                }
                (None, Some(e), _) => {
                    ui.colored_label(Color32::from_rgb(0xff, 0x8a, 0x80), e);
                }
                _ => {}
            }
            if ui.button("Choose client jar…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Minecraft client jar", &["jar"]).pick_file() {
                    self.settings.jar_override = Some(p.clone());
                    self.dirty_settings = true;
                    self.reload_assets(p);
                }
            }
            ui.separator();
            ui.label(RichText::new("Schematic folders").strong());
            for f in self.settings.extra_folders.clone() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(f.display().to_string()).size(11.0));
                    if ui.small_button("✖").clicked() {
                        self.settings.extra_folders.retain(|x| x != &f);
                        self.dirty_settings = true;
                        self.last_scan = Instant::now() - Duration::from_secs(60);
                    }
                });
            }
            if ui.button("Add folder…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.settings.extra_folders.push(p);
                    self.dirty_settings = true;
                    self.last_scan = Instant::now() - Duration::from_secs(60);
                }
            }
            ui.separator();
            ui.label(RichText::new("Updates").strong());
            ui.label(format!("Version {}  \u{b7}  {}", update::current_version(), self.update_status_text()));
            if ui
                .checkbox(&mut self.settings.auto_update, "Update automatically")
                .on_hover_text("Downloads new versions in the background and installs them when you close the app.")
                .changed()
            {
                self.dirty_settings = true;
            }
            let busy = matches!(self.updater.status(), update::Status::Checking | update::Status::Downloading(_));
            if ui.add_enabled(!busy, egui::Button::new("Check for updates")).clicked() {
                let auto = self.settings.auto_update;
                self.updater.check(ui.ctx(), auto);
            }
            ui.separator();
            if ui.button("Open save folder").clicked() {
                let _ = std::fs::create_dir_all(storage::config_dir());
                let _ = std::process::Command::new("explorer").arg(storage::config_dir()).spawn();
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        if ui
            .add_sized([ui.available_width(), 30.0], egui::Button::new("\u{1F4C2}  Open file\u{2026}"))
            .on_hover_text(".json, .litematic, .csv or .txt \u{2014} or drop a file on the window")
            .clicked()
        {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Material lists", list::EXTENSIONS)
                .set_directory(self.settings.last_file.as_ref().and_then(|p| p.parent()).unwrap_or(Path::new(".")))
                .pick_file()
            {
                self.open(&p);
            }
        }
        ui.add_space(8.0);
        let mut to_open_entry = None;
        let mut to_open_file = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // ---- Library
            section_title(ui, "LIBRARY", Some(self.library.entries.len()));
            if self.library.entries.is_empty() {
                ui.label(
                    RichText::new("Lists you open are saved here with their progress.")
                        .size(12.0)
                        .color(WEAK),
                );
            }
            let entries: Vec<library::LibEntry> = self.library.sorted().into_iter().cloned().collect();
            for e in &entries {
                let selected = self.current.as_deref() == Some(e.id.as_str());
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
                let bg = if selected {
                    SELECTED
                } else if resp.hovered() {
                    ROW_HOVER
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                if selected {
                    ui.painter().rect_filled(
                        Rect::from_min_size(rect.min + Vec2::new(0.0, 10.0), Vec2::new(3.0, rect.height() - 20.0)),
                        CornerRadius::same(2),
                        ACCENT,
                    );
                }
                // The list's picture: its most-needed item.
                let thumb = Rect::from_min_size(Pos2::new(rect.left() + 9.0, rect.center().y - 15.0), Vec2::splat(30.0));
                ui.painter().rect_filled(thumb.expand(3.0), CornerRadius::same(6), SLOT);
                let thumb_id = if e.thumb.is_empty() { "minecraft:chest" } else { e.thumb.as_str() };
                self.paint_icon(ui, thumb, thumb_id, false);
                let p = ui.painter();
                let x = thumb.right() + 11.0;
                let w = rect.right() - x - 8.0;
                let name = p.layout(e.name.clone(), bold(13.5), TEXT, f32::INFINITY);
                let name = if name.size().x > w {
                    let mut job = egui::text::LayoutJob::simple_singleline(e.name.clone(), bold(13.5), TEXT);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(w);
                    ui.fonts_mut(|f| f.layout_job(job))
                } else {
                    name
                };
                p.galley(Pos2::new(x, rect.top() + 7.0), name, TEXT);
                let frac = e.fraction();
                let line = if e.total == 0 {
                    "not opened yet".to_string()
                } else if e.remaining == 0 {
                    format!("Done \u{2714}  \u{b7}  {} items", stacks::group(e.total))
                } else {
                    format!("{:.0}%  \u{b7}  {} left", (frac * 100.0).floor(), stacks::group(e.remaining))
                };
                let line_color = if e.remaining == 0 && e.total > 0 { ACCENT } else { WEAK };
                p.text(Pos2::new(x, rect.top() + 25.0), Align2::LEFT_TOP, line, FontId::proportional(11.5), line_color);
                let bar = Rect::from_min_size(Pos2::new(x, rect.bottom() - 8.0), Vec2::new(w, 3.0));
                p.rect_filled(bar, CornerRadius::same(1), BORDER);
                if frac > 0.0 {
                    p.rect_filled(
                        Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())),
                        CornerRadius::same(1),
                        ACCENT,
                    );
                }
                let resp = resp.on_hover_text(format!(
                    "{}\nFrom: {}",
                    if e.schematic_name.is_empty() { e.name.clone() } else { e.schematic_name.clone() },
                    e.source.display()
                ));
                if resp.clicked() {
                    to_open_entry = Some(e.id.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        to_open_entry = Some(e.id.clone());
                        ui.close();
                    }
                    if ui
                        .add_enabled(e.source.exists(), egui::Button::new("Show original file"))
                        .clicked()
                    {
                        let _ = std::process::Command::new("explorer")
                            .arg(format!("/select,{}", e.source.display()))
                            .spawn();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Remove from library\u{2026}").clicked() {
                        self.confirm_remove = Some(e.id.clone());
                        ui.close();
                    }
                });
                ui.add_space(2.0);
            }

            // ---- Schematic folders (Ember instances, .minecraft, extra folders)
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                section_title(ui, "SCHEMATIC FOLDERS", None);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("\u{27F3}").on_hover_text("Rescan folders").clicked() {
                        self.last_scan = Instant::now() - Duration::from_secs(60);
                    }
                });
            });
            if self.groups.is_empty() {
                ui.label(RichText::new("No schematics found in your Ember instances yet.").color(WEAK).size(12.0));
            }
            let current_src = self.current_entry().map(|e| e.source.clone());
            for g in &self.groups {
                let default_open = g.title == "Fabulously Optimized";
                egui::CollapsingHeader::new(RichText::new(&g.title).strong())
                    .id_salt(&g.title)
                    .default_open(default_open)
                    .show(ui, |ui| {
                        ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                            for f in &g.files {
                                let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                                let badge = match ext.as_str() {
                                    "litematic" => "\u{25C6}",
                                    "json" => "\u{2261}",
                                    _ => "\u{2022}",
                                };
                                let selected = current_src
                                    .as_ref()
                                    .map(|c| storage::list_key(c) == storage::list_key(f))
                                    .unwrap_or(false);
                                let label = format!("{badge}  {name}");
                                if ui
                                    .add(egui::Button::selectable(selected, label).truncate())
                                    .on_hover_text(f.display().to_string())
                                    .clicked()
                                {
                                    to_open_file = Some(f.clone());
                                }
                            }
                        });
                    });
            }
        });
        if let Some(id) = to_open_entry {
            self.open_entry(&id);
        }
        if let Some(p) = to_open_file {
            self.open(&p);
        }
    }

    /// Remembers the window's normal size/position and maximized state, and
    /// never lets the window end up smaller than the minimum size.
    fn track_window(&mut self, ctx: &egui::Context) {
        self.window_frames += 1;
        if self.window_frames == 2 && self.settings.window_maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        if std::env::var_os("MCML_DEBUG_WINDOW").is_some() && self.window_frames < 20 && self.window_frames % 3 == 1 {
            let info = ctx.input(|i| i.viewport().clone());
            eprintln!("early frame {} inner={:?}", self.window_frames, info.inner_rect);
        }
        // Let the startup maximize settle before recording anything.
        if self.window_frames < 20 {
            ctx.request_repaint();
            return;
        }
        let info = ctx.input(|i| i.viewport().clone());
        if std::env::var_os("MCML_DEBUG_WINDOW").is_some() && self.window_frames % 10 == 0 {
            eprintln!(
                "frame {} inner={:?} outer={:?} max={:?} monitor={:?} ppp={}",
                self.window_frames, info.inner_rect, info.outer_rect, info.maximized, info.monitor_size, ctx.pixels_per_point()
            );
        }
        let maximized = info.maximized.unwrap_or(false);
        let minimized = info.minimized.unwrap_or(false);
        if minimized {
            return;
        }
        if self.settings.window_maximized != maximized {
            self.settings.window_maximized = maximized;
            self.dirty_settings = true;
        }
        if maximized {
            return;
        }
        if let Some(m) = info.monitor_size {
            let arr = [m.x.round(), m.y.round()];
            if self.settings.monitor_size != Some(arr) {
                self.settings.monitor_size = Some(arr);
                self.dirty_settings = true;
            }
        }
        if let Some(inner) = info.inner_rect {
            let size = inner.size();
            if size.x < MIN_WINDOW[0] - 1.0 || size.y < MIN_WINDOW[1] - 1.0 {
                // Safety net: restore a usable size instead of a tiny window.
                let [w, h] = self.settings.window_size.unwrap_or(DEFAULT_WINDOW);
                let w = w.max(MIN_WINDOW[0]);
                let h = h.max(MIN_WINDOW[1]);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(w, h)));
                return;
            }
            let arr = [size.x.round(), size.y.round()];
            if self.settings.window_size != Some(arr) {
                self.settings.window_size = Some(arr);
                self.dirty_settings = true;
            }
        }
        if let Some(outer) = info.outer_rect {
            let arr = [outer.min.x.round(), outer.min.y.round()];
            if self.settings.window_pos != Some(arr) {
                self.settings.window_pos = Some(arr);
                self.dirty_settings = true;
            }
        }
    }

    /// Keeps the sidebar's cached progress numbers for the open entry current.
    fn update_entry_stats(&mut self, rows: &[Row]) {
        let t = Self::totals(rows);
        let Some(id) = self.current.clone() else { return };
        // The list's picture: the item with the most still to gather (or the biggest one).
        let thumb = rows
            .iter()
            .max_by_key(|r| (r.remaining(), r.count))
            .map(|r| r.id.clone())
            .unwrap_or_default();
        if let Some(e) = self.library.get_mut(&id) {
            if e.total != t.items
                || e.remaining != t.remaining
                || e.entries != t.entries
                || e.done_entries != t.done_entries
                || e.thumb != thumb
            {
                e.total = t.items;
                e.remaining = t.remaining;
                e.entries = t.entries;
                e.done_entries = t.done_entries;
                e.thumb = thumb;
                self.dirty_library = true;
            }
        }
    }

    fn totals_bar(&mut self, ui: &mut egui::Ui, rows: &[Row]) {
        let t = Self::totals(rows);
        let frac = if t.items == 0 { 0.0 } else { 1.0 - t.remaining as f32 / t.items as f32 };
        let all_done = t.remaining == 0 && t.items > 0;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            // Never round 99.6 % up to "100 %" while something is still missing.
            let pct = if all_done { 100.0 } else { (frac * 100.0).floor() };
            let (pct_rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 40.0), Sense::hover());
            ui.painter().text(
                pct_rect.left_center(),
                Align2::LEFT_CENTER,
                format!("{pct:.0}%"),
                bold(26.0),
                ACCENT,
            );
            ui.vertical(|ui| {
                ui.add_space(3.0);
                let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(4), BORDER);
                if frac > 0.0 {
                    let w = (bar.width() * frac).max(8.0);
                    ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(w, bar.height())), CornerRadius::same(4), ACCENT);
                }
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if all_done {
                        stat(ui, "\u{2714}", &format!("all {} items gathered", stacks::group(t.items)));
                        stat(ui, &stacks::group(t.total_slots), "stacks");
                        stat(ui, &stacks::fmt_boxes(t.total_slots as f64 / 27.0), "shulker boxes");
                    } else {
                        stat(ui, &stacks::group(t.remaining), &format!("of {} items left", stacks::group(t.items)));
                        stat(ui, &stacks::group(t.remaining_slots), if t.remaining_slots == 1 { "stack" } else { "stacks" });
                        stat(ui, &stacks::fmt_boxes(t.remaining_shulkers), "shulker boxes");
                        stat(ui, &stacks::fmt_boxes(t.remaining_dcs), "double chests");
                    }
                    stat(ui, &format!("{}/{}", t.done_entries, t.entries), "done");
                });
            });
        });
        ui.add_space(2.0);
    }

    fn filtered(&self, mut rows: Vec<Row>) -> Vec<Row> {
        let q = self.search.trim().to_lowercase();
        rows.retain(|r| {
            (q.is_empty() || r.name.to_lowercase().contains(&q) || r.id.contains(&q))
                && !(self.settings.hide_completed && r.done())
        });
        match self.settings.sort {
            Sort::CountDesc => rows.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name))),
            Sort::CountAsc => rows.sort_by(|a, b| a.count.cmp(&b.count).then(a.name.cmp(&b.name))),
            Sort::Name => rows.sort_by(|a, b| a.name.cmp(&b.name)),
            Sort::Remaining => rows.sort_by(|a, b| b.remaining().cmp(&a.remaining()).then(a.name.cmp(&b.name))),
            Sort::DoneLast => rows.sort_by(|a, b| a.done().cmp(&b.done()).then(b.count.cmp(&a.count))),
        }
        rows
    }

    fn list_view(&mut self, ui: &mut egui::Ui, rows: &[Row], actions: &mut Vec<Action>) {
        const H: f32 = 60.0;
        const GAP: f32 = 6.0;
        let mut area = egui::ScrollArea::vertical().id_salt("items_list").auto_shrink([false, false]);
        if let Some(off) = std::env::var("MCML_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            if self.frames < 60 {
                area = area.vertical_scroll_offset(off); // developer screenshots only
            }
        }
        if let Some(off) = self.scroll_jump.take() {
            area = area.vertical_scroll_offset(off);
        }
        let out = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for r in rows {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::click());
                ui.add_space(GAP);
                // Rows outside the visible area only reserve their space.
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let hovered = resp.hovered();
                let done = r.done();
                let p = ui.painter().clone();
                let bg = if hovered {
                    ROW_HOVER
                } else if done {
                    ROW_DONE
                } else {
                    ROW
                };
                p.rect_filled(rect, CornerRadius::same(10), bg);
                if hovered {
                    p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, BORDER_HI), egui::StrokeKind::Inside);
                }
                // Progress fill along the bottom edge.
                let frac = r.fraction();
                if frac > 0.0 {
                    let bar = Rect::from_min_max(
                        Pos2::new(rect.left() + 10.0, rect.bottom() - 4.0),
                        Pos2::new(rect.left() + 10.0 + (rect.width() - 20.0) * frac, rect.bottom() - 2.0),
                    );
                    p.rect_filled(bar, CornerRadius::same(1), if done { ACCENT_DARK } else { ACCENT });
                }
                // Checkbox.
                let cb = Rect::from_center_size(Pos2::new(rect.left() + 24.0, rect.center().y), Vec2::splat(22.0));
                paint_check(&p, cb, done);
                // Icon on a slot-like tile.
                let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 68.0, rect.center().y), Vec2::splat(38.0));
                p.rect_filled(icon_rect.expand(4.0), CornerRadius::same(7), if done { ROW } else { SLOT });
                self.paint_icon(ui, icon_rect, &r.id, done);
                // Texts.
                let tx = rect.left() + 102.0;
                let name_color = if done { WEAK } else { TEXT };
                let name_galley = p.layout_no_wrap(r.name.clone(), bold(15.0), name_color);
                let name_pos = Pos2::new(tx, rect.top() + 10.0);
                if done {
                    let w = name_galley.size().x;
                    let y = name_pos.y + name_galley.size().y * 0.55;
                    p.galley(name_pos, name_galley, name_color);
                    p.line_segment([Pos2::new(tx, y), Pos2::new(tx + w, y)], Stroke::new(1.0, WEAK));
                } else {
                    p.galley(name_pos, name_galley, name_color);
                }

                // Right side: [−] have [+] / total
                let right = rect.right() - 14.0;
                let total_text = format!("/ {}", stacks::group(r.count));
                let total_galley = p.layout_no_wrap(total_text, FontId::proportional(14.0), WEAK);
                let col = right - 74.0; // fixed column so every row lines up
                p.galley(Pos2::new(col, rect.center().y - total_galley.size().y / 2.0), total_galley, WEAK);
                let step = r.stack.max(1);
                let plus = Rect::from_min_size(Pos2::new(col - 34.0, rect.center().y - 13.0), Vec2::splat(26.0));
                let field = Rect::from_min_size(Pos2::new(plus.left() - 82.0, rect.center().y - 13.0), Vec2::new(78.0, 26.0));
                let minus = Rect::from_min_size(Pos2::new(field.left() - 30.0, rect.center().y - 13.0), Vec2::splat(26.0));
                let mut have = if done && r.have < r.count { r.count } else { r.have };
                // Detached child UIs: `ui.put` would move the row cursor back up
                // and make the next row overlap this one.
                let mut child = |r: Rect| ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)));
                let step_text = if step == 1 { "1".to_string() } else { format!("1 stack ({step})") };
                let dv = child(field).add_sized(
                    field.size(),
                    egui::DragValue::new(&mut have)
                        .range(0..=r.count.saturating_mul(10).max(1))
                        .speed((r.count as f64 / 200.0).max(0.25)),
                );
                if dv.on_hover_text("How many you have. Drag, or click to type.").changed() {
                    actions.push(Action::SetHave(r.idx, have));
                }
                if child(minus)
                    .add_enabled(have > 0, egui::Button::new("\u{2212}").min_size(minus.size()))
                    .on_hover_text(format!("\u{2212}{step_text}"))
                    .clicked()
                {
                    actions.push(Action::SetHave(r.idx, have.saturating_sub(step)));
                }
                if child(plus).add(egui::Button::new("+").min_size(plus.size())).on_hover_text(format!("+{step_text}")).clicked() {
                    actions.push(Action::SetHave(r.idx, have + step));
                }

                // Detail line, kept clear of the controls on the right.
                let detail_w = (minus.left() - 12.0 - tx).max(40.0);
                let mut job = egui::text::LayoutJob::simple_singleline(self.detail_text(r), FontId::proportional(12.0), WEAK);
                job.wrap = egui::text::TextWrapping::truncate_at_width(detail_w);
                let detail = ui.fonts_mut(|f| f.layout_job(job));
                p.galley(Pos2::new(tx, rect.top() + 33.0), detail, WEAK);

                // Clicking anywhere else on the row toggles it.
                let toggle_zone = Rect::from_min_max(rect.min, Pos2::new(minus.left() - 8.0, rect.max.y));
                if resp.clicked() && resp.interact_pointer_pos().map(|pos| toggle_zone.contains(pos)).unwrap_or(false) {
                    actions.push(Action::Toggle(r.idx));
                }
                resp.context_menu(|ui| self.quick_menu(ui, r, actions));
            }
        });
        let offset = out.state.clamped_offset().y;
        let view_h = out.inner_rect.height();
        // Rows that start below the bottom edge (not even partly visible).
        let first_hidden = ((offset + view_h) / (H + GAP)).ceil().max(0.0) as usize;
        let hidden = rows.len().saturating_sub(first_hidden);
        scroll_edge_shadow(ui, out.inner_rect, offset);
        self.more_below(ui, out.inner_rect, offset, out.content_size.y, hidden);
    }

    fn grid_view(&mut self, ui: &mut egui::Ui, rows: &[Row], actions: &mut Vec<Action>) {
        const MIN_SLOT: f32 = 66.0;
        const MAX_SLOT: f32 = 92.0;
        const GAP: f32 = 6.0;
        let mut area = egui::ScrollArea::vertical().id_salt("items_grid").auto_shrink([false, false]);
        if let Some(off) = self.scroll_jump.take() {
            area = area.vertical_scroll_offset(off);
        }
        let mut cols = 1usize;
        let mut slot = MIN_SLOT;
        let out = area.show(ui, |ui| {
            // Slots stretch so the grid fills the width instead of leaving a gap on the right.
            let avail = ui.available_width();
            cols = (((avail + GAP) / (MIN_SLOT + GAP)).floor() as usize).max(1);
            slot = ((avail - GAP * (cols as f32 - 1.0)) / cols as f32).clamp(MIN_SLOT * 0.8, MAX_SLOT);
            let scale = slot / 68.0;
            for chunk in rows.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for r in chunk {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(slot), Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let done = r.done();
                        let p = ui.painter().clone();
                        let bg = if resp.hovered() { ROW_HOVER } else { SLOT };
                        p.rect_filled(rect, CornerRadius::same(8), bg);
                        let edge = if resp.hovered() { BORDER_HI } else { BORDER };
                        p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                        let icon_rect = Rect::from_center_size(rect.center() - Vec2::new(0.0, 3.0 * scale), Vec2::splat(slot * 0.66));
                        self.paint_icon(ui, icon_rect, &r.id, done);
                        if done {
                            p.rect_filled(rect, CornerRadius::same(8), Color32::from_rgba_unmultiplied(0x6c, 0xc3, 0x49, 34));
                            p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, ACCENT_DARK), egui::StrokeKind::Inside);
                            let cb = Rect::from_min_size(rect.min + Vec2::new(5.0, 5.0), Vec2::splat(16.0));
                            paint_check(&p, cb, true);
                        } else if r.have > 0 {
                            let bar = Rect::from_min_max(
                                Pos2::new(rect.left() + 7.0, rect.bottom() - 6.0),
                                Pos2::new(rect.left() + 7.0 + (rect.width() - 14.0) * r.fraction(), rect.bottom() - 3.0),
                            );
                            p.rect_filled(bar, CornerRadius::same(1), ACCENT);
                        }
                        // Count badge, inventory style.
                        let n = if self.settings.count_down { r.remaining() } else { r.count };
                        let badge = if done { stacks::compact(r.count) } else { stacks::compact(n) };
                        let pos = Pos2::new(rect.right() - 6.0, rect.bottom() - 7.0);
                        let font = bold(15.0 * scale.clamp(0.9, 1.25));
                        p.text(pos + Vec2::new(1.5, 1.5), Align2::RIGHT_BOTTOM, &badge, font.clone(), Color32::from_black_alpha(220));
                        p.text(pos, Align2::RIGHT_BOTTOM, &badge, font, if done { WEAK } else { Color32::WHITE });

                        if resp.clicked() {
                            actions.push(Action::Toggle(r.idx));
                        }
                        let detail = self.detail_text(r);
                        let resp = resp.on_hover_ui(|ui| {
                            ui.label(RichText::new(&r.name).strong().size(14.0));
                            ui.label(RichText::new(format!("Needed: {}", stacks::group(r.count))).size(12.0));
                            if r.have > 0 {
                                ui.label(RichText::new(format!("Have: {}", stacks::group(r.have))).size(12.0));
                            }
                            ui.label(RichText::new(detail).size(12.0).color(WEAK));
                            ui.label(RichText::new("Click to check off \u{b7} right-click to enter a count").size(11.0).color(WEAK));
                        });
                        resp.context_menu(|ui| self.quick_menu(ui, r, actions));
                    }
                });
                ui.add_space(GAP - ui.spacing().item_spacing.y);
            }
        });
        let offset = out.state.clamped_offset().y;
        let view_h = out.inner_rect.height();
        let pitch = slot + GAP;
        let first_hidden_row = ((offset + view_h) / pitch).ceil().max(0.0) as usize;
        let hidden = rows.len().saturating_sub(first_hidden_row * cols);
        scroll_edge_shadow(ui, out.inner_rect, offset);
        self.more_below(ui, out.inner_rect, offset, out.content_size.y, hidden);
    }

    /// A "▼ 9 more below" button over the bottom of the item list whenever
    /// there is more to scroll to, so a list never looks finished when it isn't.
    fn more_below(&mut self, ui: &mut egui::Ui, rect: Rect, offset: f32, content_h: f32, hidden: usize) {
        let below = content_h - offset - rect.height();
        if below <= 2.0 {
            return;
        }
        let text = if hidden > 0 {
            format!("\u{25BC}  {} more below", hidden)
        } else {
            "\u{25BC}  Scroll for more".to_string()
        };
        let galley = ui.painter().layout_no_wrap(text, bold(13.0), TEXT);
        let size = galley.size() + Vec2::new(30.0, 14.0);
        let pill = Rect::from_center_size(Pos2::new(rect.center().x, rect.bottom() - size.y / 2.0 - 10.0), size);
        let resp = ui.interact(pill, Id::unique("more_below"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let p = ui.painter_at(rect);
        p.rect_filled(pill.translate(Vec2::new(0.0, 3.0)).expand(2.0), CornerRadius::same(255), Color32::from_black_alpha(110));
        p.rect_filled(pill, CornerRadius::same(255), if resp.hovered() { ACCENT_DARK } else { Color32::from_rgb(0x2b, 0x3d, 0x27) });
        p.rect_stroke(pill, CornerRadius::same(255), Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
        p.galley(pill.center() - galley.size() / 2.0, galley, TEXT);
        if resp.clicked() {
            let max = (content_h - rect.height()).max(0.0);
            self.scroll_jump = Some((offset + rect.height() * 0.8).min(max));
        }
    }

    fn quick_menu(&self, ui: &mut egui::Ui, r: &Row, actions: &mut Vec<Action>) {
        ui.label(RichText::new(&r.name).strong());
        ui.horizontal(|ui| {
            ui.label("Have");
            let mut have = r.have;
            if ui.add(egui::DragValue::new(&mut have).range(0..=r.count.saturating_mul(10).max(1))).changed() {
                actions.push(Action::SetHave(r.idx, have));
            }
            ui.label(format!("/ {}", stacks::group(r.count)));
        });
        ui.separator();
        let add = |n: u64| (r.have + n).min(r.count.max(r.have + n));
        if r.stack > 1 && ui.button(format!("+1 stack ({})", r.stack)).clicked() {
            actions.push(Action::SetHave(r.idx, add(r.stack)));
            ui.close();
        }
        if ui.button(format!("+1 shulker box ({})", r.stack * 27)).clicked() {
            actions.push(Action::SetHave(r.idx, add(r.stack * 27)));
            ui.close();
        }
        if ui.button("Have all").clicked() {
            actions.push(Action::SetHave(r.idx, r.count));
            ui.close();
        }
        if ui.button("Clear count").clicked() {
            actions.push(Action::SetHave(r.idx, 0));
            ui.close();
        }
        ui.separator();
        if ui.button(if r.done() { "Mark as not done" } else { "Mark as done" }).clicked() {
            actions.push(Action::Toggle(r.idx));
            ui.close();
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.24);
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(84.0), Sense::hover());
            ui.painter().rect_filled(icon.expand(10.0), CornerRadius::same(18), PANEL);
            self.paint_icon(ui, icon, "minecraft:chest", false);
            ui.add_space(18.0);
            ui.label(RichText::new("No list open").font(bold(22.0)).color(TEXT));
            ui.add_space(4.0);
            ui.label(
                RichText::new("Drop a .litematic or material list file here, pick a schematic on the left,\nor open a file.")
                    .color(WEAK),
            );
            ui.add_space(14.0);
            let btn = egui::Button::new(RichText::new("\u{1F4C2}  Open file\u{2026}").strong().color(Color32::WHITE))
                .fill(ACCENT_DARK)
                .min_size(Vec2::new(170.0, 36.0));
            if ui.add(btn).clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Material lists", list::EXTENSIONS).pick_file() {
                    self.open(&p);
                }
            }
            if let Some(e) = &self.load_error {
                ui.add_space(12.0);
                ui.colored_label(Color32::from_rgb(0xff, 0x8a, 0x80), e);
            }
        });
    }

    /// Developer aid: `MCML_SCREENSHOT=out.png` captures the window (or the
    /// overlay with `MCML_SHOT_OVERLAY=1`) once everything has loaded, then exits.
    fn debug_screenshot(&mut self, ctx: &egui::Context) {
        let Some(out) = std::env::var_os("MCML_SCREENSHOT") else { return };
        self.frames += 1;
        if self.frames == 2 {
            if let Ok(v) = std::env::var("MCML_VIEW") {
                self.settings.view = if v == "grid" { View::Grid } else { View::List };
            }
            if std::env::var_os("MCML_SHOT_OVERLAY").is_some() {
                self.settings.overlay_visible = true;
            }
            if std::env::var_os("MCML_SHOT_PHONE").is_some() {
                self.phone_start();
                self.phone_dialog = true;
            }
        }
        if self.frames == 40 && std::env::var_os("MCML_DEMO").is_some() && self.list.is_some() {
            self.apply(Action::Toggle(3));
            self.apply(Action::SetHave(1, 900));
            self.apply(Action::Toggle(8));
            self.apply(Action::SetHave(0, 640));
        }
        if self.frames == 90 {
            let out = PathBuf::from(out);
            ctx.send_viewport_cmd(screenshot_cmd(out));
        }
        ctx.request_repaint();
    }

    // ---------- updates ----------

    fn update_status_text(&self) -> String {
        match self.updater.status() {
            update::Status::Idle => "not checked yet".into(),
            update::Status::Checking => "checking\u{2026}".into(),
            update::Status::UpToDate => "up to date".into(),
            update::Status::Available(r) => format!("{} is available", r.version),
            update::Status::Downloading(r) => format!("downloading {}\u{2026}", r.version),
            update::Status::Ready(r, _) => format!("{} installs when you close the app", r.version),
            update::Status::Failed(e) => e,
        }
    }

    /// A slim bar above everything when a new version is ready or available.
    fn update_bar(&mut self, ui: &mut egui::Ui) {
        let status = self.updater.status();
        let (text, release) = match &status {
            update::Status::Ready(r, _) => (
                format!("\u{2B06}  Version {} is ready. It installs when you close Material List.", r.version),
                r.clone(),
            ),
            update::Status::Available(r) => (format!("\u{2B06}  Version {} of Material List is available.", r.version), r.clone()),
            _ => return,
        };
        let ctx = ui.ctx().clone();
        egui::Panel::top("update_bar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x22, 0x33, 0x1f))
                    .inner_margin(Margin::symmetric(16, 6))
                    .stroke(Stroke::new(1.0, ACCENT_DARK)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(text).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !release.page.is_empty() && ui.button("What's new").clicked() {
                            let _ = std::process::Command::new("explorer").arg(&release.page).spawn();
                        }
                        match &status {
                            update::Status::Ready(..) => {
                                if ui.button(RichText::new("Restart now").strong()).clicked() {
                                    self.save_if_needed(true);
                                    if self.updater.install(true) {
                                        self.closing_for_setup = true;
                                        ctx.send_viewport_cmd(ViewportCommand::Close);
                                    }
                                }
                            }
                            _ if self.updater.can_install() => {
                                if ui.button(RichText::new("Update").strong()).clicked() {
                                    self.updater.download_now(&ctx);
                                }
                            }
                            _ => {
                                // A portable copy: send them to the download.
                                if ui.button(RichText::new("Download").strong()).clicked() {
                                    let _ = std::process::Command::new("explorer").arg(&release.page).spawn();
                                }
                            }
                        }
                    });
                });
            });
    }

    // ---------- phone ----------

    fn phone_start(&mut self) {
        if self.phone.is_some() {
            return;
        }
        if self.settings.phone_token.is_empty() {
            self.settings.phone_token = phone::new_token();
            self.dirty_settings = true;
        }
        match phone::Server::start(&self.settings.phone_token, self.ctx.clone()) {
            Ok(server) => {
                self.phone = Some(server);
                self.phone_error = None;
                if !self.settings.phone_enabled {
                    self.settings.phone_enabled = true;
                    self.dirty_settings = true;
                }
                self.phone_published = Instant::now() - Duration::from_secs(1);
            }
            Err(e) => self.phone_error = Some(format!("Couldn't start phone access: {e:#}")),
        }
    }

    fn phone_stop(&mut self) {
        self.phone = None;
        self.phone_qr = None;
        self.settings.phone_enabled = false;
        self.dirty_settings = true;
    }

    /// Applies what the phone asked for and sends it the current state.
    fn phone_tick(&mut self, ctx: &egui::Context, after_ui: bool) {
        let Some(server) = &self.phone else { return };
        let commands = server.commands();
        let had_commands = !commands.is_empty();
        for c in commands {
            self.phone_command(c);
        }
        // Building the state is cheap, but no need to do it more than ~20×/s.
        if !had_commands && !after_ui && self.phone_published.elapsed() < Duration::from_millis(50) {
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        }
        let rows = self.rows();
        self.update_entry_stats(&rows);
        let json = self.phone_state(&rows);
        let assets = self.assets.clone();
        if let Some(server) = &mut self.phone {
            server.set_assets(assets.as_ref());
            server.publish(json);
        }
        self.phone_published = Instant::now();
        if had_commands {
            ctx.request_repaint();
        }
    }

    fn phone_command(&mut self, c: phone::Command) {
        let is_current = |list: &str| self.current.as_deref() == Some(list);
        let idx_of = |item: &str| self.list.as_ref().and_then(|l| l.entries.iter().position(|e| e.id == item));
        match c {
            phone::Command::Toggle { list, item } => {
                if let Some(idx) = idx_of(&item).filter(|_| is_current(&list)) {
                    self.apply(Action::Toggle(idx));
                }
            }
            phone::Command::SetHave { list, item, have } => {
                if let Some(idx) = idx_of(&item).filter(|_| is_current(&list)) {
                    self.apply(Action::SetHave(idx, have));
                }
            }
            phone::Command::Open { list } => {
                if self.library.get(&list).is_some() {
                    self.open_entry(&list);
                }
            }
            phone::Command::Reset { list } => {
                if is_current(&list) {
                    self.reset_progress();
                    self.toast("Progress reset from your phone");
                }
            }
            phone::Command::Overlay { on } => {
                if self.settings.overlay_visible != on {
                    self.settings.overlay_visible = on;
                    self.dirty_settings = true;
                    self.paint_while_hidden = 10;
                }
            }
        }
    }

    fn phone_state(&self, rows: &[Row]) -> String {
        let lists: Vec<serde_json::Value> = self
            .library
            .sorted()
            .into_iter()
            .map(|e| serde_json::json!({ "id": e.id, "name": e.name, "total": e.total, "remaining": e.remaining }))
            .collect();
        let items: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id, "name": r.name, "count": r.count, "stack": r.stack,
                    "have": r.have, "checked": r.checked,
                })
            })
            .collect();
        let s = &self.settings;
        serde_json::json!({
            "lists": lists,
            "current": if self.list.is_some() { self.current.clone() } else { None },
            "title": self.title(),
            "items": items,
            "overlay": s.overlay_visible,
            "hotkey": s.hotkey,
            "textures": self.assets.is_some(),
            "prefs": {
                "count_down": s.count_down,
                "show_stacks": s.show_stacks,
                "show_shulkers": s.show_shulkers,
                "show_double_chests": s.show_double_chests,
            },
        })
        .to_string()
    }

    /// The "Use it on your phone" window: on/off, QR code and address.
    fn phone_window(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.phone_firewall {
            if let Ok(res) = rx.try_recv() {
                self.phone_firewall = None;
                match res {
                    Ok(()) => self.toast("Windows Firewall now lets your phone connect"),
                    Err(e) => self.phone_error = Some(e),
                }
            }
        }
        let url = self.phone.as_mut().and_then(|s| s.url());
        if let Some(url) = &url {
            if self.phone_qr.as_ref().is_none_or(|(u, _)| u != url) {
                self.phone_qr = phone::qr_image(url, 6)
                    .map(|img| (url.clone(), ctx.load_texture("phone_qr", img, TextureOptions::NEAREST)));
            }
        }
        let connected = self.phone.as_ref().is_some_and(|s| s.phone_connected());
        let mut close = false;
        let mut turn_on = false;
        let mut turn_off = false;
        let mut firewall = false;
        let modal = egui::Modal::new(Id::unique("phone_modal")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new("Use it on your phone").font(bold(19.0)).color(TEXT));
            ui.label(
                RichText::new("Check items off on your phone while you play. It syncs with this PC both ways. Works on iPhone and Android, nothing to install.")
                    .color(WEAK),
            );
            ui.add_space(10.0);
            if self.phone.is_none() {
                ui.label("Phone access is off.");
                ui.add_space(6.0);
                if ui.add(egui::Button::new(RichText::new("Turn on phone access").strong()).min_size(Vec2::new(200.0, 34.0))).clicked() {
                    turn_on = true;
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("If Windows asks whether to allow Material List on your network, click Allow.")
                        .size(12.0)
                        .color(WEAK),
                );
            } else {
                ui.horizontal_top(|ui| {
                    match &self.phone_qr {
                        Some((_, tex)) => {
                            ui.add(egui::Image::new((tex.id(), Vec2::splat(190.0))).corner_radius(CornerRadius::same(8)));
                        }
                        None => {
                            ui.allocate_exact_size(Vec2::splat(190.0), Sense::hover());
                        }
                    }
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.label(RichText::new("1.  Connect your phone to the same Wi-Fi as this PC.").color(TEXT));
                        ui.label(RichText::new("2.  Point your phone's camera at the code and tap the link. Or type this into the phone's browser:").color(TEXT));
                        match &url {
                            Some(u) => {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(u).monospace().size(14.0).color(ACCENT));
                                    if ui.small_button("Copy").clicked() {
                                        ui.ctx().copy_text(u.clone());
                                        self.toast = Some(("Address copied".into(), Instant::now()));
                                    }
                                });
                            }
                            None => {
                                ui.colored_label(
                                    Color32::from_rgb(0xff, 0x8a, 0x80),
                                    "This PC doesn't seem to be connected to a network.",
                                );
                            }
                        }
                        ui.label(RichText::new("3.  Tip: on the phone, use \u{201C}Add to Home Screen\u{201D} to open it like an app.").color(TEXT));
                        ui.add_space(4.0);
                        if connected {
                            ui.label(RichText::new("\u{25CF}  Phone connected").color(ACCENT).strong());
                        } else {
                            ui.label(RichText::new("\u{25CB}  Waiting for a phone\u{2026}").color(WEAK));
                        }
                    });
                });
                ui.add_space(8.0);
                egui::CollapsingHeader::new(RichText::new("Phone can't connect?").color(TEXT)).id_salt("phone_help").show(ui, |ui| {
                    for tip in [
                        "Make sure the phone is on the same Wi-Fi as the PC (not mobile data, not a guest network).",
                        "Windows Firewall may be blocking it. Click the button below and allow it (needs admin).",
                        "Some Wi-Fi routers keep devices apart (\u{201C}AP isolation\u{201D}); the PC on a cable works fine with that turned off.",
                        "Material List must stay open on the PC. Minimized is fine.",
                    ] {
                        ui.label(RichText::new(format!("\u{2022}  {tip}")).size(12.5).color(WEAK));
                    }
                    ui.add_space(4.0);
                    let busy = self.phone_firewall.is_some();
                    let label = if busy { "Waiting for Windows\u{2026}" } else { "Allow through Windows Firewall\u{2026}" };
                    if ui.add_enabled(!busy && cfg!(windows), egui::Button::new(label)).clicked() {
                        firewall = true;
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Phone access stays on the next time you open the app, with the same address.")
                        .size(12.0)
                        .color(WEAK),
                );
            }
            if let Some(e) = &self.phone_error {
                ui.add_space(4.0);
                ui.colored_label(Color32::from_rgb(0xff, 0x8a, 0x80), e);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
                if self.phone.is_some() && ui.button("Turn off phone access").clicked() {
                    turn_off = true;
                }
            });
        });
        if turn_on {
            self.phone_start();
        }
        if turn_off {
            self.phone_stop();
        }
        if firewall {
            let port = self.phone.as_ref().map(|s| s.port).unwrap_or(phone::PORT);
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                #[cfg(windows)]
                let res = phone::allow_through_firewall(port).map_err(|e| format!("{e:#}"));
                #[cfg(not(windows))]
                let res: Result<(), String> = { let _ = port; Ok(()) };
                let _ = tx.send(res);
                ctx.request_repaint();
            });
            self.phone_error = None;
            self.phone_firewall = Some(rx);
        }
        if close || modal.should_close() {
            self.phone_dialog = false;
        }
        if connected || self.phone.is_some() {
            // Keep "Phone connected" current while the window is open.
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    // ---------- overlay ----------

    fn overlay(&mut self, ctx: &egui::Context, rows: &[Row]) {
        if !self.settings.overlay_visible || self.list.is_none() {
            self.overlay_spawn_pos = None;
            return;
        }
        let spawn = *self.overlay_spawn_pos.get_or_insert_with(|| {
            self.settings
                .overlay_pos
                .map(|p| Pos2::new(p[0], p[1]))
                .unwrap_or(Pos2::new(40.0, 120.0))
        });
        let builder = ViewportBuilder::default()
            .with_title("Material list overlay")
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_inner_size([OVERLAY_WIDTH, self.overlay_height])
            .with_position(spawn)
            .with_mouse_passthrough(self.settings.overlay_click_through);

        let mut new_pos = None;
        let mut close = false;
        let mut measured = None;
        ctx.clone().show_viewport_immediate(ViewportId::from_hash_of("overlay"), builder, |ui, _class| {
            let ctx = ui.ctx().clone();
            if ctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            let card = self.overlay_card(ui, rows);
            measured = Some(card.rect.height());
            let drag = ui.interact(card.rect, Id::unique("overlay_drag"), Sense::click_and_drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
                new_pos = Some(r.min);
            }
        });
        // Grow or shrink the window to fit the card exactly.
        if let Some(h) = measured {
            let h = h.ceil() + 1.0;
            if (h - self.overlay_height).abs() > 0.5 {
                self.overlay_height = h;
                ctx.request_repaint();
            }
        }
        if close {
            self.settings.overlay_visible = false;
            self.dirty_settings = true;
        }
        if let Some(p) = new_pos {
            let arr = [p.x, p.y];
            if self.settings.overlay_pos != Some(arr) {
                self.settings.overlay_pos = Some(arr);
                self.dirty_settings = true;
            }
        }
    }

    /// The overlay content: remaining items with icons, counts and totals.
    fn overlay_card(&mut self, ui: &mut egui::Ui, rows: &[Row]) -> egui::Response {
        let mut remaining: Vec<&Row> = rows.iter().filter(|r| !r.done()).collect();
        remaining.sort_by(|a, b| b.remaining().cmp(&a.remaining()));
        let shown = remaining.len().min(self.settings.overlay_max_items);
        let extra = remaining.len() - shown;
        let t = Self::totals(rows);
        let name = self.title();
        let opacity = self.settings.overlay_opacity;
        let frame = egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(0x12, 0x14, 0x17, (opacity * 255.0) as u8))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x6c, 0xc3, 0x49, 90)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10));
        frame
            .show(ui, |ui| {
                ui.set_width(OVERLAY_WIDTH - 22.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let frac = if t.items == 0 { 0.0 } else { 1.0 - t.remaining as f32 / t.items as f32 };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).font(bold(13.5)).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{:.0}%", frac * 100.0)).font(bold(13.5)).color(ACCENT));
                    });
                });
                let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(2), BORDER);
                ui.painter().rect_filled(
                    Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())),
                    CornerRadius::same(2),
                    ACCENT,
                );
                ui.add_space(6.0);
                if remaining.is_empty() {
                    ui.label(RichText::new("Everything gathered! \u{2714}").color(ACCENT).size(13.0));
                }
                for r in remaining.iter().take(shown) {
                    let n = r.remaining();
                    // Second line only when it adds something (stacks, or unstackable).
                    let sub = if r.stack == 1 && n > 1 {
                        Some("unstackable".to_string())
                    } else if r.stack > 1 && n >= r.stack {
                        let mut s = stacks::stacks_text(n, r.stack);
                        let sh = stacks::shulkers(n, r.stack);
                        if sh >= 0.1 {
                            s.push_str(&format!("  \u{b7}  {} shulker", stacks::fmt_boxes(sh)));
                        }
                        Some(s)
                    } else {
                        None
                    };
                    let h = if sub.is_some() { 32.0 } else { 24.0 };
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
                    let icon = if sub.is_some() { 28.0 } else { 22.0 };
                    let icon_rect = Rect::from_min_size(
                        Pos2::new(rect.left() + (28.0 - icon) / 2.0, rect.center().y - icon / 2.0),
                        Vec2::splat(icon),
                    );
                    self.paint_icon(ui, icon_rect, &r.id, false);
                    let p = ui.painter();
                    let tx = rect.left() + 36.0;
                    let top = if sub.is_some() { rect.top() } else { rect.center().y - 9.0 };
                    let count = p.layout_no_wrap(stacks::group(n), bold(13.0), Color32::WHITE);
                    let cw = count.size().x;
                    p.galley(Pos2::new(tx, top), count, Color32::WHITE);
                    p.text(Pos2::new(tx + cw + 6.0, top), Align2::LEFT_TOP, &r.name, FontId::proportional(13.0), TEXT);
                    if let Some(sub) = sub {
                        p.text(Pos2::new(tx, rect.top() + 17.0), Align2::LEFT_TOP, sub, FontId::proportional(11.0), WEAK);
                    }
                }
                if extra > 0 {
                    ui.label(RichText::new(format!("+ {extra} more")).size(11.0).color(WEAK));
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "{} left  \u{b7}  {} stacks  \u{b7}  {} shulkers",
                        stacks::group(t.remaining),
                        stacks::group(t.remaining_slots),
                        stacks::fmt_boxes(t.remaining_shulkers)
                    ))
                    .size(11.0)
                    .color(WEAK),
                );
            })
            .response
    }
}

const OVERLAY_WIDTH: f32 = 300.0;

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut toggled = false;
        while let Ok(e) = self.hotkey_rx.try_recv() {
            if Some(e.id) == self.hotkey.map(|h| h.id()) && e.state == HotKeyState::Pressed {
                toggled = true;
            }
        }
        if toggled {
            self.settings.overlay_visible = !self.settings.overlay_visible;
            self.dirty_settings = true;
            self.paint_while_hidden = 10;
        }
        // Keep running UI passes for a few frames even if the main window is
        // minimized, so the overlay can appear, load icons and size itself.
        if self.paint_while_hidden > 0 {
            self.paint_while_hidden -= 1;
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
        // Files sent from a second launch (double-clicked file, "Open with").
        // Handled here (not in `ui`) so it also works while minimized.
        let mut incoming = Vec::new();
        if let Some(rx) = &self.ipc_rx {
            while let Ok(msg) = rx.try_recv() {
                incoming.push(msg);
            }
        }
        for msg in incoming {
            if msg.trim() == "::quit::" {
                // setup.exe is updating the app: save everything and close.
                self.closing_for_setup = true;
                self.save_if_needed(true);
                ctx.send_viewport_cmd(ViewportCommand::Close);
                continue;
            }
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            let p = PathBuf::from(msg.trim());
            if !msg.trim().is_empty() && p.exists() {
                self.open(&p);
            }
        }
        self.updater.tick(ctx, self.settings.auto_update);
        // Runs even while the window is minimized, so the phone works while you play.
        self.phone_tick(ctx, false);
        self.save_if_needed(false);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.icon_budget = 24;
        self.debug_screenshot(&ctx);
        self.poll_assets(&ctx);
        if self.last_scan.elapsed() > Duration::from_secs(3) {
            self.scan_schematics();
        }

        // Drag and drop.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.into_iter().find(|p| list::is_supported(p)) {
            self.open(&p);
        }
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

        self.track_window(&ctx);
        let all_rows = self.rows();
        self.update_entry_stats(&all_rows);
        let rows = self.filtered(self.rows());
        let mut actions = Vec::new();

        self.update_bar(ui);

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(230.0)
            .size_range(180.0..=420.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| self.sidebar(ui));

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin { left: 16, right: 16, top: 12, bottom: 10 }))
            .show(ui, |ui| self.header(ui, &all_rows));

        if self.list.is_some() {
            egui::Panel::bottom("totals")
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .inner_margin(Margin { left: 16, right: 16, top: 6, bottom: 6 })
                        .stroke(Stroke::new(1.0, BORDER)),
                )
                .show(ui, |ui| self.totals_bar(ui, &all_rows));
        }

        egui::CentralPanel::default_margins()
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin { left: 16, right: 12, top: 4, bottom: 8 }))
            .show(ui, |ui| {
                if self.list.is_none() {
                    self.empty_state(ui);
                    return;
                }
                if let Some(e) = &self.assets_error {
                    ui.colored_label(Color32::from_rgb(0xff, 0xb7, 0x4d), format!("Textures unavailable: {e}"));
                }
                if rows.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        let msg = if all_rows.iter().all(|r| r.done()) && !all_rows.is_empty() {
                            "Everything is gathered! 🎉"
                        } else {
                            "No items match."
                        };
                        ui.label(RichText::new(msg).size(16.0).color(WEAK));
                    });
                    return;
                }
                match self.settings.view {
                    View::List => self.list_view(ui, &rows, &mut actions),
                    View::Grid => self.grid_view(ui, &rows, &mut actions),
                }
            });

        for a in actions {
            self.apply(a);
        }

        // Reset confirmation.
        if self.confirm_reset {
            let modal = egui::Modal::new(Id::unique("reset_modal")).show(&ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new("Reset progress?").size(16.0).strong());
                ui.label("This clears every checkmark and count for this list.");
                ui.add_space(8.0);
                let mut result = None;
                ui.horizontal(|ui| {
                    if ui.button("Reset").clicked() {
                        result = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        result = Some(false);
                    }
                });
                result
            });
            match modal.inner {
                Some(true) => {
                    self.reset_progress();
                    self.confirm_reset = false;
                }
                Some(false) => self.confirm_reset = false,
                None if modal.should_close() => self.confirm_reset = false,
                None => {}
            }
        }

        // Remove-from-library confirmation.
        if let Some(id) = self.confirm_remove.clone() {
            let name = self.library.get(&id).map(|e| e.name.clone()).unwrap_or_default();
            let modal = egui::Modal::new(Id::unique("remove_modal")).show(&ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(format!("Remove \u{201C}{name}\u{201D}?")).size(16.0).strong());
                ui.label("It is removed from your library together with its progress. The original file is not touched.");
                ui.add_space(8.0);
                let mut result = None;
                ui.horizontal(|ui| {
                    if ui.button("Remove").clicked() {
                        result = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        result = Some(false);
                    }
                });
                result
            });
            let close = match modal.inner {
                Some(true) => {
                    self.library.remove(&id, &mut self.progress);
                    if self.current.as_deref() == Some(id.as_str()) {
                        self.current = None;
                        self.list = None;
                    }
                    self.dirty_library = true;
                    self.dirty_progress = true;
                    true
                }
                Some(false) => true,
                None => modal.should_close(),
            };
            if close {
                self.confirm_remove = None;
            }
        }

        // Drop hint.
        if hovering_files {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
            painter.rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(170));
            painter.rect_stroke(screen.shrink(12.0), CornerRadius::same(12), Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
            painter.text(screen.center(), Align2::CENTER_CENTER, "Drop to open", FontId::proportional(24.0), TEXT);
        }

        // Toast.
        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(3) {
                egui::Area::new(Id::unique("toast"))
                    .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -70.0))
                    .order(egui::Order::Foreground)
                    .show(&ctx, |ui| {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(0x2b, 0x30, 0x37))
                            .stroke(Stroke::new(1.0, ACCENT_DARK))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(14, 8))
                            .show(ui, |ui| ui.label(RichText::new(msg).color(TEXT)));
                    });
                ctx.request_repaint_after(Duration::from_millis(250));
            } else {
                self.toast = None;
            }
        }

        if self.phone_dialog {
            self.phone_window(&ctx);
        }
        // Changes made on the PC this frame go to the phone straight away.
        self.phone_tick(&ctx, true);

        let all_rows = self.rows();
        self.overlay(&ctx, &all_rows);
        if std::env::var_os("MCML_SHOT_OVERLAY").is_some() && std::env::var_os("MCML_SCREENSHOT").is_some() {
            // Separate windows can not be screenshotted, so preview the card here.
            egui::Area::new(Id::unique("overlay_preview"))
                .fixed_pos(Pos2::new(700.0, 110.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    self.overlay_card(ui, &all_rows);
                });
        }
        ctx.request_repaint_after(Duration::from_secs(3));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent so the overlay window's rounded corners show the game behind it.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_if_needed(true);
        // A downloaded update installs now, while nobody is using the app.
        if !self.closing_for_setup {
            self.updater.install(false);
        }
    }
}

struct TextColor;
impl TextColor {
    fn text() -> Color32 {
        TEXT
    }
}

fn screenshot_cmd(out: PathBuf) -> ViewportCommand {
    ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let [w, h] = img.size;
        let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
        if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
            let _ = buf.save(&out);
        }
        std::process::exit(0);
    }))
}

/// A soft shadow under the toolbar while rows are scrolled up under it.
/// (Nothing at the bottom edge: a half-visible row there shows that the
/// list goes on.)
fn scroll_edge_shadow(ui: &egui::Ui, rect: Rect, offset: f32) {
    if offset <= 0.5 {
        return;
    }
    let painter = ui.painter_at(rect);
    let mut mesh = egui::Mesh::default();
    let r = Rect::from_min_size(rect.left_top(), Vec2::new(rect.width(), 12.0));
    let dark = Color32::from_black_alpha(120);
    let clear = Color32::TRANSPARENT;
    mesh.colored_vertex(r.left_top(), dark);
    mesh.colored_vertex(r.right_top(), dark);
    mesh.colored_vertex(r.right_bottom(), clear);
    mesh.colored_vertex(r.left_bottom(), clear);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A small all-caps heading for sidebar sections.
fn section_title(ui: &mut egui::Ui, text: &str, count: Option<usize>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).size(11.5).strong().color(WEAK).extra_letter_spacing(0.8));
        if let Some(n) = count {
            ui.label(RichText::new(n.to_string()).size(11.5).color(Color32::from_rgb(0x6f, 0x76, 0x80)));
        }
    });
    ui.add_space(2.0);
}

/// A framed toolbar button that shows when it is switched on.
fn toolbar_button(label: &str, on: bool) -> egui::Button<'static> {
    let text = RichText::new(label.to_string()).color(if on { Color32::WHITE } else { TEXT });
    let mut b = egui::Button::new(text).min_size(Vec2::new(0.0, 30.0));
    if on {
        b = b.fill(ACCENT_DARK).stroke(Stroke::new(1.0, ACCENT));
    }
    b
}

/// "123 stacks" in the totals bar: the number stands out, the label doesn't.
fn stat(ui: &mut egui::Ui, value: &str, label: &str) {
    ui.label(RichText::new(value).font(bold(14.0)).color(TEXT));
    ui.label(RichText::new(label).size(12.5).color(WEAK));
    ui.add_space(14.0);
}

fn paint_check(p: &egui::Painter, rect: Rect, on: bool) {
    if on {
        p.rect_filled(rect, CornerRadius::same(5), ACCENT);
        let a = rect.lerp_inside(Vec2::new(0.24, 0.52));
        let b = rect.lerp_inside(Vec2::new(0.43, 0.72));
        let c = rect.lerp_inside(Vec2::new(0.78, 0.30));
        let s = Stroke::new(rect.width() * 0.13, Color32::from_rgb(0x10, 0x20, 0x0c));
        p.line_segment([a, b], s);
        p.line_segment([b, c], s);
    } else {
        p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.5, Color32::from_rgb(0x5a, 0x61, 0x6b)), egui::StrokeKind::Inside);
    }
}

/// Joined buttons like a segmented switch: [ List | Grid ].
fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], dirty: &mut bool) {
    // Laid out right to left in the header, so add them in reverse.
    egui::Frame::new()
        .fill(Color32::from_rgb(0x12, 0x14, 0x17))
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // In a right-to-left row the first button added ends up rightmost.
            let rtl = ui.layout().prefer_right_to_left();
            let ordered: Vec<&(T, &str)> = if rtl { options.iter().rev().collect() } else { options.iter().collect() };
            for (v, label) in ordered {
                let on = *value == *v;
                let text = RichText::new(*label).color(if on { Color32::WHITE } else { WEAK });
                let b = egui::Button::new(text)
                    .fill(if on { ACCENT_DARK } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .min_size(Vec2::new(70.0, 26.0));
                if ui.add(b).clicked() && !on {
                    *value = *v;
                    *dirty = true;
                }
            }
        });
}

fn walk_dir(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_dir(&p, depth + 1, out);
        } else if list::is_supported(&p) {
            out.push(p);
        }
    }
}

pub fn parse_hotkey(s: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut code = None;
    for part in s.split('+').map(str::trim) {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" => mods |= Modifiers::ALT,
            k => {
                code = Some(match k {
                    "f1" => Code::F1,
                    "f2" => Code::F2,
                    "f3" => Code::F3,
                    "f4" => Code::F4,
                    "f5" => Code::F5,
                    "f6" => Code::F6,
                    "f7" => Code::F7,
                    "f8" => Code::F8,
                    "f9" => Code::F9,
                    "f10" => Code::F10,
                    "f11" => Code::F11,
                    "f12" => Code::F12,
                    "l" => Code::KeyL,
                    "m" => Code::KeyM,
                    "o" => Code::KeyO,
                    _ => return None,
                })
            }
        }
    }
    Some(HotKey::new(if mods.is_empty() { None } else { Some(mods) }, code?))
}

/// Segoe UI for a native Windows look, plus fallbacks for symbols and CJK names.
fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::Path::new("C:\\Windows\\Fonts");
    let mut load = |key: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts.font_data.insert(key.to_string(), Arc::new(egui::FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let regular = load("segoe", "segoeui.ttf");
    let bold = load("segoe_bold", "segoeuib.ttf");
    let symbols = load("symbols", "seguisym.ttf");
    let cjk = load("cjk", "msyh.ttc");
    let defaults = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let mut fallbacks: Vec<String> = Vec::new();
    if symbols {
        fallbacks.push("symbols".into());
    }
    if cjk {
        fallbacks.push("cjk".into());
    }
    let mut prop: Vec<String> = Vec::new();
    if regular {
        prop.push("segoe".into());
    }
    prop.extend(defaults.iter().cloned());
    prop.extend(fallbacks.iter().cloned());
    let mut bold_family: Vec<String> = Vec::new();
    if bold {
        bold_family.push("segoe_bold".into());
    }
    bold_family.extend(prop.iter().cloned());
    fonts.families.insert(egui::FontFamily::Proportional, prop);
    fonts.families.insert(egui::FontFamily::Name("bold".into()), bold_family);
    if let Some(mono) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        mono.extend(fallbacks);
    }
    ctx.set_fonts(fonts);
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn setup_style(ctx: &egui::Context) {
    setup_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.extreme_bg_color = Color32::from_rgb(0x12, 0x14, 0x17);
        v.faint_bg_color = ROW;
        v.override_text_color = None;
        v.selection.bg_fill = ACCENT_DARK;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.bg_fill = Color32::from_rgb(0x2b, 0x30, 0x37);
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2b, 0x30, 0x37);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.hovered.bg_fill = Color32::from_rgb(0x35, 0x3b, 0x44);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x35, 0x3b, 0x44);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DARK);
        v.widgets.active.bg_fill = ACCENT_DARK;
        v.widgets.active.weak_bg_fill = ACCENT_DARK;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(6);
        }
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        // Scroll bars that are always there when a list is longer than the
        // window (the default ones hide until you hover them).
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = 8.0;
        scroll.bar_inner_margin = 6.0;
        scroll.handle_min_length = 24.0;
        // Only a hint of fading at the edges, so half-visible rows stay visible.
        scroll.fade.strength = 0.25;
        scroll.fade.size = 12.0;
        style.spacing.scroll = scroll;
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.interact_size.y = 26.0;
        use egui::TextStyle::*;
        style.text_styles.insert(Body, FontId::proportional(14.0));
        style.text_styles.insert(Button, FontId::proportional(14.0));
        style.text_styles.insert(Small, FontId::proportional(11.5));
        style.text_styles.insert(Heading, FontId::proportional(20.0));
    });
}
