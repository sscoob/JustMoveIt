use crate::archive::{
    extract_media_date_for_name, natural_folder_sort_key, normalize_iphone_stem, ArchiveIndex,
};
use crate::config::AppConfig;
use crate::device::DeviceBackend;
use crate::manifest::{ManifestEntry, SyncManifest};
use crate::model::{
    format_bytes, sanitize_filename, ActivityRecord, DeviceInfo, DeviceItem, DeviceState,
    FolderLayout, FolderPlanEntry, MediaKind, ScanProgress, ScanResult, TransferMode,
    TransferProgress, TransferSummary,
};
use crate::system::{free_disk_space_bytes, play_done_chime, KeepAwakeGuard};
use chrono::{DateTime, Datelike, Local, Utc};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File, FileTimes};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DISK_SPACE_BUFFER_BYTES: u64 = 256 * 1024 * 1024; // 256 MB safety headroom
const LOW_IPHONE_FREE_BYTES: u64 = 500 * 1024 * 1024; // 500 MB iOS transfer buffer warning threshold
const IO_BUF_SIZE: usize = 1024 * 1024; // 1 MB buffered I/O & SHA-256 readback buffer
const DELETE_BATCH_SIZE: usize = 48; // Batch iOS PTP deletes to avoid per-item SQLite thrash
const REOPEN_EVERY_DELETES: usize = 400; // Refresh WPD/PTP session to prevent long-run iOS throttling

/// 5-second sliding window throughput meter so displayed MB/s & ETA reflect true live speed
/// rather than a decaying cumulative average from second 0.
pub struct SpeedMeter {
    started_at: Instant,
    samples: VecDeque<(Instant, u64)>,
}

impl SpeedMeter {
    pub fn new() -> Self {
        let now = Instant::now();
        let mut samples = VecDeque::with_capacity(64);
        samples.push_back((now, 0));
        Self {
            started_at: now,
            samples,
        }
    }

    pub fn record(&mut self, total_bytes: u64) -> f64 {
        let now = Instant::now();
        let should_push = self
            .samples
            .back()
            .map(|(t, b)| {
                total_bytes != *b && now.duration_since(*t) >= Duration::from_millis(80)
            })
            .unwrap_or(true);
        if should_push {
            self.samples.push_back((now, total_bytes));
        }

        let window = Duration::from_secs(5);
        while self.samples.len() > 2 {
            if let Some((front_t, _)) = self.samples.front() {
                if now.duration_since(*front_t) > window {
                    self.samples.pop_front();
                    continue;
                }
            }
            break;
        }

        if let Some((old_t, old_b)) = self.samples.front() {
            let dt = now.duration_since(*old_t).as_secs_f64();
            if dt >= 0.25 && total_bytes >= *old_b {
                return (total_bytes - *old_b) as f64 / dt;
            }
        }
        let elapsed = now.duration_since(self.started_at).as_secs_f64().max(0.05);
        total_bytes as f64 / elapsed
    }
}

impl Default for SpeedMeter {
    fn default() -> Self {
        Self::new()
    }
}

/// Hashing writer wrapper that computes SHA-256 on the fly while writing to disk.
struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finish(mut self) -> io::Result<(W, String)> {
        self.inner.flush()?;
        let digest = hex::encode(self.hasher.finalize());
        Ok((self.inner, digest))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn set_open_file_modified_time(file: &File, dt: DateTime<Utc>) {
    let secs = dt.timestamp().max(0) as u64;
    if let Some(sys_t) = UNIX_EPOCH.checked_add(Duration::from_secs(secs)) {
        let _ = file.set_times(FileTimes::new().set_modified(sys_t));
    }
}

pub fn set_file_modified_time(path: &Path, dt: DateTime<Utc>) {
    let secs = dt.timestamp().max(0) as u64;
    if let Some(sys_t) = UNIX_EPOCH.checked_add(Duration::from_secs(secs)) {
        if let Ok(f) = fs::OpenOptions::new().write(true).open(path) {
            let _ = f.set_times(FileTimes::new().set_modified(sys_t));
        }
    }
}

pub fn sha256_file(path: &Path) -> Result<(u64, String), String> {
    let mut buf = vec![0u8; IO_BUF_SIZE];
    sha256_file_with_buf(path, &mut buf)
}

pub fn sha256_file_with_buf(path: &Path, buf: &mut [u8]) -> Result<(u64, String), String> {
    let never_cancel = AtomicBool::new(false);
    sha256_file_with_buf_cancel(path, buf, &never_cancel)
}

pub fn sha256_file_with_buf_cancel(
    path: &Path,
    buf: &mut [u8],
    cancel: &AtomicBool,
) -> Result<(u64, String), String> {
    let mut f = File::open(path)
        .map_err(|e| format!("Verification failed opening {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled by user".to_string());
        }
        let n = f
            .read(buf)
            .map_err(|e| format!("Verification failed reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hex::encode(hasher.finalize())))
}

pub fn item_enabled(kind: MediaKind, cfg: &AppConfig) -> bool {
    match kind {
        MediaKind::Photo => cfg.include_photos,
        MediaKind::Video => cfg.include_videos,
        MediaKind::Sidecar => cfg.include_sidecars,
        MediaKind::File => cfg.include_other_files,
    }
}

/// Builds a pairing lookup so `.AAE`/`.XMP` sidecars (including `IMG_O####.AAE` / `IMG_E####.AAE`)
/// and Live Photo `.MOV` companions inherit the exact media type and date of their sibling photo
/// in the same folder (e.g. `IMG_4821.AAE` / `IMG_4821.MOV` -> `IMG_4821.HEIC`).
pub fn build_sidecar_pair_map(
    items: &[DeviceItem],
) -> HashMap<(String, String), (MediaKind, DateTime<Utc>)> {
    let mut map = HashMap::new();
    for item in items {
        if matches!(item.kind, MediaKind::Photo | MediaKind::Video) {
            if let Some(stem) = file_stem_lower(&item.name) {
                let folder = item.relative_folder.to_ascii_lowercase();
                let normalized = normalize_iphone_stem(&stem);
                for key_stem in [stem.clone(), normalized] {
                    let key = (folder.clone(), key_stem);
                    // Prefer Photo over Video if Live Photo has both .HEIC and .MOV with same stem
                    map.entry(key)
                        .and_modify(|existing: &mut (MediaKind, DateTime<Utc>)| {
                            if item.kind == MediaKind::Photo {
                                *existing = (item.kind, item.created_at);
                            }
                        })
                        .or_insert((item.kind, item.created_at));
                }
            }
        }
    }
    map
}

fn file_stem_lower(name: &str) -> Option<String> {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name).trim();
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_ascii_lowercase())
    }
}

pub fn effective_category_and_date(
    item: &DeviceItem,
    sidecar_pairs: &HashMap<(String, String), (MediaKind, DateTime<Utc>)>,
) -> (&'static str, DateTime<Utc>) {
    if let Some(stem) = file_stem_lower(&item.name) {
        let folder = item.relative_folder.to_ascii_lowercase();
        let norm = normalize_iphone_stem(&stem);
        let found = sidecar_pairs
            .get(&(folder.clone(), stem))
            .or_else(|| sidecar_pairs.get(&(folder, norm)));
        if let Some(&(parent_kind, parent_dt)) = found {
            if item.kind == MediaKind::Sidecar {
                return (parent_kind.folder_name(), parent_dt);
            }
            // Live Photo `.MOV` companion inherits sibling photo date so midnight shots stay in same month
            if item.kind == MediaKind::Video
                && parent_kind == MediaKind::Photo
                && item.name.to_ascii_lowercase().ends_with(".mov")
            {
                return (item.kind.folder_name(), parent_dt);
            }
        }
    }
    (item.kind.folder_name(), item.created_at)
}

