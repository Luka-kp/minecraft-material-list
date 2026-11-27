//! Single instance: the first launch listens on a local port; later launches
//! hand their file to it (and bring it to the front) instead of opening a
//! second window that would fight over the save files.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const PORT: u16 = 47_653;
const HELLO: &str = "MCML-OPEN";

pub enum Instance {
    /// We are the main instance; messages (file paths, or "" for "focus") arrive here.
    Primary(Receiver<String>, Arc<OnceLock<eframe::egui::Context>>),
    /// Another instance took our request; this process should exit.
    Forwarded,
    /// Couldn't coordinate (port blocked etc.): just run normally.
    Standalone,
}

pub fn start(open_arg: Option<&Path>) -> Instance {
    match TcpListener::bind(("127.0.0.1", PORT)) {
        Ok(listener) => {
            let (tx, rx) = channel();
            let ctx_cell: Arc<OnceLock<eframe::egui::Context>> = Arc::new(OnceLock::new());
            let cell = ctx_cell.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(&stream);
                    let mut hello = String::new();
                    if reader.read_line(&mut hello).is_err() || hello.trim() != HELLO {
                        continue;
                    }
                    let mut path = String::new();
                    let _ = reader.read_to_string(&mut path);
                    let _ = (&stream).write_all(b"OK\n");
                    let _ = tx.send(path.trim().to_string());
                    if let Some(ctx) = cell.get() {
                        ctx.request_repaint();
                    }
                }
            });
            Instance::Primary(rx, ctx_cell)
        }
        Err(_) => {
            if forward(open_arg).is_ok() { Instance::Forwarded } else { Instance::Standalone }
        }
    }
}

fn forward(open_arg: Option<&Path>) -> std::io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_millis(500))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let path = open_arg.map(|p| p.display().to_string()).unwrap_or_default();
    stream.write_all(format!("{HELLO}\n{path}").as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    if reply.trim() == "OK" {
        Ok(())
    } else {
        Err(std::io::Error::other("no reply"))
    }
}
