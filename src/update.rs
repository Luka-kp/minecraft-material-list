//! Auto-update from GitHub Releases.
//!
//! The app asks GitHub for the latest release, and if it is newer, downloads
//! its `Material-List-Setup.exe` in the background. The update is installed
//! when the app closes (or right away with "Restart now"): the setup runs with
//! `--update`, which has no window, keeps the user's shortcuts and relaunches
//! the app if asked. Library and progress live in %APPDATA% and are untouched.
//!
//! Downloads use Windows' own curl.exe, so the app needs no TLS library.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

pub const REPO: &str = "Luka-kp/minecraft-material-list";
const ASSET: &str = "Material-List-Setup.exe";
/// How often a running app checks again.
const RECHECK: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub setup_url: String,
    pub size: u64,
    pub page: String,
}

#[derive(Clone, Debug)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    /// Newer version found, not downloaded (auto-update off, or not an installed copy).
    Available(Release),
    Downloading(Release),
    /// Downloaded; installs when the app closes.
    Ready(Release, PathBuf),
    Failed(String),
}

pub struct Updater {
    status: Arc<Mutex<Status>>,
    last_check: Option<Instant>,
    /// The app's folder, when it is the installed copy that setup.exe manages.
    install_dir: Option<PathBuf>,
    registered: bool,
    installing: bool,
}

pub fn current_version() -> String {
    // Developer testing: pretend to be an older version.
    std::env::var("MCML_FAKE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

/// "v1.2.10" → [1, 2, 10]
fn parse_version(v: &str) -> Vec<u64> {
    let mut parts: Vec<u64> = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    parts.resize(3, 0);
    parts
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

fn curl() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("curl.exe")
}

fn run_curl(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let mut cmd = std::process::Command::new(curl());
    cmd.args(["-sSfL", "--max-time", "600", "-A", "MaterialList-updater"]).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| anyhow::anyhow!("couldn't run curl.exe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        anyhow::bail!("{}", if err.is_empty() { "network error".to_string() } else { err });
    }
    Ok(out.stdout)
}

fn fetch_latest() -> anyhow::Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = run_curl(&["--max-time", "20", "-H", "Accept: application/vnd.github+json", &url])?;
    let v: serde_json::Value = serde_json::from_slice(&body)?;
    let tag = v["tag_name"].as_str().ok_or_else(|| anyhow::anyhow!("no release found"))?;
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET)))
        .ok_or_else(|| anyhow::anyhow!("the release has no {ASSET}"))?;
    Ok(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        setup_url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        page: v["html_url"].as_str().unwrap_or_default().to_string(),
    })
}

fn download_dir() -> PathBuf {
    std::env::temp_dir().join("material-list-update")
}

fn download(r: &Release) -> anyhow::Result<PathBuf> {
    let dir = download_dir();
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("Material-List-Setup-{}.exe", r.version));
    let size_ok = |p: &Path| std::fs::metadata(p).map(|m| r.size == 0 || m.len() == r.size).unwrap_or(false);
    if file.exists() && size_ok(&file) {
        return Ok(file); // already downloaded earlier
    }
    let part = file.with_extension("part");
    let _ = std::fs::remove_file(&part);
    run_curl(&["-o", &part.display().to_string(), &r.setup_url])?;
    if !size_ok(&part) {
        let _ = std::fs::remove_file(&part);
        anyhow::bail!("the download was incomplete");
    }
    std::fs::rename(&part, &file)?;
    // Old downloads aren't needed any more.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p != file && p.extension().is_some_and(|x| x == "exe") {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    Ok(file)
}

#[cfg(windows)]
fn registered_install_dir() -> Option<PathBuf> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MaterialList")
        .ok()?
        .get_value::<String, _>("InstallLocation")
        .ok()
        .map(PathBuf::from)
}

#[cfg(not(windows))]
fn registered_install_dir() -> Option<PathBuf> {
    None
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    norm(a) == norm(b)
}

