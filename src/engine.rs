use crate::config::AppConfig;
use crate::device::DeviceBackend;
use crate::manifest::{ManifestEntry, SyncManifest};
use crate::model::{
    sanitize_filename, ActivityRecord, DeviceInfo, DeviceItem, DeviceState, FolderLayout,
    MediaKind, ScanResult, TransferMode, TransferProgress, TransferSummary,
};
use chrono::{Datelike, Utc};
use sha2::{Digest, Sha256};
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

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
    let mut f =
        File::open(path).map_err(|e| format!("Verification failed opening {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f
            .read(&mut buf)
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

pub fn compute_dest_path(base_dir: &Path, item: &DeviceItem, layout: FolderLayout) -> PathBuf {
    let safe_name = sanitize_filename(&item.name);
    match layout {
        FolderLayout::YearMonth => {
            let year = format!("{:04}", item.created_at.year());
            let ym = format!("{:04}-{:02}", item.created_at.year(), item.created_at.month());
            base_dir.join(year).join(ym).join(safe_name)
        }
        FolderLayout::ByType => base_dir.join(item.kind.folder_name()).join(safe_name),
        FolderLayout::OriginalFolders => {
            let mut target = base_dir.to_path_buf();
            for part in item.relative_folder.split(['/', '\\']) {
                let p = part.trim();
                if p.is_empty() || p == "." || p == ".." {
                    continue;
                }
                target.push(sanitize_filename(p));
            }
            target.join(safe_name)
        }
    }
}

/// Resolves a destination path cleanly:
/// - If `desired` does not exist -> `Ok(Some(desired))`
/// - If `desired` exists and matches exact size + SHA-256 -> `Ok(None)` (already identical on disk!)
/// - Otherwise picks `stem_2.ext`, `stem_3.ext`, ... without ever overwriting existing files.
fn resolve_unique_or_identical(
    desired: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Result<Option<PathBuf>, String> {
    if !desired.exists() {
        return Ok(Some(desired.to_path_buf()));
    }

    if let Ok(meta) = fs::metadata(desired) {
        if meta.len() == expected_size {
            if let Ok((_, existing_hash)) = sha256_file(desired) {
                if existing_hash == expected_hash {
                    return Ok(None);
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
            return Ok(Some(candidate));
        }
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.len() == expected_size {
                if let Ok((_, h)) = sha256_file(&candidate) {
                    if h == expected_hash {
                        return Ok(None);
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

pub fn build_scan_result(
    all_devices: Vec<DeviceInfo>,
    device: Option<DeviceInfo>,
    items: Vec<DeviceItem>,
    cfg: &AppConfig,
    manifest: &SyncManifest,
) -> ScanResult {
    let mut res = ScanResult {
        device: device.clone(),
        all_devices,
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

    let mut new_items = Vec::new();
    for item in &items {
        if !item_enabled(item.kind, cfg) {
            continue;
        }
        if manifest.is_synced(&dev.id, item) {
            res.already_synced_count += 1;
            continue;
        }
        match item.kind {
            MediaKind::Photo => res.photo_count += 1,
            MediaKind::Video => res.video_count += 1,
            MediaKind::Sidecar => res.sidecar_count += 1,
            MediaKind::File => res.file_count += 1,
        }
        res.total_new_bytes = res.total_new_bytes.saturating_add(item.size);
        new_items.push(item.clone());
    }

    res.items = items;
    res.new_items = new_items;
    res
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
    let start_time = Instant::now();

    let mut summary = TransferSummary {
        mode: cfg.mode,
        copied_count: 0,
        verified_count: 0,
        deleted_count: 0,
        skipped_count: 0,
        failed_count: 0,
        delete_failed_count: 0,
        bytes_copied: 0,
        bytes_freed: 0,
        cancelled: false,
        destination: cfg.destination_dir.clone(),
        issues: Vec::new(),
        finished_at: Utc::now(),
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

    let mut bytes_done_overall: u64 = 0;

    for (idx, item) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            break;
        }

        let desired_path = compute_dest_path(&cfg.destination_dir, item, cfg.folder_layout);
        if let Some(parent) = desired_path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                summary.failed_count += 1;
                summary
                    .issues
                    .push(format!("{}: failed to create folder ({e})", item.name));
                continue;
            }
        }

        let part_path = {
            let parent = desired_path.parent().unwrap_or(&cfg.destination_dir);
            let safe = sanitize_filename(&item.name);
            parent.join(format!(".{safe}.{idx}.jmi-part"))
        };

        // Emit progress start for this item
        let elapsed = start_time.elapsed().as_secs_f64().max(0.05);
        on_progress(TransferProgress {
            current_index: idx + 1,
            total_items,
            bytes_done: bytes_done_overall,
            total_bytes,
            current_file: item.name.clone(),
            stage: "Copying".to_string(),
            speed_bytes_per_sec: bytes_done_overall as f64 / elapsed,
            verified_count: summary.verified_count,
            freed_bytes: summary.bytes_freed,
        });

        // Stream from device to .jmi-part (retry once on transient read error unless cancelled)
        let mut attempt = 0;
        let stream_result: Result<(u64, String), String> = loop {
            attempt += 1;
            let _ = fs::remove_file(&part_path);

            let file = match File::create(&part_path) {
                Ok(f) => f,
                Err(e) => break Err(format!("Cannot create temp file: {e}")),
            };
            let mut hw = HashingWriter::new(file);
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
                        let sec = start_time.elapsed().as_secs_f64().max(0.05);
                        on_progress(TransferProgress {
                            current_index: idx + 1,
                            total_items,
                            bytes_done: now_done,
                            total_bytes,
                            current_file: item.name.clone(),
                            stage: "Copying".to_string(),
                            speed_bytes_per_sec: now_done as f64 / sec,
                            verified_count: summary.verified_count,
                            freed_bytes: summary.bytes_freed,
                        });
                    }
                },
            );

            match read_res {
                Ok(written) => match hw.finish() {
                    Ok((f, sha)) => {
                        if let Err(e) = f.sync_all() {
                            let _ = fs::remove_file(&part_path);
                            break Err(format!("Failed flushing file to disk: {e}"));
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
                        thread::sleep(Duration::from_millis(150));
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

        // Collision-safe final path resolution
        let final_path = match resolve_unique_or_identical(&desired_path, written_bytes, &expected_sha) {
            Ok(Some(target)) => {
                if let Err(e) = fs::rename(&part_path, &target) {
                    let _ = fs::remove_file(&part_path);
                    summary.failed_count += 1;
                    summary
                        .issues
                        .push(format!("{}: failed saving to final path ({e})", item.name));
                    continue;
                }
                let secs = item.created_at.timestamp().max(0) as u64;
                if let Some(sys_t) = UNIX_EPOCH.checked_add(Duration::from_secs(secs)) {
                    if let Ok(f) = fs::OpenOptions::new().write(true).open(&target) {
                        let _ = f.set_times(FileTimes::new().set_modified(sys_t));
                    }
                }
                summary.copied_count += 1;
                summary.bytes_copied = summary.bytes_copied.saturating_add(written_bytes);
                target
            }
            Ok(None) => {
                // Exact identical file already exists on disk! Clean up temp file.
                let _ = fs::remove_file(&part_path);
                summary.skipped_count += 1;
                desired_path.clone()
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                summary.failed_count += 1;
                summary.issues.push(format!("{}: {e}", item.name));
                continue;
            }
        };

        // Independent disk readback verification before ever deleting from iPhone!
        let sec = start_time.elapsed().as_secs_f64().max(0.05);
        on_progress(TransferProgress {
            current_index: idx + 1,
            total_items,
            bytes_done: bytes_done_overall,
            total_bytes,
            current_file: item.name.clone(),
            stage: "Verifying".to_string(),
            speed_bytes_per_sec: bytes_done_overall as f64 / sec,
            verified_count: summary.verified_count,
            freed_bytes: summary.bytes_freed,
        });

        let verified_ok = match sha256_file(&final_path) {
            Ok((disk_size, disk_sha)) if disk_size == written_bytes && disk_sha == expected_sha => {
                summary.verified_count += 1;
                true
            }
            Ok((disk_size, _)) => {
                summary.failed_count += 1;
                summary.issues.push(format!(
                    "{}: disk verification mismatch (size {disk_size} vs {written_bytes}); original kept safely on iPhone",
                    item.name
                ));
                false
            }
            Err(e) => {
                summary.failed_count += 1;
                summary.issues.push(format!(
                    "{}: disk verification failed ({e}); original kept safely on iPhone",
                    item.name
                ));
                false
            }
        };

        if !verified_ok {
            continue;
        }

        // Delete from iPhone ONLY in MoveAndFreeSpace mode AND ONLY after full readback SHA-256 verification!
        let mut deleted_from_device = false;
        if cfg.mode == TransferMode::MoveAndFreeSpace {
            let sec = start_time.elapsed().as_secs_f64().max(0.05);
            on_progress(TransferProgress {
                current_index: idx + 1,
                total_items,
                bytes_done: bytes_done_overall,
                total_bytes,
                current_file: item.name.clone(),
                stage: "Freeing space".to_string(),
                speed_bytes_per_sec: bytes_done_overall as f64 / sec,
                verified_count: summary.verified_count,
                freed_bytes: summary.bytes_freed,
            });

            match backend.delete_item(&device.id, &item.object_id) {
                Ok(()) => {
                    deleted_from_device = true;
                    summary.deleted_count += 1;
                    summary.bytes_freed = summary.bytes_freed.saturating_add(written_bytes);
                }
                Err(e) => {
                    summary.delete_failed_count += 1;
                    summary.issues.push(format!(
                        "{}: backed up safely, but could not remove from iPhone ({e})",
                        item.name
                    ));
                }
            }
        }

        let _ = manifest.record_synced(ManifestEntry {
            device_id: device.id.clone(),
            persistent_id: item.persistent_id.clone(),
            name: item.name.clone(),
            size: written_bytes,
            created_ts: item.created_at.timestamp(),
            sha256: expected_sha,
            dest_path: final_path.to_string_lossy().to_string(),
            deleted_from_device,
            synced_at: Utc::now(),
        });
    }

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
    }

    summary
}

pub enum WorkerCommand {
    ScanNow {
        preferred_device_id: Option<String>,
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
    ReloadManifest,
    Shutdown,
}

pub enum WorkerEvent {
    Scanning,
    ScanComplete(ScanResult),
    ScanError(String),
    Progress(TransferProgress),
    TransferFinished(TransferSummary),
    ManifestStats {
        total_synced_items: usize,
        total_copied_bytes: u64,
        total_freed_bytes: u64,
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

            let emit_stats = |m: &SyncManifest| {
                emit(WorkerEvent::ManifestStats {
                    total_synced_items: m.total_synced_items(),
                    total_copied_bytes: m.total_lifetime_copied_bytes(),
                    total_freed_bytes: m.total_lifetime_freed_bytes(),
                    activities: m.activities().to_vec(),
                });
            };

            emit_stats(&manifest);

            let run_scan = |backend: &mut Box<dyn DeviceBackend>,
                            preferred: &Option<String>,
                            cfg: &AppConfig,
                            manifest: &SyncManifest,
                            last_ids: &mut Vec<String>,
                            last_locked: &mut bool| {
                emit(WorkerEvent::Scanning);
                match backend.list_devices() {
                    Ok(devices) => {
                        *last_ids = devices.iter().map(|d| d.id.clone()).collect();
                        if devices.is_empty() {
                            *last_locked = false;
                            emit(WorkerEvent::ScanComplete(ScanResult::default()));
                            return;
                        }
                        let chosen = preferred
                            .as_ref()
                            .and_then(|pid| devices.iter().find(|d| &d.id == pid))
                            .unwrap_or(&devices[0])
                            .clone();

                        match backend.scan_device(&chosen.id) {
                            Ok((refreshed_dev, items)) => {
                                *last_locked = refreshed_dev.state == DeviceState::LockedOrUntrusted;
                                let scan = build_scan_result(
                                    devices,
                                    Some(refreshed_dev),
                                    items,
                                    cfg,
                                    manifest,
                                );
                                emit(WorkerEvent::ScanComplete(scan));
                            }
                            Err(e) => {
                                *last_locked = true;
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
                &mut last_device_ids,
                &mut last_device_locked,
            );

            loop {
                match cmd_rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(WorkerCommand::ScanNow {
                        preferred_device_id,
                        config,
                    }) => {
                        preferred_id = preferred_device_id;
                        active_config = config;
                        manifest = SyncManifest::load(&data_dir);
                        emit_stats(&manifest);
                        run_scan(
                            &mut backend,
                            &preferred_id,
                            &active_config,
                            &manifest,
                            &mut last_device_ids,
                            &mut last_device_locked,
                        );
                    }
                    Ok(WorkerCommand::StartTransfer {
                        device,
                        items,
                        config,
                    }) => {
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
                        // Rescan right after transfer so counts and free space update automatically
                        run_scan(
                            &mut backend,
                            &Some(device.id),
                            &active_config,
                            &manifest,
                            &mut last_device_ids,
                            &mut last_device_locked,
                        );
                    }
                    Ok(WorkerCommand::ResetManifest { config }) => {
                        active_config = config;
                        let _ = manifest.reset_sync_memory();
                        emit_stats(&manifest);
                        run_scan(
                            &mut backend,
                            &preferred_id,
                            &active_config,
                            &manifest,
                            &mut last_device_ids,
                            &mut last_device_locked,
                        );
                    }
                    Ok(WorkerCommand::ReloadManifest) => {
                        manifest = SyncManifest::load(&data_dir);
                        emit_stats(&manifest);
                    }
                    Ok(WorkerCommand::Shutdown) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Lightweight background hotplug detection (only rescans if USB list changed OR phone was locked)
                        if let Ok(devices) = backend.list_devices() {
                            let new_ids: Vec<String> = devices.iter().map(|d| d.id.clone()).collect();
                            if new_ids != last_device_ids || (last_device_locked && !devices.is_empty()) {
                                run_scan(
                                    &mut backend,
                                    &preferred_id,
                                    &active_config,
                                    &manifest,
                                    &mut last_device_ids,
                                    &mut last_device_locked,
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
