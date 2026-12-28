#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use justmoveit::config::default_data_dir;
use justmoveit::icon::build_window_icon;
use justmoveit::install;
use justmoveit::ui::{JustMoveItApp, Tab};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Gui,
    Help,
    Version,
    Install,
    Uninstall,
    Diagnose,
    Audit,
    Verify,
    SyncNow,
}

#[derive(Debug, Clone)]
struct CliArgs {
    action: CliAction,
    data_dir: PathBuf,
    mock_device_dir: Option<PathBuf>,
    initial_pc_source: Option<PathBuf>,
    initial_tab: Tab,
    auto_start_wifi: bool,
    override_window_size: Option<[f32; 2]>,
    deep: bool,
}

impl CliArgs {
    fn parse(args: &[String], default_data: PathBuf) -> Self {
        let mut parsed = Self {
            action: CliAction::Gui,
            data_dir: default_data,
            mock_device_dir: None,
            initial_pc_source: None,
            initial_tab: Tab::UsbSync,
            auto_start_wifi: false,
            override_window_size: None,
            deep: false,
        };

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--help" | "-h" => parsed.action = CliAction::Help,
                "--version" | "-v" => parsed.action = CliAction::Version,
                "--diagnose" => parsed.action = CliAction::Diagnose,
                "--audit" => parsed.action = CliAction::Audit,
                "--verify" => parsed.action = CliAction::Verify,
                "--deep" => parsed.deep = true,
                "--sync-now" => parsed.action = CliAction::SyncNow,
                "--install" => parsed.action = CliAction::Install,
                "--uninstall" => parsed.action = CliAction::Uninstall,
                "--data-dir" => {
                    if let Some(val) = args.get(i + 1) {
                        parsed.data_dir = PathBuf::from(val);
                        i += 1;
                    }
                }
                "--mock-device" => {
                    if let Some(val) = args.get(i + 1) {
                        parsed.mock_device_dir = Some(PathBuf::from(val));
                        i += 1;
                    }
                }
                "--pc-source" => {
                    if let Some(val) = args.get(i + 1) {
                        parsed.initial_pc_source = Some(PathBuf::from(val));
                        i += 1;
                    }
                }
                "--tab" => {
                    if let Some(val) = args.get(i + 1) {
                        parsed.initial_tab = match val.to_ascii_lowercase().as_str() {
                            "wifi" | "files" => Tab::WifiFiles,
                            "organize" | "pc" => Tab::OrganizePc,
                            "activity" => Tab::Activity,
                            "settings" => Tab::Settings,
                            _ => Tab::UsbSync,
                        };
                        i += 1;
                    }
                }
                "--start-wifi" => parsed.auto_start_wifi = true,
                "--window-size" => {
                    if let Some(val) = args.get(i + 1) {
                        if let Some((w, h)) = val.split_once('x').or_else(|| val.split_once('X')) {
                            if let (Ok(wf), Ok(hf)) =
                                (w.trim().parse::<f32>(), h.trim().parse::<f32>())
                            {
                                parsed.override_window_size =
                                    Some([wf.clamp(780.0, 2400.0), hf.clamp(580.0, 1600.0)]);
                            }
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        parsed
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = CliArgs::parse(&args, default_data_dir());

    // Release builds use the GUI subsystem, so stdout goes nowhere. Re-attach to the
    // launching terminal for CLI actions so `--version`, `--diagnose`, `--verify`, etc. print cleanly.
    #[cfg(windows)]
    if cli.action != CliAction::Gui {
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(
                windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }

    match cli.action {
        CliAction::Help => {
            println!(
                "JustMoveIt {} — One-click Windows 11 iPhone backup, sort & cleanup\n\n\
                 Usage: JustMoveIt.exe [OPTIONS]\n\n\
                 Options:\n\
                   -h, --help                 Show this help message\n\
                   -v, --version              Print version\n\
                       --install              Install per-user Start Menu shortcut\n\
                       --uninstall            Remove per-user Start Menu shortcut & registry entry\n\
                       --diagnose             Print connected WPD iPhone & archive diagnostics\n\
                       --audit                Scan archive for exact SHA-256 duplicates\n\
                       --verify               Verify every file in sync manifest on disk (pass --deep for SHA-256)\n\
                       --sync-now             Run a headless USB transfer using saved settings\n\
                       --tab <name>           Open tab (usb, wifi, organize, activity, settings)\n\
                       --start-wifi           Auto-start Wi-Fi Files Drop server on launch\n\
                       --pc-source <dir>      Preload a PC folder in Organize PC\n\
                       --mock-device <dir>    Simulate an iPhone from a local folder\n\
                       --window-size <WxH>    Override initial window size (e.g. 1280x800)\n\
                       --data-dir <dir>       Override app config/manifest directory",
                install::APP_VERSION
            );
            return;
        }
        CliAction::Version => {
            println!("JustMoveIt {}", install::APP_VERSION);
            return;
        }
        CliAction::Diagnose => {
            run_diagnose(&cli.data_dir, cli.mock_device_dir.as_deref());
            return;
        }
        CliAction::Audit => {
            run_audit(&cli.data_dir);
            return;
        }
        CliAction::Verify => {
            run_verify(&cli.data_dir, cli.deep);
            return;
        }
        CliAction::SyncNow => {
            run_cli_sync(&cli.data_dir, cli.mock_device_dir.as_deref());
            return;
        }
        CliAction::Install => match install::install_current_exe() {
            Ok(msg) => {
                println!("{msg}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Install failed: {e}");
                std::process::exit(1);
            }
        },
        CliAction::Uninstall => match install::uninstall_app() {
            Ok(msg) => {
                println!("{msg}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Uninstall failed: {e}");
                std::process::exit(1);
            }
        },
        CliAction::Gui => {}
    }

    let data_dir = cli.data_dir;
    let mock_device_dir = cli.mock_device_dir;
    let initial_pc_source = cli.initial_pc_source;
    let initial_tab = cli.initial_tab;
    let auto_start_wifi = cli.auto_start_wifi;
    let override_window_size = cli.override_window_size;

    // Prevent duplicate instances on the same data directory from colliding on WPD USB handles;
    // if already open, restore & focus the existing window and exit cleanly.
    let _instance_guard = match justmoveit::system::SingleInstanceGuard::acquire_or_focus(&data_dir)
    {
        Some(g) => g,
        None => return,
    };

    let initial_size = override_window_size
        .unwrap_or_else(|| justmoveit::config::AppConfig::load(&data_dir).initial_window_size());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("JustMoveIt")
            .with_inner_size(initial_size)
            .with_min_inner_size([780.0, 580.0])
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    if let Err(e) = eframe::run_native(
        "JustMoveIt",
        options,
        Box::new(move |cc| {
            Ok(Box::new(JustMoveItApp::new(
                cc,
                data_dir,
                mock_device_dir,
                initial_tab,
                auto_start_wifi,
                initial_pc_source,
            )))
        }),
    ) {
        eprintln!("JustMoveIt failed to start: {e}");
        #[cfg(windows)]
        unsafe {
            use std::os::windows::ffi::OsStrExt;
            use windows::core::PCWSTR;
            use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
            let title: Vec<u16> = "JustMoveIt\0".encode_utf16().collect();
            let msg: Vec<u16> = std::ffi::OsStr::new(&format!(
                "JustMoveIt could not initialize its window:\n\n{e}"
            ))
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
            let _ = MessageBoxW(
                None,
                PCWSTR(msg.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}

fn open_cli_backend(
    mock_device_dir: Option<&std::path::Path>,
) -> Result<Box<dyn justmoveit::device::DeviceBackend>, String> {
    if let Some(mock_dir) = mock_device_dir {
        return Ok(Box::new(justmoveit::device::mock::FolderMockBackend::new(
            mock_dir.to_path_buf(),
        )));
    }
    #[cfg(windows)]
    {
        Ok(Box::new(justmoveit::device::wpd::WpdBackend::new()?))
    }
    #[cfg(not(windows))]
    {
        Err("WPD is only available on Windows".to_string())
    }
}

fn run_diagnose(data_dir: &std::path::Path, mock_device_dir: Option<&std::path::Path>) {
    use chrono::{Datelike, Local, Utc};
    use justmoveit::config::AppConfig;
    use justmoveit::manifest::SyncManifest;
    use std::collections::BTreeMap;

    let cfg = AppConfig::load(data_dir);
    let manifest = SyncManifest::load(data_dir);
    println!(
        "Config: mode={:?} filter={:?} dest={}",
        cfg.mode,
        cfg.age_filter,
        cfg.destination_dir.display()
    );
    println!("Manifest total entries: {}", manifest.total_synced_items());

    let mut backend = match open_cli_backend(mock_device_dir) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Device backend init failed: {e}");
            std::process::exit(1);
        }
    };
    let devs = match backend.list_devices() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("list_devices failed: {e}");
            std::process::exit(1);
        }
    };
    println!("Connected devices: {}", devs.len());
    for d in &devs {
        println!("  - {} (apple={}, id={})", d.name, d.is_apple, d.id);
    }
    let Some(dev) = devs.first() else {
        return;
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let (info, items) = match backend.scan_device(&dev.id, &cancel, &mut |_| {}) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("scan_device failed: {e}");
            std::process::exit(1);
        }
    };
    println!("Scanned {} total items (state={:?})", items.len(), info.state);

    let now = Utc::now();
    let cutoff = now - chrono::Duration::days(90);
    let mut by_month: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut older_unmatched_samples = Vec::new();
    let mut older_del_true = 0usize;
    let mut older_del_false = 0usize;
    let mut older_in_manifest_samples = Vec::new();
    let mut older_in_manifest = 0usize;
    let mut older_not_in_manifest = 0usize;

    for item in &items {
        let local_dt = item.created_at.with_timezone(&Local);
        let ym = format!("{:04}-{:02}", local_dt.year(), local_dt.month());
        let in_m = manifest.is_synced(&info.id, item);
        let is_old = item.created_at <= cutoff;
        let e = by_month.entry(ym).or_insert((0, 0, 0));
        e.0 += 1;
        if in_m {
            e.1 += 1;
        }
        if is_old {
            e.2 += 1;
            if in_m {
                older_in_manifest += 1;
                let ent = manifest.find_existing(item);
                let d_flag = ent.map(|x| x.deleted_from_device).unwrap_or(false);
                let dest_ok = ent
                    .map(|x| std::path::Path::new(&x.dest_path).exists())
                    .unwrap_or(false);
                if d_flag {
                    older_del_true += 1;
                } else {
                    older_del_false += 1;
                }
                if older_in_manifest_samples.len() < 18 {
                    older_in_manifest_samples.push(format!(
                        "  {} | folder={} | date={} | size={} | can_del={} | del_flag={} | on_pc={}",
                        item.name,
                        item.relative_folder,
                        local_dt.format("%Y-%m-%d %H:%M"),
                        item.size,
                        item.can_delete,
                        d_flag,
                        dest_ok
                    ));
                }
            } else {
                older_not_in_manifest += 1;
                if older_unmatched_samples.len() < 15 {
                    older_unmatched_samples.push(format!(
                        "  {} | folder={} | date={} | size={} | can_del={}",
                        item.name,
                        item.relative_folder,
                        local_dt.format("%Y-%m-%d %H:%M"),
                        item.size,
                        item.can_delete
                    ));
                }
            }
        }
    }

    println!(
        "Items older than 90d (<= {}): in_manifest={} (del_true={}, del_false={}) | NOT_in_manifest={}",
        cutoff.with_timezone(&Local).format("%Y-%m-%d"),
        older_in_manifest,
        older_del_true,
        older_del_false,
        older_not_in_manifest
    );
    if !older_in_manifest_samples.is_empty() {
        println!("Sample older-than-90d still on iPhone:");
        for s in &older_in_manifest_samples {
            println!("{s}");
        }
    }
    println!("Breakdown by year-month (total / in_manifest / older_than_90d):");
    for (ym, (tot, inm, old)) in &by_month {
        println!("  {ym}: total={tot}, in_manifest={inm}, older90d={old}");
    }
    if !older_unmatched_samples.is_empty() {
        println!("Sample older-than-90d NOT in manifest:");
        for s in &older_unmatched_samples {
            println!("{s}");
        }
    }
}

fn run_cli_sync(data_dir: &std::path::Path, mock_device_dir: Option<&std::path::Path>) {
    use justmoveit::config::AppConfig;
    use justmoveit::engine::{build_scan_result, execute_transfer};
    use justmoveit::manifest::SyncManifest;
    use justmoveit::model::format_bytes;
    use std::sync::atomic::AtomicBool;

    let cfg = AppConfig::load(data_dir);
    let mut manifest = SyncManifest::load(data_dir);

    let mut backend = match open_cli_backend(mock_device_dir) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Device backend init failed: {e}");
            std::process::exit(1);
        }
    };
    let devs = match backend.list_devices() {
        Ok(d) if !d.is_empty() => d,
        Ok(_) => {
            eprintln!("No iPhone connected.");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("list_devices failed: {e}");
            std::process::exit(1);
        }
    };
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = match backend.scan_device(&devs[0].id, &scan_cancel, &mut |_| {}) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("scan_device failed: {e}");
            std::process::exit(1);
        }
    };
    let scan = build_scan_result(devs, Some(dev.clone()), items, &cfg, &manifest);
    println!(
        "Ready: {} items ({}) into {} folders (mode={:?}, filter={:?})",
        scan.new_items.len(),
        format_bytes(scan.total_new_bytes),
        scan.folder_plan.len(),
        cfg.mode,
        cfg.age_filter
    );
    if scan.new_items.is_empty() {
        println!("Nothing left to sync.");
        return;
    }
    let cancel = AtomicBool::new(false);
    let mut last_idx = 0usize;
    let summary = execute_transfer(
        backend.as_mut(),
        &dev,
        &scan.new_items,
        &cfg,
        &mut manifest,
        &cancel,
        |p| {
            if p.current_index != last_idx
                && (p.current_index % 50 == 0 || p.current_index == p.total_items)
            {
                last_idx = p.current_index;
                println!(
                    "[{}/{}] {} ({}) | verified={} freed={} | {:.1} MB/s",
                    p.current_index,
                    p.total_items,
                    p.current_file,
                    p.stage,
                    p.verified_count,
                    format_bytes(p.freed_bytes),
                    p.speed_bytes_per_sec / (1024.0 * 1024.0)
                );
            }
        },
    );
    println!(
        "DONE: copied={} skipped={} verified={} deleted={} delete_failed={} failed={} copied_bytes={} freed_bytes={} issues={}",
        summary.copied_count,
        summary.skipped_count,
        summary.verified_count,
        summary.deleted_count,
        summary.delete_failed_count,
        summary.failed_count,
        format_bytes(summary.bytes_copied),
        format_bytes(summary.bytes_freed),
        summary.issues.len()
    );
    for iss in summary.issues.iter().take(10) {
        println!("  ISSUE: {iss}");
    }
    if summary.failed_count > 0 || summary.delete_failed_count > 0 {
        std::process::exit(1);
    }
}

