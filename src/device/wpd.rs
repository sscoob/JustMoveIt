use crate::device::{friendly_wpd_error, is_apple_device, DeviceBackend};
use crate::model::{DeviceInfo, DeviceItem, DeviceState, MediaKind, ScanProgress};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, GUID, HRESULT, PCWSTR, PROPVARIANT, PWSTR};
use windows::Win32::Devices::PortableDevices::{
    IPortableDevice, IPortableDeviceContent, IPortableDeviceKeyCollection, IPortableDeviceManager,
    IPortableDevicePropVariantCollection, IPortableDeviceProperties, IPortableDevicePropertiesBulk,
    IPortableDevicePropertiesBulkCallback, IPortableDevicePropertiesBulkCallback_Impl,
    IPortableDeviceResources, IPortableDeviceValues, IPortableDeviceValuesCollection,
    PortableDeviceFTM, PortableDeviceKeyCollection, PortableDeviceManager,
    PortableDevicePropVariantCollection, PortableDeviceValues, PORTABLE_DEVICE_DELETE_NO_RECURSION,
    WPD_CLIENT_DESIRED_ACCESS, WPD_CLIENT_MAJOR_VERSION, WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME,
    WPD_CLIENT_REVISION, WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE, WPD_CONTENT_TYPE_FOLDER,
    WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_OBJECT_CAN_DELETE, WPD_OBJECT_CONTENT_TYPE,
    WPD_OBJECT_DATE_AUTHORED, WPD_OBJECT_DATE_CREATED, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_ID,
    WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_PERSISTENT_UNIQUE_ID,
    WPD_OBJECT_SIZE, WPD_RESOURCE_DEFAULT, WPD_STORAGE_CAPACITY, WPD_STORAGE_FREE_SPACE_IN_BYTES,
};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, S_FALSE};
use windows::Win32::Storage::FileSystem::SECURITY_IMPERSONATION;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Variant::{VT_DATE, VT_FILETIME, VT_LPWSTR};

const WPD_ENUM_BATCH_SIZE: usize = 256;
const WPD_BULK_CHUNK_SIZE: usize = 128;

/// Native Windows Portable Devices (WPD / MTP / PTP) backend.
/// Talks directly to connected iPhones on Windows 11 with zero iTunes or extra drivers.
pub struct WpdBackend {
    com_initialized: bool,
    manager: Option<IPortableDeviceManager>,
    last_mgr_refresh: Instant,
    open_device_id: Option<String>,
    open_device: Option<IPortableDevice>,
    open_content: Option<IPortableDeviceContent>,
    open_resources: Option<IPortableDeviceResources>,
    open_read_only: bool,
    /// Reusable USB stream read buffer (avoids 2 MB heap alloc + zero-fill per file).
    read_buf: Vec<u8>,
}

impl WpdBackend {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            // S_OK or S_FALSE both mean COM is initialized for this thread; RPC_E_CHANGED_MODE means already initialized in STA.
            let com_initialized = hr.is_ok();
            let manager: IPortableDeviceManager =
                match CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) {
                    Ok(m) => m,
                    Err(e) => {
                        if com_initialized {
                            CoUninitialize();
                        }
                        return Err(format!("Failed to initialize Windows Portable Devices: {e}"));
                    }
                };
            Ok(Self {
                com_initialized,
                manager: Some(manager),
                last_mgr_refresh: Instant::now(),
                open_device_id: None,
                open_device: None,
                open_content: None,
                open_resources: None,
                open_read_only: false,
                read_buf: vec![0u8; 2 * 1024 * 1024],
            })
        }
    }

    fn ensure_open(&mut self, device_id: &str) -> Result<IPortableDevice, String> {
        if self.open_device_id.as_deref() == Some(device_id) {
            if let Some(dev) = &self.open_device {
                return Ok(dev.clone());
            }
        }
        self.close_device();

        unsafe {
            let device: IPortableDevice =
                CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| friendly_wpd_error(&format!("Failed to create WPD device: {e}")))?;

            let client_info = build_client_info(true)?;
            let wide_id = to_wide_null(device_id);
            let open_res = device.Open(PCWSTR(wide_id.as_ptr()), &client_info);
            let mut opened_ro = false;
            if open_res.is_err() {
                // Retry read-only if write access was denied, and record read-only state
                let ro_info = build_client_info(false)?;
                device
                    .Open(PCWSTR(wide_id.as_ptr()), &ro_info)
                    .map_err(|e| friendly_wpd_error(&format!("Could not open device: {e}")))?;
                opened_ro = true;
            }

            let content = device.Content().ok();
            let resources = content.as_ref().and_then(|c| c.Transfer().ok());

            self.open_device_id = Some(device_id.to_string());
            self.open_device = Some(device.clone());
            self.open_content = content;
            self.open_resources = resources;
            self.open_read_only = opened_ro;
            Ok(device)
        }
    }

    fn ensure_content(&mut self, device_id: &str) -> Result<IPortableDeviceContent, String> {
        let device = self.ensure_open(device_id)?;
        if let Some(c) = &self.open_content {
            return Ok(c.clone());
        }
        unsafe {
            let content = device
                .Content()
                .map_err(|e| friendly_wpd_error(&format!("Failed to access device content: {e}")))?;
            self.open_content = Some(content.clone());
            Ok(content)
        }
    }

    fn ensure_resources(&mut self, device_id: &str) -> Result<IPortableDeviceResources, String> {
        let content = self.ensure_content(device_id)?;
        if let Some(r) = &self.open_resources {
            return Ok(r.clone());
        }
        unsafe {
            let resources = content
                .Transfer()
                .map_err(|e| friendly_wpd_error(&format!("Failed to start transfer interface: {e}")))?;
            self.open_resources = Some(resources.clone());
            Ok(resources)
        }
    }

    pub fn close_device(&mut self) {
        self.open_resources = None;
        self.open_content = None;
        if let Some(dev) = self.open_device.take() {
            unsafe {
                let _ = dev.Close();
            }
        }
        self.open_device_id = None;
        self.open_read_only = false;
    }

    fn query_device_metadata(&self, device_id: &str) -> DeviceInfo {
        let Some(mgr) = &self.manager else {
            return DeviceInfo {
                id: device_id.to_string(),
                name: "Portable Device".to_string(),
                manufacturer: String::new(),
                is_apple: false,
                state: DeviceState::Ready,
                storage_total_bytes: 0,
                storage_free_bytes: 0,
                read_only: false,
            };
        };

        let wide_id = to_wide_null(device_id);
        let pcw = PCWSTR(wide_id.as_ptr());

        let friendly = unsafe {
            read_wpd_string(|buf, len| mgr.GetDeviceFriendlyName(pcw, buf, len))
        };
        let description = unsafe {
            read_wpd_string(|buf, len| mgr.GetDeviceDescription(pcw, buf, len))
        };
        let manufacturer = unsafe {
            read_wpd_string(|buf, len| mgr.GetDeviceManufacturer(pcw, buf, len))
        };

        let name = if !friendly.is_empty() {
            friendly
        } else if !description.is_empty() {
            description
        } else {
            "Portable Device".to_string()
        };

        let is_apple = is_apple_device(&name, &manufacturer);
        DeviceInfo {
            id: device_id.to_string(),
            name,
            manufacturer,
            is_apple,
            state: DeviceState::Ready,
            storage_total_bytes: 0,
            storage_free_bytes: 0,
            read_only: false,
        }
    }
}

