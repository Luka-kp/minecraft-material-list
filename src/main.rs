#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod ipc;
mod itemdef;
mod library;
mod list;
mod litematic;
mod math;
mod model;
mod phone;
mod render;
mod special;
mod stacks;
mod storage;
mod uninstall;
mod update;

use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--render-sheet") => {
            let out = args.get(2).cloned().unwrap_or_else(|| "sheet.png".into());
            return render_sheet(&out, &args[3.min(args.len())..]);
        }
        Some("--dump") => return dump(&args[2..]),
        Some("--uninstall") => return uninstall::run(args.iter().any(|a| a == "--quiet")),
        Some("--make-icon") => return make_icon(args.get(2).map(String::as_str).unwrap_or("assets/icon.ico")),
        _ => {}
    }
    let open_arg = args.get(1).map(PathBuf::from).filter(|p| p.exists());

    // One window at a time: a second launch passes its file to the first one.
    // Developer runs (screenshots, or a separate test config folder) skip this.
    let (ipc_rx, ctx_cell) = if std::env::var_os("MCML_SCREENSHOT").is_some() || std::env::var_os("MCML_CONFIG_DIR").is_some() {
        (None, None)
    } else {
        match ipc::start(open_arg.as_deref()) {
            ipc::Instance::Primary(rx, cell) => (Some(rx), Some(cell)),
            ipc::Instance::Forwarded => return Ok(()),
            ipc::Instance::Standalone => (None, None),
        }
    };

    // The app remembers its own window geometry. eframe's built-in window
    // memory could reopen the window maximized with no usable "restore" size,
    // so dragging it off the maximized state shrank it to a tiny box.
    let settings = storage::load_settings();
    // A saved size below the minimum came from a glitch: use the default.
    let mut size = settings
        .window_size
        .filter(|[w, h]| *w >= app::MIN_WINDOW[0] && *h >= app::MIN_WINDOW[1])
        .unwrap_or(app::DEFAULT_WINDOW);
    // Keep it inside the screen (leaving room for the taskbar and title bar).
    if let Some([mw, mh]) = settings.monitor_size {
        size[0] = size[0].min(mw * 0.95).max(app::MIN_WINDOW[0].min(mw * 0.95));
        size[1] = size[1].min(mh * 0.88).max(app::MIN_WINDOW[1].min(mh * 0.88));
    }
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Material List")
        .with_inner_size(size)
        .with_min_inner_size(app::MIN_WINDOW)
        .with_drag_and_drop(true)
        // Needed so the overlay window (same GL setup) can be see-through.
        .with_transparent(true);
    if let Some([x, mut y]) = settings.window_pos.filter(|[x, y]| (-200.0..8000.0).contains(x) && (-50.0..5000.0).contains(y)) {
        // Don't let the bottom of the window hang off the screen.
        if let Some([_, mh]) = settings.monitor_size {
            if (0.0..mh).contains(&y) && y + size[1] + 40.0 > mh {
                y = (mh - size[1] - 60.0).max(0.0);
            }
        }
        viewport = viewport.with_position([x, y]);
    }
    // Maximizing happens on the first frame (see App::track_window), so the
    // window always has a real normal size to go back to.
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "mc-material-list",
        options,
        Box::new(move |cc| {
            if let Some(cell) = &ctx_cell {
                let _ = cell.set(cc.egui_ctx.clone());
            }
            Ok(Box::new(app::App::new(cc, open_arg, ipc_rx)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Debug: print the computed material list of files.
fn dump(paths: &[String]) -> anyhow::Result<()> {
    let jar = assets::find_client_jar("26.3");
    let assets = jar.and_then(|j| assets::Assets::load(&j).ok());
    for path in paths {
        let l = list::load(std::path::Path::new(path), assets.as_ref())?;
        println!("== {} ({} entries)", l.name, l.entries.len());
        for e in &l.entries {
            println!("{:>7}  {}", e.count, e.id);
        }
    }
    Ok(())
}

/// Debug: renders a contact sheet of item icons to a PNG (all items if none given).
fn render_sheet(out: &str, ids: &[String]) -> anyhow::Result<()> {
    let jar = assets::find_client_jar("26.3").ok_or_else(|| anyhow::anyhow!("no client jar found"))?;
    let assets = assets::Assets::load(&jar)?;
    let size = 64u32;
    let cols = 16u32;
    let rows = (ids.len() as u32).div_ceil(cols).max(1);
    let mut sheet = image::RgbaImage::from_pixel(cols * size, rows * size, image::Rgba([139, 139, 139, 255]));
    for (i, id) in ids.iter().enumerate() {
        let layers = itemdef::item_layers(&assets, &assets::normalize_id(id));
        let icon = render::render(&layers, size);
        let (x, y) = ((i as u32 % cols) * size, (i as u32 / cols) * size);
        image::imageops::overlay(&mut sheet, &icon, x as i64, y as i64);
    }
    sheet.save(out)?;
    println!("wrote {out}");
    Ok(())
}

/// Developer: writes the app icon (a rendered chest) as a multi-size .ico.
fn make_icon(out: &str) -> anyhow::Result<()> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let jar = assets::find_client_jar("26.3").ok_or_else(|| anyhow::anyhow!("no client jar found"))?;
    let assets = assets::Assets::load(&jar)?;
    let layers = itemdef::item_layers(&assets, "minecraft:chest");
    let mut frames = Vec::new();
    for size in [16u32, 20, 24, 32, 40, 48, 64, 128, 256] {
        let img = render::render(&layers, size);
        frames.push(IcoFrame::as_png(img.as_raw(), size, size, image::ExtendedColorType::Rgba8)?);
    }
    if let Some(dir) = std::path::Path::new(out).parent() {
        std::fs::create_dir_all(dir)?;
    }
    IcoEncoder::new(std::fs::File::create(out)?).encode_images(&frames)?;
    println!("wrote {out}");
    Ok(())
}
