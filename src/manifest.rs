use crate::model::{ActivityRecord, DeviceItem, TransferMode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub device_id: String,
    pub persistent_id: String,
    pub name: String,
    pub size: u64,
    pub created_ts: i64,
    pub sha256: String,
    pub dest_path: String,
    pub deleted_from_device: bool,
    pub synced_at: DateTime<Utc>,
}

type FingerprintKey = (String, u64, i64);

/// Persistent append-only JSONL manifest + activity log.
/// Loads entry-by-entry and skips unknown/corrupted lines safely so newer/older versions never wipe data.
///
/// NOTE: On Apple iPhones over Windows WPD/PTP, `WPD_OBJECT_PERSISTENT_UNIQUE_ID` is derived from
/// volatile PTP handles and is REUSED by different photos after unplug/replug or deletes.
/// Therefore, dedup matches strictly by stable file fingerprint `(lowercase_name, size, created_ts)`
/// — NEVER by `persistent_id` alone!
#[derive(Debug, Default)]
pub struct SyncManifest {
    manifest_path: PathBuf,
    activity_path: PathBuf,
    /// Maps stable `(lowercase_name, size, created_ts)` -> latest ManifestEntry
    by_fingerprint: HashMap<FingerprintKey, ManifestEntry>,
    activities: Vec<ActivityRecord>,
    pub raw_line_count: usize,
    pub skipped_corrupt_lines: usize,
    /// Persistent buffered append handle to avoid thousands of open/close + AV scan stalls per run.
    manifest_writer: Option<BufWriter<File>>,
    unflushed_writes: usize,
}

impl SyncManifest {
    pub fn load(data_dir: &Path) -> Self {
        let manifest_path = data_dir.join("manifest.jsonl");
        let activity_path = data_dir.join("activity.jsonl");
        let mut store = Self::default();
        store.manifest_path = manifest_path.clone();
        store.activity_path = activity_path.clone();

        if let Ok(file) = fs::File::open(&manifest_path) {
            let reader = BufReader::new(file);
            for line in reader.lines().map_while(Result::ok) {
                let trimmed = line.trim_start_matches('\u{feff}').trim();
                if trimmed.is_empty() {
                    continue;
                }
                store.raw_line_count += 1;
                match serde_json::from_str::<ManifestEntry>(trimmed) {
                    Ok(entry) => store.index_entry(entry),
                    Err(_) => store.skipped_corrupt_lines += 1,
                }
            }
        }

        if let Ok(file) = fs::File::open(&activity_path) {
            let reader = BufReader::new(file);
            for line in reader.lines().map_while(Result::ok) {
                let trimmed = line.trim_start_matches('\u{feff}').trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(rec) = serde_json::from_str::<ActivityRecord>(trimmed) {
                    store.activities.push(rec);
                }
            }
        }

        store
    }

    fn key_for_entry(entry: &ManifestEntry) -> FingerprintKey {
        (
            entry.name.to_ascii_lowercase(),
            entry.size,
            entry.created_ts,
        )
    }

    fn key_for_item(item: &DeviceItem) -> FingerprintKey {
        (
            item.name.to_ascii_lowercase(),
            item.size,
            item.created_at.timestamp(),
        )
    }

    fn index_entry(&mut self, entry: ManifestEntry) {
        let key = Self::key_for_entry(&entry);
        self.by_fingerprint
            .entry(key)
            .and_modify(|existing| {
                // Keep deleted_from_device=true once deleted, or update to newer record
                if entry.deleted_from_device || !existing.deleted_from_device {
                    *existing = entry.clone();
                }
            })
            .or_insert(entry);
    }

    /// Checks if an item has been backed up to PC (regardless of whether it was deleted from iPhone).
    pub fn is_synced(&self, _device_id: &str, item: &DeviceItem) -> bool {
        self.by_fingerprint.contains_key(&Self::key_for_item(item))
    }

    /// Mode-aware sync check:
    /// - In `BackupOnly`: skipped if already backed up (regardless of `deleted_from_device`).
    /// - In `MoveAndFreeSpace`: ONLY skipped if `deleted_from_device == true`!
    ///   If an earlier run backed it up but iOS refused/timed out on delete, it stays in the queue
    ///   so JustMoveIt verifies the PC copy and retries freeing space on the iPhone.
    pub fn is_synced_for_mode(&self, _device_id: &str, item: &DeviceItem, mode: TransferMode) -> bool {
        match self.by_fingerprint.get(&Self::key_for_item(item)) {
            None => false,
            Some(entry) => match mode {
                TransferMode::BackupOnly => true,
                TransferMode::MoveAndFreeSpace => entry.deleted_from_device,
            },
        }
    }

