//! Phone access: a small web server on the local network. A phone on the
//! same Wi-Fi opens the page in its browser (scan the QR code shown in the
//! app), sees the open list and can check items off. Changes go both ways:
//! the phone sends commands, and waits ("long polls") for the next state.
//!
//! Every address starts with a random key, so other devices on the network
//! can't use it without the link shown on the PC.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;
use tiny_http::{Header, Method, Request, Response};

use crate::assets::Assets;

/// First port tried. It stays the same between runs so a saved phone
/// bookmark keeps working.
pub const PORT: u16 = 47_654;
const PAGE: &str = include_str!("phone.html");
/// How long the phone's "anything new?" request waits before answering anyway.
const LONG_POLL: Duration = Duration::from_secs(20);

/// What the phone asks the app to do.
#[derive(Deserialize, Debug)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    Toggle { list: String, item: String },
    SetHave { list: String, item: String, have: u64 },
    Open { list: String },
    Reset { list: String },
    Overlay { on: bool },
}

struct State {
    version: u64,
    json: Arc<String>,
}

struct Shared {
    token: String,
    state: Mutex<State>,
    changed: Condvar,
    assets: Mutex<Option<Arc<Assets>>>,
    icons: Mutex<HashMap<(String, u32), Arc<Vec<u8>>>>,
    last_seen: Mutex<Option<Instant>>,
    waiting: AtomicUsize,
    tx: Mutex<Sender<Command>>,
    ctx: egui::Context,
}

pub struct Server {
    pub port: u16,
    shared: Arc<Shared>,
    http: Arc<tiny_http::Server>,
    rx: Receiver<Command>,
    last_json: String,
    assets_ptr: usize,
    ip: Option<Ipv4Addr>,
    ip_checked: Instant,
}

impl Server {
    pub fn start(token: &str, ctx: egui::Context) -> anyhow::Result<Server> {
        let mut last_err = String::new();
        for port in PORT..PORT + 10 {
            // Developer test runs can stay on this PC only (no firewall question).
            let host = if std::env::var_os("MCML_PHONE_LOCAL_ONLY").is_some() { "127.0.0.1" } else { "0.0.0.0" };
            match tiny_http::Server::http((host, port)) {
                Ok(http) => {
                    let http = Arc::new(http);
                    let (tx, rx) = channel();
                    let shared = Arc::new(Shared {
                        token: token.to_string(),
                        state: Mutex::new(State { version: 1, json: Arc::new("null".into()) }),
                        changed: Condvar::new(),
                        assets: Mutex::new(None),
                        icons: Mutex::new(HashMap::new()),
                        last_seen: Mutex::new(None),
                        waiting: AtomicUsize::new(0),
                        tx: Mutex::new(tx),
                        ctx,
                    });
                    let (h, s) = (http.clone(), shared.clone());
                    std::thread::spawn(move || {
                        for req in h.incoming_requests() {
                            let s = s.clone();
                            std::thread::spawn(move || handle(&s, req));
                        }
                    });
                    return Ok(Server {
                        port,
                        shared,
                        http,
                        rx,
                        last_json: String::new(),
                        assets_ptr: 0,
                        ip: local_ip(),
                        ip_checked: Instant::now(),
                    });
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        anyhow::bail!("could not open a network port ({last_err})")
    }

    /// The address to open on the phone, if this PC is on a network.
    pub fn url(&mut self) -> Option<String> {
        if self.ip_checked.elapsed() > Duration::from_secs(3) {
            self.ip = local_ip();
            self.ip_checked = Instant::now();
        }
        self.ip.map(|ip| format!("http://{ip}:{}/{}", self.port, self.shared.token))
    }

    pub fn commands(&self) -> Vec<Command> {
        self.rx.try_iter().collect()
    }

    /// Hands the current state (JSON) to waiting phones, if it changed.
    pub fn publish(&mut self, json: String) {
        if json == self.last_json {
            return;
        }
        let mut st = self.shared.state.lock().unwrap();
        st.version += 1;
        st.json = Arc::new(json.clone());
        drop(st);
        self.last_json = json;
        self.shared.changed.notify_all();
    }

    pub fn set_assets(&mut self, assets: Option<&Arc<Assets>>) {
        let ptr = assets.map(|a| Arc::as_ptr(a) as usize).unwrap_or(0);
        if ptr != self.assets_ptr {
            self.assets_ptr = ptr;
            *self.shared.assets.lock().unwrap() = assets.cloned();
            self.shared.icons.lock().unwrap().clear();
        }
    }

    /// True while a phone has the page open.
    pub fn phone_connected(&self) -> bool {
        self.shared.waiting.load(Ordering::Relaxed) > 0
            || self.shared.last_seen.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(8))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.http.unblock();
        self.shared.changed.notify_all();
    }
}

/// The IPv4 address other devices on the network reach this PC at.
/// (Connecting a UDP socket sends nothing; it only picks the outgoing interface.)
pub fn local_ip() -> Option<Ipv4Addr> {
    for target in ["8.8.8.8:80", "192.168.0.1:80", "192.168.1.1:80", "10.0.0.1:80"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { continue };
        if sock.connect(target).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V4(a)) = sock.local_addr() {
            let ip = *a.ip();
            if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() {
                return Some(ip);
            }
        }
    }
    None
}

/// A short random key for the phone link (no look-alike characters).
pub fn new_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.write_u32(std::process::id());
    let mut n = h.finish();
    let mut h2 = std::collections::hash_map::RandomState::new().build_hasher();
    h2.write_u64(n);
    n ^= h2.finish().rotate_left(17);
    (0..8)
        .map(|_| {
            let c = ALPHABET[(n % ALPHABET.len() as u64) as usize] as char;
            n /= ALPHABET.len() as u64;
            c
        })
        .collect()
}

