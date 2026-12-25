use crate::archive::{extract_media_date, natural_folder_sort_key, ArchiveIndex};
use crate::config::AppConfig;
use crate::engine::{
    build_sidecar_pair_map, effective_category_and_date, item_enabled, record_folder_plan_entry,
    resolve_item_destination, resolve_unique_or_identical_with_buf, set_file_modified_time,
    set_open_file_modified_time, sha256_file_with_buf_cancel, DestResolution, SpeedMeter,
    DISK_SPACE_BUFFER_BYTES,
};
use crate::manifest::SyncManifest;
use crate::model::{
    format_bytes, ActivityRecord, DeviceItem, FolderPlanEntry, MediaKind, ScanProgress,
    TransferMode, TransferProgress, TransferSummary,
};
use crate::system::{free_disk_space_bytes, play_done_chime, same_volume, KeepAwakeGuard};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct LocalOrganizeItem {
    pub source_path: PathBuf,
    pub device_item: DeviceItem,
    pub planned_dest: PathBuf,
    pub planned_rel_dir: String,
    pub will_create_folder: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LocalOrganizePlan {
    pub source_dir: PathBuf,
    pub items: Vec<LocalOrganizeItem>,
    pub folder_plan: Vec<FolderPlanEntry>,
    pub new_folders_count: usize,
    pub total_bytes: u64,
    pub dest_free_bytes: Option<u64>,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub sidecar_count: usize,
    pub skipped_unreadable_count: usize,
}

/// Scans any messy PC folder (e.g. Downloads or an old dump) and plans exact chronological sorting
/// into the user's archive structure using true EXIF / MP4 dates!
pub fn scan_local_folder(source_dir: &Path, cfg: &AppConfig) -> Result<LocalOrganizePlan, String> {
    let cancel = AtomicBool::new(false);
    scan_local_folder_with_progress(source_dir, cfg, &cancel, &mut |_| {})
}

pub fn scan_local_folder_with_progress(
    source_dir: &Path,
    cfg: &AppConfig,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<LocalOrganizePlan, String> {
    if !source_dir.exists() || !source_dir.is_dir() {
        return Err(format!("Folder does not exist: {}", source_dir.display()));
    }

    on_progress(ScanProgress {
        stage: "Scanning PC folder...".to_string(),
        current_folder: source_dir.to_string_lossy().to_string(),
        ..ScanProgress::default()
    });

    let top_entries = fs::read_dir(source_dir)
        .map_err(|e| format!("Failed reading folder {}: {e}", source_dir.display()))?
        .filter_map(Result::ok)
        .count()
        .max(1);

    let canon_dest = fs::canonicalize(&cfg.destination_dir).ok();
    let mut raw_entries: Vec<(PathBuf, DeviceItem)> = Vec::new();
    let mut bytes_found = 0u64;
    let mut skipped_unreadable = 0usize;
    let mut top_done = 0usize;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    walk_local_dir(
        source_dir,
        source_dir,
        canon_dest.as_deref(),
        &mut raw_entries,
        &mut bytes_found,
        &mut skipped_unreadable,
        true,
        0,
        &mut top_done,
        top_entries,
        cancel,
        &mut last_emit,
        on_progress,
    )?;

    on_progress(ScanProgress {
        stage: "Building sort preview...".to_string(),
        current_folder: String::new(),
        folders_scanned: top_entries,
        folders_total: top_entries,
        items_found: raw_entries.len(),
        bytes_found,
    });

    let all_device_items: Vec<DeviceItem> = raw_entries.iter().map(|(_, d)| d.clone()).collect();
    let sidecar_pairs = build_sidecar_pair_map(&all_device_items);
    let archive_index = ArchiveIndex::scan(&cfg.destination_dir, cfg.archive_start_year);

    let mut plan = LocalOrganizePlan {
        source_dir: source_dir.to_path_buf(),
        dest_free_bytes: free_disk_space_bytes(&cfg.destination_dir),
        skipped_unreadable_count: skipped_unreadable,
        ..LocalOrganizePlan::default()
    };
    let mut folder_map: BTreeMap<String, FolderPlanEntry> = BTreeMap::new();

    for (src_path, item) in raw_entries {
        if cancel.load(Ordering::Relaxed) {
            return Err("Scan cancelled by user".to_string());
        }
        if !item_enabled(item.kind, cfg) {
            continue;
        }
        let (eff_cat, eff_date) = effective_category_and_date(&item, &sidecar_pairs);
        let (dest_file, rel_dir, will_create) = resolve_item_destination(
            &cfg.destination_dir,
            &item,
            eff_cat,
            eff_date,
            cfg.folder_layout,
            &archive_index,
        );

        // Avoid expensive per-file canonicalize unless dest already exists on disk
        if dest_file.exists() {
            if let (Ok(a), Ok(b)) = (fs::canonicalize(&src_path), fs::canonicalize(&dest_file)) {
                if a == b {
                    continue;
                }
            }
        }

        match item.kind {
            MediaKind::Photo => plan.photo_count += 1,
            MediaKind::Video => plan.video_count += 1,
            MediaKind::File => plan.file_count += 1,
            MediaKind::Sidecar => plan.sidecar_count += 1,
        }
        plan.total_bytes = plan.total_bytes.saturating_add(item.size);

        let full_dir = dest_file
            .parent()
            .unwrap_or(&cfg.destination_dir)
            .to_path_buf();
        record_folder_plan_entry(&mut folder_map, rel_dir.clone(), full_dir, will_create, &item);

        plan.items.push(LocalOrganizeItem {
            source_path: src_path,
            device_item: item,
            planned_dest: dest_file,
            planned_rel_dir: rel_dir,
            will_create_folder: will_create,
        });
    }

    let mut folders: Vec<FolderPlanEntry> = folder_map.into_values().collect();
    folders.sort_by(|a, b| {
        natural_folder_sort_key(&a.relative_dir).cmp(&natural_folder_sort_key(&b.relative_dir))
    });
    plan.new_folders_count = folders.iter().filter(|f| f.will_create).count();
    plan.folder_plan = folders;
    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
fn walk_local_dir(
    root: &Path,
    current: &Path,
    skip_dest: Option<&Path>,
    out: &mut Vec<(PathBuf, DeviceItem)>,
    bytes_found: &mut u64,
    skipped_unreadable: &mut usize,
    is_top: bool,
    depth: usize,
    top_done: &mut usize,
    top_total: usize,
    cancel: &AtomicBool,
    last_emit: &mut Instant,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Scan cancelled by user".to_string());
    }
    if depth > 32 {
        return Ok(());
    }
    if let Some(dest) = skip_dest {
        if fs::canonicalize(current).ok().as_deref() == Some(dest) {
            return Ok(());
        }
    }

    let entries = match fs::read_dir(current) {
        Ok(rd) => rd,
        Err(e) if is_top => {
            return Err(format!("Failed reading folder {}: {e}", current.display()));
        }
        Err(_) => {
            *skipped_unreadable += 1;
            return Ok(());
        }
    };
    let mut sorted = Vec::new();
    for res in entries {
        match res {
            Ok(e) => sorted.push(e),
            Err(_) => *skipped_unreadable += 1,
        }
    }
    sorted.sort_by_key(|e| e.file_name());

    let cur_rel = current
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    for entry in sorted {
        if cancel.load(Ordering::Relaxed) {
            return Err("Scan cancelled by user".to_string());
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".jmi-part") {
            if is_top {
                *top_done += 1;
            }
            continue;
        }
        // Use file_type() (lstat / reparse attributes) so symlinks & Windows NTFS junctions are NEVER followed.
        let Ok(ft) = entry.file_type() else {
            *skipped_unreadable += 1;
            if is_top {
                *top_done += 1;
            }
            continue;
        };
        if ft.is_symlink() {
            if is_top {
                *top_done += 1;
            }
            continue;
        }
        if ft.is_dir() {
            walk_local_dir(
                root,
                &path,
                skip_dest,
                out,
                bytes_found,
                skipped_unreadable,
                false,
                depth + 1,
                top_done,
                top_total,
                cancel,
                last_emit,
                on_progress,
            )?;
        } else if ft.is_file() {
            let Ok(meta) = entry.metadata() else {
                *skipped_unreadable += 1;
                if is_top {
                    *top_done += 1;
                }
                continue;
            };
            let rel_folder = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let fallback_dt = meta
                .modified()
                .or_else(|_| meta.created())
                .map(DateTime::<Utc>::from)
                .unwrap_or_else(|_| Utc::now());
            let true_date = extract_media_date(&path, fallback_dt);

            *bytes_found = bytes_found.saturating_add(meta.len());
            let item = DeviceItem {
                object_id: path.to_string_lossy().to_string(),
                persistent_id: String::new(),
                kind: MediaKind::classify(&name),
                name,
                relative_folder: rel_folder,
                size: meta.len(),
                created_at: true_date,
                can_delete: true,
            };
            out.push((path, item));
        }

        if is_top {
            *top_done += 1;
        }
        if last_emit.elapsed() >= Duration::from_millis(70) {
            *last_emit = Instant::now();
            on_progress(ScanProgress {
                stage: "Reading dates & EXIF metadata".to_string(),
                current_folder: cur_rel.clone(),
                folders_scanned: (*top_done).min(top_total),
                folders_total: top_total,
                items_found: out.len(),
                bytes_found: *bytes_found,
            });
        }
    }

    Ok(())
}

/// Executes a local PC folder organization plan with full SHA-256 verification before any source removal.
pub fn execute_local_organize(
    plan: &LocalOrganizePlan,
    move_files: bool,
    cfg: &AppConfig,
    data_dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(TransferProgress),
) -> TransferSummary {
    let total_items = plan.items.len();
    let total_bytes = plan.total_bytes;
    let started_at = Instant::now();
    let mut speed_meter = SpeedMeter::new();
    let mut peak_speed_bps: f64 = 0.0;
    let mut io_buf = vec![0u8; 1024 * 1024];
    let _awake = if cfg.keep_awake {
        Some(KeepAwakeGuard::acquire())
    } else {
        None
    };

    let mode = if move_files {
        TransferMode::MoveAndFreeSpace
    } else {
        TransferMode::BackupOnly
    };

    let mut summary = TransferSummary {
        mode,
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

    if plan.skipped_unreadable_count > 0 {
        summary.issues.push(format!(
            "{} unreadable file(s) or subfolder(s) were skipped during scan.",
            plan.skipped_unreadable_count
        ));
    }

    let same_drive = same_volume(&plan.source_dir, &cfg.destination_dir);
    if !move_files || !same_drive {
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
    }

    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    let mut touched_source_dirs: HashSet<PathBuf> = HashSet::new();
    let mut bytes_done = 0u64;

    for (idx, item) in plan.items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }

        let live_spd = speed_meter.record(bytes_done);
        peak_speed_bps = peak_speed_bps.max(live_spd);
        on_progress(TransferProgress {
            current_index: idx + 1,
            total_items,
            bytes_done,
            total_bytes: total_bytes.max(bytes_done),
            current_file: item.device_item.name.clone(),
            current_folder: item.planned_rel_dir.clone(),
            stage: if move_files { "Moving" } else { "Sorting" }.to_string(),
            speed_bytes_per_sec: live_spd,
            verified_count: summary.verified_count,
            freed_bytes: summary.bytes_freed,
        });

        let Some(parent) = item.planned_dest.parent() else {
            summary.failed_count += 1;
            summary.issues.push(format!(
                "{}: invalid destination path (no parent folder)",
                item.device_item.name
            ));
            continue;
        };
        let existed = parent.exists();
        if let Err(e) = fs::create_dir_all(parent) {
            summary.failed_count += 1;
            summary
                .issues
                .push(format!("{}: cannot create folder ({e})", item.device_item.name));
            continue;
        }
        if !existed && created_dirs.insert(parent.to_path_buf()) {
            summary.folders_created += 1;
            let rel = parent
                .strip_prefix(&summary.destination)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| parent.to_string_lossy().to_string());
            summary.created_folder_names.push(rel);
        }

        // Fast path: same-volume Move when destination does not yet exist — instant atomic rename without redundant SHA-256 read!
        if move_files
            && same_drive
            && !item.planned_dest.exists()
            && fs::rename(&item.source_path, &item.planned_dest).is_ok()
        {
            let sz = fs::metadata(&item.planned_dest)
                .map(|m| m.len())
                .unwrap_or(item.device_item.size);
            set_file_modified_time(&item.planned_dest, item.device_item.created_at);
            summary.copied_count += 1;
            summary.bytes_copied = summary.bytes_copied.saturating_add(sz);
            summary.verified_count += 1;
            summary.deleted_count += 1;
            summary.bytes_freed = summary.bytes_freed.saturating_add(sz);
            bytes_done = bytes_done.saturating_add(sz);
            if let Some(p) = item.source_path.parent() {
                touched_source_dirs.insert(p.to_path_buf());
            }
            continue;
        }

        let (src_size, src_sha) =
            match sha256_file_with_buf_cancel(&item.source_path, &mut io_buf, cancel) {
                Ok(v) => v,
                Err(e) if e == "Cancelled by user" => {
                    summary.cancelled = true;
                    break;
                }
                Err(e) => {
                    summary.failed_count += 1;
                    summary.issues.push(format!("{}: {e}", item.device_item.name));
                    continue;
                }
            };

        let mut moved_in_place = false;
        let mut wrote_new_dest = false;
        let target_path = match resolve_unique_or_identical_with_buf(
            &item.planned_dest,
            src_size,
            &src_sha,
            &mut io_buf,
        ) {
            Ok(DestResolution::WriteTo(dest)) => {
                // Fast path: when moving on the same volume, atomic rename is instant with zero disk duplication
                if move_files && fs::rename(&item.source_path, &dest).is_ok() {
                    set_file_modified_time(&dest, item.device_item.created_at);
                    moved_in_place = true;
                    summary.copied_count += 1;
                    summary.bytes_copied = summary.bytes_copied.saturating_add(src_size);
                    summary.deleted_count += 1;
                    summary.bytes_freed = summary.bytes_freed.saturating_add(src_size);
                    if let Some(p) = item.source_path.parent() {
                        touched_source_dirs.insert(p.to_path_buf());
                    }
                    dest
                } else {
                    let part = parent.join(format!(".{idx:06}.jmi-part"));
                    if let Err(e) = copy_stream_cancellable(
                        &item.source_path,
                        &part,
                        item.device_item.created_at,
                        cancel,
                        &mut io_buf,
                    ) {
                        let _ = fs::remove_file(&part);
                        if cancel.load(Ordering::Relaxed) {
                            summary.cancelled = true;
                            break;
                        }
                        summary.failed_count += 1;
                        summary.issues.push(format!("{}: {e}", item.device_item.name));
                        continue;
                    }
                    if let Err(e) = fs::rename(&part, &dest) {
                        let _ = fs::remove_file(&part);
                        summary.failed_count += 1;
                        summary
                            .issues
                            .push(format!("{}: finalize failed ({e})", item.device_item.name));
                        continue;
                    }
                    wrote_new_dest = true;
                    summary.copied_count += 1;
                    summary.bytes_copied = summary.bytes_copied.saturating_add(src_size);
                    dest
                }
            }
            Ok(DestResolution::AlreadyIdentical(existing_path)) => {
                summary.skipped_count += 1;
                existing_path
            }
            Err(e) => {
                summary.failed_count += 1;
                summary.issues.push(format!("{}: {e}", item.device_item.name));
                continue;
            }
        };

        bytes_done = bytes_done.saturating_add(src_size);

        // Verify SHA-256 on destination disk before removing source!
        let verified = if moved_in_place {
            summary.verified_count += 1;
            true
        } else {
            match sha256_file_with_buf_cancel(&target_path, &mut io_buf, cancel) {
                Ok((dsize, dsha)) if dsize == src_size && dsha == src_sha => {
                    summary.verified_count += 1;
                    true
                }
                Err(e) if e == "Cancelled by user" => {
                    summary.cancelled = true;
                    break;
                }
                _ => {
                    if wrote_new_dest {
                        let _ = fs::remove_file(&target_path);
                    }
                    summary.failed_count += 1;
                    summary.issues.push(format!(
                        "{}: verification mismatch (corrupt copy removed); original kept untouched",
                        item.device_item.name
                    ));
                    false
                }
            }
        };

        if verified && move_files && !moved_in_place {
            match fs::remove_file(&item.source_path) {
                Ok(()) => {
                    summary.deleted_count += 1;
                    summary.bytes_freed = summary.bytes_freed.saturating_add(src_size);
                    if let Some(p) = item.source_path.parent() {
                        touched_source_dirs.insert(p.to_path_buf());
                    }
                }
                Err(e) => {
                    summary.delete_failed_count += 1;
                    summary.issues.push(format!(
                        "{}: sorted safely, could not delete source ({e})",
                        item.device_item.name
                    ));
                }
            }
        }
    }

    if move_files && !summary.cancelled {
        prune_empty_source_subdirs(&plan.source_dir, &touched_source_dirs);
    }

    summary.created_folder_names.sort();
    summary.elapsed_secs = started_at.elapsed().as_secs_f64();
    summary.peak_bytes_per_sec = peak_speed_bps;
    summary.finished_at = Utc::now();
    if summary.copied_count > 0 || summary.deleted_count > 0 {
        let _ = SyncManifest::append_activity(
            data_dir,
            &ActivityRecord {
                timestamp: summary.finished_at,
                source: format!(
                    "PC Folder ({})",
                    plan.source_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Local")
                ),
                action: if move_files {
                    "Organized & moved"
                } else {
                    "Organized & copied"
                }
                .to_string(),
                item_count: summary.copied_count.max(summary.deleted_count),
                bytes_moved: summary.bytes_copied,
                bytes_freed: summary.bytes_freed,
                destination: cfg.destination_dir.to_string_lossy().to_string(),
                warnings: summary.issues.len(),
            },
        );
        if cfg.sound_on_complete && !summary.cancelled {
            play_done_chime();
        }
    }

    summary
}

