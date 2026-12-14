use chrono::{DateTime, Datelike, Duration, Local, Utc};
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
            MediaKind::Sidecar => "Photos",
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
    /// Photos / Videos / Files -> 03_March, 2024 ... 24_December, 2025 ... (oldest at top, latest going down)
    ArchiveTimeline,
    /// e.g. 2026/2026-12/IMG_0001.HEIC
    YearMonth,
    /// e.g. Photos/IMG_0001.HEIC, Videos/IMG_0002.MOV
    ByType,
    /// Keeps iPhone folder hierarchy (e.g. DCIM/100APPLE/IMG_0001.HEIC)
    OriginalFolders,
}

impl FolderLayout {
    pub fn short_label(self) -> &'static str {
        match self {
            FolderLayout::ArchiveTimeline => "Numbered Months (Photos/Videos → 24_December, 2025)",
            FolderLayout::YearMonth => "Year / Month (2025 / 2025-12)",
            FolderLayout::ByType => "By Type (Photos / Videos / Files)",
            FolderLayout::OriginalFolders => "Original iPhone Folders (DCIM / 100APPLE)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AgeFilter {
    #[default]
    All,
    KeepCurrentMonth,
    OlderThan30Days,
    OlderThan90Days,
}

impl AgeFilter {
    pub fn label(self) -> &'static str {
        match self {
            AgeFilter::All => "All new items",
            AgeFilter::KeepCurrentMonth => "Keep this month on iPhone",
            AgeFilter::OlderThan30Days => "Older than 30 days",
            AgeFilter::OlderThan90Days => "Older than 90 days",
        }
    }

    pub fn matches(self, created_at: DateTime<Utc>, now_utc: DateTime<Utc>) -> bool {
        match self {
            AgeFilter::All => true,
            AgeFilter::KeepCurrentMonth => {
                let item_local = created_at.with_timezone(&Local);
                let now_local = now_utc.with_timezone(&Local);
                (item_local.year(), item_local.month()) < (now_local.year(), now_local.month())
            }
            AgeFilter::OlderThan30Days => created_at <= now_utc - Duration::days(30),
            AgeFilter::OlderThan90Days => created_at <= now_utc - Duration::days(90),
        }
    }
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

#[derive(Debug, Clone)]
pub struct FolderPlanEntry {
    pub relative_dir: String,
    pub full_path: PathBuf,
    pub will_create: bool,
    pub item_count: usize,
    pub total_bytes: u64,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub sidecar_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub device: Option<DeviceInfo>,
    pub all_devices: Vec<DeviceInfo>,
    pub items: Vec<DeviceItem>,
    pub new_items: Vec<DeviceItem>,
    pub already_synced_count: usize,
    pub already_in_archive_count: usize,
    pub filtered_out_by_age_count: usize,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub sidecar_count: usize,
    pub total_new_bytes: u64,
    pub folder_plan: Vec<FolderPlanEntry>,
    pub new_folders_count: usize,
    pub dest_free_bytes: Option<u64>,
    pub inferred_start_year: i32,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TransferProgress {
    pub current_index: usize,
    pub total_items: usize,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub current_file: String,
    pub current_folder: String,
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
    pub folders_created: usize,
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
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("file").trim();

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
    let stem_upper = clean.split('.').next().unwrap_or("").to_ascii_uppercase();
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

    #[test]
    fn age_filter_matches_expected_cutoffs() {
        let now = Utc::now();
        let old = now - Duration::days(120);
        let recent = now - Duration::days(2);
        assert!(AgeFilter::All.matches(recent, now));
        assert!(AgeFilter::OlderThan30Days.matches(old, now));
        assert!(!AgeFilter::OlderThan30Days.matches(recent, now));
        assert!(AgeFilter::OlderThan90Days.matches(old, now));
        assert!(!AgeFilter::OlderThan90Days.matches(recent, now));
    }
}