impl Drop for WpdBackend {
    fn drop(&mut self) {
        self.close_device();
        self.manager = None;
        if self.com_initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

impl DeviceBackend for WpdBackend {
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, String> {
        let Some(mgr) = &self.manager else {
            return Ok(Vec::new());
        };

        unsafe {
            let _ = mgr.RefreshDeviceList();

            let mut count: u32 = 0;
            mgr.GetDevices(std::ptr::null_mut(), &mut count)
                .map_err(|e| format!("Failed to count WPD devices: {e}"))?;

            if count == 0 {
                self.close_device();
                // Recreate PortableDeviceManager at most every 10s to clear stale WPD cache after replug
                if self.last_mgr_refresh.elapsed() >= Duration::from_secs(10) {
                    self.last_mgr_refresh = Instant::now();
                    if let Ok(fresh) = CoCreateInstance::<_, IPortableDeviceManager>(
                        &PortableDeviceManager,
                        None,
                        CLSCTX_INPROC_SERVER,
                    ) {
                        let _ = fresh.RefreshDeviceList();
                        let mut fresh_count: u32 = 0;
                        if fresh.GetDevices(std::ptr::null_mut(), &mut fresh_count).is_ok()
                            && fresh_count > 0
                        {
                            self.manager = Some(fresh);
                            count = fresh_count;
                        } else {
                            self.manager = Some(fresh);
                            return Ok(Vec::new());
                        }
                    } else {
                        return Ok(Vec::new());
                    }
                } else {
                    return Ok(Vec::new());
                }
            }

            let mgr = self.manager.as_ref().unwrap();

            let mut raw_ids: Vec<PWSTR> = vec![PWSTR::null(); count as usize];
            mgr.GetDevices(raw_ids.as_mut_ptr(), &mut count)
                .map_err(|e| format!("Failed to list WPD devices: {e}"))?;

            let mut ids = Vec::with_capacity(count as usize);
            for pw in raw_ids.into_iter().take(count as usize) {
                if !pw.is_null() {
                    if let Ok(s) = pw.to_string() {
                        ids.push(s);
                    }
                    CoTaskMemFree(Some(pw.0 as *const _));
                }
            }

            let mut devices: Vec<DeviceInfo> =
                ids.iter().map(|id| self.query_device_metadata(id)).collect();

            // Put Apple devices (iPhone / iPad) first
            devices.sort_by_key(|d| (!d.is_apple, d.name.clone()));

            // If previously open device was unplugged, close our stale handle
            if let Some(open_id) = &self.open_device_id {
                if !devices.iter().any(|d| &d.id == open_id) {
                    self.close_device();
                }
            }

            Ok(devices)
        }
    }

    fn scan_device(
        &mut self,
        device_id: &str,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<(DeviceInfo, Vec<DeviceItem>), String> {
        on_progress(ScanProgress {
            stage: "Connecting to iPhone...".to_string(),
            ..ScanProgress::default()
        });

        let mut info = self.query_device_metadata(device_id);
        let device = self.ensure_open(device_id)?;
        info.read_only = self.open_read_only;

        unsafe {
            let content = device
                .Content()
                .map_err(|e| friendly_wpd_error(&format!("Failed to access device content: {e}")))?;
            let props = content
                .Properties()
                .map_err(|e| friendly_wpd_error(&format!("Failed to access properties: {e}")))?;

            let item_keys = build_item_property_keys()?;
            let storage_keys = build_storage_property_keys()?;

            on_progress(ScanProgress {
                stage: "Reading iPhone storage folders...".to_string(),
                ..ScanProgress::default()
            });

            let mut items = Vec::new();
            let mut found_any_storage = false;
            let mut access_denied_root = false;
            let mut total_capacity: u64 = 0;
            let mut total_free: u64 = 0;
            let mut folders_seen: usize = 0;

            let root_children = match enum_child_ids_raw(&content, "DEVICE") {
                Ok(c) => c,
                Err(raw) if is_access_denied_error(&raw) && info.is_apple => {
                    info.state = DeviceState::LockedOrUntrusted;
                    return Ok((info, Vec::new()));
                }
                Err(raw) => return Err(friendly_wpd_error(&raw)),
            };

            // Pre-collect top-level folder list so we can render a real determinate progress bar!
            let mut top_work: Vec<(String, String)> = Vec::new();
            for child_id in root_children {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Scan cancelled by user".to_string());
                }
                if let Ok(sv) = read_values(&props, &child_id, &storage_keys) {
                    if let Ok(cap) = sv.GetUnsignedLargeIntegerValue(&WPD_STORAGE_CAPACITY) {
                        total_capacity = total_capacity.saturating_add(cap);
                    }
                    if let Ok(free) = sv.GetUnsignedLargeIntegerValue(&WPD_STORAGE_FREE_SPACE_IN_BYTES) {
                        total_free = total_free.saturating_add(free);
                    }
                }
                found_any_storage = true;

                let storage_name = read_values(&props, &child_id, &item_keys)
                    .ok()
                    .map(|v| {
                        let o = get_prop_string(&v, &WPD_OBJECT_ORIGINAL_FILE_NAME);
                        if !o.is_empty() {
                            o
                        } else {
                            get_prop_string(&v, &WPD_OBJECT_NAME)
                        }
                    })
                    .unwrap_or_else(|| "Internal Storage".to_string());

                match enum_child_ids_raw(&content, &child_id) {
                    Ok(storage_children) => {
                        if storage_children.len() == 1 {
                            // Common iOS layout: Internal Storage -> DCIM -> 202509__, 202510__, ...
                            let only_id = &storage_children[0];
                            if let Ok(v) = read_values(&props, only_id, &item_keys) {
                                let is_dir = matches!(
                                    v.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok(),
                                    Some(g) if g == WPD_CONTENT_TYPE_FOLDER || g == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT
                                );
                                if is_dir {
                                    let sub_name = {
                                        let o = get_prop_string(&v, &WPD_OBJECT_ORIGINAL_FILE_NAME);
                                        if !o.is_empty() { o } else { get_prop_string(&v, &WPD_OBJECT_NAME) }
                                    };
                                    let rel = format!("{storage_name}/{sub_name}");
                                    match enum_child_ids_raw(&content, only_id) {
                                        Ok(dcim_children) => {
                                            folders_seen += dcim_children.len();
                                            for dcid in dcim_children {
                                                top_work.push((dcid, rel.clone()));
                                            }
                                            continue;
                                        }
                                        Err(raw) if is_access_denied_error(&raw) => {
                                            access_denied_root = true;
                                            continue;
                                        }
                                        Err(raw) if is_fatal_wpd_error(&raw) => {
                                            return Err(friendly_wpd_error(&raw));
                                        }
                                        Err(_) => {}
                                    }
                                }
                            }
                        }
                        folders_seen += storage_children.len();
                        for scid in storage_children {
                            top_work.push((scid, storage_name.clone()));
                        }
                    }
                    Err(raw) if is_access_denied_error(&raw) => {
                        access_denied_root = true;
                    }
                    Err(raw) if is_fatal_wpd_error(&raw) => {
                        return Err(friendly_wpd_error(&raw));
                    }
                    Err(_) => {}
                }
            }

            let folders_total = top_work.len();
            let mut bytes_found = 0u64;
            let mut last_emit = Instant::now() - Duration::from_secs(1);

            on_progress(ScanProgress {
                stage: "Scanning iPhone folders".to_string(),
                current_folder: String::new(),
                folders_scanned: 0,
                folders_total,
                items_found: 0,
                bytes_found: 0,
            });

            for (idx, (obj_id, parent_rel)) in top_work.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Scan cancelled by user".to_string());
                }
                walk_wpd_object(
                    &content,
                    &props,
                    &item_keys,
                    &obj_id,
                    &parent_rel,
                    &mut items,
                    &mut bytes_found,
                    0,
                    cancel,
                    idx,
                    folders_total,
                    &mut last_emit,
                    on_progress,
                )?;
                on_progress(ScanProgress {
                    stage: "Scanning iPhone folders".to_string(),
                    current_folder: parent_rel,
                    folders_scanned: idx + 1,
                    folders_total,
                    items_found: items.len(),
                    bytes_found,
                });
            }

            info.storage_total_bytes = total_capacity;
            info.storage_free_bytes = total_free;

            // On a locked/untrusted iPhone, WPD may expose 0 storages, 0 folders & 0 capacity,
            // or (on iOS 16+) non-zero capacity while returning E_ACCESSDENIED on storage/DCIM enumeration.
            if info.is_apple
                && (!found_any_storage
                    || (items.is_empty() && access_denied_root)
                    || (items.is_empty() && total_capacity == 0 && folders_seen == 0))
            {
                info.state = DeviceState::LockedOrUntrusted;
            } else {
                info.state = DeviceState::Ready;
            }

            Ok((info, items))
        }
    }

