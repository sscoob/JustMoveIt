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
