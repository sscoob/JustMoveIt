use std::fs::{self, File};
use std::io::Write;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

/// Writes `bytes` atomically to `path` (`write_all` -> `sync_all` -> rename with Windows AV-lock retry).
/// Cleans up the `.tmp` file if any step fails.
pub fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("jmi")
    ));
    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("Failed creating temp file {}: {e}", tmp.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("Failed writing temp file {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("Failed syncing temp file {}: {e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    let mut last_err = None;
    for attempt in 0..3 {
        match fs::rename(&tmp, path) {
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
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed committing {}: {e}", path.display()));
    }
    Ok(())
}

/// Encodes a PowerShell script as UTF-16LE Base64 for `-EncodedCommand` (zero cmd/shell quoting hazards).
pub(crate) fn encode_powershell_command(script: &str) -> String {
    let mut utf16_bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(utf16_bytes.len().div_ceil(3) * 4);
    for chunk in utf16_bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 63) as usize] as char);
        out.push(TBL[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TBL[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TBL[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Returns `true` if paths `a` and `b` reside on the same filesystem volume (junction/mount-point aware on Windows).
#[cfg(windows)]
pub fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetVolumePathNameW;

    fn resolve_vol(path: &Path) -> Option<String> {
        let mut probe = path.to_path_buf();
        while !probe.exists() {
            if let Some(p) = probe.parent() {
                if p == probe {
                    break;
                }
                probe = p.to_path_buf();
            } else {
                break;
            }
        }
        let wide: Vec<u16> = probe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut out = vec![0u16; 512];
        unsafe {
            GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut out).ok()?;
        }
        let len = out.iter().position(|&c| c == 0).unwrap_or(out.len());
        Some(String::from_utf16_lossy(&out[..len]).to_lowercase())
    }

    if let (Some(va), Some(vb)) = (resolve_vol(a), resolve_vol(b)) {
        return va == vb;
    }
    same_volume_prefix_fallback(a, b)
}

#[cfg(not(windows))]
pub fn same_volume(a: &Path, b: &Path) -> bool {
    same_volume_prefix_fallback(a, b)
}

fn same_volume_prefix_fallback(a: &Path, b: &Path) -> bool {
    let pa = a.components().next();
    let pb = b.components().next();
    matches!(
        (pa, pb),
        (
            Some(std::path::Component::Prefix(x)),
            Some(std::path::Component::Prefix(y))
        ) if x.as_os_str().eq_ignore_ascii_case(y.as_os_str())
    )
}

/// A live local IPv4 network interface candidate for Wi-Fi Files Drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanAdapter {
    pub ip: String,
    pub name: String,
    pub metric: u32,
    pub has_gateway: bool,
    pub is_virtual: bool,
}

fn is_virtual_adapter_name(name: &str, desc: &str, ip: &str) -> bool {
    let combined = format!("{name} {desc}").to_ascii_lowercase();
    let virtual_keyword = [
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "tailscale",
        "wireguard",
        "zerotier",
        "tap-",
        "wintun",
        "vpn",
        "vmware",
        "virtualbox",
        "radmin",
        "hamachi",
        "nordlynx",
        "cloudflare",
        "loopback",
        "bluetooth",
        "teredo",
    ]
    .iter()
    .any(|kw| combined.contains(kw));
    if virtual_keyword {
        return true;
    }
    // Tailscale / CGNAT 100.64.0.0/10 range is almost never a local home Wi-Fi LAN
    if let Ok(v4) = ip.parse::<std::net::Ipv4Addr>() {
        let oct = v4.octets();
        if oct[0] == 100 && (64..=127).contains(&oct[1]) {
            return true;
        }
    }
    false
}

pub fn rank_lan_adapters(adapters: &mut [LanAdapter]) {
    adapters.sort_by(|a, b| {
        let a_rfc1918_pref = a.ip.starts_with("192.168.") || a.ip.starts_with("10.");
        let b_rfc1918_pref = b.ip.starts_with("192.168.") || b.ip.starts_with("10.");
        (a.is_virtual, !a.has_gateway, a.metric, !a_rfc1918_pref, &a.ip).cmp(&(
            b.is_virtual,
            !b.has_gateway,
            b.metric,
            !b_rfc1918_pref,
            &b.ip,
        ))
    });
}

/// Enumerates live IPv4 LAN adapters on Windows, ranking real physical Wi-Fi/Ethernet LAN adapters
/// ahead of WSL2, Hyper-V, Tailscale, WireGuard, and VPN virtual adapters.
#[cfg(windows)]
pub fn detect_lan_adapters() -> Vec<LanAdapter> {
    use std::net::Ipv4Addr;
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IF_TYPE_SOFTWARE_LOOPBACK,
        IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let mut out: Vec<LanAdapter> = Vec::new();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS;
    let mut buf_len: u32 = 32 * 1024;
    let mut buf: Vec<u8> = vec![0u8; buf_len as usize];

    let rc = unsafe {
        let rc1 = GetAdaptersAddresses(
            AF_INET.0 as u32,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut buf_len,
        );
        if rc1 == ERROR_BUFFER_OVERFLOW.0 && buf_len > 0 && buf_len < 4 * 1024 * 1024 {
            buf.resize(buf_len as usize, 0);
            GetAdaptersAddresses(
                AF_INET.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut buf_len,
            )
        } else {
            rc1
        }
    };

    if rc == NO_ERROR.0 {
        unsafe {
            let mut ptr = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !ptr.is_null() {
                let adapter = &*ptr;
                if adapter.OperStatus == IfOperStatusUp
                    && adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK
                {
                    let friendly = if !adapter.FriendlyName.is_null() {
                        adapter.FriendlyName.to_string().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let desc = if !adapter.Description.is_null() {
                        adapter.Description.to_string().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let has_gateway = !adapter.FirstGatewayAddress.is_null();
                    let is_tunnel = adapter.IfType == IF_TYPE_TUNNEL;

                    let mut uni = adapter.FirstUnicastAddress;
                    while !uni.is_null() {
                        let addr = (*uni).Address;
                        if !addr.lpSockaddr.is_null()
                            && (*addr.lpSockaddr).sa_family == AF_INET
                        {
                            let sin = &*(addr.lpSockaddr as *const SOCKADDR_IN);
                            let raw = u32::from_be(sin.sin_addr.S_un.S_addr);
                            let ip = Ipv4Addr::from(raw);
                            if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() {
                                let ip_str = ip.to_string();
                                if !out.iter().any(|a| a.ip == ip_str) {
                                    let is_virtual =
                                        is_tunnel || is_virtual_adapter_name(&friendly, &desc, &ip_str);
                                    let label = if !friendly.is_empty() {
                                        friendly.clone()
                                    } else if !desc.is_empty() {
                                        desc.clone()
                                    } else {
                                        "Network".to_string()
                                    };
                                    out.push(LanAdapter {
                                        ip: ip_str,
                                        name: label,
                                        metric: adapter.Ipv4Metric,
                                        has_gateway,
                                        is_virtual,
                                    });
                                }
                            }
                        }
                        uni = (*uni).Next;
                    }
                }
                ptr = adapter.Next;
            }
        }
    }

    if out.is_empty() {
        if let Ok(ip) = local_ip_address::local_ip() {
            if !ip.is_loopback() {
                out.push(LanAdapter {
                    ip: ip.to_string(),
                    name: "Local LAN".to_string(),
                    metric: 100,
                    has_gateway: true,
                    is_virtual: false,
                });
            }
        }
    }

    rank_lan_adapters(&mut out);
    out
}

#[cfg(not(windows))]
pub fn detect_lan_adapters() -> Vec<LanAdapter> {
    if let Ok(ip) = local_ip_address::local_ip() {
        if !ip.is_loopback() {
            return vec![LanAdapter {
                ip: ip.to_string(),
                name: "Local LAN".to_string(),
                metric: 10,
                has_gateway: true,
                is_virtual: false,
            }];
        }
    }
    Vec::new()
}

/// Returns available free bytes on the filesystem containing `path` (walking up to the nearest existing ancestor).
#[cfg(windows)]
pub fn free_disk_space_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if let Some(parent) = probe.parent() {
            if parent == probe {
                break;
            }
            probe = parent.to_path_buf();
        } else {
            break;
        }
    }

    let wide: Vec<u16> = probe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut avail: u64 = 0;
    unsafe {
        if GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut avail), None, None).is_ok() {
            return Some(avail);
        }
    }
    None
}