    fn read_item_to_writer(
        &mut self,
        device_id: &str,
        object_id: &str,
        writer: &mut dyn Write,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(u64),
    ) -> Result<u64, String> {
        let resources = self.ensure_resources(device_id)?;
        unsafe {
            let wide_obj = to_wide_null(object_id);
            let mut optimal_size: u32 = 1024 * 1024;
            let mut stream_opt: Option<IStream> = None;

            resources
                .GetStream(
                    PCWSTR(wide_obj.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut optimal_size,
                    &mut stream_opt,
                )
                .map_err(|e| friendly_wpd_error(&format!("Failed to open iPhone file stream: {e}")))?;

            let stream = stream_opt.ok_or_else(|| "Device returned empty file stream".to_string())?;
            // Keep bulk USB read chunks large (512 KB..2 MB) using the reusable buffer (zero per-file allocs)
            let chunk_len = (optimal_size as usize).clamp(512 * 1024, 2 * 1024 * 1024);
            if self.read_buf.len() < chunk_len {
                self.read_buf.resize(chunk_len, 0);
            }
            let buf = &mut self.read_buf[..chunk_len];
            let mut total_written: u64 = 0;

            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled by user".to_string());
                }
                let mut cb_read: u32 = 0;
                let hr = stream.Read(
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    Some(&mut cb_read),
                );
                if hr.is_err() {
                    return Err(friendly_wpd_error(&format!(
                        "Error reading from iPhone: {:?}",
                        hr
                    )));
                }
                if cb_read > 0 {
                    writer
                        .write_all(&buf[..cb_read as usize])
                        .map_err(|e| format!("Failed writing to backup folder: {e}"))?;
                    total_written += cb_read as u64;
                    on_chunk(cb_read as u64);
                }
                // S_FALSE signals clean EOF on IStream::Read — break immediately without a trailing round-trip
                if cb_read == 0 || hr == S_FALSE {
                    break;
                }
            }

            Ok(total_written)
        }
    }

    fn delete_item(&mut self, device_id: &str, object_id: &str) -> Result<(), String> {
        let single = [object_id.to_string()];
        self.delete_items_batch(device_id, &single)
            .into_iter()
            .next()
            .unwrap_or(Ok(()))
    }

    fn delete_items_batch(
        &mut self,
        device_id: &str,
        object_ids: &[String],
    ) -> Vec<Result<(), String>> {
        if object_ids.is_empty() {
            return Vec::new();
        }
        let content = match self.ensure_content(device_id) {
            Ok(c) => c,
            Err(e) => return vec![Err(e); object_ids.len()],
        };

        unsafe {
            let to_delete: IPortableDevicePropVariantCollection = match CoCreateInstance(
                &PortableDevicePropVariantCollection,
                None,
                CLSCTX_INPROC_SERVER,
            ) {
                Ok(c) => c,
                Err(e) => {
                    return vec![
                        Err(format!("Failed to create delete collection: {e}"));
                        object_ids.len()
                    ]
                }
            };

            let helper: IPortableDeviceValues =
                match CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) {
                    Ok(h) => h,
                    Err(e) => {
                        return vec![
                            Err(format!("Failed to create helper values: {e}"));
                            object_ids.len()
                        ]
                    }
                };

            for object_id in object_ids {
                let wide_obj = to_wide_null(object_id);
                if let Err(e) = helper.SetStringValue(&WPD_OBJECT_NAME, PCWSTR(wide_obj.as_ptr())) {
                    return vec![
                        Err(format!("Failed to set delete target: {e}"));
                        object_ids.len()
                    ];
                }
                let pv = match helper.GetValue(&WPD_OBJECT_NAME) {
                    Ok(v) => v,
                    Err(e) => {
                        return vec![
                            Err(format!("Failed to get delete PROPVARIANT: {e}"));
                            object_ids.len()
                        ]
                    }
                };
                if let Err(e) = to_delete.Add(&pv) {
                    return vec![
                        Err(format!("Failed to queue delete target: {e}"));
                        object_ids.len()
                    ];
                }
            }

            let mut results: Option<IPortableDevicePropVariantCollection> = None;
            let hr = content.Delete(
                PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32,
                &to_delete,
                &mut results,
            );

            let mut slot_codes: Vec<Option<i32>> = Vec::new();
            if let Some(res_coll) = results {
                let mut cnt: u32 = 0;
                // windows-rs marks GetCount's out-pointer as `*const u32` due to win32metadata;
                // derive the pointer from `&mut cnt` and read via volatile so LLVM never folds `cnt` to 0.
                let cnt_ptr: *mut u32 = &mut cnt;
                if res_coll.GetCount(cnt_ptr as *const u32).is_ok() {
                    let count_val = std::ptr::read_volatile(cnt_ptr);
                    let n = (count_val as usize).min(object_ids.len());
                    slot_codes.reserve(n);
                    for i in 0..n {
                        let mut item_pv = PROPVARIANT::default();
                        let code = if res_coll
                            .GetAt(i as u32, &mut item_pv as *mut PROPVARIANT as *const PROPVARIANT)
                            .is_ok()
                        {
                            let raw_vt = item_pv.as_raw().Anonymous.Anonymous.vt;
                            if raw_vt == windows::Win32::System::Variant::VT_ERROR.0 {
                                Some(item_pv.as_raw().Anonymous.Anonymous.Anonymous.scode)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        slot_codes.push(code);
                    }
                }
            }

            let overall_err = match &hr {
                Ok(()) => String::new(),
                Err(e) => friendly_wpd_error(&format!("Could not remove item from iPhone: {e}")),
            };
            interpret_delete_batch_results(hr.is_ok(), &overall_err, object_ids.len(), &slot_codes)
        }
    }

    fn reopen_device(&mut self, device_id: &str) -> Result<(), String> {
        self.close_device();
        std::thread::sleep(Duration::from_millis(80));
        self.ensure_open(device_id).map(|_| ())
    }
}

