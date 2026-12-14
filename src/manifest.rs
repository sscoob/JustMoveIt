use crate::model::{ActivityRecord, DeviceItem};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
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

/// Persistent append-only JSONL manifest + activity log.
/// Loads entry-by-entry and skips unknown/corrupted lines safely so newer/older versions never wipe data.
#[derive(Debug, Default)]
pub struct SyncManifest {
    manifest_path: PathBuf,
    activity_path: PathBuf,
    by_persistent_id: HashSet<(String, String)>,
    by_fingerprint: HashSet<(String, u64, i64)>,
    entries: Vec<ManifestEntry>,
    activities: Vec<ActivityRecord>,
    pub skipped_corrupt_lines: usize,
}

impl SyncManifest {
    pub fn load(data_dir: &Path) -> Self {
        let manifest_path = data_dir.join("manifest.jsonl");
        let activity_path = data_dir.join("activity.jsonl");
        let mut store = Self {
            manifest_path: manifest_path.clone(),
            activity_path: activity_path.clone(),
            ..Self::default()
        };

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

    fn index_entry(&mut self, entry: ManifestEntry) {
        if !entry.persistent_id.is_empty() {
            self.by_persistent_id
                .insert((entry.device_id.clone(), entry.persistent_id.clone()));
        }
        self.by_fingerprint.insert((
            entry.name.to_ascii_lowercase(),
            entry.size,
            entry.created_ts,
        ));
        self.entries.push(entry);
    }

    pub fn is_synced(&self, device_id: &str, item: &DeviceItem) -> bool {
        if !item.persistent_id.is_empty()
            && self
                .by_persistent_id
                .contains(&(device_id.to_string(), item.persistent_id.clone()))
        {
            return true;
        }
        self.by_fingerprint.contains(&(
            item.name.to_ascii_lowercase(),
            item.size,
            item.created_at.timestamp(),
        ))
    }

    pub fn record_synced(&mut self, entry: ManifestEntry) -> Result<(), String> {
        if let Some(parent) = self.manifest_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create manifest directory: {e}"))?;
        }
        let line = serde_json::to_string(&entry)
            .map_err(|e| format!("Failed to encode manifest record: {e}"))?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.manifest_path)
            .map_err(|e| format!("Failed to open manifest: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("Failed to write manifest: {e}"))?;
        f.flush().map_err(|e| format!("Failed to flush manifest: {e}"))?;
        self.index_entry(entry);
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
        if self.manifest_path.exists() {
            fs::remove_file(&self.manifest_path)
                .map_err(|e| format!("Failed to reset sync memory: {e}"))?;
        }
        self.by_persistent_id.clear();
        self.by_fingerprint.clear();
        self.entries.clear();
        self.skipped_corrupt_lines = 0;
        Ok(())
    }

    pub fn activities(&self) -> &[ActivityRecord] {
        &self.activities
    }

    pub fn total_synced_items(&self) -> usize {
        self.entries.len()
    }

    pub fn total_lifetime_copied_bytes(&self) -> u64 {
        self.activities.iter().map(|a| a.bytes_moved).sum()
    }

    pub fn total_lifetime_freed_bytes(&self) -> u64 {
        self.activities.iter().map(|a| a.bytes_freed).sum()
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
    }
}