// ---------- HTTP ----------

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn send(req: Request, status: u16, content_type: &str, body: Vec<u8>, cache: &str) {
    let resp = Response::from_data(body)
        .with_status_code(status)
        .with_header(header("Content-Type", content_type))
        .with_header(header("Cache-Control", cache));
    let _ = req.respond(resp);
}

fn send_json(req: Request, status: u16, body: String) {
    send(req, status, "application/json; charset=utf-8", body.into_bytes(), "no-store");
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn handle(sh: &Shared, mut req: Request) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let path = path.trim_start_matches('/');
    let (first, rest) = path.split_once('/').unwrap_or((path, ""));
    let method = req.method().clone();

    if first != sh.token {
        // A plain page load still gets the page, so it can explain what to do.
        if method == Method::Get && rest.is_empty() && first != "favicon.ico" {
            send(req, 200, "text/html; charset=utf-8", PAGE.as_bytes().to_vec(), "no-store");
        } else {
            send_json(req, 403, r#"{"error":"wrong link"}"#.into());
        }
        return;
    }

    match (method, rest) {
        (Method::Get, "") => send(req, 200, "text/html; charset=utf-8", PAGE.as_bytes().to_vec(), "no-store"),
        (Method::Get, "api/state") => {
            let since: Option<u64> = query_param(query, "v").and_then(|v| v.parse().ok());
            *sh.last_seen.lock().unwrap() = Some(Instant::now());
            sh.waiting.fetch_add(1, Ordering::Relaxed);
            let deadline = Instant::now() + LONG_POLL;
            let mut st = sh.state.lock().unwrap();
            while Some(st.version) == since {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                st = sh.changed.wait_timeout(st, left).unwrap().0;
            }
            let body = format!("{{\"v\":{},\"state\":{}}}", st.version, st.json);
            drop(st);
            sh.waiting.fetch_sub(1, Ordering::Relaxed);
            *sh.last_seen.lock().unwrap() = Some(Instant::now());
            send_json(req, 200, body);
        }
        (Method::Post, "api/cmd") => {
            let mut body = String::new();
            let ok = req.as_reader().take(64 * 1024).read_to_string(&mut body).is_ok();
            match serde_json::from_str::<Command>(&body) {
                Ok(cmd) if ok => {
                    let _ = sh.tx.lock().unwrap().send(cmd);
                    sh.ctx.request_repaint();
                    send_json(req, 200, r#"{"ok":true}"#.into());
                }
                _ => send_json(req, 400, r#"{"error":"bad command"}"#.into()),
            }
        }
        (Method::Get, "manifest.webmanifest") => {
            let t = &sh.token;
            let body = serde_json::json!({
                "name": "Material List",
                "short_name": "Materials",
                "start_url": format!("/{t}"),
                "scope": format!("/{t}"),
                "display": "standalone",
                "background_color": "#17191d",
                "theme_color": "#17191d",
                "icons": [
                    { "src": format!("/{t}/app-icon/192"), "sizes": "192x192", "type": "image/png" },
                    { "src": format!("/{t}/app-icon/512"), "sizes": "512x512", "type": "image/png" }
                ]
            });
            send(req, 200, "application/manifest+json", body.to_string().into_bytes(), "no-store");
        }
        (Method::Get, r) if r.starts_with("icon/") || r.starts_with("app-icon/") => {
            // icon/<px>/<item id>  or  app-icon/<px> (home screen icon, on a dark tile)
            let app_icon = r.starts_with("app-icon/");
            let mut parts = r.splitn(3, '/').skip(1);
            let px: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(64);
            let id = if app_icon {
                "minecraft:chest".to_string()
            } else {
                percent_decode(parts.next().unwrap_or(""))
            };
            match icon_png(sh, &id, px, app_icon) {
                Some(png) => send(req, 200, "image/png", png.to_vec(), "public, max-age=86400"),
                None => send(req, 404, "text/plain", b"no textures yet".to_vec(), "no-store"),
            }
        }
        _ => send_json(req, 404, r#"{"error":"not found"}"#.into()),
    }
}

fn icon_png(sh: &Shared, id: &str, px: u32, app_icon: bool) -> Option<Arc<Vec<u8>>> {
    let px = px.clamp(16, 512);
    let key = (if app_icon { format!("app:{id}") } else { id.to_string() }, px);
    if let Some(png) = sh.icons.lock().unwrap().get(&key) {
        return Some(png.clone());
    }
    let assets = sh.assets.lock().unwrap().clone()?;
    let layers = crate::itemdef::item_layers(&assets, id);
    let img = if app_icon {
        let mut tile = image::RgbaImage::from_pixel(px, px, image::Rgba([0x17, 0x19, 0x1d, 255]));
        let inner = px * 3 / 4;
        let icon = crate::render::render(&layers, inner);
        let off = ((px - inner) / 2) as i64;
        image::imageops::overlay(&mut tile, &icon, off, off);
        tile
    } else {
        crate::render::render(&layers, px)
    };
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    let png = Arc::new(out.into_inner());
    let mut cache = sh.icons.lock().unwrap();
    if cache.len() > 2000 {
        cache.clear();
    }
    cache.insert(key, png.clone());
    Some(png)
}

/// The phone link as a QR code image (black on white, with a quiet zone).
pub fn qr_image(text: &str, module_px: usize) -> Option<egui::ColorImage> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let colors = code.to_colors();
    let quiet = 3;
    let size = (w + quiet * 2) * module_px;
    let mut pixels = vec![egui::Color32::WHITE; size * size];
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                for dy in 0..module_px {
                    let row = ((y + quiet) * module_px + dy) * size;
                    for dx in 0..module_px {
                        pixels[row + (x + quiet) * module_px + dx] = egui::Color32::BLACK;
                    }
                }
            }
        }
    }
    Some(egui::ColorImage::new([size, size], pixels))
}