/// Returns strict delete-order rank:
/// - `0`: original media/files (deleted first)
/// - `1`: iOS edited renditions (`IMG_E1234.*` or `ABCD` + `E` + digits, never `VACATION_EVENING.MP4`)
/// - `2`: `.AAE` / `.XMP` sidecars (deleted last)
pub(crate) fn delete_sort_rank(filename: &str) -> u8 {
    let upper = filename.to_ascii_uppercase();
    if upper.ends_with(".AAE") || upper.ends_with(".XMP") {
        return 2;
    }
    let stem = upper.rsplit_once('.').map(|(s, _)| s).unwrap_or(&upper);
    let b = stem.as_bytes();
    // Match `IMG_E1234` (or `ABC_E1234`) where `_E` is immediately followed by an ASCII digit
    let is_underscore_e = b.len() >= 6
        && b[..3].iter().all(|c| c.is_ascii_alphabetic())
        && b[3] == b'_'
        && b[4] == b'E'
        && b[5].is_ascii_digit();
    // Match 4-letter + E + digits (e.g. `ABCDE1234`)
    let is_four_letter_e = b.len() >= 6
        && b[..4].iter().all(|c| c.is_ascii_alphabetic())
        && b[4] == b'E'
        && b[5].is_ascii_digit();
    if is_underscore_e || is_four_letter_e {
        1
    } else {
        0
    }
}

