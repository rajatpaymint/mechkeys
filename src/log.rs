//! Tiny size-capped log file (`mechkeys.log` in the data folder). Never logs keystrokes.

use std::io::Write;
use std::sync::Mutex;

const MAX_BYTES: u64 = 256 * 1024;

static FILE: Mutex<Option<(std::fs::File, u64)>> = Mutex::new(None);

/// Start a fresh log for this run (the previous run's log is replaced).
pub fn init(path: &std::path::Path) {
    if let Ok(f) = std::fs::File::create(path) {
        *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some((f, 0));
    }
}

pub fn write(msg: &str) {
    #[cfg(debug_assertions)]
    eprintln!("{msg}");
    let mut guard = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((file, written)) = guard.as_mut() {
        if *written >= MAX_BYTES {
            return;
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let line = format!("{secs} {msg}\n");
        if file.write_all(line.as_bytes()).is_ok() {
            *written += line.len() as u64;
        }
    }
}
