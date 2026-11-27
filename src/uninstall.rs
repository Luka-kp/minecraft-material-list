//! `Material List.exe --uninstall`: what Windows runs from Settings → Apps.
//! Removes shortcuts, registry entries and the install folder recorded by setup.exe.

use std::path::{Path, PathBuf};

use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MaterialList";
pub const PROG_ID: &str = "MaterialList.litematic";

pub fn run(quiet: bool) -> anyhow::Result<()> {
    if !quiet {
        let answer = MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("Uninstall Material List")
            .set_description("Remove Material List from this computer?")
            .set_buttons(MessageButtons::YesNo)
            .show();
        if answer != MessageDialogResult::Yes {
            return Ok(());
        }
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let install_dir: Option<PathBuf> = hkcu
        .open_subkey(UNINSTALL_KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>("InstallLocation").ok())
        .map(PathBuf::from);

    // Shortcuts.
    for lnk in shortcut_paths() {
        let _ = std::fs::remove_file(lnk);
    }
    // "Open with" registration and the uninstall entry.
    let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{PROG_ID}"));
    if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\Classes\.litematic\OpenWithProgids", winreg::enums::KEY_ALL_ACCESS) {
        let _ = k.delete_value(PROG_ID);
    }
    let _ = hkcu.delete_subkey_all(UNINSTALL_KEY);

    // Saved library and progress are kept unless the user says otherwise.
    if !quiet {
        let wipe = MessageDialog::new()
            .set_level(MessageLevel::Info)
            .set_title("Uninstall Material List")
            .set_description(
                "Also delete your library and saved progress?\n\nChoose No to keep them for a later reinstall.",
            )
            .set_buttons(MessageButtons::YesNo)
            .show();
        if wipe == MessageDialogResult::Yes {
            let _ = std::fs::remove_dir_all(crate::storage::config_dir());
        }
    }

    // Delete the install folder, but only the one setup.exe recorded, and only
    // if this exe actually lives there (never a development folder).
    let me = std::env::current_exe().ok();
    if let (Some(dir), Some(me)) = (install_dir, me) {
        if is_inside(&me, &dir) && dir.join("Material List.exe").exists() {
            delete_after_exit(&dir);
        }
    }
    if !quiet {
        MessageDialog::new()
            .set_level(MessageLevel::Info)
            .set_title("Uninstall Material List")
            .set_description("Material List was uninstalled.")
            .set_buttons(MessageButtons::Ok)
            .show();
    }
    Ok(())
}

pub fn shortcut_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = dirs::desktop_dir() {
        v.push(d.join("Material List.lnk"));
    }
    if let Some(a) = dirs::data_dir() {
        v.push(a.join(r"Microsoft\Windows\Start Menu\Programs\Material List.lnk"));
    }
    v
}

fn is_inside(file: &Path, dir: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).map(|p| p.to_string_lossy().to_lowercase());
    match (canon(file), canon(dir)) {
        (Ok(f), Ok(d)) => f.starts_with(&d),
        _ => false,
    }
}

/// A running exe can't delete itself, so a hidden cmd waits a moment, then removes the folder.
fn delete_after_exit(dir: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("cmd")
        .raw_arg(format!("/C ping 127.0.0.1 -n 3 > nul & rmdir /S /Q \"{}\"", dir.display()))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