unsafe fn build_client_info(writable: bool) -> Result<IPortableDeviceValues, String> {
    let info: IPortableDeviceValues =
        CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Failed to create WPD client info: {e}"))?;

    let app_name = to_wide_null("JustMoveIt");
    let _ = info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(app_name.as_ptr()));
    let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 2);
    let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 1);
    let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0);
    let _ = info.SetUnsignedIntegerValue(
        &WPD_CLIENT_SECURITY_QUALITY_OF_SERVICE,
        SECURITY_IMPERSONATION.0,
    );
    let access = if writable {
        GENERIC_READ.0 | GENERIC_WRITE.0
    } else {
        GENERIC_READ.0
    };
    let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, access);
    Ok(info)
}

unsafe fn build_item_property_keys() -> Result<IPortableDeviceKeyCollection, String> {
    let keys: IPortableDeviceKeyCollection =
        CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Failed to create WPD key collection: {e}"))?;
    let _ = keys.Add(&WPD_OBJECT_ID);
    let _ = keys.Add(&WPD_OBJECT_NAME);
    let _ = keys.Add(&WPD_OBJECT_ORIGINAL_FILE_NAME);
    let _ = keys.Add(&WPD_OBJECT_SIZE);
    let _ = keys.Add(&WPD_OBJECT_DATE_CREATED);
    let _ = keys.Add(&WPD_OBJECT_DATE_MODIFIED);
    let _ = keys.Add(&WPD_OBJECT_DATE_AUTHORED);
    let _ = keys.Add(&WPD_OBJECT_CONTENT_TYPE);
    let _ = keys.Add(&WPD_OBJECT_PERSISTENT_UNIQUE_ID);
    let _ = keys.Add(&WPD_OBJECT_CAN_DELETE);
    Ok(keys)
}

