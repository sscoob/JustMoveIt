use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Utc};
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
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CustomDateMode {
    #[default]
    OlderThanDays,
    BeforeDate,
    DateRange,
    AnyDate,
}

impl CustomDateMode {
    pub fn label(self) -> &'static str {
        match self {
            CustomDateMode::OlderThanDays => "Older than N days",
            CustomDateMode::BeforeDate => "Before date",
            CustomDateMode::DateRange => "Date range",
            CustomDateMode::AnyDate => "Any date",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomFilter {
    pub date_mode: CustomDateMode,
    pub older_than_days: u32,
    pub before_date: String,
    pub from_date: String,
    pub to_date: String,
    pub min_size_mb: u32,
}

impl Default for CustomFilter {
    fn default() -> Self {
        let now = Local::now().date_naive();
        let before = now - Duration::days(60);
        let from = now - Duration::days(365);
        Self {
            date_mode: CustomDateMode::OlderThanDays,
            older_than_days: 60,
            before_date: before.format("%Y-%m-%d").to_string(),
            from_date: from.format("%Y-%m-%d").to_string(),
            to_date: before.format("%Y-%m-%d").to_string(),
            min_size_mb: 0,
        }
    }
}

impl CustomFilter {
    pub fn parse_date(raw: &str) -> Option<NaiveDate> {
        let s = raw.trim();
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .or_else(|_| NaiveDate::parse_from_str(s, "%Y/%m/%d"))
            .ok()
    }

    pub fn validation_error(&self) -> Option<String> {
        match self.date_mode {
            CustomDateMode::OlderThanDays | CustomDateMode::AnyDate => None,
            CustomDateMode::BeforeDate => {
                if Self::parse_date(&self.before_date).is_none() {
                    Some("Use YYYY-MM-DD format (example: 2026-09-15).".to_string())
                } else {
                    None
                }
            }
            CustomDateMode::DateRange => {
                let from = Self::parse_date(&self.from_date);
                let to = Self::parse_date(&self.to_date);
                match (from, to) {
                    (None, _) => Some("Start date must be YYYY-MM-DD (example: 2025-01-01).".to_string()),
                    (_, None) => Some("End date must be YYYY-MM-DD (example: 2026-09-15).".to_string()),
                    (Some(f), Some(t)) if f > t => {
                        Some("Start date must be on or before end date.".to_string())
                    }
                    _ => None,
                }
            }
        }
    }

    pub fn matches_date(&self, created_at: DateTime<Utc>, now_utc: DateTime<Utc>) -> bool {
        match self.date_mode {
            CustomDateMode::AnyDate => true,
            CustomDateMode::OlderThanDays => {
                // Clamp: chrono panics on huge day counts; ~1000 years already matches everything.
                let days = (self.older_than_days as i64).min(365_000);
                match now_utc.checked_sub_signed(Duration::days(days)) {
                    Some(cutoff) => created_at <= cutoff,
                    None => true,
                }
            }
            CustomDateMode::BeforeDate => {
                // Invalid date must match NOTHING (never everything): Move mode deletes what matches.
                let Some(cutoff) = Self::parse_date(&self.before_date) else {
                    return false;
                };
                created_at.with_timezone(&Local).date_naive() < cutoff
            }
            CustomDateMode::DateRange => {
                let (Some(from), Some(to)) = (
                    Self::parse_date(&self.from_date),
                    Self::parse_date(&self.to_date),
                ) else {
                    return false;
                };
                let d = created_at.with_timezone(&Local).date_naive();
                d >= from && d <= to
            }
        }
    }

    pub fn matches_size(&self, size_bytes: u64) -> bool {
        if self.min_size_mb == 0 {
            return true;
        }
        size_bytes >= (self.min_size_mb as u64).saturating_mul(1024 * 1024)
    }

    pub fn summary_label(&self) -> String {
        let mut parts = Vec::new();
        match self.date_mode {
            CustomDateMode::OlderThanDays => {
                parts.push(format!("Older than {}d", self.older_than_days));
            }
            CustomDateMode::BeforeDate => {
                parts.push(format!("Before {}", self.before_date.trim()));
            }
            CustomDateMode::DateRange => {
                parts.push(format!(
                    "{} → {}",
                    self.from_date.trim(),
                    self.to_date.trim()
                ));
            }
            CustomDateMode::AnyDate => {
                parts.push("Any date".to_string());
            }
        }
        if self.min_size_mb > 0 {
            parts.push(format!("≥ {} MB", self.min_size_mb));
        }
        parts.join(" · ")
    }
}

impl AgeFilter {
    pub fn label(self) -> &'static str {
        match self {
            AgeFilter::All => "All new items",
            AgeFilter::KeepCurrentMonth => "Keep this month",
            AgeFilter::OlderThan30Days => "Older than 30d",
            AgeFilter::OlderThan90Days => "Older than 90d",
            AgeFilter::Custom => "Custom",
        }
    }

    pub fn matches(self, created_at: DateTime<Utc>, now_utc: DateTime<Utc>) -> bool {
        self.matches_with_custom(created_at, 0, now_utc, None)
    }

    pub fn matches_with_custom(
        self,
        created_at: DateTime<Utc>,
        size_bytes: u64,
        now_utc: DateTime<Utc>,
        custom: Option<&CustomFilter>,
    ) -> bool {
        match self {
            AgeFilter::All => true,
            AgeFilter::KeepCurrentMonth => {
                let item_local = created_at.with_timezone(&Local);
                let now_local = now_utc.with_timezone(&Local);
                (item_local.year(), item_local.month()) < (now_local.year(), now_local.month())
            }
            AgeFilter::OlderThan30Days => created_at <= now_utc - Duration::days(30),
            AgeFilter::OlderThan90Days => created_at <= now_utc - Duration::days(90),
            AgeFilter::Custom => match custom {
                Some(cf) => cf.matches_date(created_at, now_utc) && cf.matches_size(size_bytes),
                None => true,
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    pub stage: String,
    pub current_folder: String,
    pub folders_scanned: usize,
    pub folders_total: usize,
    pub items_found: usize,
    pub bytes_found: u64,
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
    pub read_only: bool,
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
    /// Top largest files (filename, bytes) landing in this folder, for the expandable preview inspector.
    pub sample_files: Vec<(String, u64)>,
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
    pub photo_bytes: u64,
    pub video_bytes: u64,
    pub file_bytes: u64,
    pub total_new_bytes: u64,
    pub folder_plan: Vec<FolderPlanEntry>,
    /// Maps `DeviceItem::object_id` -> planned `relative_dir` for instant per-folder selection filtering.
    pub planned_folder_by_id: std::collections::HashMap<String, String>,
    pub new_folders_count: usize,
    pub dest_free_bytes: Option<u64>,
    pub inferred_start_year: i32,
    pub zero_byte_count: usize,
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
    pub elapsed_secs: f64,
    pub peak_bytes_per_sec: f64,
    pub created_folder_names: Vec<String>,
    pub transcode_detected: bool,
    pub slow_transfer: bool,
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

pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "0s".to_string();
    }
    if seconds < 1.0 {
        return "< 1s".to_string();
    }
    if seconds < 60.0 {
        return format!("{seconds:.1}s");
    }
    let s = seconds.round() as u64;
    if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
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

    if clean.encode_utf16().count() > 200 {
        fn take_utf16(s: &str, max_units: usize) -> String {
            let mut out = String::new();
            let mut units = 0usize;
            for ch in s.chars() {
                let len = ch.len_utf16();
                if units + len > max_units {
                    break;
                }
                out.push(ch);
                units += len;
            }
            out
        }
        if let Some((stem, ext)) = clean.rsplit_once('.') {
            let short_ext = take_utf16(ext, 20);
            let max_stem = 199usize.saturating_sub(short_ext.encode_utf16().count());
            let truncated = take_utf16(stem, max_stem);
            clean = format!("{truncated}.{short_ext}");
        } else {
            clean = take_utf16(&clean, 200);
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
    fn invalid_custom_dates_match_nothing_and_huge_days_never_panic() {
        let now = Utc::now();
        let old = now - Duration::days(400);
        let mut cf = CustomFilter {
            date_mode: CustomDateMode::BeforeDate,
            before_date: "2026-02-30".into(),
            ..CustomFilter::default()
        };
        assert!(!cf.matches_date(old, now));
        cf.date_mode = CustomDateMode::DateRange;
        cf.from_date = "garbage".into();
        assert!(!cf.matches_date(old, now));
        cf.date_mode = CustomDateMode::OlderThanDays;
        cf.older_than_days = u32::MAX;
        assert!(!cf.matches_date(old, now));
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

    #[test]
    fn formats_durations_cleanly() {
        assert_eq!(format_duration(0.3), "< 1s");
        assert_eq!(format_duration(12.44), "12.4s");
        assert_eq!(format_duration(138.0), "2m 18s");
        assert_eq!(format_duration(3725.0), "1h 02m");
    }
}
