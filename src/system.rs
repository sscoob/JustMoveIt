use std::path::Path;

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
pub struct KeepAwakeGuard;

impl KeepAwakeGuard {
    pub fn acquire() -> Self {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        Self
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
#[cfg(windows)]
pub fn allow_wifi_drop_firewall() -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not locate JustMoveIt.exe: {e}"))?;
    let exe_str = exe.to_string_lossy();
    let rule_name = "JustMoveIt Wi-Fi Drop";
    let cmd_args = format!(
        r#"/c netsh advfirewall firewall delete rule name="{rule_name}" >nul 2>&1 & netsh advfirewall firewall add rule name="{rule_name}" dir=in action=allow program="{exe_str}" enable=yes profile=private"#
    );

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = "cmd.exe\0".encode_utf16().collect();
    let params: Vec<u16> = std::ffi::OsStr::new(&cmd_args)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    if (res.0 as isize) <= 32 {
        return Err("Windows Firewall prompt was cancelled or blocked.".to_string());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn allow_wifi_drop_firewall() -> Result<(), String> {
    Err("Windows Firewall helper is only available on Windows.".to_string())
}

/// Sends one or more files safely to the Windows Recycle Bin (`FOF_ALLOWUNDO`, recoverable!).
/// Never permanently deletes files. Returns `(recycled_count, failed_messages)`.
#[cfg(windows)]
pub fn move_files_to_recycle_bin(paths: &[std::path::PathBuf]) -> (usize, Vec<String>) {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    let mut recycled = 0usize;
    let mut errors = Vec::new();

    for path in paths {
        if !path.is_file() {
            continue;
        }
        // SHFileOperationW requires a double-NUL-terminated UTF-16 buffer and canonical/normal paths (no `\\?\` prefix).
        let raw = path.to_string_lossy();
        let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let mut wide: Vec<u16> = std::ffi::OsStr::new(clean).encode_wide().collect();
        wide.push(0);
        wide.push(0);

        let mut op = SHFILEOPSTRUCTW {
            hwnd: windows::Win32::Foundation::HWND(std::ptr::null_mut()),
            wFunc: FO_DELETE,
            pFrom: PCWSTR(wide.as_ptr()),
            pTo: PCWSTR::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
            fAnyOperationsAborted: windows::Win32::Foundation::BOOL(0),
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: PCWSTR::null(),
        };

        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc == 0 && !op.fAnyOperationsAborted.as_bool() && !path.exists() {
            recycled += 1;
        } else {
            errors.push(format!(
                "Could not recycle {} (code {rc})",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
            ));
        }
    }

    (recycled, errors)
}

#[cfg(not(windows))]
pub fn move_files_to_recycle_bin(_paths: &[std::path::PathBuf]) -> (usize, Vec<String>) {
    (
        0,
        vec!["Windows Recycle Bin helper is only available on Windows.".to_string()],
    )
}

/// RAII single-instance mutex guard scoped to `data_dir` so launching JustMoveIt twice from
/// Windows Search focuses the running window instead of causing WPD `ERROR_BUSY` device conflicts.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

impl SingleInstanceGuard {
    /// Tries to claim the single-instance lock for `data_dir`.
    /// Returns `Some(guard)` if this process is the sole instance; returns `None` after restoring
    /// and focusing the already-running JustMoveIt window.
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
            .to_ascii_lowercase();
        let digest = hex::encode(Sha256::digest(canonical.as_bytes()));
        let mutex_name = format!("Local\\JustMoveIt_Instance_{}", &digest[..16]);
        let wide: Vec<u16> = std::ffi::OsStr::new(&mutex_name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }.ok()?;
        let already_exists = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        if already_exists {
            unsafe {
                let _ = CloseHandle(handle);
            }
            focus_existing_justmoveit_window();
            return None;
        }
        Some(Self { handle })
    }

    #[cfg(not(windows))]
    pub fn acquire_or_focus(_data_dir: &Path) -> Option<Self> {
        Some(Self {})
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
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
        if self.hwnd.is_some() {
            return self.hwnd;
        }
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
        };

        struct Search {
            pid: u32,
            found: Option<HWND>,
        }

        unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = &mut *(lparam.0 as *mut Search);
            let mut win_pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
            if win_pid == state.pid {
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
        unsafe {
            let _ = tb.HrInit();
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
            unsafe {
                let _ = DwmSetWindowAttribute(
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
            }
            self.last_dark = Some(dark);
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
            unsafe {
                match state {
                    TaskbarProgress::Off => {
                        let _ = tb.SetProgressState(hwnd, TBPF_NOPROGRESS);
                    }
                    TaskbarProgress::Indeterminate => {
                        let _ = tb.SetProgressState(hwnd, TBPF_INDETERMINATE);
                    }
                    TaskbarProgress::Normal(done, total) => {
                        let _ = tb.SetProgressState(hwnd, TBPF_NORMAL);
                        let _ = tb.SetProgressValue(hwnd, done.min(total), total.max(1));
                    }
                    TaskbarProgress::Paused(done, total) => {
                        let _ = tb.SetProgressState(hwnd, TBPF_PAUSED);
                        let _ = tb.SetProgressValue(hwnd, done.min(total), total.max(1));
                    }
                    TaskbarProgress::Error(done, total) => {
                        let _ = tb.SetProgressState(hwnd, TBPF_ERROR);
                        let _ = tb.SetProgressValue(hwnd, done.min(total), total.max(1));
                    }
                }
            }
            self.last_progress = Some(state);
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
}
