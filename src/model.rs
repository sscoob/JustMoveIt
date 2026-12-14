use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKind {
    Photo,
    Video,
    Sidecar,
    File,
}

impl MediaKind {
    pub fn classify(filename: &str) -> Self {
        let ext = filename
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "heic" | "heif" | "png" | "dng" | "raw" | "cr2" | "nef" | "arw"
            | "webp" | "gif" | "tif" | "tiff" | "bmp" | "avif" => MediaKind::Photo,
            "mov" | "mp4" | "m4v" | "3gp" | "3g2" | "avi" | "mkv" | "webm" => MediaKind::Video,
            "aae" | "xmp" => MediaKind::Sidecar,
            _ => MediaKind::File,
        }
    }

    pub fn folder_name(self) -> &'static str {
        match self {
            MediaKind::Photo => "Photos",
            MediaKind::Video => "Videos",
            MediaKind::Sidecar => "Edits",
            MediaKind::File => "Files",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferMode {
    /// Copy to PC, SHA-256 verify on disk, then delete from iPhone to free space.
    MoveAndFreeSpace,
    /// Copy new items to PC and keep originals on iPhone.
    BackupOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderLayout {
    /// e.g. 2026/2026-12/IMG_0001.HEIC
    YearMonth,
    /// e.g. Photos/IMG_0001.HEIC, Videos/IMG_0002.MOV
    ByType,
    /// Keeps iPhone folder hierarchy (e.g. DCIM/100APPLE/IMG_0001.HEIC)
    OriginalFolders,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Ready,
    LockedOrUntrusted,
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub manufacturer: String,
    pub is_apple: bool,
    pub state: DeviceState,
    pub storage_total_bytes: u64,
    pub storage_free_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct DeviceItem {
    pub object_id: String,
    pub persistent_id: String,
    pub name: String,
    pub relative_folder: String,
    pub size: u64,
    pub created_at: DateTime<Utc>,
    pub kind: MediaKind,
    pub can_delete: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub device: Option<DeviceInfo>,
    pub all_devices: Vec<DeviceInfo>,
    pub items: Vec<DeviceItem>,
    pub new_items: Vec<DeviceItem>,
    pub already_synced_count: usize,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub sidecar_count: usize,
    pub total_new_bytes: u64,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TransferProgress {
    pub current_index: usize,
    pub total_items: usize,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub current_file: String,
    pub stage: String,
    pub speed_bytes_per_sec: f64,
    pub verified_count: usize,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct TransferSummary {
    pub mode: TransferMode,
    pub copied_count: usize,
    pub verified_count: usize,
    pub deleted_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub delete_failed_count: usize,
    pub bytes_copied: u64,
    pub bytes_freed: u64,
    pub cancelled: bool,
    pub destination: PathBuf,
    pub issues: Vec<String>,
    pub finished_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityRecord {
    pub timestamp: DateTime<Utc>,
    pub source: String,
    pub action: String,
    pub item_count: usize,
    pub bytes_moved: u64,
    pub bytes_freed: u64,
    pub destination: String,
    pub warnings: usize,
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_eta(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "calculating...".to_string();
    }
    let s = seconds.round() as u64;
    if s < 60 {
        format!("{}s left", s.max(1))
    } else if s < 3600 {
        format!("{}m {}s left", s / 60, s % 60)
    } else {
        format!("{}h {}m left", s / 3600, (s % 3600) / 60)
    }
}

/// Sanitizes a filename so it is always safe on Windows filesystems.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("file")
        .trim();

    let mut clean: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    while clean.ends_with('.') || clean.ends_with(' ') {
        clean.pop();
    }

    if clean.is_empty() || clean == "." || clean == ".." {
        clean = "unnamed_file".to_string();
    }

    // Protect against Windows reserved device names (CON, PRN, AUX, NUL, COM1..9, LPT1..9)
    let stem_upper = clean
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let is_reserved = matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        clean = format!("_{clean}");
    }

    if clean.len() > 200 {
        // Keep extension if possible
        if let Some((stem, ext)) = clean.rsplit_once('.') {
            let max_stem = 190usize.saturating_sub(ext.len().min(20));
            let truncated: String = stem.chars().take(max_stem).collect();
            let short_ext: String = ext.chars().take(20).collect();
            clean = format!("{truncated}.{short_ext}");
        } else {
            clean = clean.chars().take(200).collect();
        }
    }

    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_media_extensions() {
        assert_eq!(MediaKind::classify("IMG_0001.HEIC"), MediaKind::Photo);
        assert_eq!(MediaKind::classify("IMG_0001.jpg"), MediaKind::Photo);
        assert_eq!(MediaKind::classify("CLIP_99.MOV"), MediaKind::Video);
        assert_eq!(MediaKind::classify("IMG_0001.AAE"), MediaKind::Sidecar);
        assert_eq!(MediaKind::classify("Invoice.pdf"), MediaKind::File);
    }

    #[test]
    fn sanitizes_unsafe_windows_names() {
        assert_eq!(sanitize_filename("../../evil.txt"), "evil.txt");
        assert_eq!(sanitize_filename("a:b*c?d.jpg"), "a_b_c_d.jpg");
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("   "), "unnamed_file");
        assert_eq!(sanitize_filename("hello.jpg... "), "hello.jpg");
    }
}
