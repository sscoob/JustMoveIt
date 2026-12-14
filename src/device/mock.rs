use crate::device::DeviceBackend;
use crate::model::{DeviceInfo, DeviceItem, DeviceState, MediaKind};
use chrono::{DateTime, Utc};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Local-folder mock iPhone backend used by `--mock-device <dir>` and automated integration tests.
pub struct FolderMockBackend {
    root: PathBuf,
    device_name: String,
    simulate_locked: bool,
    fail_delete_for: Vec<String>,
}

impl FolderMockBackend {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            device_name: "Apple iPhone (Simulated)".to_string(),
            simulate_locked: false,
            fail_delete_for: Vec::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.device_name = name.into();
        self
    }

    pub fn with_locked(mut self, locked: bool) -> Self {
        self.simulate_locked = locked;
        self
    }

    pub fn with_fail_delete(mut self, filenames: Vec<String>) -> Self {
        self.fail_delete_for = filenames;
        self
    }

    fn device_id(&self) -> String {
        format!("mock://{}", self.root.to_string_lossy())
    }

    fn walk_dir(root: &Path, current: &Path, items: &mut Vec<DeviceItem>) -> Result<(), String> {
        let entries = fs::read_dir(current)
            .map_err(|e| format!("Failed to read mock folder {}: {e}", current.display()))?;

        let mut sorted: Vec<_> = entries.filter_map(Result::ok).collect();
        sorted.sort_by_key(|e| e.file_name());

        for entry in sorted {
            let path = entry.path();
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.is_dir() {
                Self::walk_dir(root, &path, items)?;
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let name = entry.file_name().to_string_lossy().to_string();
                let rel_folder = path
                    .parent()
                    .and_then(|p| p.strip_prefix(root).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let created_at = meta
                    .modified()
                    .or_else(|_| meta.created())
                    .map(DateTime::<Utc>::from)
                    .unwrap_or_else(|_| Utc::now());

                items.push(DeviceItem {
                    object_id: rel.clone(),
                    persistent_id: format!("mock-puid:{rel}:{}", meta.len()),
                    kind: MediaKind::classify(&name),
                    name,
                    relative_folder: rel_folder,
                    size: meta.len(),
                    created_at,
                    can_delete: true,
                });
            }
        }
        Ok(())
    }
}

impl DeviceBackend for FolderMockBackend {
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, String> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        Ok(vec![DeviceInfo {
            id: self.device_id(),
            name: self.device_name.clone(),
            manufacturer: "Apple Inc.".to_string(),
            is_apple: true,
            state: if self.simulate_locked {
                DeviceState::LockedOrUntrusted
            } else {
                DeviceState::Ready
            },
            storage_total_bytes: 128 * 1024 * 1024 * 1024,
            storage_free_bytes: 14 * 1024 * 1024 * 1024,
        }])
    }

    fn scan_device(&mut self, device_id: &str) -> Result<(DeviceInfo, Vec<DeviceItem>), String> {
        if device_id != self.device_id() {
            return Err("Simulated device not found".to_string());
        }
        let mut info = self
            .list_devices()?
            .into_iter()
            .next()
            .ok_or_else(|| "Simulated device folder does not exist".to_string())?;

        if self.simulate_locked {
            info.state = DeviceState::LockedOrUntrusted;
            return Ok((info, Vec::new()));
        }

        let mut items = Vec::new();
        Self::walk_dir(&self.root, &self.root, &mut items)?;
        let used: u64 = items.iter().map(|i| i.size).sum();
        info.storage_free_bytes = info.storage_total_bytes.saturating_sub(used + 100 * 1024 * 1024 * 1024);
        Ok((info, items))
    }

    fn read_item_to_writer(
        &mut self,
        _device_id: &str,
        object_id: &str,
        writer: &mut dyn Write,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(u64),
    ) -> Result<u64, String> {
        let full_path = self.root.join(object_id.replace('/', "\\"));
        let mut f = File::open(&full_path)
            .map_err(|e| format!("Failed to open source file {}: {e}", full_path.display()))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled by user".to_string());
            }
            let n = f
                .read(&mut buf)
                .map_err(|e| format!("Failed to read source file: {e}"))?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("Failed to write destination file: {e}"))?;
            total += n as u64;
            on_chunk(n as u64);
        }
        Ok(total)
    }

    fn delete_item(&mut self, _device_id: &str, object_id: &str) -> Result<(), String> {
        let fname = object_id.rsplit('/').next().unwrap_or(object_id);
        if self.fail_delete_for.iter().any(|x| x == fname) {
            return Err("iPhone blocked delete (simulated locked screen)".to_string());
        }
        let full_path = self.root.join(object_id.replace('/', "\\"));
        fs::remove_file(&full_path)
            .map_err(|e| format!("Failed to remove file from device: {e}"))
    }
}