    /// Returns an existing manifest entry for this exact file fingerprint, if one was already backed up.
    pub fn find_existing(&self, item: &DeviceItem) -> Option<&ManifestEntry> {
        self.by_fingerprint.get(&Self::key_for_item(item))
    }

    pub fn record_synced(&mut self, entry: ManifestEntry) -> Result<(), String> {
        if self.manifest_writer.is_none() {
            if let Some(parent) = self.manifest_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create manifest directory: {e}"))?;
            }
            let f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.manifest_path)
                .map_err(|e| format!("Failed to open manifest: {e}"))?;
            self.manifest_writer = Some(BufWriter::with_capacity(64 * 1024, f));
        }
        let line = serde_json::to_string(&entry)
            .map_err(|e| format!("Failed to encode manifest record: {e}"))?;
        if let Some(w) = &mut self.manifest_writer {
            writeln!(w, "{line}").map_err(|e| format!("Failed to write manifest: {e}"))?;
            self.raw_line_count += 1;
            self.unflushed_writes += 1;
            if self.unflushed_writes >= 16 {
                w.flush()
                    .map_err(|e| format!("Failed to flush manifest: {e}"))?;
                self.unflushed_writes = 0;
            }
        }
        self.index_entry(entry);
        Ok(())
    }

    /// Flushes any buffered manifest writes durably to storage (`sync_data`)
    /// before deleting anything permanently from an iPhone.
    pub fn flush(&mut self) -> Result<(), String> {
        if let Some(w) = &mut self.manifest_writer {
            w.flush()
                .map_err(|e| format!("Failed to flush manifest: {e}"))?;
            w.get_ref()
                .sync_data()
                .map_err(|e| format!("Failed to sync manifest to disk: {e}"))?;
            self.unflushed_writes = 0;
        }
        Ok(())
    }

    /// Flushes and closes the persistent manifest file handle.
    pub fn close_writer(&mut self) {
        if let Some(mut w) = self.manifest_writer.take() {
            let _ = w.flush();
            let _ = w.get_ref().sync_data();
        }
        self.unflushed_writes = 0;
    }

    fn append_activity_to_path(activity_path: &Path, record: &ActivityRecord) -> Result<(), String> {
        if let Some(parent) = activity_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create activity directory: {e}"))?;
        }
        let line = serde_json::to_string(record)
            .map_err(|e| format!("Failed to encode activity record: {e}"))?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(activity_path)
            .map_err(|e| format!("Failed to open activity log: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("Failed to write activity log: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed to flush activity log: {e}"))?;
        Ok(())
    }

    pub fn append_activity(data_dir: &Path, record: &ActivityRecord) -> Result<(), String> {
        Self::append_activity_to_path(&data_dir.join("activity.jsonl"), record)
    }

    pub fn record_activity(&mut self, record: ActivityRecord) -> Result<(), String> {
        Self::append_activity_to_path(&self.activity_path, &record)?;
        self.activities.push(record);
        Ok(())
    }

    pub fn reset_sync_memory(&mut self) -> Result<(), String> {
        self.close_writer();
        if self.manifest_path.exists() {
            fs::remove_file(&self.manifest_path)
                .map_err(|e| format!("Failed to reset sync memory: {e}"))?;
        }
        self.by_fingerprint.clear();
        self.raw_line_count = 0;
        self.skipped_corrupt_lines = 0;
        Ok(())
    }

    /// Atomically rewrites `manifest.jsonl` keeping only the latest deduplicated entry per file,
    /// reclaiming duplicate Move-mode lines and stripping any corrupt lines.
    /// Returns the number of redundant/corrupt lines removed.
    pub fn compact(&mut self) -> Result<usize, String> {
        self.close_writer();
        let before = self.raw_line_count;
        if let Some(parent) = self.manifest_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create manifest directory: {e}"))?;
        }
        let tmp_path = self.manifest_path.with_extension("jsonl.tmp");
        let file = File::create(&tmp_path)
            .map_err(|e| format!("Failed creating compacted manifest: {e}"))?;
        let mut bw = BufWriter::with_capacity(64 * 1024, file);
        let mut entries: Vec<&ManifestEntry> = self.by_fingerprint.values().collect();
        entries.sort_by(|a, b| a.synced_at.cmp(&b.synced_at).then_with(|| a.name.cmp(&b.name)));
        for entry in &entries {
            let line = serde_json::to_string(entry)
                .map_err(|e| format!("Failed encoding manifest entry: {e}"))?;
            writeln!(bw, "{line}").map_err(|e| format!("Failed writing compacted manifest: {e}"))?;
        }
        bw.flush()
            .map_err(|e| format!("Failed flushing compacted manifest: {e}"))?;
        let f = bw
            .into_inner()
            .map_err(|e| format!("Failed finalizing compacted manifest: {}", e.error()))?;
        if let Err(e) = f.sync_all() {
            drop(f);
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed syncing compacted manifest: {e}"));
        }
        drop(f);
        let mut last_err = None;
        for attempt in 0..3 {
            match fs::rename(&tmp_path, &self.manifest_path) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(50 * (attempt + 1)));
                    }
                }
            }
        }
        if let Some(e) = last_err {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed replacing manifest: {e}"));
        }

        let after = entries.len();
        self.raw_line_count = after;
        self.skipped_corrupt_lines = 0;
        Ok(before.saturating_sub(after))
    }

    /// Compacts automatically when redundant lines exceed `2x unique + 256` (e.g. after big Move runs).
    pub fn auto_compact_if_bloated(&mut self) {
        let unique = self.by_fingerprint.len();
        if self.raw_line_count > unique.saturating_mul(2).saturating_add(256)
            || self.skipped_corrupt_lines > 0
        {
            let _ = self.compact();
        }
    }

    pub fn manifest_file_bytes(&self) -> u64 {
        fs::metadata(&self.manifest_path).map(|m| m.len()).unwrap_or(0)
    }

    pub fn activities(&self) -> &[ActivityRecord] {
        &self.activities
    }

    pub fn total_synced_items(&self) -> usize {
        self.by_fingerprint.len()
    }

    pub fn total_lifetime_copied_bytes(&self) -> u64 {
        self.activities.iter().map(|a| a.bytes_moved).sum()
    }

    pub fn total_lifetime_freed_bytes(&self) -> u64 {
        self.activities.iter().map(|a| a.bytes_freed).sum()
    }

    pub fn entries(&self) -> Vec<ManifestEntry> {
        self.by_fingerprint.values().cloned().collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ArchiveVerifyProgress {
    pub checked: usize,
    pub total: usize,
    pub current_file: String,
    pub full_sha256: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ArchiveVerifyResult {
    pub archive_root: PathBuf,
    pub total_checked: usize,
    pub intact_count: usize,
    pub missing_count: usize,
    pub changed_count: usize,
    pub other_archive_skipped: usize,
    pub full_sha256: bool,
    pub cancelled: bool,
    pub missing_samples: Vec<String>,
    pub changed_samples: Vec<String>,
}

fn normalize_archive_prefix(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s.to_ascii_lowercase()
}

/// Filters manifest entries to those whose `dest_path` resides under `archive_root`.
/// Returns `(matching_entries, skipped_from_other_archives)`.
pub fn filter_entries_for_archive(
    entries: &[ManifestEntry],
    archive_root: &Path,
) -> (Vec<ManifestEntry>, usize) {
    let root_norm = normalize_archive_prefix(archive_root);
    if root_norm.is_empty() {
        return (entries.to_vec(), 0);
    }
    let prefix_with_sep = if root_norm.ends_with('\\') {
        root_norm.clone()
    } else {
        format!("{root_norm}\\")
    };
    let mut matched = Vec::new();
    let mut skipped = 0usize;
    for entry in entries {
        let p_norm = normalize_archive_prefix(Path::new(&entry.dest_path));
        if p_norm == root_norm || p_norm.starts_with(&prefix_with_sep) {
            matched.push(entry.clone());
        } else {
            skipped += 1;
        }
    }
    (matched, skipped)
}

/// Re-verifies every unique file recorded in `manifest.jsonl` on disk.
/// Fast mode checks existence + byte size; `full_sha256 = true` runs full SHA-256 readback.
pub fn verify_archive_entries(
    entries: &[ManifestEntry],
    full_sha256: bool,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: &mut dyn FnMut(ArchiveVerifyProgress),
) -> ArchiveVerifyResult {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let mut res = ArchiveVerifyResult {
        full_sha256,
        ..ArchiveVerifyResult::default()
    };
    let total = entries.len();
    let mut io_buf = if full_sha256 {
        vec![0u8; 1024 * 1024]
    } else {
        Vec::new()
    };
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    for (idx, entry) in entries.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            res.cancelled = true;
            return res;
        }
        let path = Path::new(&entry.dest_path);
        match fs::metadata(path) {
            Err(_) => {
                res.missing_count += 1;
                if res.missing_samples.len() < 12 {
                    res.missing_samples.push(entry.dest_path.clone());
                }
            }
            Ok(meta) => {
                if meta.len() != entry.size {
                    res.changed_count += 1;
                    if res.changed_samples.len() < 12 {
                        res.changed_samples.push(format!(
                            "{} (expected {} B, got {} B)",
                            entry.dest_path,
                            entry.size,
                            meta.len()
                        ));
                    }
                } else if full_sha256 && !entry.sha256.is_empty() {
                    match crate::engine::sha256_file_with_buf_cancel(path, &mut io_buf, cancel) {
                        Ok((sz, sha)) if sz == entry.size && sha == entry.sha256 => {
                            res.intact_count += 1;
                        }
                        Err(e) if e == "Cancelled by user" => {
                            res.cancelled = true;
                            return res;
                        }
                        Ok(_) | Err(_) => {
                            res.changed_count += 1;
                            if res.changed_samples.len() < 12 {
                                res.changed_samples
                                    .push(format!("{} (SHA-256 mismatch)", entry.dest_path));
                            }
                        }
                    }
                } else {
                    res.intact_count += 1;
                }
            }
        }
        res.total_checked = idx + 1;
        if last_emit.elapsed() >= Duration::from_millis(60) || idx + 1 == total {
            last_emit = Instant::now();
            on_progress(ArchiveVerifyProgress {
                checked: idx + 1,
                total,
                current_file: entry.name.clone(),
                full_sha256,
            });
        }
    }
    res
}