#[cfg(not(windows))]
pub fn free_disk_space_bytes(_path: &Path) -> Option<u64> {
    None
}

/// RAII guard that prevents Windows from going to sleep while a long USB transfer is running.
/// Marked `!Send` because `SetThreadExecutionState` is thread-local.
pub struct KeepAwakeGuard {
    _not_send: PhantomData<*const ()>,
}

impl KeepAwakeGuard {
    pub fn acquire() -> Self {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            let _ = SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

/// Plays a subtle native Windows notification chime when a transfer completes.
pub fn play_done_chime() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
        let _ = MessageBeep(MB_ICONASTERISK);
    }
}

/// Prompts Windows UAC once (only when the user explicitly clicks the Firewall helper button)
/// to allow inbound Private-network Wi-Fi Drop traffic for the current `JustMoveIt.exe`.
/// Uses `ShellExecuteExW` + Base64-encoded PowerShell (zero `cmd.exe` quoting hazards) and
/// waits for the real exit code instead of returning blindly.
#[cfg(windows)]
pub fn allow_wifi_drop_firewall() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not locate JustMoveIt.exe: {e}"))?;
    let exe_escaped = exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$exe = '{exe_escaped}'; \
         & netsh.exe advfirewall firewall delete rule name='JustMoveIt Wi-Fi Drop' | Out-Null; \
         & netsh.exe advfirewall firewall add rule name='JustMoveIt Wi-Fi Drop' dir=in action=allow program=$exe enable=yes profile=private | Out-Null; \
         exit $LASTEXITCODE"
    );
    let encoded = encode_powershell_command(&script);
    let ps_args = format!("-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {encoded}");

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = "powershell.exe\0".encode_utf16().collect();
    let params: Vec<u16> = std::ffi::OsStr::new(&ps_args)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe {
        if ShellExecuteExW(&mut sei).is_err() {
            return Err("Windows Firewall prompt was cancelled or blocked.".to_string());
        }
        let hproc = sei.hProcess;
        if hproc.is_invalid() {
            return Err("Windows Firewall helper did not start.".to_string());
        }
        let wait = WaitForSingleObject(hproc, 30_000);
        let mut exit_code: u32 = 1;
        let got_code = GetExitCodeProcess(hproc, &mut exit_code).is_ok();
        let _ = CloseHandle(hproc);
        if wait != WAIT_OBJECT_0 {
            return Err("Timed out waiting for Windows Firewall rule update.".to_string());
        }
        if !got_code || exit_code != 0 {
            return Err(format!(
                "Windows Firewall rule command failed (exit code {exit_code})."
            ));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn allow_wifi_drop_firewall() -> Result<(), String> {
    Err("Windows Firewall helper is only available on Windows.".to_string())
}

/// Sends one or more files safely to the Windows Recycle Bin via COM `IFileOperation` with
/// `FOFX_RECYCLEONDELETE` (supports long paths >260 chars, batches in one call, and fails
/// safely instead of permanently deleting when Recycle Bin is disabled on that volume).
/// Returns `(recycled_count, failed_messages)`.
#[cfg(windows)]
pub fn move_files_to_recycle_bin(paths: &[PathBuf]) -> (usize, Vec<String>) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE,
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    };

    let mut errors = Vec::new();
    let mut targets: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !path.exists() {
            errors.push(format!(
                "{} no longer exists (skipped)",
                path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
            ));
            continue;
        }
        if !path.is_file() {
            errors.push(format!(
                "{} is not a file (skipped)",
                path.file_name().and_then(|s| s.to_str()).unwrap_or("path")
            ));
            continue;
        }
        targets.push(path.clone());
    }
    if targets.is_empty() {
        return (0, errors);
    }

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr_init.is_ok();

        let res = (|| -> Result<usize, String> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                .map_err(|e| format!("Failed initializing Windows Recycle Bin helper: {e}"))?;
            op.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT,
            )
            .map_err(|e| format!("Failed configuring Recycle Bin flags: {e}"))?;

            let mut queued: Vec<PathBuf> = Vec::new();
            for path in &targets {
                let abs = if path.is_absolute() {
                    path.clone()
                } else {
                    std::env::current_dir()
                        .map(|cwd| cwd.join(path))
                        .unwrap_or_else(|_| path.clone())
                };
                // Normalize forward slashes to backslashes for Shell parsing
                let normalized = abs.to_string_lossy().replace('/', "\\");
                let wide: Vec<u16> = std::ffi::OsStr::new(&normalized)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                match SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) {
                    Ok(item) => {
                        if let Err(e) = op.DeleteItem(&item, None) {
                            errors.push(format!(
                                "Could not queue {} for Recycle Bin ({e})",
                                path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
                            ));
                        } else {
                            queued.push(path.clone());
                        }
                    }
                    Err(e) => {
                        errors.push(format!(
                            "Could not resolve {} for Recycle Bin ({e})",
                            path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
                        ));
                    }
                }
            }

            if queued.is_empty() {
                return Ok(0);
            }

            let perf_res = op.PerformOperations();
            let mut recycled = 0usize;
            for path in queued {
                if !path.exists() {
                    recycled += 1;
                } else {
                    let detail = perf_res
                        .as_ref()
                        .err()
                        .map(|e| format!(" ({e})"))
                        .unwrap_or_default();
                    errors.push(format!(
                        "Could not recycle {}{detail} (check Recycle Bin is enabled for this drive)",
                        path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
                    ));
                }
            }
            Ok(recycled)
        })();

        if need_uninit {
            CoUninitialize();
        }

        match res {
            Ok(recycled) => (recycled, errors),
            Err(e) => {
                errors.push(e);
                (0, errors)
            }
        }
    }
}

