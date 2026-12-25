use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "JustMoveIt";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn install_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("Programs").join(APP_NAME)
}

pub fn installed_exe_path() -> PathBuf {
    install_dir().join("JustMoveIt.exe")
}

pub fn start_menu_shortcut_path() -> PathBuf {
    let appdata = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("JustMoveIt.lnk")
}

#[cfg(windows)]
pub fn install_current_exe() -> Result<String, String> {
    let current = std::env::current_exe()
        .map_err(|e| format!("Failed locating current executable: {e}"))?;
    let target_dir = install_dir();
    let target_exe = installed_exe_path();

    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed creating install folder {}: {e}", target_dir.display()))?;

    let same_path = matches!(
        (fs::canonicalize(&current).ok(), fs::canonicalize(&target_exe).ok()),
        (Some(a), Some(b)) if a == b
    );
    if !same_path {
        fs::copy(&current, &target_exe).map_err(|e| {
            format!(
                "Failed copying {} to {}: {e}",
                current.display(),
                target_exe.display()
            )
        })?;
    }

    let shortcut = start_menu_shortcut_path();
    create_shortcut(&target_exe, &shortcut, "One-click iPhone photo, video, and file sync")?;
    register_uninstall_entry(&target_exe)?;

    Ok(format!(
        "Installed JustMoveIt v{APP_VERSION} to {} and added Start Menu shortcut.",
        target_exe.display()
    ))
}

#[cfg(windows)]
pub fn uninstall_app() -> Result<String, String> {
    let mut warnings = Vec::new();
    let shortcut = start_menu_shortcut_path();
    if shortcut.exists() {
        if let Err(e) = fs::remove_file(&shortcut) {
            warnings.push(format!("Could not remove Start Menu shortcut: {e}"));
        }
    }
    remove_uninstall_entry();

    let dir = install_dir();
    let exe = installed_exe_path();
    let current = std::env::current_exe().ok();
    let running_from_install = matches!(
        (
            current.as_deref().and_then(|c| fs::canonicalize(c).ok()),
            fs::canonicalize(&exe).ok(),
        ),
        (Some(a), Some(b)) if a == b
    );

    if running_from_install {
        // Wait cleanly for this exact PID to exit, then remove install folder (zero cmd.exe injection)
        let pid = std::process::id();
        let dir_escaped = dir.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
             Start-Sleep -Milliseconds 250; \
             Remove-Item -LiteralPath '{dir_escaped}' -Recurse -Force -ErrorAction SilentlyContinue"
        );
        let encoded = crate::system::encode_powershell_command(&script);
        if let Err(e) = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-EncodedCommand",
                &encoded,
            ])
            .spawn()
        {
            warnings.push(format!("Could not schedule self-cleanup: {e}"));
        }
    } else if dir.exists() {
        if let Err(e) = fs::remove_dir_all(&dir) {
            warnings.push(format!("Could not remove install folder {}: {e}", dir.display()));
        }
    }

    if !warnings.is_empty() {
        return Err(warnings.join("; "));
    }

    Ok("Uninstalled JustMoveIt and removed Start Menu shortcut.".to_string())
}

#[cfg(windows)]
fn create_shortcut(target: &Path, shortcut_path: &Path, description: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    if let Some(parent) = shortcut_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating Start Menu folder: {e}"))?;
    }

    let to_wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();

        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("Failed creating IShellLinkW: {e}"))?;

            let target_w = to_wide(&target.to_string_lossy());
            let dir_w = to_wide(
                &target
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_string_lossy(),
            );
            let desc_w = to_wide(description);

            link.SetPath(PCWSTR(target_w.as_ptr()))
                .map_err(|e| format!("SetPath failed: {e}"))?;
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
                .map_err(|e| format!("SetWorkingDirectory failed: {e}"))?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))
                .map_err(|e| format!("SetDescription failed: {e}"))?;
            link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)
                .map_err(|e| format!("SetIconLocation failed: {e}"))?;

            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("IPersistFile cast failed: {e}"))?;
            let lnk_w = to_wide(&shortcut_path.to_string_lossy());
            persist
                .Save(PCWSTR(lnk_w.as_ptr()), true)
                .map_err(|e| format!("Saving shortcut failed: {e}"))?;
            Ok(())
        })();

        if need_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(windows)]
fn register_uninstall_entry(exe_path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let to_wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };

    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\JustMoveIt");
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if status.is_err() {
            return Err(format!("Failed opening uninstall registry key: {:?}", status));
        }

        let set_sz = |name: &str, value: &str| -> Result<(), String> {
            let n = to_wide(name);
            let v = to_wide(value);
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let st = RegSetValueExW(hkey, PCWSTR(n.as_ptr()), 0, REG_SZ, Some(bytes));
            if st.is_err() {
                return Err(format!("Failed writing registry value {name}: {st:?}"));
            }
            Ok(())
        };

        let exe_str = exe_path.to_string_lossy().to_string();
        let install_loc = exe_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .to_string();
        let uninstall_cmd = format!(r#""{exe_str}" --uninstall"#);

        let reg_res = (|| -> Result<(), String> {
            set_sz("DisplayName", APP_NAME)?;
            set_sz("DisplayVersion", APP_VERSION)?;
            set_sz("Publisher", "JustMoveIt")?;
            set_sz("DisplayIcon", &exe_str)?;
            set_sz("InstallLocation", &install_loc)?;
            set_sz("UninstallString", &uninstall_cmd)?;

            let one: u32 = 1;
            let one_bytes = one.to_le_bytes();
            for flag in ["NoModify", "NoRepair"] {
                let n = to_wide(flag);
                let st = RegSetValueExW(hkey, PCWSTR(n.as_ptr()), 0, REG_DWORD, Some(&one_bytes));
                if st.is_err() {
                    return Err(format!("Failed writing registry flag {flag}: {st:?}"));
                }
            }
            Ok(())
        })();

        let _ = RegCloseKey(hkey);
        reg_res?;
    }
    Ok(())
}

#[cfg(windows)]
fn remove_uninstall_entry() {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};

    let subkey: Vec<u16> =
        std::ffi::OsStr::new(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\JustMoveIt")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
    unsafe {
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()));
    }
}

#[cfg(not(windows))]
pub fn install_current_exe() -> Result<String, String> {
    Err("Windows install is only supported on Windows".into())
}

#[cfg(not(windows))]
pub fn uninstall_app() -> Result<String, String> {
    Err("Windows uninstall is only supported on Windows".into())
}
