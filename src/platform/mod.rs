//! Platform layer. Each platform provides the same small set of functions:
//!
//! - `run(app)`: run the native event loop and UI forever (main thread).
//! - `start_input(sink)`: start the global keyboard/mouse listener on its own thread.
//! - `post(f)`: run `f(&mut App)` on the main thread, then refresh the UI. Callable from any thread.
//! - `set_open_at_login(bool)`, `open_url(url)`, `http_get(url)`, `single_instance()`.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_ui;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_ui;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(any(target_os = "macos", windows)))]
compile_error!("MechKeys supports macOS and Windows.");

use crate::app::App;

pub type MainTask = Box<dyn FnOnce(&mut App) + Send>;

/// Fetch a URL with the system's curl (built into macOS and Windows 10+), so the app needs
/// no TLS/HTTP library. Returns None on any failure.
pub fn http_get(url: &str) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "/usr/bin/curl" });
    cmd.args(["-fsSL", "--max-time", "10", "-H", "Accept: application/vnd.github+json", "-A", "MechKeys", url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then_some(out.stdout)
}