unsafe fn build_storage_property_keys() -> Result<IPortableDeviceKeyCollection, String> {
    let keys: IPortableDeviceKeyCollection =
        CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("Failed to create WPD storage key collection: {e}"))?;
    let _ = keys.Add(&WPD_STORAGE_CAPACITY);
    let _ = keys.Add(&WPD_STORAGE_FREE_SPACE_IN_BYTES);
    Ok(keys)
}

unsafe fn read_values(
    props: &IPortableDeviceProperties,
    object_id: &str,
    keys: &IPortableDeviceKeyCollection,
) -> Result<IPortableDeviceValues, String> {
    let wide = to_wide_null(object_id);
    props
        .GetValues(PCWSTR(wide.as_ptr()), keys)
        .map_err(|e| format!("GetValues failed for {object_id}: {e}"))
}

/// Fail-closed interpretation of `IPortableDeviceContent::Delete` batch results.
/// Never marks an unconfirmed slot as `Ok(())` when the overall COM call failed or returned a truncated list.
fn interpret_delete_batch_results(
    overall_ok: bool,
    overall_err: &str,
    expected_len: usize,
    slot_codes: &[Option<i32>],
) -> Vec<Result<(), String>> {
    if overall_ok && slot_codes.is_empty() {
        return vec![Ok(()); expected_len];
    }
    let fallback_err = if overall_err.is_empty() {
        "iPhone did not confirm item deletion.".to_string()
    } else {
        overall_err.to_string()
    };
    let mut out = Vec::with_capacity(expected_len);
    for i in 0..expected_len {
        match slot_codes.get(i).copied().flatten() {
            Some(scode) if scode >= 0 => out.push(Ok(())),
            Some(scode) => out.push(Err(friendly_wpd_error(&format!(
                "iPhone refused delete (0x{:08X})",
                scode as u32
            )))),
            None => {
                if overall_ok && slot_codes.len() == expected_len {
                    out.push(Ok(()));
                } else {
                    out.push(Err(fallback_err.clone()));
                }
            }
        }
    }
    out
}

fn is_access_denied_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("80070005") || lower.contains("access is denied")
}

fn is_fatal_wpd_error(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("80070005")
        || lower.contains("access is denied")
        || lower.contains("8007001f")
        || lower.contains("802a0002")
        || lower.contains("not open")
        || lower.contains("800700aa")
        || lower.contains("busy")
        || lower.contains("80070015")
        || lower.contains("8007048f")
}

struct ParsedWpdObject {
    object_id: String,
    is_container: bool,
    display_name: String,
    size: u64,
    persistent_id: String,
    can_delete: bool,
    created_at: DateTime<Utc>,
}