impl Drop for SyncManifest {
    fn drop(&mut self) {
        self.close_writer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MediaKind;

    #[test]
    fn manifest_skips_corrupt_and_unknown_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let mpath = tmp.path().join("manifest.jsonl");
        let valid = ManifestEntry {
            device_id: "dev1".into(),
            persistent_id: "puid-1".into(),
            name: "IMG_001.HEIC".into(),
            size: 1234,
            created_ts: 1700000000,
            sha256: "abc".into(),
            dest_path: "D:\\out\\IMG_001.HEIC".into(),
            deleted_from_device: true,
            synced_at: Utc::now(),
        };
        let valid_json = serde_json::to_string(&valid).unwrap();
        fs::write(
            &mpath,
            format!("{valid_json}\n{{broken json\n{{\"unknown_v99\": true}}\n"),
        )
        .unwrap();

        let loaded = SyncManifest::load(tmp.path());
        assert_eq!(loaded.total_synced_items(), 1);
        assert_eq!(loaded.skipped_corrupt_lines, 2);

        let item = DeviceItem {
            object_id: "obj1".into(),
            persistent_id: "puid-1".into(),
            name: "IMG_001.HEIC".into(),
            relative_folder: "DCIM/100APPLE".into(),
            size: 1234,
            created_at: DateTime::from_timestamp(1700000000, 0).unwrap(),
            kind: MediaKind::Photo,
            can_delete: true,
        };
        assert!(loaded.is_synced("dev1", &item));
        assert!(loaded.is_synced_for_mode("dev1", &item, TransferMode::MoveAndFreeSpace));
    }

