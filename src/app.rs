//! Platform-neutral app state and actions. Lives on the main (UI) thread; both platform UIs
//! call these methods and then redraw from the getters.

use crate::audio::{Engine, SLOT_KEYBOARD, SLOT_MOUSE};
use crate::keys;
use crate::pack;
use crate::platform;
use crate::settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_API: &str = "https://api.github.com/repos/rajatpaymint/mechkeys/releases/latest";
#[cfg(target_os = "macos")]
const ASSET: &str = "MechKeys-macos-universal.zip";
#[cfg(not(target_os = "macos"))]
const ASSET: &str = "MechKeys-windows-x64.zip";
const DAY: u64 = 24 * 60 * 60;

#[derive(Default)]
pub struct SlotState {
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available { version: String, url: String },
    Failed,
}

pub struct App {
    pub settings: Settings,
    engine: Engine,
    pub keyboard: SlotState,
    pub mouse: SlotState,
    pub update: UpdateState,
    updater: mpsc::Sender<()>,
    auto_update: Arc<AtomicBool>,
    last_check: Arc<AtomicU64>,
}

impl App {
    pub fn new(settings: Settings, engine: Engine) -> App {
        engine.set_volume(settings.volume as f32 / 100.0);
        engine.set_muted(settings.muted);
        let auto_update = Arc::new(AtomicBool::new(settings.auto_update));
        let last_check = Arc::new(AtomicU64::new(settings.last_update_check));
        let updater = spawn_updater(auto_update.clone(), last_check.clone());
        let mut app = App {
            settings,
            engine,
            keyboard: SlotState::default(),
            mouse: SlotState::default(),
            update: UpdateState::Idle,
            updater,
            auto_update,
            last_check,
        };
        for slot in [SLOT_KEYBOARD, SLOT_MOUSE] {
            if let Some(path) = app.pack_path(slot).cloned() {
                if let Err(e) = app.load_pack(slot, &path) {
                    crate::log::write(&format!("pack: {e}"));
                }
            }
        }
        if app.settings.start_at_login {
            // Refresh the login entry so it points at wherever the app lives now.
            let _ = platform::set_open_at_login(true);
        }
        app
    }

    fn pack_path(&self, slot: usize) -> Option<&PathBuf> {
        if slot == SLOT_MOUSE { self.settings.mouse_pack.as_ref() } else { self.settings.keyboard_pack.as_ref() }
    }

    fn slot_state(&mut self, slot: usize) -> &mut SlotState {
        if slot == SLOT_MOUSE { &mut self.mouse } else { &mut self.keyboard }
    }

    /// Load a pack zip into a slot. On error the previous pack keeps playing.
    pub fn load_pack(&mut self, slot: usize, path: &Path) -> Result<(), String> {
        let result = pack::load(path).and_then(|p| {
            let wanted = |code: usize| keys::is_mouse(code as u8) == (slot == SLOT_MOUSE);
            if (0..keys::COUNT).any(|c| wanted(c) && p.down[c].is_some()) {
                Ok(p)
            } else if slot == SLOT_MOUSE {
                Err("This pack has no mouse sounds. Choose it under Keyboard pack instead.".to_string())
            } else {
                Err("This is a mouse pack. Choose it under Mouse pack instead.".to_string())
            }
        });
        match result {
            Ok(p) => {
                self.engine.set_pack(slot, Some(p));
                self.slot_state(slot).error = None;
                let path = Some(import_pack(path));
                if slot == SLOT_MOUSE {
                    self.settings.mouse_pack = path;
                } else {
                    self.settings.keyboard_pack = path;
                }
                self.settings.save();
                prune_library(&[&self.settings.keyboard_pack, &self.settings.mouse_pack]);
                crate::log::write(&format!("pack: loaded slot {slot}"));
                Ok(())
            }
            Err(e) => {
                self.slot_state(slot).error = Some(e.clone());
                Err(e)
            }
        }
    }

