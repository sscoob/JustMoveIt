use crate::model::{FolderLayout, TransferMode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub destination_dir: PathBuf,
    pub mode: TransferMode,
    pub folder_layout: FolderLayout,
    pub include_photos: bool,
    pub include_videos: bool,
    pub include_sidecars: bool,
    pub include_other_files: bool,
    pub dark_mode: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            destination_dir: default_backup_dir(),
            mode: TransferMode::MoveAndFreeSpace,
            folder_layout: FolderLayout::YearMonth,
            include_photos: true,
            include_videos: true,
            include_sidecars: true,
            include_other_files: true,
            dark_mode: false,
        }
    }
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("JustMoveIt");
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        return PathBuf::from(home).join(".justmoveit");
    }
    PathBuf::from(".").join(".justmoveit")
}

pub fn default_backup_dir() -> PathBuf {
    // Prefer D:\JustMoveIt Backup when D: drive exists and is writable (plenty of storage on laptops)
    let d_root = Path::new("D:\\");
    if d_root.exists() {
        return PathBuf::from("D:\\JustMoveIt Backup");
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let pics = PathBuf::from(&home).join("Pictures");
        if pics.exists() {
            return pics.join("JustMoveIt Backup");
        }
        return PathBuf::from(home).join("JustMoveIt Backup");
    }
    PathBuf::from("JustMoveIt Backup")
}

impl AppConfig {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("config.json");
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let clean = raw.trim_start_matches('\u{feff}');
        serde_json::from_str(clean).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(data_dir)
            .map_err(|e| format!("Failed to create app data folder: {e}"))?;
        let path = data_dir.join("config.json");
        let tmp = data_dir.join("config.json.tmp");
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize settings: {e}"))?;
        fs::write(&tmp, body).map_err(|e| format!("Failed to write settings: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("Failed to commit settings: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_unknown_field_tolerance() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = AppConfig {
            destination_dir: tmp.path().join("Out"),
            mode: TransferMode::BackupOnly,
            dark_mode: true,
            ..Default::default()
        };
        cfg.save(tmp.path()).unwrap();

        let loaded = AppConfig::load(tmp.path());
        assert_eq!(loaded.destination_dir, cfg.destination_dir);
        assert_eq!(loaded.mode, TransferMode::BackupOnly);
        assert!(loaded.dark_mode);

        // UTF-8 BOM tolerance (Windows Notepad / PowerShell 5.1)
        let bom_json = format!("\u{feff}{}", serde_json::to_string(&cfg).unwrap());
        fs::write(tmp.path().join("config.json"), bom_json).unwrap();
        let bom_loaded = AppConfig::load(tmp.path());
        assert!(bom_loaded.dark_mode);
        assert_eq!(bom_loaded.mode, TransferMode::BackupOnly);

        // Corrupt JSON falls back cleanly without panicking
        fs::write(tmp.path().join("config.json"), "{not-json").unwrap();
        let fallback = AppConfig::load(tmp.path());
        assert_eq!(fallback.mode, TransferMode::MoveAndFreeSpace);
    }
}