    #[test]
    fn reused_iphone_ptp_persistent_id_never_causes_false_skip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut manifest = SyncManifest::load(tmp.path());
        manifest
            .record_synced(ManifestEntry {
                device_id: "iphone".into(),
                persistent_id: "{00004446-0000-0000-4644-000000000000}".into(),
                name: "IMG_OLD_DELETED.HEIC".into(),
                size: 55555,
                created_ts: 1700000000,
                sha256: "deadbeef".into(),
                dest_path: "D:\\out\\IMG_OLD_DELETED.HEIC".into(),
                deleted_from_device: true,
                synced_at: Utc::now(),
            })
            .unwrap();

        // Different photo that got assigned the exact same recycled WPD handle after reconnect!
        let different_photo = DeviceItem {
            object_id: "o4446".into(),
            persistent_id: "{00004446-0000-0000-4644-000000000000}".into(),
            name: "IMG_DIFFERENT_PHOTO.HEIC".into(),
            relative_folder: "DCIM/202509__".into(),
            size: 99999,
            created_at: DateTime::from_timestamp(1757000000, 0).unwrap(),
            kind: MediaKind::Photo,
            can_delete: true,
        };
        assert!(!manifest.is_synced("iphone", &different_photo));
        assert!(!manifest.is_synced_for_mode(
            "iphone",
            &different_photo,
            TransferMode::MoveAndFreeSpace
        ));
    }

    #[test]
    fn move_mode_retries_items_where_previous_delete_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut manifest = SyncManifest::load(tmp.path());
        manifest
            .record_synced(ManifestEntry {
                device_id: "iphone".into(),
                persistent_id: "p1".into(),
                name: "IMG_STUCK.JPG".into(),
                size: 8000,
                created_ts: 1750000000,
                sha256: "abc".into(),
                dest_path: "D:\\out\\IMG_STUCK.JPG".into(),
                deleted_from_device: false,
                synced_at: Utc::now(),
            })
            .unwrap();

        let item = DeviceItem {
            object_id: "o1".into(),
            persistent_id: "p1".into(),
            name: "IMG_STUCK.JPG".into(),
            relative_folder: "DCIM/202506__".into(),
            size: 8000,
            created_at: DateTime::from_timestamp(1750000000, 0).unwrap(),
            kind: MediaKind::Photo,
            can_delete: true,
        };

        // BackupOnly skips it (already backed up safely)
        assert!(manifest.is_synced_for_mode("iphone", &item, TransferMode::BackupOnly));
        // MoveAndFreeSpace does NOT skip it (needs delete retry!)
        assert!(!manifest.is_synced_for_mode("iphone", &item, TransferMode::MoveAndFreeSpace));
    }

    #[test]
    fn manifest_compact_deduplicates_lines_and_preserves_deleted_state() {
        let tmp = tempfile::tempdir().unwrap();
        let mut manifest = SyncManifest::load(tmp.path());
        // Simulate Move mode writing deleted_from_device=false, then deleted_from_device=true
        manifest
            .record_synced(ManifestEntry {
                device_id: "iphone".into(),
                persistent_id: "p1".into(),
                name: "IMG_100.HEIC".into(),
                size: 4096,
                created_ts: 1750000000,
                sha256: "abc".into(),
                dest_path: "D:\\out\\IMG_100.HEIC".into(),
                deleted_from_device: false,
                synced_at: Utc::now(),
            })
            .unwrap();
        manifest
            .record_synced(ManifestEntry {
                device_id: "iphone".into(),
                persistent_id: "p1".into(),
                name: "IMG_100.HEIC".into(),
                size: 4096,
                created_ts: 1750000000,
                sha256: "abc".into(),
                dest_path: "D:\\out\\IMG_100.HEIC".into(),
                deleted_from_device: true,
                synced_at: Utc::now(),
            })
            .unwrap();
        assert_eq!(manifest.raw_line_count, 2);
        assert_eq!(manifest.total_synced_items(), 1);

        let removed = manifest.compact().unwrap();
        assert_eq!(removed, 1);
        assert_eq!(manifest.raw_line_count, 1);

        let reloaded = SyncManifest::load(tmp.path());
        assert_eq!(reloaded.raw_line_count, 1);
        assert_eq!(reloaded.total_synced_items(), 1);
        let item = DeviceItem {
            object_id: "o1".into(),
            persistent_id: "p1".into(),
            name: "IMG_100.HEIC".into(),
            relative_folder: "DCIM".into(),
            size: 4096,
            created_at: DateTime::from_timestamp(1750000000, 0).unwrap(),
            kind: MediaKind::Photo,
            can_delete: true,
        };
        assert!(reloaded.is_synced_for_mode("iphone", &item, TransferMode::MoveAndFreeSpace));
    }

    #[test]
    fn filter_entries_for_archive_uses_component_boundaries_and_ignores_case() {
        let make = |p: &str| ManifestEntry {
            device_id: "d".into(),
            persistent_id: p.into(),
            name: "a.jpg".into(),
            size: 10,
            created_ts: 1700000000,
            sha256: "abc".into(),
            dest_path: p.into(),
            deleted_from_device: true,
            synced_at: Utc::now(),
        };
        let entries = vec![
            make(r"D:\Archive\Photos\24_December, 2025\IMG_1.HEIC"),
            make(r"d:/archive/Videos/11_November, 2024/CLIP.MOV"),
            make(r"D:\Archive2\Photos\IMG_2.HEIC"),
            make(r"E:\ExternalSSD\Photos\IMG_3.HEIC"),
        ];
        let (matched, skipped) = filter_entries_for_archive(&entries, Path::new(r"D:\Archive\"));
        assert_eq!(matched.len(), 2);
        assert_eq!(skipped, 2);
    }
}