#[cfg(not(windows))]
pub fn move_files_to_recycle_bin(_paths: &[PathBuf]) -> (usize, Vec<String>) {
    (
        0,
        vec!["Windows Recycle Bin helper is only available on Windows.".to_string()],
    )
}

/// RAII single-instance mutex guard scoped to `data_dir` so launching JustMoveIt twice from
/// Windows Search focuses the running window instead of causing WPD `ERROR_BUSY` device conflicts.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<windows::Win32::Foundation::HANDLE>,
}

impl SingleInstanceGuard {
    /// Tries to claim the single-instance lock for `data_dir`.
    /// Returns `Some(guard)` if this process may run; returns `None` ONLY when another instance
    /// already owns the mutex (after restoring and focusing the already-running window).
    #[cfg(windows)]
    pub fn acquire_or_focus(data_dir: &Path) -> Option<Self> {
        use sha2::{Digest, Sha256};
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;

        let raw = std::fs::canonicalize(data_dir)
            .unwrap_or_else(|_| data_dir.to_path_buf())
            .to_string_lossy()
            .to_string();
        let canonical = raw
            .strip_prefix(r"\\?\")
            .unwrap_or(&raw)
            .trim_end_matches(['\\', '/'])
            .to_lowercase();
        let digest = hex::encode(Sha256::digest(canonical.as_bytes()));
        let mutex_name = format!("Local\\JustMoveIt_Instance_{}", &digest[..16]);
        let wide: Vec<u16> = std::ffi::OsStr::new(&mutex_name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let Ok(handle) = (unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }) else {
            // Do not silently block launch if OS ACL/object creation fails unexpectedly
            return Some(Self { handle: None });
        };
        let already_exists = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        if already_exists {
            unsafe {
                let _ = CloseHandle(handle);
            }
            focus_existing_justmoveit_window();
            return None;
        }
        Some(Self {
            handle: Some(handle),
        })
    }

    #[cfg(not(windows))]
    pub fn acquire_or_focus(_data_dir: &Path) -> Option<Self> {
        Some(Self {})
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

#[cfg(windows)]
fn focus_existing_justmoveit_window() {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    struct Target {
        my_pid: u32,
        found: Option<HWND>,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut Target);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != state.my_pid && IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 64];
            let len = GetWindowTextW(hwnd, &mut buf) as usize;
            if len > 0 {
                let title = String::from_utf16_lossy(&buf[..len]);
                if title == "JustMoveIt" || title.starts_with("JustMoveIt ·") {
                    state.found = Some(hwnd);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }

    let mut target = Target {
        my_pid: std::process::id(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut target as *mut Target as isize));
        if let Some(hwnd) = target.found {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Resolves the user's real Windows Known Folders (`Downloads`, `Pictures`, `Desktop`) via
/// `SHGetKnownFolderPath` so OneDrive-redirected or custom-moved folders work reliably.
#[cfg(windows)]
pub fn known_user_media_folders() -> Vec<(&'static str, std::path::PathBuf)> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Pictures, SHGetKnownFolderPath,
        KNOWN_FOLDER_FLAG,
    };

    let mut out = Vec::new();
    let specs = [
        ("Downloads", &FOLDERID_Downloads, "Downloads"),
        ("Pictures", &FOLDERID_Pictures, "Pictures"),
        ("Desktop", &FOLDERID_Desktop, "Desktop"),
    ];
    let profile = std::env::var("USERPROFILE").ok().map(std::path::PathBuf::from);

    for (label, folder_id, fallback_sub) in specs {
        let mut resolved: Option<std::path::PathBuf> = None;
        unsafe {
            if let Ok(pwstr) = SHGetKnownFolderPath(folder_id, KNOWN_FOLDER_FLAG(0), None) {
                if !pwstr.is_null() {
                    if let Ok(s) = pwstr.to_string() {
                        let p = std::path::PathBuf::from(s);
                        if p.is_dir() {
                            resolved = Some(p);
                        }
                    }
                    CoTaskMemFree(Some(pwstr.0 as *const _));
                }
            }
        }
        if resolved.is_none() {
            if let Some(root) = &profile {
                let p = root.join(fallback_sub);
                if p.is_dir() {
                    resolved = Some(p);
                }
            }
        }
        if let Some(p) = resolved {
            out.push((label, p));
        }
    }
    out
}

#[cfg(not(windows))]
pub fn known_user_media_folders() -> Vec<(&'static str, std::path::PathBuf)> {
    let Ok(home) = std::env::var("HOME") else {
        return Vec::new();
    };
    let root = std::path::PathBuf::from(home);
    [
        ("Downloads", root.join("Downloads")),
        ("Pictures", root.join("Pictures")),
        ("Desktop", root.join("Desktop")),
    ]
    .into_iter()
    .filter(|(_, p)| p.is_dir())
    .collect()
}

/// Taskbar progress bar state for native Windows 11 taskbar integration (`ITaskbarList3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarProgress {
    Off,
    Indeterminate,
    Normal(u64, u64),
    Paused(u64, u64),
    Error(u64, u64),
}

/// Native Windows 11 window chrome & taskbar controller:
/// - Syncs DWM immersive dark/light titlebar + pure OLED caption & border colors
/// - Drives the native Windows Taskbar live progress indicator (`ITaskbarList3`)
/// - Subtly flashes the taskbar icon if a transfer finishes while the app is unfocused
pub struct WindowsChrome {
    #[cfg(windows)]
    hwnd: Option<windows::Win32::Foundation::HWND>,
    #[cfg(windows)]
    taskbar: Option<windows::Win32::UI::Shell::ITaskbarList3>,
    last_dark: Option<bool>,
    last_progress: Option<TaskbarProgress>,
}

impl Default for WindowsChrome {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsChrome {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            hwnd: None,
            #[cfg(windows)]
            taskbar: None,
            last_dark: None,
            last_progress: None,
        }
    }

    #[cfg(windows)]
    fn ensure_hwnd(&mut self) -> Option<windows::Win32::Foundation::HWND> {
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
        };

        if let Some(h) = self.hwnd {
            if unsafe { IsWindow(h).as_bool() } {
                return Some(h);
            }
            self.hwnd = None;
            self.last_dark = None;
            self.last_progress = None;
        }

        struct Search {
            pid: u32,
            found: Option<HWND>,
        }

        unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = &mut *(lparam.0 as *mut Search);
            let mut win_pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
            if win_pid == state.pid && IsWindowVisible(hwnd).as_bool() {
                let mut buf = [0u16; 64];
                let len = GetWindowTextW(hwnd, &mut buf) as usize;
                if len > 0 && String::from_utf16_lossy(&buf[..len]).starts_with("JustMoveIt") {
                    state.found = Some(hwnd);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }

        let mut search = Search {
            pid: std::process::id(),
            found: None,
        };
        unsafe {
            let _ = EnumWindows(Some(callback), LPARAM(&mut search as *mut Search as isize));
        }
        if let Some(h) = search.found {
            self.hwnd = Some(h);
            return Some(h);
        }
        None
    }

    #[cfg(windows)]
    fn ensure_taskbar(&mut self) -> Option<windows::Win32::UI::Shell::ITaskbarList3> {
        if let Some(tb) = &self.taskbar {
            return Some(tb.clone());
        }
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
        let tb: ITaskbarList3 =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok()?;
        if unsafe { tb.HrInit() }.is_err() {
            return None;
        }
        self.taskbar = Some(tb.clone());
        Some(tb)
    }

    /// Syncs the native Windows 11 titlebar & border colors seamlessly to OLED dark or crisp light mode.
    pub fn sync_theme(&mut self, dark: bool) {
        if self.last_dark == Some(dark) {
            return;
        }
        #[cfg(windows)]
        {
            let Some(hwnd) = self.ensure_hwnd() else {
                return;
            };
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
                DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
            };
            let use_dark: u32 = if dark { 1 } else { 0 };
            // COLORREF is 0x00BBGGRR: match sidebar/canvas (#121317 dark, #F6F6F4 warm paper light)
            let caption_color: u32 = if dark { 0x00171312 } else { 0x00F4F6F6 };
            let text_color: u32 = if dark { 0x00F6F4F3 } else { 0x00141211 };
            let border_color: u32 = if dark { 0x00322926 } else { 0x00D6DCDC };
            let ok = unsafe {
                let r1 = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &use_dark as *const _ as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CAPTION_COLOR,
                    &caption_color as *const _ as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TEXT_COLOR,
                    &text_color as *const _ as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_BORDER_COLOR,
                    &border_color as *const _ as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
                r1.is_ok()
            };
            if ok {
                self.last_dark = Some(dark);
            }
        }
        #[cfg(not(windows))]
        {
            self.last_dark = Some(dark);
        }
    }

    /// Updates the native Windows 11 Taskbar progress bar (deduplicated so idle frames do 0 COM calls).
    pub fn set_taskbar_progress(&mut self, state: TaskbarProgress) {
        if self.last_progress == Some(state) {
            return;
        }
        #[cfg(windows)]
        {
            let Some(hwnd) = self.ensure_hwnd() else {
                return;
            };
            let Some(tb) = self.ensure_taskbar() else {
                return;
            };
            use windows::Win32::UI::Shell::{
                TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
            };
            let ok = unsafe {
                match state {
                    TaskbarProgress::Off => tb.SetProgressState(hwnd, TBPF_NOPROGRESS).is_ok(),
                    TaskbarProgress::Indeterminate => {
                        tb.SetProgressState(hwnd, TBPF_INDETERMINATE).is_ok()
                    }
                    TaskbarProgress::Normal(done, total) => {
                        let a = tb.SetProgressState(hwnd, TBPF_NORMAL).is_ok();
                        let b = tb
                            .SetProgressValue(hwnd, done.min(total), total.max(1))
                            .is_ok();
                        a && b
                    }
                    TaskbarProgress::Paused(done, total) => {
                        let a = tb.SetProgressState(hwnd, TBPF_PAUSED).is_ok();
                        let b = tb
                            .SetProgressValue(hwnd, done.min(total), total.max(1))
                            .is_ok();
                        a && b
                    }
                    TaskbarProgress::Error(done, total) => {
                        let a = tb.SetProgressState(hwnd, TBPF_ERROR).is_ok();
                        let b = tb
                            .SetProgressValue(hwnd, done.min(total), total.max(1))
                            .is_ok();
                        a && b
                    }
                }
            };
            if ok {
                self.last_progress = Some(state);
            } else {
                // Explorer may have restarted; drop cached ITaskbarList3 so next update rebinds
                self.taskbar = None;
            }
        }
        #[cfg(not(windows))]
        {
            self.last_progress = Some(state);
        }
    }

    /// Subtly flashes the Windows taskbar button when a background transfer completes (never steals focus).
    pub fn flash_if_unfocused(&mut self) {
        #[cfg(windows)]
        {
            let Some(hwnd) = self.ensure_hwnd() else {
                return;
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                FlashWindowEx, GetForegroundWindow, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY,
            };
            unsafe {
                if GetForegroundWindow() == hwnd {
                    return;
                }
                let info = FLASHWINFO {
                    cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                    hwnd,
                    dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                    uCount: 3,
                    dwTimeout: 0,
                };
                let _ = FlashWindowEx(&info);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_guard_blocks_duplicate_same_dir_and_allows_distinct_dir() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        let guard_a = SingleInstanceGuard::acquire_or_focus(dir_a.path());
        assert!(guard_a.is_some());

        // Second acquisition for the same directory must return None
        let dup_a = SingleInstanceGuard::acquire_or_focus(dir_a.path());
        assert!(dup_a.is_none());

        // Distinct data_dir (e.g. isolated --data-dir smoke run) succeeds independently
        let guard_b = SingleInstanceGuard::acquire_or_focus(dir_b.path());
        assert!(guard_b.is_some());

        // Releasing guard_a allows re-acquiring cleanly
        drop(guard_a);
        let reacquired = SingleInstanceGuard::acquire_or_focus(dir_a.path());
        assert!(reacquired.is_some());
    }

    #[test]
    fn known_user_media_folders_resolves_existing_directories() {
        let folders = known_user_media_folders();
        for (_, path) in &folders {
            assert!(path.is_dir(), "expected directory: {}", path.display());
        }
    }

    #[test]
    fn lan_adapter_ranking_prefers_physical_wifi_over_wsl_and_tailscale() {
        let mut adapters = vec![
            LanAdapter {
                ip: "172.24.16.1".into(),
                name: "vEthernet (WSL)".into(),
                metric: 5,
                has_gateway: false,
                is_virtual: is_virtual_adapter_name("vEthernet (WSL)", "Hyper-V Virtual Ethernet", "172.24.16.1"),
            },
            LanAdapter {
                ip: "100.101.202.3".into(),
                name: "Tailscale".into(),
                metric: 10,
                has_gateway: true,
                is_virtual: is_virtual_adapter_name("Tailscale", "Tailscale Tunnel", "100.101.202.3"),
            },
            LanAdapter {
                ip: "192.168.1.42".into(),
                name: "Wi-Fi".into(),
                metric: 25,
                has_gateway: true,
                is_virtual: is_virtual_adapter_name("Wi-Fi", "Intel Wi-Fi 6", "192.168.1.42"),
            },
        ];
        rank_lan_adapters(&mut adapters);
        assert_eq!(adapters[0].ip, "192.168.1.42");
        assert!(!adapters[0].is_virtual);
        assert!(adapters[1].is_virtual);
        assert!(adapters[2].is_virtual);
    }
}