unsafe fn parse_wpd_object(fallback_id: &str, values: &IPortableDeviceValues) -> ParsedWpdObject {
    let id_prop = get_prop_string(values, &WPD_OBJECT_ID);
    let object_id = if !id_prop.is_empty() {
        id_prop
    } else {
        fallback_id.to_string()
    };
    let content_type = values.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
    let is_container = matches!(
        content_type,
        Some(g) if g == WPD_CONTENT_TYPE_FOLDER || g == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT
    );
    let orig_name = get_prop_string(values, &WPD_OBJECT_ORIGINAL_FILE_NAME);
    let obj_name = get_prop_string(values, &WPD_OBJECT_NAME);
    let display_name = if !orig_name.is_empty() {
        orig_name
    } else {
        obj_name
    };
    let size = values
        .GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE)
        .or_else(|_| values.GetUnsignedIntegerValue(&WPD_OBJECT_SIZE).map(|v| v as u64))
        .unwrap_or_else(|_| {
            get_prop_string(values, &WPD_OBJECT_SIZE)
                .parse::<u64>()
                .unwrap_or(0)
        });
    let persistent_id = get_prop_string(values, &WPD_OBJECT_PERSISTENT_UNIQUE_ID);
    let can_delete = values
        .GetBoolValue(&WPD_OBJECT_CAN_DELETE)
        .map(|b| b.as_bool())
        .unwrap_or(true);
    let created_at = get_prop_datetime(values, &WPD_OBJECT_DATE_CREATED)
        .or_else(|| get_prop_datetime(values, &WPD_OBJECT_DATE_AUTHORED))
        .or_else(|| get_prop_datetime(values, &WPD_OBJECT_DATE_MODIFIED))
        .unwrap_or_else(Utc::now);

    ParsedWpdObject {
        object_id,
        is_container,
        display_name,
        size,
        persistent_id,
        can_delete,
        created_at,
    }
}

#[implement(IPortableDevicePropertiesBulkCallback)]
struct BulkPropsCallback {
    parsed: Arc<Mutex<Vec<ParsedWpdObject>>>,
    done: Arc<AtomicBool>,
    status: Arc<Mutex<Option<HRESULT>>>,
}

impl IPortableDevicePropertiesBulkCallback_Impl for BulkPropsCallback_Impl {
    fn OnStart(&self, _pcontext: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnProgress(
        &self,
        _pcontext: *const GUID,
        presults: Option<&IPortableDeviceValuesCollection>,
    ) -> windows::core::Result<()> {
        if let Some(coll) = presults {
            unsafe {
                let mut cnt: u32 = 0;
                let cnt_ptr: *mut u32 = &mut cnt;
                if coll.GetCount(cnt_ptr as *const u32).is_ok() {
                    let n = std::ptr::read_volatile(cnt_ptr);
                    let mut batch = Vec::with_capacity(n as usize);
                    for i in 0..n {
                        if let Ok(vals) = coll.GetAt(i) {
                            let obj = parse_wpd_object("", &vals);
                            if !obj.object_id.is_empty() {
                                batch.push(obj);
                            }
                        }
                    }
                    if let Ok(mut guard) = self.parsed.lock() {
                        guard.extend(batch);
                    }
                }
            }
        }
        Ok(())
    }

    fn OnEnd(&self, _pcontext: *const GUID, hrstatus: HRESULT) -> windows::core::Result<()> {
        if let Ok(mut guard) = self.status.lock() {
            *guard = Some(hrstatus);
        }
        self.done.store(true, Ordering::Release);
        Ok(())
    }
}

/// Attempts fast bulk property retrieval for a folder's child IDs via `IPortableDevicePropertiesBulk`.
/// Returns `Ok(Some(objects))` on success, `Ok(None)` if the driver doesn't support bulk (caller falls back to `GetValues`),
/// or `Err(msg)` on cancellation or fatal disconnect.
unsafe fn try_read_children_bulk(
    props: &IPortableDeviceProperties,
    keys: &IPortableDeviceKeyCollection,
    child_ids: &[String],
    cancel: &AtomicBool,
) -> Result<Option<Vec<ParsedWpdObject>>, String> {
    if child_ids.len() < 16 {
        return Ok(None);
    }
    let Ok(bulk) = props.cast::<IPortableDevicePropertiesBulk>() else {
        return Ok(None);
    };

    let mut all_parsed = Vec::with_capacity(child_ids.len());
    let helper: IPortableDeviceValues =
        match CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) {
            Ok(h) => h,
            Err(_) => return Ok(None),
        };

    for chunk in child_ids.chunks(WPD_BULK_CHUNK_SIZE) {
        if cancel.load(Ordering::Relaxed) {
            return Err("Scan cancelled by user".to_string());
        }
        let id_coll: IPortableDevicePropVariantCollection = match CoCreateInstance(
            &PortableDevicePropVariantCollection,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };

        for cid in chunk {
            let wide_id = to_wide_null(cid);
            if helper
                .SetStringValue(&WPD_OBJECT_NAME, PCWSTR(wide_id.as_ptr()))
                .is_err()
            {
                return Ok(None);
            }
            let Ok(pv) = helper.GetValue(&WPD_OBJECT_NAME) else {
                return Ok(None);
            };
            if id_coll.Add(&pv).is_err() {
                return Ok(None);
            }
        }

        let parsed = Arc::new(Mutex::new(Vec::with_capacity(chunk.len())));
        let done = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(None));
        let cb: IPortableDevicePropertiesBulkCallback = BulkPropsCallback {
            parsed: Arc::clone(&parsed),
            done: Arc::clone(&done),
            status: Arc::clone(&status),
        }
        .into();

        let Ok(ctx) = bulk.QueueGetValuesByObjectList(&id_coll, keys, &cb) else {
            return Ok(None);
        };
        if bulk.Start(&ctx).is_err() {
            return Ok(None);
        }

