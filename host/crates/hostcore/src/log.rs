//! Minimal logger: stderr, plus an optional file (the agent runs without a console
//! when started from a scheduled task, so the file is how you see what it did).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();

/// Call once at startup. `path = None` logs to stderr only.
pub fn init(path: Option<&Path>) -> std::io::Result<()> {
    START.get_or_init(Instant::now);
    let file = match path {
        Some(p) => Some(OpenOptions::new().create(true).append(true).open(p)?),
        None => None,
    };
    let _ = FILE.set(Mutex::new(file));
    Ok(())
}

pub fn line(msg: &str) {
    let t = START.get_or_init(Instant::now).elapsed().as_secs_f64();
    let text = format!("[{t:9.3}] {msg}\n");
    eprint!("{text}");
    if let Some(lock) = FILE.get() {
        if let Ok(mut guard) = lock.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = f.write_all(text.as_bytes());
                let _ = f.flush();
            }
        }
    }
}

/// `hlog!("x = {}", x)` — formats and logs one line.
#[macro_export]
macro_rules! hlog {
    ($($arg:tt)*) => { $crate::log::line(&format!($($arg)*)) };
}