/// Removes now-empty nested subdirectories under `source_root` (never removing `source_root` itself).
fn prune_empty_source_subdirs(source_root: &Path, dirs: &HashSet<PathBuf>) {
    let mut sorted: Vec<&PathBuf> = dirs.iter().collect();
    // Deepest paths first so parent directories become empty and can also be removed.
    sorted.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    for dir in sorted {
        let mut cur = dir.as_path();
        while cur != source_root && cur.starts_with(source_root) {
            if fs::remove_dir(cur).is_err() {
                break;
            }
            let Some(parent) = cur.parent() else {
                break;
            };
            cur = parent;
        }
    }
}

fn copy_stream_cancellable(
    src: &Path,
    dst: &Path,
    modified_dt: DateTime<Utc>,
    cancel: &AtomicBool,
    buf: &mut [u8],
) -> Result<(), String> {
    let mut r = File::open(src).map_err(|e| format!("Cannot read source: {e}"))?;
    let w = File::create(dst).map_err(|e| format!("Cannot write destination: {e}"))?;
    if let Ok(meta) = r.metadata() {
        if meta.len() >= 1024 * 1024 {
            let _ = w.set_len(meta.len());
        }
    }
    let mut bw = std::io::BufWriter::with_capacity(1024 * 1024, w);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled by user".to_string());
        }
        let n = r.read(buf).map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        bw.write_all(&buf[..n])
            .map_err(|e| format!("Write error: {e}"))?;
    }
    bw.flush().map_err(|e| format!("Flush error: {e}"))?;
    let f = bw
        .into_inner()
        .map_err(|e| format!("Flush error: {}", e.error()))?;
    set_open_file_modified_time(&f, modified_dt);
    f.sync_all().map_err(|e| format!("Sync error: {e}"))?;
    Ok(())
}