    pub fn pack_hint(&self, slot: usize) -> String {
        let (state, path, none) = if slot == SLOT_MOUSE {
            (&self.mouse, &self.settings.mouse_pack, "No mouse pack loaded.")
        } else {
            (&self.keyboard, &self.settings.keyboard_pack, "No keyboard pack loaded.")
        };
        match (&state.error, path) {
            (Some(e), _) => e.clone(),
            (None, Some(p)) => p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
            (None, None) => none.into(),
        }
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.settings.volume = volume.min(100);
        self.engine.set_volume(self.settings.volume as f32 / 100.0);
        self.settings.save();
    }

    pub fn toggle_mute(&mut self) {
        self.settings.muted = !self.settings.muted;
        self.engine.set_muted(self.settings.muted);
        self.settings.save();
    }

    pub fn toggle_start_at_login(&mut self) -> Result<(), String> {
        let want = !self.settings.start_at_login;
        platform::set_open_at_login(want)?;
        self.settings.start_at_login = want;
        self.settings.save();
        Ok(())
    }

    pub fn toggle_auto_update(&mut self) {
        self.settings.auto_update = !self.settings.auto_update;
        self.auto_update.store(self.settings.auto_update, Relaxed);
        self.settings.save();
        if self.settings.auto_update {
            let _ = self.updater.send(()); // checks only if a day has passed
        }
    }

    /// The update-status button: "Download" when an update is known, otherwise "Check again".
    pub fn update_button_clicked(&mut self) {
        match &self.update {
            UpdateState::Available { url, .. } => platform::open_url(url),
            UpdateState::Checking => {}
            _ => {
                self.last_check.store(0, Relaxed);
                self.update = UpdateState::Checking;
                let _ = self.updater.send(());
            }
        }
    }

    pub fn update_finished(&mut self, result: Option<Option<(String, String)>>) {
        self.update = match result {
            None => UpdateState::Failed,
            Some(None) => UpdateState::UpToDate,
            Some(Some((version, url))) => UpdateState::Available { version, url },
        };
        if self.update != UpdateState::Failed {
            self.settings.last_update_check = now();
            self.settings.save();
        }
    }

    pub fn update_checking(&mut self) {
        self.update = UpdateState::Checking;
    }

    pub fn update_text(&self) -> String {
        match &self.update {
            UpdateState::Checking => "Checking GitHub releases…".into(),
            UpdateState::Available { version, .. } => format!("MechKeys {version} is available."),
            UpdateState::Failed => "Couldn't check for updates.".into(),
            _ if self.settings.last_update_check == 0 => "Not checked yet.".into(),
            _ => format!("Up to date. Checked {}.", ago(self.settings.last_update_check, now())),
        }
    }

    pub fn update_button_title(&self) -> &'static str {
        match self.update {
            UpdateState::Available { .. } => "Download",
            UpdateState::Checking => "Checking…",
            _ => "Check again",
        }
    }
}

fn library_dir() -> PathBuf {
    crate::settings::data_dir().join("packs")
}

/// Keep MechKeys' own copy of a chosen pack in its data folder, so startup never reads from
/// Documents/Downloads (which triggers macOS privacy prompts) and deleting the original
/// download doesn't break sounds. Falls back to the original path if copying fails.
fn import_pack(path: &Path) -> PathBuf {
    let dir = library_dir();
    if path.parent() == Some(dir.as_path()) {
        return path.to_path_buf();
    }
    let Some(name) = path.file_name() else { return path.to_path_buf() };
    if std::fs::create_dir_all(&dir).is_err() {
        return path.to_path_buf();
    }
    let src = std::fs::read(path).ok();
    let stem = Path::new(name).file_stem().map_or_else(|| "pack".into(), |s| s.to_string_lossy().into_owned());
    for n in 1..100 {
        let dest = if n == 1 { dir.join(name) } else { dir.join(format!("{stem}-{n}.zip")) };
        match std::fs::read(&dest) {
            Ok(existing) if Some(&existing) == src.as_ref() => return dest,
            Ok(_) => continue, // a different pack with the same name
            Err(_) => {
                return match std::fs::copy(path, &dest) {
                    Ok(_) => dest,
                    Err(e) => {
                        crate::log::write(&format!("pack: couldn't copy into library: {e}"));
                        path.to_path_buf()
                    }
                }
            }
        }
    }
    path.to_path_buf()
}

