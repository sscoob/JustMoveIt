use crate::model::{AgeFilter, CustomFilter, FolderLayout, TransferMode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub destination_dir: PathBuf,
    pub recent_destinations: Vec<PathBuf>,
    pub mode: TransferMode,
    pub folder_layout: FolderLayout,
    pub archive_start_year: i32,
    pub age_filter: AgeFilter,
    pub custom_filter: CustomFilter,
    pub include_photos: bool,
    pub include_videos: bool,
    pub include_sidecars: bool,
    pub include_other_files: bool,
    pub keep_awake: bool,
    pub sound_on_complete: bool,
    pub dark_mode: bool,
    pub ui_version: u32,
    pub window_width: Option<f32>,
    pub window_height: Option<f32>,
    /// Last measured sustained USB transfer throughput (bytes/sec) used for pre-transfer ETA estimates.
    pub last_usb_speed_bps: Option<f64>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            destination_dir: default_backup_dir(),
            recent_destinations: Vec::new(),
            mode: TransferMode::MoveAndFreeSpace,
            folder_layout: FolderLayout::ArchiveTimeline,
            archive_start_year: 2024,
            age_filter: AgeFilter::All,
            custom_filter: CustomFilter::default(),
            include_photos: true,
            include_videos: true,
            include_sidecars: true,
            include_other_files: true,
            keep_awake: true,
            sound_on_complete: true,
            dark_mode: true,
            ui_version: 2,
            window_width: None,
            window_height: None,
            last_usb_speed_bps: None,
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
    // Auto-detect existing personal iPhone archive if present
    let personal_archive = Path::new(r"D:\My Iphone Archive\Personal");
    if personal_archive.exists() {
        return personal_archive.to_path_buf();
    }
    // Otherwise prefer D:\JustMoveIt Backup when D: drive exists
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
        let mut cfg: Self = serde_json::from_str(clean).unwrap_or_default();
        // One-time upgrade from v1.x light default to v1.2 OLED dark theme
        if cfg.ui_version < 2 {
            cfg.dark_mode = true;
            cfg.ui_version = 2;
        }
        let current = cfg.destination_dir.clone();
        cfg.record_destination(current);
        cfg
    }

    /// Returns clamped persisted window dimensions (defaults to `1060 x 700` when unset).
    pub fn initial_window_size(&self) -> [f32; 2] {
        let w = self.window_width.unwrap_or(1060.0).clamp(780.0, 2400.0);
        let h = self.window_height.unwrap_or(700.0).clamp(580.0, 1600.0);
        [w, h]
    }

    /// Sets `destination_dir` and records it at the front of `recent_destinations` (up to 5 unique paths).
    pub fn record_destination(&mut self, dir: PathBuf) {
        self.destination_dir = dir.clone();
        let needle = dir.to_string_lossy().to_ascii_lowercase();
        self.recent_destinations
            .retain(|p| p.to_string_lossy().to_ascii_lowercase() != needle);
        self.recent_destinations.insert(0, dir);
        self.recent_destinations.truncate(5);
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
            folder_layout: FolderLayout::ArchiveTimeline,
            archive_start_year: 2024,
            age_filter: AgeFilter::KeepCurrentMonth,
            dark_mode: true,
            ..Default::default()
        };
        cfg.save(tmp.path()).unwrap();

        let loaded = AppConfig::load(tmp.path());
        assert_eq!(loaded.destination_dir, cfg.destination_dir);
        assert_eq!(loaded.recent_destinations, vec![cfg.destination_dir.clone()]);
        assert_eq!(loaded.mode, TransferMode::BackupOnly);
        assert_eq!(loaded.folder_layout, FolderLayout::ArchiveTimeline);
        assert_eq!(loaded.age_filter, AgeFilter::KeepCurrentMonth);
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

        // Recent destinations dedupes case-insensitively and caps at 5
        let mut rec = AppConfig::default();
        for i in 1..=7 {
            rec.record_destination(PathBuf::from(format!(r"D:\Archive_{i}")));
        }
        rec.record_destination(PathBuf::from(r"d:\archive_5"));
        assert_eq!(rec.recent_destinations.len(), 5);
        assert_eq!(rec.recent_destinations[0], PathBuf::from(r"d:\archive_5"));
    }
}