        let started = Instant::now();
        while !done.load(Ordering::Acquire) {
            if cancel.load(Ordering::Relaxed) {
                let _ = bulk.Cancel(&ctx);
                return Err("Scan cancelled by user".to_string());
            }
            if started.elapsed() >= Duration::from_secs(20) {
                let _ = bulk.Cancel(&ctx);
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(4));
        }

        let hr = status.lock().ok().and_then(|g| *g);
        if let Some(h) = hr {
            if h.is_err() {
                let raw = format!("Bulk GetValues failed: {h:?}");
                if is_fatal_wpd_error(&raw) {
                    return Err(friendly_wpd_error(&raw));
                }
                return Ok(None);
            }
        }
        let chunk_items = parsed
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        if chunk_items.len() != chunk.len() {
            // Partial bulk response: fall back to exact per-object GetValues so nothing is silently dropped
            return Ok(None);
        }
        all_parsed.extend(chunk_items);
    }

    Ok(Some(all_parsed))
}

unsafe fn enum_child_ids_raw(
    content: &IPortableDeviceContent,
    parent_id: &str,
) -> Result<Vec<String>, String> {
    let wide_parent = to_wide_null(parent_id);
    let enumerator = content
        .EnumObjects(0, PCWSTR(wide_parent.as_ptr()), None)
        .map_err(|e| format!("Failed to list iPhone folder: {e}"))?;

    let mut out = Vec::new();
    let mut batch: [PWSTR; WPD_ENUM_BATCH_SIZE] = [PWSTR::null(); WPD_ENUM_BATCH_SIZE];
    loop {
        let mut fetched: u32 = 0;
        let hr = enumerator.Next(&mut batch, &mut fetched);
        for pw in batch.iter_mut().take(fetched as usize) {
            if !pw.is_null() {
                if let Ok(s) = pw.to_string() {
                    out.push(s);
                }
                CoTaskMemFree(Some(pw.0 as *const _));
                *pw = PWSTR::null();
            }
        }
        if hr.is_err() {
            return Err(format!("Failed enumerating iPhone folder: {hr:?}"));
        }
        if fetched == 0 || hr == S_FALSE {
            break;
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
unsafe fn walk_wpd_object(
    content: &IPortableDeviceContent,
    props: &IPortableDeviceProperties,
    keys: &IPortableDeviceKeyCollection,
    object_id: &str,
    parent_rel: &str,
    items: &mut Vec<DeviceItem>,
    bytes_found: &mut u64,
    depth: usize,
    cancel: &AtomicBool,
    folders_scanned: usize,
    folders_total: usize,
    last_emit: &mut Instant,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Scan cancelled by user".to_string());
    }
    if depth > 16 {
        return Ok(());
    }

    let values = match read_values(props, object_id, keys) {
        Ok(v) => v,
        Err(raw) if is_fatal_wpd_error(&raw) => return Err(friendly_wpd_error(&raw)),
        Err(_) => return Ok(()),
    };
    let parsed = parse_wpd_object(object_id, &values);

    process_parsed_object(
        content,
        props,
        keys,
        parsed,
        parent_rel,
        items,
        bytes_found,
        depth,
        cancel,
        folders_scanned,
        folders_total,
        last_emit,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
unsafe fn process_parsed_object(
    content: &IPortableDeviceContent,
    props: &IPortableDeviceProperties,
    keys: &IPortableDeviceKeyCollection,
    obj: ParsedWpdObject,
    parent_rel: &str,
    items: &mut Vec<DeviceItem>,
    bytes_found: &mut u64,
    depth: usize,
    cancel: &AtomicBool,
    folders_scanned: usize,
    folders_total: usize,
    last_emit: &mut Instant,
    on_progress: &mut dyn FnMut(ScanProgress),
) -> Result<(), String> {
    if obj.is_container {
        let next_rel = if parent_rel.is_empty() {
            obj.display_name
        } else if obj.display_name.is_empty() {
            parent_rel.to_string()
        } else {
            format!("{parent_rel}/{}", obj.display_name)
        };

        if last_emit.elapsed() >= Duration::from_millis(60) {
            *last_emit = Instant::now();
            on_progress(ScanProgress {
                stage: "Scanning iPhone folders".to_string(),
                current_folder: next_rel.clone(),
                folders_scanned,
                folders_total,
                items_found: items.len(),
                bytes_found: *bytes_found,
            });
        }

        let children = match enum_child_ids_raw(content, &obj.object_id) {
            Ok(c) => c,
            Err(raw) if is_fatal_wpd_error(&raw) => return Err(friendly_wpd_error(&raw)),
            Err(_) => return Ok(()),
        };

        if let Some(bulk_objs) = try_read_children_bulk(props, keys, &children, cancel)? {
            for child_obj in bulk_objs {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Scan cancelled by user".to_string());
                }
                process_parsed_object(
                    content,
                    props,
                    keys,
                    child_obj,
                    &next_rel,
                    items,
                    bytes_found,
                    depth + 1,
                    cancel,
                    folders_scanned,
                    folders_total,
                    last_emit,
                    on_progress,
                )?;
            }
        } else {
            for cid in children {
                walk_wpd_object(
                    content,
                    props,
                    keys,
                    &cid,
                    &next_rel,
                    items,
                    bytes_found,
                    depth + 1,
                    cancel,
                    folders_scanned,
                    folders_total,
                    last_emit,
                    on_progress,
                )?;
            }
        }
        return Ok(());
    }

    if obj.display_name.is_empty() {
        return Ok(());
    }

    *bytes_found = bytes_found.saturating_add(obj.size);
    items.push(DeviceItem {
        object_id: obj.object_id,
        persistent_id: obj.persistent_id,
        kind: MediaKind::classify(&obj.display_name),
        name: obj.display_name,
        relative_folder: parent_rel.to_string(),
        size: obj.size,
        created_at: obj.created_at,
        can_delete: obj.can_delete,
    });

    if last_emit.elapsed() >= Duration::from_millis(80) {
        *last_emit = Instant::now();
        on_progress(ScanProgress {
            stage: "Scanning iPhone folders".to_string(),
            current_folder: parent_rel.to_string(),
            folders_scanned,
            folders_total,
            items_found: items.len(),
            bytes_found: *bytes_found,
        });
    }

    Ok(())
}

unsafe fn get_prop_string(
    values: &IPortableDeviceValues,
    key: &windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY,
) -> String {
    match values.GetStringValue(key) {
        Ok(pw) if !pw.is_null() => {
            let s = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const _));
            s
        }
        _ => String::new(),
    }
}

unsafe fn get_prop_datetime(
    values: &IPortableDeviceValues,
    key: &windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY,
) -> Option<DateTime<Utc>> {
    let pv: PROPVARIANT = values.GetValue(key).ok()?;
    let raw = pv.as_raw();
    let vt = raw.Anonymous.Anonymous.vt;

    if vt == VT_DATE.0 {
        // OLE Automation date from iPhone PTP is local camera wall-clock time: days since 1899-12-30 00:00:00
        let ole_days: f64 = raw.Anonymous.Anonymous.Anonymous.date;
        if ole_days.is_finite() && ole_days > 1.0 {
            let epoch = NaiveDate::from_ymd_opt(1899, 12, 30)?.and_hms_opt(0, 0, 0)?;
            let whole_days = ole_days.trunc() as i64;
            let frac_secs = ((ole_days - ole_days.trunc()).abs() * 86_400.0).round() as i64;
            let dt = epoch + chrono::Duration::days(whole_days) + chrono::Duration::seconds(frac_secs);
            return Some(
                Local
                    .from_local_datetime(&dt)
                    .earliest()
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|| Utc.from_utc_datetime(&dt)),
            );
        }
    } else if vt == VT_FILETIME.0 {
        let ft = raw.Anonymous.Anonymous.Anonymous.filetime;
        let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        // Windows FILETIME: 100-ns intervals since 1601-01-01
        const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
        let secs = ticks / 10_000_000;
        if secs > EPOCH_DIFF_SECS {
            let unix_secs = (secs - EPOCH_DIFF_SECS) as i64;
            return DateTime::from_timestamp(unix_secs, 0);
        }
    } else if vt == VT_LPWSTR.0 {
        let pw = PWSTR(raw.Anonymous.Anonymous.Anonymous.pwszVal);
        if !pw.is_null() {
            if let Ok(s) = pw.to_string() {
                return parse_wpd_date_string(&s);
            }
        }
    }
    None
}