fn run_verify(data_dir: &std::path::Path, deep: bool) {
    use justmoveit::manifest::{verify_archive_entries, SyncManifest};
    use std::sync::atomic::AtomicBool;

    let manifest = SyncManifest::load(data_dir);
    let entries = manifest.entries();
    if entries.is_empty() {
        println!("Sync manifest is empty — run a backup first.");
        return;
    }
    println!(
        "Verifying {} manifest entries ({})...",
        entries.len(),
        if deep { "full SHA-256" } else { "existence + byte size" }
    );
    let cancel = AtomicBool::new(false);
    let res = verify_archive_entries(&entries, deep, &cancel, &mut |_| {});
    println!(
        "Result: {} intact · {} missing · {} changed",
        res.intact_count, res.missing_count, res.changed_count
    );
    for m in &res.missing_samples {
        println!("  MISSING: {m}");
    }
    for c in &res.changed_samples {
        println!("  CHANGED: {c}");
    }
    if res.missing_count > 0 || res.changed_count > 0 {
        std::process::exit(1);
    }
}

fn run_audit(data_dir: &std::path::Path) {
    use justmoveit::archive::scan_archive_duplicates;
    use justmoveit::config::AppConfig;
    use justmoveit::model::format_bytes;
    use std::sync::atomic::AtomicBool;

    let cfg = AppConfig::load(data_dir);
    println!("Auditing archive: {}", cfg.destination_dir.display());
    let cancel = AtomicBool::new(false);
    let audit = scan_archive_duplicates(&cfg.destination_dir, &cancel, &mut |_| {});
    println!(
        "Scanned {} files ({} size-match candidates verified with SHA-256).",
        audit.scanned_files, audit.hashed_candidates
    );
    if audit.groups.is_empty() {
        println!("Zero exact duplicates found. Archive is spotless!");
        return;
    }
    println!(
        "Found {} duplicate groups ({} extra files · {} reclaimable):",
        audit.groups.len(),
        audit.duplicate_file_count,
        format_bytes(audit.reclaimable_bytes)
    );
    for (idx, grp) in audit.groups.iter().take(20).enumerate() {
        println!(
            "  {}. {} ({} wasted):",
            idx + 1,
            grp.keep
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file"),
            format_bytes(grp.wasted_bytes())
        );
        println!("     KEEP: {}", grp.keep.display());
        for d in &grp.duplicates {
            println!("     DUP : {}", d.display());
        }
    }
    if audit.groups.len() > 20 {
        println!("  ...and {} more groups", audit.groups.len() - 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_args_respect_data_dir_and_mock_device_in_any_order() {
        let default_data = PathBuf::from(r"C:\DefaultData");
        let after = CliArgs::parse(
            &[
                "--verify".into(),
                "--deep".into(),
                "--data-dir".into(),
                r"D:\CustomData".into(),
            ],
            default_data.clone(),
        );
        assert_eq!(after.action, CliAction::Verify);
        assert!(after.deep);
        assert_eq!(after.data_dir, PathBuf::from(r"D:\CustomData"));

        let sync = CliArgs::parse(
            &[
                "--sync-now".into(),
                "--mock-device".into(),
                r"D:\MockPhone".into(),
                "--data-dir".into(),
                r"D:\CustomData".into(),
            ],
            default_data,
        );
        assert_eq!(sync.action, CliAction::SyncNow);
        assert_eq!(sync.mock_device_dir, Some(PathBuf::from(r"D:\MockPhone")));
        assert_eq!(sync.data_dir, PathBuf::from(r"D:\CustomData"));
    }
}
