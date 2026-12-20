//! Persistent settings: one small JSON file in the per-user data folder.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub keyboard_pack: Option<PathBuf>,
    pub mouse_pack: Option<PathBuf>,
    /// 0–100.
    pub volume: u8,
    pub muted: bool,
    pub start_at_login: bool,
    pub auto_update: bool,
    /// Unix seconds of the last finished update check (0 = never).
    pub last_update_check: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keyboard_pack: None,
            mouse_pack: None,
            volume: 70,
            muted: false,
            start_at_login: false,
            auto_update: true,
            last_update_check: 0,
        }
    }
}

/// macOS: ~/Library/Application Support/MechKeys — Windows: %APPDATA%\MechKeys
pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", windows)))]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"));
    base.unwrap_or_else(std::env::temp_dir).join("MechKeys")
}

fn file() -> PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        let mut s: Settings = std::fs::read(file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.volume = s.volume.min(100);
        s
    }

    /// Write to a temp file then rename, so a crash mid-write can't corrupt settings.
    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join("settings.json.tmp");
        let Ok(json) = serde_json::to_vec_pretty(self) else { return };
        if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, file()).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let s: Settings = serde_json::from_str(r#"{"volume": 40}"#).unwrap();
        assert_eq!(s.volume, 40);
        assert!(s.auto_update);
        assert!(s.keyboard_pack.is_none());
    }
}