/// Detects iOS default `Settings -> Photos -> Transfer to Mac or PC -> Automatic` transcoding,
/// where WPD reports the original `.HEIC`/`.MOV` size while `GetStream` delivers transcoded JPEG/MP4 bytes.
fn detect_ios_transcode_mismatch(
    part_path: &Path,
    filename: &str,
    expected_size: u64,
    written_size: u64,
) -> bool {
    if expected_size == 0 || written_size == 0 || written_size == expected_size {
        return false;
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let Ok(mut f) = File::open(part_path) else {
        return false;
    };
    let mut head = [0u8; 16];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    if n < 4 {
        return false;
    }
    // HEIC/HEIF file streamed as JPEG (FF D8 FF)
    if matches!(ext.as_str(), "heic" | "heif") && head[0] == 0xFF && head[1] == 0xD8 && head[2] == 0xFF
    {
        return true;
    }
    // MOV/HEVC file transcoded on the fly to MP4/H.264 (clean ftyp box with distinct byte length)
    if ext == "mov" && n >= 12 && &head[4..8] == b"ftyp" {
        return true;
    }
    false
}

/// Inserts or updates a folder entry in `plan_map` (shared between USB scan and Organize PC).
pub(crate) fn record_folder_plan_entry(
    plan_map: &mut BTreeMap<String, FolderPlanEntry>,
    rel_dir: String,
    full_dir: PathBuf,
    will_create: bool,
    item: &DeviceItem,
) {
    let entry = plan_map.entry(rel_dir.clone()).or_insert_with(|| FolderPlanEntry {
        relative_dir: rel_dir,
        full_path: full_dir,
        will_create,
        item_count: 0,
        total_bytes: 0,
        photo_count: 0,
        video_count: 0,
        file_count: 0,
        sidecar_count: 0,
        sample_files: Vec::new(),
    });
    entry.item_count += 1;
    entry.total_bytes = entry.total_bytes.saturating_add(item.size);
    record_sample_file(&mut entry.sample_files, item.name.clone(), item.size);
    match item.kind {
        MediaKind::Photo => entry.photo_count += 1,
        MediaKind::Video => entry.video_count += 1,
        MediaKind::File => entry.file_count += 1,
        MediaKind::Sidecar => entry.sidecar_count += 1,
    }
}

/// Resolves `(full_dest_file_path, relative_folder_display, folder_will_be_created)` for an item.
pub fn resolve_item_destination(
    base_dir: &Path,
    item: &DeviceItem,
    effective_category: &str,
    effective_date: DateTime<Utc>,
    layout: FolderLayout,
    archive_index: &ArchiveIndex,
) -> (PathBuf, String, bool) {
    let safe_name = sanitize_filename(&item.name);
    let local_dt = effective_date.with_timezone(&Local);
    let year = local_dt.year();
    let month = local_dt.month();

    match layout {
        FolderLayout::ArchiveTimeline => {
            let (folder, rel, will_create) =
                archive_index.resolve_folder(base_dir, effective_category, year, month);
            (folder.join(safe_name), rel, will_create)
        }
        FolderLayout::YearMonth => {
            let y = format!("{year:04}");
            let ym = format!("{year:04}-{month:02}");
            let folder = base_dir.join(&y).join(&ym);
            let will_create = !folder.exists();
            (folder.join(safe_name), format!("{y}\\{ym}"), will_create)
        }
        FolderLayout::ByType => {
            let folder = base_dir.join(effective_category);
            let will_create = !folder.exists();
            (
                folder.join(safe_name),
                effective_category.to_string(),
                will_create,
            )
        }
        FolderLayout::OriginalFolders => {
            let mut folder = base_dir.to_path_buf();
            let mut rel_parts = Vec::new();
            for part in item.relative_folder.split(['/', '\\']) {
                let p = part.trim();
                if p.is_empty() || p == "." || p == ".." {
                    continue;
                }
                let clean = sanitize_filename(p);
                folder.push(&clean);
                rel_parts.push(clean);
            }
            let rel = if rel_parts.is_empty() {
                ".".to_string()
            } else {
                rel_parts.join("\\")
            };
            let will_create = !folder.exists();
            (folder.join(safe_name), rel, will_create)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestResolution {
    WriteTo(PathBuf),
    AlreadyIdentical(PathBuf),
}

/// Resolves a destination path cleanly:
/// - If `desired` does not exist -> `Ok(DestResolution::WriteTo(desired))`
/// - If `desired` (or a `_2`..`_9999` sibling) exists and matches exact size + SHA-256 -> `Ok(DestResolution::AlreadyIdentical(matched_path))`
/// - Otherwise picks `stem_2.ext`, `stem_3.ext`, ... without ever overwriting existing files.
pub fn resolve_unique_or_identical(
    desired: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Result<DestResolution, String> {
    let mut buf = vec![0u8; IO_BUF_SIZE];
    resolve_unique_or_identical_with_buf(desired, expected_size, expected_hash, &mut buf)
}

pub fn resolve_unique_or_identical_with_buf(
    desired: &Path,
    expected_size: u64,
    expected_hash: &str,
    buf: &mut [u8],
) -> Result<DestResolution, String> {
    if !desired.exists() {
        return Ok(DestResolution::WriteTo(desired.to_path_buf()));
    }

    if let Ok(meta) = fs::metadata(desired) {
        if meta.len() == expected_size {
            if let Ok((_, existing_hash)) = sha256_file_with_buf(desired, buf) {
                if existing_hash == expected_hash {
                    return Ok(DestResolution::AlreadyIdentical(desired.to_path_buf()));
                }
            }
        }
    }

    let parent = desired.parent().unwrap_or_else(|| Path::new("."));
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = desired.extension().and_then(|s| s.to_str());

    for n in 2..=9999u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem}_{n}.{e}"),
            _ => format!("{stem}_{n}"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return Ok(DestResolution::WriteTo(candidate));
        }
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.len() == expected_size {
                if let Ok((_, h)) = sha256_file_with_buf(&candidate, buf) {
                    if h == expected_hash {
                        return Ok(DestResolution::AlreadyIdentical(candidate));
                    }
                }
            }
        }
    }

    Err(format!(
        "Too many filename collisions for {}",
        desired.display()
    ))
}

/// Removes orphaned `.jmi-part` temp files left in `.jmi-staging` by a previously killed run.
pub fn cleanup_stale_staging_parts(staging_dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(staging_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".jmi-part"))
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Keeps up to the 5 largest files (descending by size, then name) for folder inspection previews.
pub(crate) fn record_sample_file(samples: &mut Vec<(String, u64)>, name: String, size: u64) {
    const LIMIT: usize = 5;
    if samples.len() == LIMIT {
        if let Some((_, smallest)) = samples.last() {
            if size < *smallest {
                return;
            }
        }
    }
    samples.push((name, size));
    samples.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    samples.truncate(LIMIT);
}

pub fn build_scan_result(
    all_devices: Vec<DeviceInfo>,
    device: Option<DeviceInfo>,
    items: Vec<DeviceItem>,
    cfg: &AppConfig,
    manifest: &SyncManifest,
) -> ScanResult {
    let archive_index = ArchiveIndex::scan(&cfg.destination_dir, cfg.archive_start_year);
    let dest_free = free_disk_space_bytes(&cfg.destination_dir);

    let mut res = ScanResult {
        device: device.clone(),
        all_devices,
        dest_free_bytes: dest_free,
        inferred_start_year: archive_index.inferred_start_year(),
        ..ScanResult::default()
    };

    let Some(dev) = device else {
        return res;
    };

    if dev.state == DeviceState::LockedOrUntrusted {
        res.warning = Some(
            "Unlock your iPhone and tap 'Trust' on screen so JustMoveIt can see your photos and videos."
                .to_string(),
        );
        return res;
    }

    let now_utc = Utc::now();
    let sidecar_pairs = build_sidecar_pair_map(&items);
    let mut plan_map: BTreeMap<String, FolderPlanEntry> = BTreeMap::new();
    let mut new_items = Vec::new();

    for item in &items {
        if !item_enabled(item.kind, cfg) {
            continue;
        }
        // In BackupOnly mode, skip items already recorded in manifest.
        // In MoveAndFreeSpace mode, if an item is STILL physically present on the iPhone right now,
        // NEVER skip it — keep it in the queue so JustMoveIt verifies the PC copy and deletes it!
        if cfg.mode == TransferMode::BackupOnly
            && manifest.is_synced_for_mode(&dev.id, item, cfg.mode)
        {
            res.already_synced_count += 1;
            continue;
        }

        let (eff_cat, eff_date) = effective_category_and_date(item, &sidecar_pairs);

        if !cfg.age_filter.matches_with_custom(
            eff_date,
            item.size,
            now_utc,
            Some(&cfg.custom_filter),
        ) {
            res.filtered_out_by_age_count += 1;
            continue;
        }

        let (dest_file, rel_dir, will_create) = resolve_item_destination(
            &cfg.destination_dir,
            item,
            eff_cat,
            eff_date,
            cfg.folder_layout,
            &archive_index,
        );

        // In BackupOnly mode, skip files that already exist in your manual archive at the exact same path & byte size.
        // In MoveAndFreeSpace mode, keep them in the queue so full SHA-256 comparison verifies 100% before deleting from iPhone!
        if cfg.mode == TransferMode::BackupOnly && item.size > 0 {
            if let Ok(meta) = fs::metadata(&dest_file) {
                if meta.len() == item.size {
                    res.already_in_archive_count += 1;
                    continue;
                }
            }
        }

        match item.kind {
            MediaKind::Photo => {
                res.photo_count += 1;
                res.photo_bytes = res.photo_bytes.saturating_add(item.size);
            }
            MediaKind::Video => {
                res.video_count += 1;
                res.video_bytes = res.video_bytes.saturating_add(item.size);
            }
            MediaKind::Sidecar => {
                res.sidecar_count += 1;
                res.photo_bytes = res.photo_bytes.saturating_add(item.size);
            }
            MediaKind::File => {
                res.file_count += 1;
                res.file_bytes = res.file_bytes.saturating_add(item.size);
            }
        }
        if item.size == 0 {
            res.zero_byte_count += 1;
        }
        res.total_new_bytes = res.total_new_bytes.saturating_add(item.size);

        let full_dir = dest_file
            .parent()
            .unwrap_or(&cfg.destination_dir)
            .to_path_buf();
        res.planned_folder_by_id
            .insert(item.object_id.clone(), rel_dir.clone());
        record_folder_plan_entry(&mut plan_map, rel_dir, full_dir, will_create, item);

        new_items.push(item.clone());
    }

    // Sort so original media files are processed & deleted BEFORE edited renditions (IMG_E*) and .AAE sidecars.
    // iOS PTP deletes edited triples cleanly when the original asset is deleted first.
    new_items.sort_by_key(|i| {
        (
            delete_sort_rank(&i.name),
            i.created_at.timestamp(),
            i.name.clone(),
        )
    });

    let mut folder_plan: Vec<FolderPlanEntry> = plan_map.into_values().collect();
    folder_plan.sort_by(|a, b| {
        natural_folder_sort_key(&a.relative_dir).cmp(&natural_folder_sort_key(&b.relative_dir))
    });
    res.new_folders_count = folder_plan.iter().filter(|f| f.will_create).count();
    res.folder_plan = folder_plan;
    res.items = items;
    res.new_items = new_items;

    if let Some(free) = dest_free {
        if res.total_new_bytes > 0
            && res.total_new_bytes.saturating_add(DISK_SPACE_BUFFER_BYTES) > free
        {
            res.warning = Some(format!(
                "Low disk space on destination drive: {} needed, only {} free.",
                format_bytes(res.total_new_bytes),
                format_bytes(free)
            ));
        }
    }
    if res.warning.is_none() && dev.read_only && cfg.mode == TransferMode::MoveAndFreeSpace {
        res.warning = Some(
            "iPhone opened in read-only mode. Copies will succeed, but Move & Free Space may be unable to delete originals — try reconnecting USB."
                .to_string(),
        );
    }
    if res.warning.is_none()
        && dev.storage_total_bytes > 0
        && dev.storage_free_bytes < LOW_IPHONE_FREE_BYTES
        && !res.new_items.is_empty()
    {
        res.warning = Some(format!(
            "iPhone is almost full ({} free) — USB copies can stall or disconnect. Free ~1 GB first or move a smaller batch.",
            format_bytes(dev.storage_free_bytes)
        ));
    }
    if res.warning.is_none() && res.zero_byte_count > 0 {
        res.warning = Some(format!(
            "{} zero-byte item(s) detected (possible iCloud placeholder or incomplete file) — JustMoveIt will never auto-delete 0-byte items.",
            res.zero_byte_count
        ));
    }

    res
}

struct StagedItemJob {
    item: DeviceItem,
    part_path: PathBuf,
    eff_cat: &'static str,
    initial_date: DateTime<Utc>,
    written_bytes: u64,
    expected_sha: String,
}

struct VerifiedItemOutcome {
    item: DeviceItem,
    written_bytes: u64,
    expected_sha: String,
    final_path: Option<PathBuf>,
    copied_new: bool,
    skipped_identical: bool,
    created_folder: Option<PathBuf>,
    verified_ok: bool,
    issue: Option<String>,
}

struct PendingDelete {
    item: DeviceItem,
    written_bytes: u64,
    expected_sha: String,
    dest_path: String,
}

pub fn execute_transfer(
    backend: &mut dyn DeviceBackend,
    device: &DeviceInfo,
    items: &[DeviceItem],
    cfg: &AppConfig,
    manifest: &mut SyncManifest,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(TransferProgress),
) -> TransferSummary {
    let total_items = items.len();
    let total_bytes: u64 = items.iter().map(|i| i.size).sum();
    let started_at = Instant::now();
    let mut speed_meter = SpeedMeter::new();
    let mut peak_speed_bps: f64 = 0.0;

    let _awake = if cfg.keep_awake {
        Some(KeepAwakeGuard::acquire())
    } else {
        None
    };

    let mut summary = TransferSummary {
        mode: cfg.mode,
        copied_count: 0,
        verified_count: 0,
        deleted_count: 0,
        skipped_count: 0,
        failed_count: 0,
        delete_failed_count: 0,
        folders_created: 0,
        bytes_copied: 0,
        bytes_freed: 0,
        cancelled: false,
        destination: cfg.destination_dir.clone(),
        issues: Vec::new(),
        finished_at: Utc::now(),
        elapsed_secs: 0.0,
        peak_bytes_per_sec: 0.0,
        created_folder_names: Vec::new(),
        transcode_detected: false,
        slow_transfer: false,
    };

    if let Err(e) = fs::create_dir_all(&cfg.destination_dir) {
        summary.failed_count = total_items;
        summary.issues.push(format!(
            "Could not create backup folder {}: {e}",
            cfg.destination_dir.display()
        ));
        summary.finished_at = Utc::now();
        return summary;
    }

    // Disk space safety check before transferring a single byte
    if let Some(free) = free_disk_space_bytes(&cfg.destination_dir) {
        if total_bytes > 0 && total_bytes.saturating_add(DISK_SPACE_BUFFER_BYTES) > free {
            summary.failed_count = total_items;
            summary.issues.push(format!(
                "Not enough free space on destination drive ({} free, {} required + 256 MB safety buffer).",
                format_bytes(free),
                format_bytes(total_bytes)
            ));
            summary.finished_at = Utc::now();
            return summary;
        }
    }

    let archive_index = ArchiveIndex::scan(&cfg.destination_dir, cfg.archive_start_year);
    let sidecar_pairs = build_sidecar_pair_map(items);
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    let mut bytes_done_overall: u64 = 0;

    // Staging folder right inside destination drive so final rename is instant & atomic (same volume)
    let staging_dir = cfg.destination_dir.join(".jmi-staging");
    let _ = fs::create_dir_all(&staging_dir);
    let _ = cleanup_stale_staging_parts(&staging_dir);

    // Dedicated background verifier thread: extracts EXIF/MP4 date, atomically moves into sorted folder,
    // and runs full disk readback SHA-256 verification (required in Move mode) CONCURRENTLY while USB reads!
    let (verify_tx, verify_rx) = mpsc::sync_channel::<StagedItemJob>(6);
    let (done_tx, done_rx) = mpsc::channel::<VerifiedItemOutcome>();
    let verifier_dest_dir = cfg.destination_dir.clone();
    let verifier_layout = cfg.folder_layout;
    let verifier_archive = archive_index.clone();
    let verifier_need_readback = cfg.mode == TransferMode::MoveAndFreeSpace;
    type ResolvedDateMap = Arc<Mutex<HashMap<(String, String), DateTime<Utc>>>>;
    let resolved_dates: ResolvedDateMap = Arc::new(Mutex::new(HashMap::new()));
    let verifier_dates = Arc::clone(&resolved_dates);
    let verifier_handle = thread::spawn(move || {
        let mut read_buf = vec![0u8; IO_BUF_SIZE];
        while let Ok(job) = verify_rx.recv() {
            let folder_key = job.item.relative_folder.to_ascii_lowercase();
            let stem_key = file_stem_lower(&job.item.name);

            let true_date = if job.item.kind == MediaKind::Sidecar {
                // Share sibling photo/video's exact resolved EXIF date so `.AAE`/`.XMP` never split months!
                stem_key
                    .as_deref()
                    .and_then(|st| {
                        let norm = normalize_iphone_stem(st);
                        verifier_dates.lock().ok().and_then(|map| {
                            map.get(&(folder_key.clone(), st.to_string()))
                                .or_else(|| map.get(&(folder_key.clone(), norm)))
                                .copied()
                        })
                    })
                    .unwrap_or(job.initial_date)
            } else {
                let extracted =
                    extract_media_date_for_name(&job.part_path, &job.item.name, job.initial_date);
                if matches!(job.item.kind, MediaKind::Photo | MediaKind::Video) {
                    if let Some(st) = &stem_key {
                        let norm = normalize_iphone_stem(st);
                        if let Ok(mut map) = verifier_dates.lock() {
                            if job.item.kind == MediaKind::Photo
                                || !map.contains_key(&(folder_key.clone(), st.clone()))
                            {
                                map.insert((folder_key.clone(), st.clone()), extracted);
                                map.insert((folder_key.clone(), norm), extracted);
                            }
                        }
                    }
                }
                extracted
            };

            let (desired_path, _, _) = resolve_item_destination(
                &verifier_dest_dir,
                &job.item,
                job.eff_cat,
                true_date,
                verifier_layout,
                &verifier_archive,
            );

            let mut created_folder = None;
            if let Some(parent) = desired_path.parent() {
                let existed = parent.exists();
                if let Err(e) = fs::create_dir_all(parent) {
                    let _ = fs::remove_file(&job.part_path);
                    let _ = done_tx.send(VerifiedItemOutcome {
                        item: job.item.clone(),
                        written_bytes: job.written_bytes,
                        expected_sha: job.expected_sha,
                        final_path: None,
                        copied_new: false,
                        skipped_identical: false,
                        created_folder: None,
                        verified_ok: false,
                        issue: Some(format!("{}: failed to create folder ({e})", job.item.name)),
                    });
                    continue;
                }
                if !existed {
                    created_folder = Some(parent.to_path_buf());
                }
            }

            let mut copied_new = false;
            let mut skipped_identical = false;
            let final_path = match resolve_unique_or_identical_with_buf(
                &desired_path,
                job.written_bytes,
                &job.expected_sha,
                &mut read_buf,
            ) {
                Ok(DestResolution::WriteTo(target)) => {
                    if let Err(e) = fs::rename(&job.part_path, &target) {
                        let _ = fs::remove_file(&job.part_path);
                        let _ = done_tx.send(VerifiedItemOutcome {
                            item: job.item.clone(),
                            written_bytes: job.written_bytes,
                            expected_sha: job.expected_sha,
                            final_path: None,
                            copied_new: false,
                            skipped_identical: false,
                            created_folder,
                            verified_ok: false,
                            issue: Some(format!(
                                "{}: failed saving to final path ({e})",
                                job.item.name
                            )),
                        });
                        continue;
                    }
                    if true_date != job.initial_date {
                        set_file_modified_time(&target, true_date);
                    }
                    copied_new = true;
                    target
                }
                Ok(DestResolution::AlreadyIdentical(existing_path)) => {
                    let _ = fs::remove_file(&job.part_path);
                    skipped_identical = true;
                    existing_path
                }
                Err(e) => {
                    let _ = fs::remove_file(&job.part_path);
                    let _ = done_tx.send(VerifiedItemOutcome {
                        item: job.item.clone(),
                        written_bytes: job.written_bytes,
                        expected_sha: job.expected_sha,
                        final_path: None,
                        copied_new: false,
                        skipped_identical: false,
                        created_folder,
                        verified_ok: false,
                        issue: Some(format!("{}: {e}", job.item.name)),
                    });
                    continue;
                }
            };

            let (verified_ok, issue) = if verifier_need_readback {
                match sha256_file_with_buf(&final_path, &mut read_buf) {
                    Ok((disk_size, disk_sha))
                        if disk_size == job.written_bytes && disk_sha == job.expected_sha =>
                    {
                        (true, None)
                    }
                    Ok((disk_size, _)) => (
                        false,
                        Some(format!(
                            "{}: disk verification mismatch (size {disk_size} vs {}); original kept safely on iPhone",
                            job.item.name, job.written_bytes
                        )),
                    ),
                    Err(e) => (
                        false,
                        Some(format!(
                            "{}: disk verification failed ({e}); original kept safely on iPhone",
                            job.item.name
                        )),
                    ),
                }
            } else {
                // BackupOnly: stream SHA-256 already computed in HashingWriter; verify final size on disk
                match fs::metadata(&final_path) {
                    Ok(meta) if meta.len() == job.written_bytes => (true, None),
                    Ok(meta) => (
                        false,
                        Some(format!(
                            "{}: saved size mismatch ({} vs {})",
                            job.item.name,
                            meta.len(),
                            job.written_bytes
                        )),
                    ),
                    Err(e) => (
                        false,
                        Some(format!("{}: saved file check failed ({e})", job.item.name)),
                    ),
                }
            };

            let _ = done_tx.send(VerifiedItemOutcome {
                item: job.item,
                written_bytes: job.written_bytes,
                expected_sha: job.expected_sha,
                final_path: Some(final_path),
                copied_new,
                skipped_identical,
                created_folder,
                verified_ok,
                issue,
            });
        }
    });

    let mut pending_deletes: Vec<PendingDelete> = Vec::with_capacity(DELETE_BATCH_SIZE);
    let mut deletes_since_reopen: usize = 0;
    let mut fast_verify_buf = vec![0u8; IO_BUF_SIZE];
    let mut in_flight_verify: usize = 0;
    let mut last_rank: u8 = 0;
    let mut transcode_mismatches: usize = 0;

    let apply_verified_outcome = |out: VerifiedItemOutcome,
                                  summary: &mut TransferSummary,
                                  created_dirs: &mut HashSet<PathBuf>,
                                  manifest: &mut SyncManifest,
                                  pending_deletes: &mut Vec<PendingDelete>,
                                  device_id: &str,
                                  mode: TransferMode| {
        if let Some(dir) = out.created_folder {
            if created_dirs.insert(dir.clone()) {
                summary.folders_created += 1;
                let rel = dir
                    .strip_prefix(&summary.destination)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| dir.to_string_lossy().to_string());
                summary.created_folder_names.push(rel);
            }
        }
        if out.copied_new {
            summary.copied_count += 1;
            summary.bytes_copied = summary.bytes_copied.saturating_add(out.written_bytes);
        }
        if out.skipped_identical {
            summary.skipped_count += 1;
        }
        if !out.verified_ok {
            summary.failed_count += 1;
            if let Some(iss) = out.issue {
                summary.issues.push(iss);
            }
            return;
        }
        summary.verified_count += 1;

        let dest_str = out
            .final_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // Always record verified backup immediately (deleted_from_device=false until batch delete succeeds).
        // If persisting to manifest fails, NEVER delete the original from the iPhone!
        if let Err(e) = manifest.record_synced(ManifestEntry {
            device_id: device_id.to_string(),
            persistent_id: out.item.persistent_id.clone(),
            name: out.item.name.clone(),
            size: out.written_bytes,
            created_ts: out.item.created_at.timestamp(),
            sha256: out.expected_sha.clone(),
            dest_path: dest_str.clone(),
            deleted_from_device: false,
            synced_at: Utc::now(),
        }) {
            summary.delete_failed_count += usize::from(mode == TransferMode::MoveAndFreeSpace);
            summary.issues.push(format!(
                "{}: backed up safely, but manifest write failed ({e}); original kept safely on iPhone",
                out.item.name
            ));
            return;
        }

        if mode == TransferMode::MoveAndFreeSpace {
            // Never auto-delete 0-byte files (possible iCloud placeholder or broken WPD stream)
            if out.written_bytes == 0 {
                summary.delete_failed_count += 1;
                summary.issues.push(format!(
                    "{}: 0-byte file (possible iCloud placeholder or empty stream); kept safely on iPhone",
                    out.item.name
                ));
                return;
            }
            if !out.item.can_delete {
                summary.delete_failed_count += 1;
                summary.issues.push(format!(
                    "{}: backed up safely, but marked read-only on iPhone (cannot delete)",
                    out.item.name
                ));
                return;
            }
            pending_deletes.push(PendingDelete {
                item: out.item,
                written_bytes: out.written_bytes,
                expected_sha: out.expected_sha,
                dest_path: dest_str,
            });
        }
    };

    let flush_delete_batch = |backend: &mut dyn DeviceBackend,
                              device_id: &str,
                              pending: &mut Vec<PendingDelete>,
                              summary: &mut TransferSummary,
                              manifest: &mut SyncManifest,
                              deletes_since_reopen: &mut usize,
                              has_more_items: bool| {
        if pending.is_empty() {
            return;
        }
        // Durably flush manifest to storage BEFORE deleting anything permanently from iPhone!
        if let Err(e) = manifest.flush() {
            let skipped = pending.len();
            summary.delete_failed_count += skipped;
            summary.issues.push(format!(
                "Manifest could not be flushed to disk ({e}); kept {skipped} item(s) safely on iPhone"
            ));
            pending.clear();
            return;
        }

        let ids: Vec<String> = pending.iter().map(|p| p.item.object_id.clone()).collect();
        let results = backend.delete_items_batch(device_id, &ids);

        for (pd, res) in pending.drain(..).zip(results) {
            let final_res = match res {
                Ok(()) => Ok(()),
                Err(err) if err.to_ascii_lowercase().contains("busy") => {
                    thread::sleep(Duration::from_millis(200));
                    backend.delete_item(device_id, &pd.item.object_id)
                }
                Err(err) => Err(err),
            };
            match final_res {
                Ok(()) => {
                    summary.deleted_count += 1;
                    summary.bytes_freed = summary.bytes_freed.saturating_add(pd.written_bytes);
                    *deletes_since_reopen += 1;
                    if let Err(e) = manifest.record_synced(ManifestEntry {
                        device_id: device_id.to_string(),
                        persistent_id: pd.item.persistent_id,
                        name: pd.item.name.clone(),
                        size: pd.written_bytes,
                        created_ts: pd.item.created_at.timestamp(),
                        sha256: pd.expected_sha,
                        dest_path: pd.dest_path,
                        deleted_from_device: true,
                        synced_at: Utc::now(),
                    }) {
                        summary.issues.push(format!(
                            "{}: freed from iPhone, but manifest update failed ({e})",
                            pd.item.name
                        ));
                    }
                }
                Err(e) => {
                    summary.delete_failed_count += 1;
                    summary.issues.push(format!(
                        "{}: backed up safely, but could not remove from iPhone ({e})",
                        pd.item.name
                    ));
                }
            }
        }
        let _ = manifest.flush();

        // Periodically refresh WPD/PTP session on long Move runs so iOS doesn't throttle USB throughput!
        if has_more_items && *deletes_since_reopen >= REOPEN_EVERY_DELETES {
            *deletes_since_reopen = 0;
            let _ = backend.reopen_device(device_id);
        }
    };

    for (idx, item) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }

        // Strict rank barrier: when moving from originals (rank 0) -> edited renditions (rank 1) -> sidecars (rank 2),
        // wait for all in-flight verifications of the lower rank so:
        // 1) `.AAE` sidecars inherit exact extracted EXIF dates from their photos, and
        // 2) edited/sidecar fast-path deletes NEVER jump ahead of original assets in `pending_deletes`!
        let cur_rank = delete_sort_rank(&item.name);
        if cur_rank > last_rank {
            while in_flight_verify > 0 {
                match done_rx.recv() {
                    Ok(out) => {
                        in_flight_verify -= 1;
                        apply_verified_outcome(
                            out,
                            &mut summary,
                            &mut created_dirs,
                            manifest,
                            &mut pending_deletes,
                            &device.id,
                            cfg.mode,
                        );
                    }
                    Err(_) => break,
                }
            }
            last_rank = cur_rank;
        }

        // Non-blocking drain of completed background verifications
        while let Ok(out) = done_rx.try_recv() {
            in_flight_verify = in_flight_verify.saturating_sub(1);
            apply_verified_outcome(
                out,
                &mut summary,
                &mut created_dirs,
                manifest,
                &mut pending_deletes,
                &device.id,
                cfg.mode,
            );
        }

        // Flush batched deletes once we accumulate DELETE_BATCH_SIZE verified items
        if pending_deletes.len() >= DELETE_BATCH_SIZE {
            let spd = speed_meter.record(bytes_done_overall);
            peak_speed_bps = peak_speed_bps.max(spd);
            let safe_total = total_bytes.max(bytes_done_overall);
            on_progress(TransferProgress {
                current_index: idx + 1,
                total_items,
                bytes_done: bytes_done_overall,
                total_bytes: safe_total,
                current_file: format!("Batch freeing {} verified items", pending_deletes.len()),
                current_folder: String::new(),
                stage: "Freeing space".to_string(),
                speed_bytes_per_sec: spd,
                verified_count: summary.verified_count,
                freed_bytes: summary.bytes_freed,
            });
            flush_delete_batch(
                backend,
                &device.id,
                &mut pending_deletes,
                &mut summary,
                manifest,
                &mut deletes_since_reopen,
                true,
            );
        }

        let (eff_cat, initial_date) = effective_category_and_date(item, &sidecar_pairs);
        let (_, initial_rel_dir, _) = resolve_item_destination(
            &cfg.destination_dir,
            item,
            eff_cat,
            initial_date,
            cfg.folder_layout,
            &archive_index,
        );

        let safe_name = sanitize_filename(&item.name);
        let part_path = staging_dir.join(format!(".{idx:06}.jmi-part"));

        // Fast path for MoveAndFreeSpace: if an earlier run already copied & SHA-256 verified this exact file
        // to disk, verify the existing PC copy on SSD without re-downloading over USB, then queue for batch delete!
        if cfg.mode == TransferMode::MoveAndFreeSpace && item.size > 0 && item.can_delete {
            if let Some(prev) = manifest.find_existing(item).cloned() {
                let prev_path = PathBuf::from(&prev.dest_path);
                if !prev.sha256.is_empty()
                    && prev.size > 0
                    && prev_path.exists()
                    && prev.size == item.size
                {
                    match sha256_file_with_buf_cancel(&prev_path, &mut fast_verify_buf, cancel) {
                        Ok((disk_size, disk_sha))
                            if disk_size == prev.size && disk_sha == prev.sha256 =>
                        {
                            bytes_done_overall = bytes_done_overall.saturating_add(disk_size);
                            let safe_total = total_bytes.max(bytes_done_overall);
                            summary.skipped_count += 1;
                            summary.verified_count += 1;

                            let spd = speed_meter.record(bytes_done_overall);
                            peak_speed_bps = peak_speed_bps.max(spd);
                            on_progress(TransferProgress {
                                current_index: idx + 1,
                                total_items,
                                bytes_done: bytes_done_overall,
                                total_bytes: safe_total,
                                current_file: item.name.clone(),
                                current_folder: initial_rel_dir.clone(),
                                stage: "Freeing space (already backed up)".to_string(),
                                speed_bytes_per_sec: spd,
                                verified_count: summary.verified_count,
                                freed_bytes: summary.bytes_freed,
                            });

                            pending_deletes.push(PendingDelete {
                                item: item.clone(),
                                written_bytes: disk_size,
                                expected_sha: prev.sha256,
                                dest_path: prev.dest_path,
                            });
                            continue;
                        }
                        Err(e) if e == "Cancelled by user" => {
                            summary.cancelled = true;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        let spd = speed_meter.record(bytes_done_overall);
        peak_speed_bps = peak_speed_bps.max(spd);
        on_progress(TransferProgress {
            current_index: idx + 1,
            total_items,
            bytes_done: bytes_done_overall,
            total_bytes: total_bytes.max(bytes_done_overall),
            current_file: item.name.clone(),
            current_folder: initial_rel_dir.clone(),
            stage: "Copying".to_string(),
            speed_bytes_per_sec: spd,
            verified_count: summary.verified_count,
            freed_bytes: summary.bytes_freed,
        });

        // Stream from device to pre-allocated 1 MB buffered .jmi-part (retry once on transient read error)
        let mut attempt = 0;
        let need_fsync = cfg.mode == TransferMode::MoveAndFreeSpace;
        let stream_result: Result<(u64, String), String> = loop {
            attempt += 1;
            let _ = fs::remove_file(&part_path);

            let file = match File::create(&part_path) {
                Ok(f) => f,
                Err(e) => break Err(format!("Cannot create temp file: {e}")),
            };
            // Pre-allocate NTFS extent for large files to eliminate fragmentation
            if item.size >= 1024 * 1024 {
                let _ = file.set_len(item.size);
            }
            let buffered = BufWriter::with_capacity(IO_BUF_SIZE, file);
            let mut hw = HashingWriter::new(buffered);
            let mut item_bytes_so_far: u64 = 0;
            let mut last_emit = Instant::now();

            let read_res = backend.read_item_to_writer(
                &device.id,
                &item.object_id,
                &mut hw,
                cancel,
                &mut |chunk_bytes| {
                    item_bytes_so_far += chunk_bytes;
                    if last_emit.elapsed() >= Duration::from_millis(80) {
                        last_emit = Instant::now();
                        let now_done = bytes_done_overall + item_bytes_so_far;
                        let live_spd = speed_meter.record(now_done);
                        peak_speed_bps = peak_speed_bps.max(live_spd);
                        on_progress(TransferProgress {
                            current_index: idx + 1,
                            total_items,
                            bytes_done: now_done,
                            total_bytes: total_bytes.max(now_done),
                            current_file: item.name.clone(),
                            current_folder: initial_rel_dir.clone(),
                            stage: "Copying".to_string(),
                            speed_bytes_per_sec: live_spd,
                            verified_count: summary.verified_count,
                            freed_bytes: summary.bytes_freed,
                        });
                    }
                },
            );

            match read_res {
                Ok(written) => match hw.finish() {
                    Ok((bw, sha)) => {
                        let f = match bw.into_inner() {
                            Ok(f) => f,
                            Err(e) => {
                                let _ = fs::remove_file(&part_path);
                                break Err(format!("Failed flushing write buffer: {}", e.error()));
                            }
                        };
                        if written < item.size {
                            let _ = f.set_len(written);
                        }
                        set_open_file_modified_time(&f, initial_date);
                        if need_fsync {
                            if let Err(e) = f.sync_all() {
                                let _ = fs::remove_file(&part_path);
                                break Err(format!("Failed flushing file to disk: {e}"));
                            }
                        }
                        drop(f);
                        if item.size > 0 && written != item.size {
                            let is_transcode = detect_ios_transcode_mismatch(
                                &part_path,
                                &safe_name,
                                item.size,
                                written,
                            );
                            let _ = fs::remove_file(&part_path);
                            if is_transcode {
                                summary.transcode_detected = true;
                                break Err(format!(
                                    "iPhone converted file during copy (expected {} B, got {} B). On iPhone: Settings → Photos → Transfer to Mac or PC → Keep Originals.",
                                    item.size, written
                                ));
                            }
                            if attempt < 2 && !cancel.load(Ordering::Relaxed) {
                                continue;
                            }
                            if written > 0 {
                                transcode_mismatches += 1;
                                if transcode_mismatches >= 2 {
                                    summary.transcode_detected = true;
                                }
                            }
                            break Err(format!(
                                "Incomplete transfer (expected {} bytes, got {})",
                                item.size, written
                            ));
                        }
                        break Ok((written, sha));
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&part_path);
                        break Err(format!("Failed finishing file write: {e}"));
                    }
                },
                Err(err) => {
                    let _ = fs::remove_file(&part_path);
                    if cancel.load(Ordering::Relaxed) {
                        break Err("Cancelled by user".to_string());
                    }
                    if attempt < 2 {
                        thread::sleep(Duration::from_millis(120));
                        continue;
                    }
                    break Err(err);
                }
            }
        };

        let (written_bytes, expected_sha) = match stream_result {
            Ok(v) => v,
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    summary.cancelled = true;
                    break;
                }
                summary.failed_count += 1;
                summary.issues.push(format!("{}: {e}", item.name));
                continue;
            }
        };

        bytes_done_overall = bytes_done_overall.saturating_add(written_bytes);

        // Hand off staged file to the background verifier thread so USB can immediately read the next file!
        let job = StagedItemJob {
            item: item.clone(),
            part_path: part_path.clone(),
            eff_cat,
            initial_date,
            written_bytes,
            expected_sha,
        };
        if verify_tx.send(job).is_err() {
            let _ = fs::remove_file(&part_path);
            summary.failed_count += 1;
            summary
                .issues
                .push(format!("{}: verifier worker stopped unexpectedly", item.name));
            break;
        }
        in_flight_verify += 1;
    }

    // Close verifier input channel and drain all remaining in-flight background verifications
    drop(verify_tx);
    if verifier_handle.join().is_err() {
        summary
            .issues
            .push("Background verifier stopped unexpectedly; unverified files were kept safely on iPhone.".to_string());
    }
    while let Ok(out) = done_rx.recv() {
        apply_verified_outcome(
            out,
            &mut summary,
            &mut created_dirs,
            manifest,
            &mut pending_deletes,
            &device.id,
            cfg.mode,
        );
    }

    // Flush any remaining verified deletes (skip new deletes if user explicitly clicked Stop Safely)
    if !summary.cancelled && !pending_deletes.is_empty() {
        let spd = speed_meter.record(bytes_done_overall);
        peak_speed_bps = peak_speed_bps.max(spd);
        on_progress(TransferProgress {
            current_index: total_items,
            total_items,
            bytes_done: bytes_done_overall,
            total_bytes: total_bytes.max(bytes_done_overall),
            current_file: format!("Finalizing {} verified items", pending_deletes.len()),
            current_folder: String::new(),
            stage: "Freeing space".to_string(),
            speed_bytes_per_sec: spd,
            verified_count: summary.verified_count,
            freed_bytes: summary.bytes_freed,
        });
        flush_delete_batch(
            backend,
            &device.id,
            &mut pending_deletes,
            &mut summary,
            manifest,
            &mut deletes_since_reopen,
            false,
        );
    }

    let _ = manifest.flush();
    manifest.close_writer();
    manifest.auto_compact_if_bloated();

    // Remove staging folder if empty
    let _ = fs::remove_dir(&staging_dir);

    summary.created_folder_names.sort();
    summary.elapsed_secs = started_at.elapsed().as_secs_f64();
    summary.peak_bytes_per_sec = peak_speed_bps;
    summary.slow_transfer = (summary.copied_count >= 50
        || summary.bytes_copied >= 250 * 1024 * 1024)
        && summary.elapsed_secs >= 10.0
        && (summary.bytes_copied as f64 / summary.elapsed_secs) < 8.0 * 1024.0 * 1024.0;
    summary.finished_at = Utc::now();

    if summary.copied_count > 0 || summary.deleted_count > 0 {
        let action = match cfg.mode {
            TransferMode::MoveAndFreeSpace => "Moved & freed space",
            TransferMode::BackupOnly => "Backed up",
        };
        let _ = manifest.record_activity(ActivityRecord {
            timestamp: summary.finished_at,
            source: device.name.clone(),
            action: action.to_string(),
            item_count: summary.copied_count.max(summary.deleted_count),
            bytes_moved: summary.bytes_copied,
            bytes_freed: summary.bytes_freed,
            destination: cfg.destination_dir.to_string_lossy().to_string(),
            warnings: summary.issues.len(),
        });
        if cfg.sound_on_complete && !summary.cancelled {
            play_done_chime();
        }
    }

    summary
}

// (Legacy single-item delete helper removed; batched delete handles transient busy retries inline.)

pub enum WorkerCommand {
    ScanNow {
        preferred_device_id: Option<String>,
        config: AppConfig,
    },
    /// Instantly recalculates sorting plan and filter counts from cached scan items (no USB rescan!)
    RecomputePlan {
        config: AppConfig,
    },
    StartTransfer {
        device: DeviceInfo,
        items: Vec<DeviceItem>,
        config: AppConfig,
    },
    ResetManifest {
        config: AppConfig,
    },
    CompactManifest,
    ReloadManifest,
    Shutdown,
}

pub enum WorkerEvent {
    Scanning(ScanProgress),
    // The UI must never start a transfer from a superseded filter or destination.
    ScanComplete(Box<ScanResult>, AppConfig),
    ScanError(String),
    Progress(TransferProgress),
    TransferFinished(TransferSummary),
    ManifestCompacted(Result<usize, String>),
    ManifestReset(Result<(), String>),
    ManifestStats {
        total_synced_items: usize,
        total_copied_bytes: u64,
        total_freed_bytes: u64,
        manifest_bytes: u64,
        manifest_raw_lines: usize,
        skipped_corrupt_lines: usize,
        activities: Vec<ActivityRecord>,
    },
}

pub struct WorkerHandle {
    pub tx: Sender<WorkerCommand>,
    pub rx: Receiver<WorkerEvent>,
    pub cancel_flag: Arc<AtomicBool>,
}

impl WorkerHandle {
    pub fn spawn(
        data_dir: PathBuf,
        initial_config: AppConfig,
        mock_device_dir: Option<PathBuf>,
        repaint_ctx: Option<egui::Context>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel_flag);

        thread::spawn(move || {
            let emit = |evt: WorkerEvent| {
                let _ = evt_tx.send(evt);
                if let Some(ctx) = &repaint_ctx {
                    ctx.request_repaint();
                }
            };

            let mut backend: Box<dyn DeviceBackend> = if let Some(mock_dir) = mock_device_dir {
                Box::new(crate::device::mock::FolderMockBackend::new(mock_dir))
            } else {
                #[cfg(windows)]
                {
                    match crate::device::wpd::WpdBackend::new() {
                        Ok(b) => Box::new(b),
                        Err(e) => {
                            emit(WorkerEvent::ScanError(e));
                            return;
                        }
                    }
                }
                #[cfg(not(windows))]
                {
                    emit(WorkerEvent::ScanError("WPD is only available on Windows".into()));
                    return;
                }
            };

            let mut manifest = SyncManifest::load(&data_dir);
            let mut active_config = initial_config;
            let mut preferred_id: Option<String> = None;
            let mut last_device_ids: Vec<String> = Vec::new();
            let mut last_device_locked = false;
            let mut last_locked_probe = Instant::now();
            let mut cached_scan: Option<(Vec<DeviceInfo>, Option<DeviceInfo>, Vec<DeviceItem>)> =
                None;

            let emit_stats = |m: &SyncManifest| {
                emit(WorkerEvent::ManifestStats {
                    total_synced_items: m.total_synced_items(),
                    total_copied_bytes: m.total_lifetime_copied_bytes(),
                    total_freed_bytes: m.total_lifetime_freed_bytes(),
                    manifest_bytes: m.manifest_file_bytes(),
                    manifest_raw_lines: m.raw_line_count,
                    skipped_corrupt_lines: m.skipped_corrupt_lines,
                    activities: m.activities().to_vec(),
                });
            };

            emit_stats(&manifest);

            let run_scan = |backend: &mut Box<dyn DeviceBackend>,
                            preferred: &Option<String>,
                            cfg: &AppConfig,
                            manifest: &SyncManifest,
                            cancel: &Arc<AtomicBool>,
                            last_ids: &mut Vec<String>,
                            last_locked: &mut bool,
                            cache: &mut Option<(
                                Vec<DeviceInfo>,
                                Option<DeviceInfo>,
                                Vec<DeviceItem>,
                            )>| {
                cancel.store(false, Ordering::Relaxed);
                // A failed refresh must not let RecomputePlan reuse a stale device session.
                *cache = None;
                emit(WorkerEvent::Scanning(ScanProgress {
                    stage: "Looking for connected iPhone...".to_string(),
                    ..ScanProgress::default()
                }));
                match backend.list_devices() {
                    Ok(devices) => {
                        *last_ids = devices.iter().map(|d| d.id.clone()).collect();
                        if devices.is_empty() {
                            *last_locked = false;
                            *cache = Some((Vec::new(), None, Vec::new()));
                            let empty = build_scan_result(Vec::new(), None, Vec::new(), cfg, manifest);
                            emit(WorkerEvent::ScanComplete(Box::new(empty), cfg.clone()));
                            return;
                        }
                        let chosen = preferred
                            .as_ref()
                            .and_then(|pid| devices.iter().find(|d| &d.id == pid))
                            .unwrap_or(&devices[0])
                            .clone();

                        let mut progress_cb = |p: ScanProgress| {
                            emit(WorkerEvent::Scanning(p));
                        };
                        match backend.scan_device(&chosen.id, cancel, &mut progress_cb) {
                            Ok((refreshed_dev, items)) => {
                                *last_locked = refreshed_dev.state == DeviceState::LockedOrUntrusted;
                                emit(WorkerEvent::Scanning(ScanProgress {
                                    stage: "Building chronological sort plan...".to_string(),
                                    current_folder: String::new(),
                                    folders_scanned: 1,
                                    folders_total: 1,
                                    items_found: items.len(),
                                    bytes_found: items.iter().map(|i| i.size).sum(),
                                }));
                                *cache = Some((
                                    devices.clone(),
                                    Some(refreshed_dev.clone()),
                                    items.clone(),
                                ));
                                let scan = build_scan_result(
                                    devices,
                                    Some(refreshed_dev),
                                    items,
                                    cfg,
                                    manifest,
                                );
                                emit(WorkerEvent::ScanComplete(Box::new(scan), cfg.clone()));
                            }
                            Err(e) => {
                                if !cancel.load(Ordering::Relaxed) {
                                    *last_locked = true;
                                }
                                emit(WorkerEvent::ScanError(e));
                            }
                        }
                    }
                    Err(e) => emit(WorkerEvent::ScanError(e)),
                }
            };

            // Initial scan immediately on launch
            run_scan(
                &mut backend,
                &preferred_id,
                &active_config,
                &manifest,
                &worker_cancel,
                &mut last_device_ids,
                &mut last_device_locked,
                &mut cached_scan,
            );

            let mut pending_cmd: Option<WorkerCommand> = None;

            loop {
                let next_cmd = if let Some(c) = pending_cmd.take() {
                    Ok(c)
                } else {
                    cmd_rx.recv_timeout(Duration::from_secs(2))
                };

                match next_cmd {
                    Ok(mut cmd) => {
                        // Drain & coalesce consecutive ScanNow / RecomputePlan commands without dropping others
                        while let Ok(next) = cmd_rx.try_recv() {
                            match (&cmd, &next) {
                                (WorkerCommand::RecomputePlan { .. }, WorkerCommand::RecomputePlan { .. })
                                | (WorkerCommand::ScanNow { .. }, WorkerCommand::ScanNow { .. })
                                | (WorkerCommand::RecomputePlan { .. }, WorkerCommand::ScanNow { .. }) => {
                                    cmd = next;
                                }
                                (_, WorkerCommand::Shutdown) => {
                                    cmd = WorkerCommand::Shutdown;
                                    break;
                                }
                                _ => {
                                    pending_cmd = Some(next);
                                    break;
                                }
                            }
                        }

                        match cmd {
                            WorkerCommand::ScanNow {
                                preferred_device_id,
                                config,
                            } => {
                                preferred_id = preferred_device_id;
                                active_config = config;
                                manifest = SyncManifest::load(&data_dir);
                                emit_stats(&manifest);
                                run_scan(
                                    &mut backend,
                                    &preferred_id,
                                    &active_config,
                                    &manifest,
                                    &worker_cancel,
                                    &mut last_device_ids,
                                    &mut last_device_locked,
                                    &mut cached_scan,
                                );
                            }
                            WorkerCommand::RecomputePlan { config } => {
                                active_config = config;
                                if let Some((devs, dev, items)) = &cached_scan {
                                    let scan = build_scan_result(
                                        devs.clone(),
                                        dev.clone(),
                                        items.clone(),
                                        &active_config,
                                        &manifest,
                                    );
                                    emit(WorkerEvent::ScanComplete(Box::new(scan), active_config.clone()));
                                } else {
                                    run_scan(
                                        &mut backend,
                                        &preferred_id,
                                        &active_config,
                                        &manifest,
                                        &worker_cancel,
                                        &mut last_device_ids,
                                        &mut last_device_locked,
                                        &mut cached_scan,
                                    );
                                }
                            }
                            WorkerCommand::StartTransfer {
                                device,
                                items,
                                config,
                            } => {
                                active_config = config.clone();
                                worker_cancel.store(false, Ordering::Relaxed);
                                let summary = execute_transfer(
                                    backend.as_mut(),
                                    &device,
                                    &items,
                                    &config,
                                    &mut manifest,
                                    &worker_cancel,
                                    |p| emit(WorkerEvent::Progress(p)),
                                );
                                emit_stats(&manifest);
                                emit(WorkerEvent::TransferFinished(summary));
                                run_scan(
                                    &mut backend,
                                    &Some(device.id),
                                    &active_config,
                                    &manifest,
                                    &worker_cancel,
                                    &mut last_device_ids,
                                    &mut last_device_locked,
                                    &mut cached_scan,
                                );
                            }
                            WorkerCommand::ResetManifest { config } => {
                                active_config = config;
                                let res = manifest.reset_sync_memory();
                                emit_stats(&manifest);
                                emit(WorkerEvent::ManifestReset(res));
                                if let Some((devs, dev, items)) = &cached_scan {
                                    let scan = build_scan_result(
                                        devs.clone(),
                                        dev.clone(),
                                        items.clone(),
                                        &active_config,
                                        &manifest,
                                    );
                                    emit(WorkerEvent::ScanComplete(Box::new(scan), active_config.clone()));
                                } else {
                                    run_scan(
                                        &mut backend,
                                        &preferred_id,
                                        &active_config,
                                        &manifest,
                                        &worker_cancel,
                                        &mut last_device_ids,
                                        &mut last_device_locked,
                                        &mut cached_scan,
                                    );
                                }
                            }
                            WorkerCommand::CompactManifest => {
                                let res = manifest.compact();
                                emit_stats(&manifest);
                                emit(WorkerEvent::ManifestCompacted(res));
                            }
                            WorkerCommand::ReloadManifest => {
                                manifest = SyncManifest::load(&data_dir);
                                emit_stats(&manifest);
                            }
                            WorkerCommand::Shutdown => break,
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Ok(devices) = backend.list_devices() {
                            let new_ids: Vec<String> = devices.iter().map(|d| d.id.clone()).collect();
                            let devices_changed = new_ids != last_device_ids;
                            let locked_retry_due = last_device_locked
                                && !devices.is_empty()
                                && last_locked_probe.elapsed() >= Duration::from_secs(12);
                            if devices_changed || locked_retry_due {
                                last_locked_probe = Instant::now();
                                run_scan(
                                    &mut backend,
                                    &preferred_id,
                                    &active_config,
                                    &manifest,
                                    &worker_cancel,
                                    &mut last_device_ids,
                                    &mut last_device_locked,
                                    &mut cached_scan,
                                );
                            }
                        }
                    }
                }
            }
        });

        Self {
            tx: cmd_tx,
            rx: evt_rx,
            cancel_flag,
        }
    }
}
