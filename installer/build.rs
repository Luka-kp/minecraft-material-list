//! Packs the release build of the app (compressed) into setup.exe and gives
//! setup.exe the app icon. Build the app first: see build-installer.ps1.

use std::io::Write;
use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let app = root.join("target").join("release").join("mc-material-list.exe");
    let icon = root.join("assets").join("icon.ico");
    println!("cargo:rerun-if-changed={}", app.display());
    println!("cargo:rerun-if-changed={}", icon.display());

    let bytes = std::fs::read(&app).unwrap_or_else(|_| {
        panic!(
            "{} not found. Build the app first: cargo build --release -p mc-material-list",
            app.display()
        )
    });
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.exe.deflate");
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(&bytes).unwrap();
    std::fs::write(&out, enc.finish().unwrap()).unwrap();

    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon.to_str().unwrap());
    res.set("ProductName", "Material List Setup");
    res.set("FileDescription", "Material List Setup");
    res.set("CompanyName", "Material List");
    if let Err(e) = res.compile() {
        println!("cargo:warning=could not embed Windows resources: {e}");
    }
}