/// Opens Windows Firewall for the phone page (asks for admin rights).
/// Also removes "block" rules Windows makes when its firewall question was
/// answered with Cancel, since those win over an allow rule.
#[cfg(windows)]
pub fn allow_through_firewall(port: u16) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.display().to_string().replace('\'', "''");
    let script = format!(
        "$exe = '{exe}'\r\n\
         netsh advfirewall firewall delete rule name=all program=\"$exe\" | Out-Null\r\n\
         netsh advfirewall firewall add rule name=\"Material List (phone)\" dir=in action=allow protocol=TCP localport={port} profile=private,public program=\"$exe\" | Out-Null\r\n"
    );
    let file = std::env::temp_dir().join("material-list-firewall.ps1");
    // A BOM so Windows PowerShell reads non-English folder names correctly.
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    std::fs::write(&file, bytes)?;
    let file = file.display().to_string().replace('\'', "''");
    let launch = format!(
        "Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','\"{file}\"'"
    );
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &launch])
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if !status.success() {
        anyhow::bail!("Windows didn't allow the change (it needs admin rights).");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_params() {
        let a = new_token();
        assert_eq!(a.len(), 8);
        assert_ne!(a, new_token());
        assert_eq!(query_param("v=3&x=1", "v"), Some("3"));
        assert_eq!(percent_decode("minecraft%3Astone"), "minecraft:stone");
        assert_eq!(percent_decode("a%"), "a%");
        assert!(qr_image("http://192.168.1.20:47654/abcdefgh", 4).is_some());
    }

    #[test]
    fn commands_parse() {
        let c: Command = serde_json::from_str(r#"{"cmd":"set_have","list":"a","item":"minecraft:stone","have":5}"#).unwrap();
        assert!(matches!(c, Command::SetHave { have: 5, .. }));
        let c: Command = serde_json::from_str(r#"{"cmd":"overlay","on":true}"#).unwrap();
        assert!(matches!(c, Command::Overlay { on: true }));
    }
}