impl Updater {
    pub fn new() -> Self {
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        let registered_dir = registered_install_dir();
        let registered = matches!((&exe_dir, &registered_dir), (Some(a), Some(b)) if same_dir(a, b));
        // Developer testing can update a copy installed somewhere else.
        let test = std::env::var_os("MCML_UPDATE_TEST").is_some();
        let install_dir = if registered || test { exe_dir } else { None };
        Updater { status: Arc::new(Mutex::new(Status::Idle)), last_check: None, install_dir, registered, installing: false }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// True for the installed app; a portable copy or a developer build only
    /// gets told that a new version exists.
    pub fn can_install(&self) -> bool {
        self.install_dir.is_some()
    }

    /// Checks on startup and every few hours (call every frame; it's cheap).
    pub fn tick(&mut self, ctx: &egui::Context, auto_download: bool) {
        let test = std::env::var_os("MCML_UPDATE_TEST").is_some();
        if !test && (cfg!(debug_assertions) || std::env::var_os("MCML_SCREENSHOT").is_some()) {
            return;
        }
        let due = self.last_check.is_none_or(|t| t.elapsed() > RECHECK);
        let busy = matches!(self.status(), Status::Checking | Status::Downloading(_) | Status::Ready(..));
        if due && !busy {
            self.check(ctx, auto_download);
        }
    }

    pub fn check(&mut self, ctx: &egui::Context, auto_download: bool) {
        self.last_check = Some(Instant::now());
        let status = self.status.clone();
        let download_it = auto_download && self.can_install();
        let ctx = ctx.clone();
        *status.lock().unwrap() = Status::Checking;
        std::thread::spawn(move || {
            let set = |s: Status| {
                *status.lock().unwrap() = s;
                ctx.request_repaint();
            };
            match fetch_latest() {
                Ok(r) if is_newer(&r.version, &current_version()) => {
                    if download_it {
                        set(Status::Downloading(r.clone()));
                        match download(&r) {
                            Ok(file) => set(Status::Ready(r, file)),
                            Err(e) => set(Status::Failed(format!("Couldn't download version {}: {e:#}", r.version))),
                        }
                    } else {
                        set(Status::Available(r));
                    }
                }
                Ok(_) => set(Status::UpToDate),
                Err(e) => set(Status::Failed(format!("Couldn't check for updates: {e:#}"))),
            }
        });
    }

    /// Downloads a release that was only announced (auto-update off).
    pub fn download_now(&mut self, ctx: &egui::Context) {
        if let Status::Available(r) = self.status() {
            if !self.can_install() {
                return;
            }
            let status = self.status.clone();
            let ctx = ctx.clone();
            *status.lock().unwrap() = Status::Downloading(r.clone());
            std::thread::spawn(move || {
                let s = match download(&r) {
                    Ok(file) => Status::Ready(r, file),
                    Err(e) => Status::Failed(format!("Couldn't download version {}: {e:#}", r.version)),
                };
                *status.lock().unwrap() = s;
                ctx.request_repaint();
            });
        }
    }

    /// Starts the downloaded setup (it waits for this app to close, replaces
    /// it, and with `relaunch` opens the new version). Returns false if there
    /// is nothing to install.
    pub fn install(&mut self, relaunch: bool) -> bool {
        if self.installing {
            return true;
        }
        let (Status::Ready(_, setup), Some(dir)) = (self.status(), self.install_dir.clone()) else { return false };
        let mut cmd = std::process::Command::new(&setup);
        cmd.arg("--update").arg("--dir").arg(&dir);
        if !self.registered {
            cmd.arg("--no-register");
        }
        if relaunch {
            cmd.arg("--launch");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Not tied to this process, so it keeps running after the app exits.
            cmd.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        }
        match cmd.current_dir(std::env::temp_dir()).spawn() {
            Ok(_) => {
                self.installing = true;
                true
            }
            Err(e) => {
                *self.status.lock().unwrap() = Status::Failed(format!("Couldn't start the update: {e}"));
                false
            }
        }
    }
}

/// Result of the last update the setup ran ("updated to 1.2.0: …"), shown once.
pub fn take_last_result() -> Option<String> {
    let log = download_dir().join("update.log");
    let text = std::fs::read_to_string(&log).ok()?;
    let _ = std::fs::remove_file(&log);
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v1.2.0", "1.1.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(!is_newer("v1.1.0", "1.1.0"));
        assert!(!is_newer("1.0.9", "1.1.0"));
        assert!(is_newer("2", "1.9"));
    }
}
