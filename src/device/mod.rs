pub mod mock;
#[cfg(windows)]
pub mod wpd;

use crate::model::{DeviceInfo, DeviceItem, ScanProgress};
use std::io::Write;
use std::sync::atomic::AtomicBool;

/// Abstraction over a connected iPhone / portable device (native WPD or folder mock for tests).
pub trait DeviceBackend {
    /// Lists all currently connected portable devices (prioritizing Apple iPhones).
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, String>;

    /// Opens a device by ID and recursively scans all files (photos, videos, sidecars, other files),
    /// reporting live scan progress and respecting `cancel`.
    /// Also returns refreshed DeviceInfo (storage capacity/free space and lock status).
    fn scan_device(
        &mut self,
        device_id: &str,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<(DeviceInfo, Vec<DeviceItem>), String>;

    /// Streams one object from the device directly into `writer`, calling `on_chunk(bytes_just_read)`
    /// and checking `cancel` between chunks. Returns total bytes written.
    fn read_item_to_writer(
        &mut self,
        device_id: &str,
        object_id: &str,
        writer: &mut dyn Write,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(u64),
    ) -> Result<u64, String>;

    /// Permanently deletes a single verified object from the device.
    fn delete_item(&mut self, device_id: &str, object_id: &str) -> Result<(), String>;

    /// Permanently deletes a batch of verified objects in one device round-trip when supported.
    /// Returns one `Result<(), String>` per input `object_id` in the exact same order.
    fn delete_items_batch(
        &mut self,
        device_id: &str,
        object_ids: &[String],
    ) -> Vec<Result<(), String>> {
        object_ids
            .iter()
            .map(|id| self.delete_item(device_id, id))
            .collect()
    }

    /// Cleanly closes and reopens the device handle to clear driver/PTP session throttling on long runs.
    fn reopen_device(&mut self, _device_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Checks if a device name or manufacturer looks like an Apple iPhone/iPad.
pub fn is_apple_device(name: &str, manufacturer: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let m = manufacturer.to_ascii_lowercase();
    n.contains("iphone")
        || n.contains("ipad")
        || n.contains("apple")
        || m.contains("apple")
}

/// Maps raw Windows COM / WPD errors into plain-English hints for users.
pub fn friendly_wpd_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("80070005") || lower.contains("access is denied") {
        return "iPhone blocked access. Keep your iPhone unlocked and tap 'Trust' on screen.".to_string();
    }
    if lower.contains("800700aa") || lower.contains("busy") {
        return "iPhone is busy. Close Windows Photos or File Explorer if open, then try again.".to_string();
    }
    if lower.contains("802a0002") || lower.contains("not open") || lower.contains("8007001f") {
        return "iPhone disconnected or locked mid-transfer. Unlock your iPhone and reconnect USB.".to_string();
    }
    if lower.contains("80070490") || lower.contains("not found") {
        return "Item is no longer on the iPhone (it may have been deleted already).".to_string();
    }
    raw.to_string()
}