fn parse_wpd_date_string(s: &str) -> Option<DateTime<Utc>> {
    let trimmed = s.trim();
    for fmt in [
        "%Y/%m/%d:%H:%M:%S%.f",
        "%Y/%m/%d:%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y%m%dT%H%M%S",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(
                Local
                    .from_local_datetime(&ndt)
                    .earliest()
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|| Utc.from_utc_datetime(&ndt)),
            );
        }
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

unsafe fn read_wpd_string<F>(mut f: F) -> String
where
    F: FnMut(PWSTR, *mut u32) -> windows::core::Result<()>,
{
    let mut len: u32 = 0;
    if f(PWSTR::null(), &mut len).is_err() || len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize];
    if f(PWSTR(buf.as_mut_ptr()), &mut len).is_err() {
        return String::new();
    }
    let actual_len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..actual_len])
        .to_string_lossy()
        .to_string()
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_batch_interpretation_fails_closed_on_partial_or_aborted_errors() {
        // Case 1: Overall Err with 1 explicit VT_ERROR and 2 unconfirmed/missing slots -> ALL unconfirmed slots MUST be Err
        let res = interpret_delete_batch_results(
            false,
            "iPhone disconnected",
            4,
            &[Some(0), Some(-2147024891), None],
        );
        assert_eq!(res.len(), 4);
        assert!(res[0].is_ok()); // explicit S_OK
        assert!(res[1].is_err()); // explicit E_ACCESSDENIED
        assert!(res[2].is_err()); // VT_EMPTY on failed batch MUST NOT be Ok
        assert!(res[3].is_err()); // truncated missing slot MUST NOT be Ok

        // Case 2: Overall Ok with empty results collection -> all Ok
        let res_ok = interpret_delete_batch_results(true, "", 3, &[]);
        assert!(res_ok.iter().all(Result::is_ok));

        // Case 3: Overall Ok with full results containing 1 error -> only that slot is Err
        let res_partial_ok = interpret_delete_batch_results(
            true,
            "",
            3,
            &[Some(0), Some(-2147024891), None],
        );
        assert!(res_partial_ok[0].is_ok());
        assert!(res_partial_ok[1].is_err());
        assert!(res_partial_ok[2].is_ok());
    }
}
