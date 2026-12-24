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
    entries: Vec<ManifestEntry>,
    activities: Vec<ActivityRecord>,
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
            .or_insert_with(|| entry.clone());
        self.entries.push(entry);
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

    /// Flushes any buffered manifest writes to disk (called before delete batches and at transfer end).
    pub fn flush(&mut self) -> Result<(), String> {
        if let Some(w) = &mut self.manifest_writer {
            w.flush()
                .map_err(|e| format!("Failed to flush manifest: {e}"))?;
            self.unflushed_writes = 0;
        }
        Ok(())
    }

    /// Flushes and closes the persistent manifest file handle.
    pub fn close_writer(&mut self) {
        if let Some(mut w) = self.manifest_writer.take() {
            let _ = w.flush();
        }
        self.unflushed_writes = 0;
    }

    pub fn append_activity(data_dir: &Path, record: &ActivityRecord) -> Result<(), String> {
        let activity_path = data_dir.join("activity.jsonl");
        if let Some(parent) = activity_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create activity directory: {e}"))?;
        }
        let line = serde_json::to_string(record)
            .map_err(|e| format!("Failed to encode activity record: {e}"))?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&activity_path)
            .map_err(|e| format!("Failed to open activity log: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("Failed to write activity log: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed to flush activity log: {e}"))?;
        Ok(())
    }

    pub fn record_activity(&mut self, record: ActivityRecord) -> Result<(), String> {
        if let Some(parent) = self.activity_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create activity directory: {e}"))?;
        }
        let line = serde_json::to_string(&record)
            .map_err(|e| format!("Failed to encode activity record: {e}"))?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.activity_path)
            .map_err(|e| format!("Failed to open activity log: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("Failed to write activity log: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed to flush activity log: {e}"))?;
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
        self.entries.clear();
        self.skipped_corrupt_lines = 0;
        Ok(())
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
}
