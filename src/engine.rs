use crate::archive::{extract_media_date_for_name, natural_folder_sort_key, ArchiveIndex};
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
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

const DISK_SPACE_BUFFER_BYTES: u64 = 256 * 1024 * 1024; // 256 MB safety headroom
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

pub fn sha256_file(path: &Path) -> Result<(u64, String), String> {
    let mut buf = vec![0u8; IO_BUF_SIZE];
    sha256_file_with_buf(path, &mut buf)
}

pub fn sha256_file_with_buf(path: &Path, buf: &mut [u8]) -> Result<(u64, String), String> {
    let mut f = File::open(path)
        .map_err(|e| format!("Verification failed opening {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    loop {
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

/// Builds a pairing lookup so `.AAE`/`.XMP` sidecars inherit the exact media type and date
/// of their sibling photo or video in the same folder (e.g. `IMG_4821.AAE` -> `IMG_4821.HEIC`).
pub fn build_sidecar_pair_map(items: &[DeviceItem]) -> HashMap<(String, String), (MediaKind, DateTime<Utc>)> {
    let mut map = HashMap::new();
    for item in items {
        if matches!(item.kind, MediaKind::Photo | MediaKind::Video) {
            if let Some(stem) = file_stem_lower(&item.name) {
                let key = (item.relative_folder.to_ascii_lowercase(), stem);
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
    if item.kind == MediaKind::Sidecar {
        if let Some(stem) = file_stem_lower(&item.name) {
            if let Some(&(parent_kind, parent_dt)) =
                sidecar_pairs.get(&(item.relative_folder.to_ascii_lowercase(), stem))
            {
                return (parent_kind.folder_name(), parent_dt);
            }
        }
    }
    (item.kind.folder_name(), item.created_at)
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
        res.total_new_bytes = res.total_new_bytes.saturating_add(item.size);

        let full_dir = dest_file
            .parent()
            .unwrap_or(&cfg.destination_dir)
            .to_path_buf();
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

        new_items.push(item.clone());
    }

    // Sort so original media files are processed & deleted BEFORE edited renditions (IMG_E*) and .AAE sidecars.
    // iOS PTP deletes edited triples cleanly when the original asset is deleted first.
    new_items.sort_by_key(|i| {
        let upper = i.name.to_ascii_uppercase();
        let rank = if upper.ends_with(".AAE") || upper.ends_with(".XMP") {
            2u8
        } else if upper.contains("_E")
            || (upper.len() > 5
                && upper.as_bytes()[4] == b'E'
                && upper.as_bytes()[..4].iter().all(|b| b.is_ascii_alphabetic())
                && upper.as_bytes()[5].is_ascii_digit())
        {
            1u8
        } else {
            0u8
        };
        (rank, i.created_at.timestamp(), i.name.clone())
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
        if res.total_new_bytes > 0 && res.total_new_bytes.saturating_add(DISK_SPACE_BUFFER_BYTES) > free {
            res.warning = Some(format!(
                "Low disk space on destination drive: {} needed, only {} free.",
                format_bytes(res.total_new_bytes),
                format_bytes(free)
            ));
        }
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
    // and runs full disk readback SHA-256 verification CONCURRENTLY while USB reads the next file!
    let (verify_tx, verify_rx) = mpsc::sync_channel::<StagedItemJob>(6);
    let (done_tx, done_rx) = mpsc::channel::<VerifiedItemOutcome>();
    let verifier_dest_dir = cfg.destination_dir.clone();
    let verifier_layout = cfg.folder_layout;
    let verifier_archive = archive_index.clone();
    let verifier_handle = thread::spawn(move || {
        let mut read_buf = vec![0u8; IO_BUF_SIZE];
        while let Ok(job) = verify_rx.recv() {
            let true_date = if job.item.kind == MediaKind::Sidecar {
                job.initial_date
            } else {
                extract_media_date_for_name(&job.part_path, &job.item.name, job.initial_date)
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
                    let secs = true_date.timestamp().max(0) as u64;
                    if let Some(sys_t) = UNIX_EPOCH.checked_add(Duration::from_secs(secs)) {
                        if let Ok(f) = fs::OpenOptions::new().write(true).open(&target) {
                            let _ = f.set_times(FileTimes::new().set_modified(sys_t));
                        }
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

            let (verified_ok, issue) = match sha256_file_with_buf(&final_path, &mut read_buf) {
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

        // Always record verified backup immediately (deleted_from_device=false until batch delete succeeds)
        let _ = manifest.record_synced(ManifestEntry {
            device_id: device_id.to_string(),
            persistent_id: out.item.persistent_id.clone(),
            name: out.item.name.clone(),
            size: out.written_bytes,
            created_ts: out.item.created_at.timestamp(),
            sha256: out.expected_sha.clone(),
            dest_path: dest_str.clone(),
            deleted_from_device: false,
            synced_at: Utc::now(),
        });

        if mode == TransferMode::MoveAndFreeSpace {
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
        // Flush manifest to disk BEFORE deleting anything from iPhone
        let _ = manifest.flush();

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
                    let _ = manifest.record_synced(ManifestEntry {
                        device_id: device_id.to_string(),
                        persistent_id: pd.item.persistent_id,
                        name: pd.item.name,
                        size: pd.written_bytes,
                        created_ts: pd.item.created_at.timestamp(),
                        sha256: pd.expected_sha,
                        dest_path: pd.dest_path,
                        deleted_from_device: true,
                        synced_at: Utc::now(),
                    });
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

        // Non-blocking drain of completed background verifications
        while let Ok(out) = done_rx.try_recv() {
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
        let part_path = staging_dir.join(format!(".{safe_name}.{idx}.jmi-part"));

        // Fast path for MoveAndFreeSpace: if an earlier run already copied & SHA-256 verified this exact file
        // to disk, verify the existing PC copy on SSD without re-downloading over USB, then queue for batch delete!
        if cfg.mode == TransferMode::MoveAndFreeSpace {
            if let Some(prev) = manifest.find_existing(item).cloned() {
                let prev_path = PathBuf::from(&prev.dest_path);
                if !prev.sha256.is_empty()
                    && prev_path.exists()
                    && (item.size == 0 || prev.size == item.size)
                {
                    if let Ok((disk_size, disk_sha)) =
                        sha256_file_with_buf(&prev_path, &mut fast_verify_buf)
                    {
                        if disk_size == prev.size && disk_sha == prev.sha256 {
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
                        if need_fsync {
                            if let Err(e) = f.sync_all() {
                                let _ = fs::remove_file(&part_path);
                                break Err(format!("Failed flushing file to disk: {e}"));
                            }
                        }
                        drop(f);
                        if item.size > 0 && written != item.size {
                            let _ = fs::remove_file(&part_path);
                            let err = format!(
                                "Incomplete transfer (expected {} bytes, got {})",
                                item.size, written
                            );
                            if attempt < 2 && !cancel.load(Ordering::Relaxed) {
                                continue;
                            }
                            break Err(err);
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
            part_path,
            eff_cat,
            initial_date,
            written_bytes,
            expected_sha,
        };
        if verify_tx.send(job).is_err() {
            summary.failed_count += 1;
            summary
                .issues
                .push(format!("{}: verifier worker stopped unexpectedly", item.name));
            break;
        }
    }

    // Close verifier input channel and drain all remaining in-flight background verifications
    drop(verify_tx);
    let _ = verifier_handle.join();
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
                                let _ = manifest.reset_sync_memory();
                                emit_stats(&manifest);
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
                            if new_ids != last_device_ids || (last_device_locked && !devices.is_empty()) {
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
