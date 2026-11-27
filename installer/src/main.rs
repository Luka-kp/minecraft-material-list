//! Material List setup: installs the app for the current user (no admin needed),
//! adds shortcuts, an "Installed apps" entry and an "Open with" entry for .litematic.
//!
//! CLI for scripted use: `setup.exe --silent [--dir <folder>] [--no-register]`
//! Used by the app's auto-update: `setup.exe --update [--dir <folder>] [--no-register] [--launch]`
//! (no window; keeps the shortcuts and "Open with" choice the user already has).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, Vec2};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const APP_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app.exe.deflate"));
const ICON_ICO: &[u8] = include_bytes!("../../assets/icon.ico");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const EXE_NAME: &str = "Material List.exe";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MaterialList";
const PROG_ID: &str = "MaterialList.litematic";

const BG: Color32 = Color32::from_rgb(0x17, 0x19, 0x1d);
const PANEL: Color32 = Color32::from_rgb(0x1e, 0x21, 0x26);
const TEXT: Color32 = Color32::from_rgb(0xe8, 0xea, 0xed);
const WEAK: Color32 = Color32::from_rgb(0x9a, 0xa1, 0xab);
const ACCENT: Color32 = Color32::from_rgb(0x6c, 0xc3, 0x49);
const ACCENT_DARK: Color32 = Color32::from_rgb(0x3c, 0x85, 0x27);
const ERROR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x80);

#[derive(Clone)]
struct Options {
    dir: PathBuf,
    desktop: bool,
    start_menu: bool,
    open_with: bool,
    launch: bool,
    register: bool,
}

fn default_dir() -> PathBuf {
    existing_install()
        .unwrap_or_else(|| dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(r"C:\")).join("Programs").join("Material List"))
}

fn existing_install() -> Option<PathBuf> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL_KEY)
        .ok()?
        .get_value::<String, _>("InstallLocation")
        .ok()
        .map(PathBuf::from)
}

// ---------------------------------------------------------------- install

fn install(o: &Options) -> Result<PathBuf> {
    std::fs::create_dir_all(&o.dir).with_context(|| format!("creating {}", o.dir.display()))?;
    let exe = o.dir.join(EXE_NAME);

    let mut bytes = Vec::with_capacity(APP_EXE.len() * 3);
    flate2::read::DeflateDecoder::new(APP_EXE).read_to_end(&mut bytes).context("unpacking the app")?;
    let tmp = o.dir.join(format!("{EXE_NAME}.new"));
    std::fs::write(&tmp, &bytes).with_context(|| format!("writing {}", tmp.display()))?;

    // If an older version is running, ask it to close, then retry for a few seconds.
    let mut replaced = std::fs::rename(&tmp, &exe);
    if replaced.is_err() {
        ask_running_app_to_quit();
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(200));
            replaced = std::fs::rename(&tmp, &exe);
            if replaced.is_ok() {
                break;
            }
        }
    }
    if replaced.is_err() {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("Material List is still running. Close it and try again.");
    }

    if o.register {
        let start_menu = dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Material List.lnk"));
        let desktop = dirs::desktop_dir().map(|d| d.join("Material List.lnk"));
        for (wanted, lnk) in [(o.start_menu, start_menu), (o.desktop, desktop)] {
            let Some(lnk) = lnk else { continue };
            if wanted {
                make_shortcut(&exe, &o.dir, &lnk)?;
            } else {
                let _ = std::fs::remove_file(&lnk);
            }
        }
        register(&exe, &o.dir, o.open_with, bytes.len())?;
    }
    Ok(exe)
}

fn make_shortcut(exe: &Path, dir: &Path, lnk: &Path) -> Result<()> {
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut sl = mslnk::ShellLink::new(exe).context("creating shortcut")?;
    sl.set_working_dir(Some(dir.display().to_string()));
    sl.set_icon_location(Some(exe.display().to_string()));
    sl.set_name(Some("Material List".to_string()));
    sl.create_lnk(lnk).with_context(|| format!("writing {}", lnk.display()))?;
    Ok(())
}

fn register(exe: &Path, dir: &Path, open_with: bool, size: usize) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (k, _) = hkcu.create_subkey(UNINSTALL_KEY).context("writing the uninstall entry")?;
    let exe_s = exe.display().to_string();
    k.set_value("DisplayName", &"Material List")?;
    k.set_value("DisplayVersion", &VERSION)?;
    k.set_value("Publisher", &"Material List")?;
    k.set_value("DisplayIcon", &format!("\"{exe_s}\",0"))?;
    k.set_value("InstallLocation", &dir.display().to_string())?;
    k.set_value("UninstallString", &format!("\"{exe_s}\" --uninstall"))?;
    k.set_value("QuietUninstallString", &format!("\"{exe_s}\" --uninstall --quiet"))?;
    k.set_value("EstimatedSize", &((size / 1024) as u32))?;
    k.set_value("NoModify", &1u32)?;
    k.set_value("NoRepair", &1u32)?;

    let progid = format!(r"Software\Classes\{PROG_ID}");
    if open_with {
        let (p, _) = hkcu.create_subkey(&progid)?;
        p.set_value("", &"Litematica schematic")?;
        let (icon, _) = hkcu.create_subkey(format!(r"{progid}\DefaultIcon"))?;
        icon.set_value("", &format!("\"{exe_s}\",0"))?;
        let (cmd, _) = hkcu.create_subkey(format!(r"{progid}\shell\open\command"))?;
        cmd.set_value("", &format!("\"{exe_s}\" \"%1\""))?;
        // Listed under "Open with" without taking over the default program.
        let (ow, _) = hkcu.create_subkey(r"Software\Classes\.litematic\OpenWithProgids")?;
        ow.set_value(PROG_ID, &"")?;
    } else {
        let _ = hkcu.delete_subkey_all(&progid);
        if let Ok(ow) = hkcu.open_subkey_with_flags(r"Software\Classes\.litematic\OpenWithProgids", winreg::enums::KEY_ALL_ACCESS) {
            let _ = ow.delete_value(PROG_ID);
        }
    }
    Ok(())
}