/// Delete library copies no slot uses any more, so the folder holds at most two packs.
fn prune_library(in_use: &[&Option<PathBuf>]) {
    let Ok(entries) = std::fs::read_dir(library_dir()) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if !in_use.iter().any(|u| u.as_deref() == Some(p.as_path())) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn ago(then: u64, now: u64) -> String {
    let d = now.saturating_sub(then);
    let plural = |n: u64, unit: &str| if n == 1 { format!("1 {unit} ago") } else { format!("{n} {unit}s ago") };
    match d {
        0..=59 => "just now".into(),
        60..=3599 => plural(d / 60, "minute"),
        3600..=86_399 => plural(d / 3600, "hour"),
        _ => plural(d / 86_400, "day"),
    }
}

/// One long-lived thread. It sleeps on a channel: a message means "check now if due"
/// (manual checks reset `last_check` to 0 first); otherwise it wakes hourly to see whether a
/// day has passed. Only one request is ever in flight.
fn spawn_updater(auto: Arc<AtomicBool>, last_check: Arc<AtomicU64>) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    let _ = std::thread::Builder::new().name("mechkeys-updates".into()).spawn(move || {
        let mut first = true;
        loop {
            let manual = if first {
                first = false;
                false
            } else {
                match rx.recv_timeout(Duration::from_secs(3600)) {
                    Ok(()) => true,
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            };
            while rx.try_recv().is_ok() {} // collapse repeated clicks into one check
            let last = last_check.load(Relaxed);
            let due = now().saturating_sub(last) >= DAY;
            if !(due && (auto.load(Relaxed) || (manual && last == 0))) {
                continue;
            }
            platform::post(Box::new(|app: &mut App| app.update_checking()));
            let result = check_latest();
            if result.is_some() {
                last_check.store(now(), Relaxed);
            }
            platform::post(Box::new(move |app: &mut App| app.update_finished(result)));
        }
    });
    tx
}

/// None = request failed; Some(None) = up to date; Some(Some((version, url))) = newer release.
fn check_latest() -> Option<Option<(String, String)>> {
    let body = platform::http_get(RELEASES_API)?;
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    if !is_newer(tag, VERSION) {
        return Some(None);
    }
    let asset = json
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|a| a.iter().find(|x| x.get("name").and_then(|n| n.as_str()) == Some(ASSET)))
        .and_then(|a| a.get("browser_download_url"))
        .and_then(|u| u.as_str());
    let page = json.get("html_url").and_then(|u| u.as_str());
    let url = asset.or(page).unwrap_or("https://github.com/rajatpaymint/mechkeys/releases/latest");
    // Only ever open GitHub links.
    let url = if url.starts_with("https://github.com/") { url } else { "https://github.com/rajatpaymint/mechkeys/releases/latest" };
    Some(Some((tag.trim_start_matches('v').to_string(), url.to_string())))
}

fn parse_version(v: &str) -> Option<[u64; 3]> {
    let mut parts = v.trim().trim_start_matches('v').split(['.', '-', '+']);
    let mut out = [0u64; 3];
    for slot in &mut out {
        *slot = parts.next()?.parse().ok()?;
    }
    Some(out)
}

pub fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse_version(tag), parse_version(current)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("v1.2.0", "1.1.9"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
    }

    #[test]
    fn ago_text() {
        assert_eq!(ago(0, 30), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7200), "2 hours ago");
        assert_eq!(ago(0, 3 * 86_400), "3 days ago");
    }
}