/// The app listens on a local port (single instance); ask it to save and close.
fn ask_running_app_to_quit() {
    if let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], 47_653).into(), Duration::from_millis(400)) {
        let _ = s.write_all(b"MCML-OPEN\n::quit::");
        let _ = s.shutdown(std::net::Shutdown::Write);
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut reply = String::new();
        let _ = s.read_to_string(&mut reply);
    }
}

fn launch(exe: &Path) {
    let _ = std::process::Command::new(exe).current_dir(exe.parent().unwrap_or(Path::new("."))).spawn();
}

// ---------------------------------------------------------------- UI

enum Stage {
    Ready,
    Done(PathBuf),
    Failed(String),
}

struct Setup {
    opts: Options,
    updating: bool,
    stage: Stage,
    logo: Option<egui::TextureHandle>,
    frames: u32,
}

impl Setup {
    fn logo(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.logo.is_none() {
            let img = image::load_from_memory(ICON_ICO).ok()?.to_rgba8();
            let (w, h) = img.dimensions();
            let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
            self.logo = Some(ctx.load_texture("logo", color, egui::TextureOptions::LINEAR));
        }
        self.logo.as_ref().map(|t| t.id())
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let logo = self.logo(&ctx);
        // Developer aid: MCML_SCREENSHOT=out.png captures this window and exits.
        if let Some(out) = std::env::var_os("MCML_SCREENSHOT") {
            self.frames += 1;
            ctx.request_repaint();
            if self.frames == 30 {
                let out = PathBuf::from(out);
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let px: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, px) {
                        let _ = buf.save(&out);
                    }
                    std::process::exit(0);
                })));
            }
        }
        egui::CentralPanel::default_margins()
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(24)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(t) = logo {
                        ui.add(egui::Image::new((t, Vec2::splat(56.0))));
                    }
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Material List").font(bold(24.0)).color(TEXT));
                        let what = if self.updating { "Update to version" } else { "Version" };
                        ui.label(RichText::new(format!("{what} {VERSION}")).size(13.0).color(WEAK));
                    });
                });
                ui.add_space(18.0);

                match &self.stage {
                    Stage::Ready | Stage::Failed(_) => {
                        egui::Frame::new()
                            .fill(PANEL)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new("Install location").strong().color(TEXT));
                                ui.horizontal(|ui| {
                                    let mut s = self.opts.dir.display().to_string();
                                    let w = ui.available_width() - 90.0;
                                    if ui.add(egui::TextEdit::singleline(&mut s).desired_width(w)).changed() {
                                        self.opts.dir = PathBuf::from(s);
                                    }
                                    if ui.button("Browse\u{2026}").clicked() {
                                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                            self.opts.dir = p.join("Material List");
                                        }
                                    }
                                });
                                ui.add_space(10.0);
                                ui.checkbox(&mut self.opts.start_menu, "Start menu shortcut");
                                ui.checkbox(&mut self.opts.desktop, "Desktop shortcut");
                                ui.checkbox(&mut self.opts.open_with, "Add to \u{201C}Open with\u{201D} for .litematic files");
                                ui.checkbox(&mut self.opts.launch, "Start Material List when done");
                            });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Installs for your user only \u{2014} no administrator rights needed. Your library and progress are kept.")
                                .size(12.0)
                                .color(WEAK),
                        );
                        if let Stage::Failed(e) = &self.stage {
                            ui.add_space(6.0);
                            ui.colored_label(ERROR, e);
                        }
                        ui.with_layout(Layout::bottom_up(Align::RIGHT), |ui| {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let label = if self.updating { "Update" } else { "Install" };
                                    let btn = egui::Button::new(RichText::new(label).font(bold(15.0)).color(Color32::WHITE))
                                        .fill(ACCENT_DARK)
                                        .min_size(Vec2::new(120.0, 36.0));
                                    if ui.add(btn).clicked() {
                                        self.stage = match install(&self.opts) {
                                            Ok(exe) => {
                                                if self.opts.launch {
                                                    launch(&exe);
                                                }
                                                Stage::Done(exe)
                                            }
                                            Err(e) => Stage::Failed(format!("{e:#}")),
                                        };
                                    }
                                    if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 36.0))).clicked() {
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                });
                            });
                        });
                    }
                    Stage::Done(exe) => {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("\u{2714}").size(44.0).color(ACCENT));
                            let msg = if self.updating { "Material List is updated." } else { "Material List is installed." };
                            ui.label(RichText::new(msg).font(bold(18.0)).color(TEXT));
                            ui.add_space(4.0);
                            ui.label(RichText::new(exe.display().to_string()).size(12.0).color(WEAK));
                            ui.label(
                                RichText::new("Find it in the Start menu. Uninstall any time from Settings \u{2192} Apps.")
                                    .size(12.0)
                                    .color(WEAK),
                            );
                        });
                        let exe = exe.clone();
                        ui.with_layout(Layout::bottom_up(Align::RIGHT), |ui| {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::Button::new("Close").min_size(Vec2::new(90.0, 36.0))).clicked() {
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                    if !self.opts.launch {
                                        let btn = egui::Button::new(RichText::new("Open Material List").color(Color32::WHITE))
                                            .fill(ACCENT_DARK)
                                            .min_size(Vec2::new(150.0, 36.0));
                                        if ui.add(btn).clicked() {
                                            launch(&exe);
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                        }
                                    }
                                });
                            });
                        });
                    }
                }
            });
    }
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = Path::new(r"C:\Windows\Fonts");
    let mut prop = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let mut bold_family = prop.clone();
    if let Ok(b) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(b)));
        prop.insert(0, "segoe".into());
        bold_family.insert(0, "segoe".into());
    }
    if let Ok(b) = std::fs::read(dir.join("segoeuib.ttf")) {
        fonts.font_data.insert("segoe_bold".into(), Arc::new(egui::FontData::from_owned(b)));
        bold_family.insert(0, "segoe_bold".into());
    }
    if let Ok(b) = std::fs::read(dir.join("seguisym.ttf")) {
        fonts.font_data.insert("symbols".into(), Arc::new(egui::FontData::from_owned(b)));
        prop.push("symbols".into());
        bold_family.push("symbols".into());
    }
    fonts.families.insert(egui::FontFamily::Proportional, prop);
    fonts.families.insert(egui::FontFamily::Name("bold".into()), bold_family);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        v.panel_fill = BG;
        v.selection.bg_fill = ACCENT_DARK;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x2b, 0x30, 0x37);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x35, 0x3b, 0x44);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DARK);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
            w.corner_radius = CornerRadius::same(6);
        }
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.interact_size.y = 26.0;
        style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    });
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let dir_arg = args.iter().position(|a| a == "--dir").and_then(|i| args.get(i + 1)).map(PathBuf::from);

    let mut opts = Options {
        dir: dir_arg.unwrap_or_else(default_dir),
        desktop: true,
        start_menu: true,
        open_with: true,
        launch: true,
        register: !flag("--no-register"),
    };

    // Developer check: write a shortcut somewhere harmless.
    if let Some(i) = args.iter().position(|a| a == "--test-shortcut") {
        let lnk = PathBuf::from(&args[i + 1]);
        let target = PathBuf::from(&args[i + 2]);
        make_shortcut(&target, target.parent().unwrap_or(Path::new(".")), &lnk)?;
        return Ok(());
    }
    if flag("--update") {
        // Keep what the user has: only refresh shortcuts that still exist.
        let start_menu = dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Material List.lnk"));
        let desktop = dirs::desktop_dir().map(|d| d.join("Material List.lnk"));
        opts.start_menu = start_menu.is_some_and(|p| p.exists());
        opts.desktop = desktop.is_some_and(|p| p.exists());
        opts.open_with = RegKey::predef(HKEY_CURRENT_USER).open_subkey(format!(r"Software\Classes\{PROG_ID}")).is_ok();
        opts.launch = flag("--launch");
        // Give the app a moment to finish closing before replacing it.
        std::thread::sleep(Duration::from_millis(700));
        let result = install(&opts);
        let log = std::env::temp_dir().join("material-list-update").join("update.log");
        let line = match &result {
            Ok(exe) => format!("updated to {VERSION}: {}\n", exe.display()),
            Err(e) => format!("update to {VERSION} failed: {e:#}\n"),
        };
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&log, line);
        let exe = result?;
        if opts.launch {
            launch(&exe);
        }
        return Ok(());
    }
    if flag("--silent") {
        opts.launch = false;
        let exe = install(&opts)?;
        println!("installed {}", exe.display());
        return Ok(());
    }

    let updating = existing_install().is_some();
    let icon = image::load_from_memory(ICON_ICO).ok().map(|i| {
        let i = i.to_rgba8();
        let (w, h) = i.dimensions();
        Arc::new(egui::IconData { rgba: i.into_raw(), width: w, height: h })
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Material List Setup")
        .with_inner_size([560.0, 420.0])
        .with_resizable(false)
        .with_maximize_button(false);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "material-list-setup",
        options,
        Box::new(move |cc| {
            setup_style(&cc.egui_ctx);
            Ok(Box::new(Setup { opts, updating, stage: Stage::Ready, logo: None, frames: 0 }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
