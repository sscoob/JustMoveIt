#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use justmoveit::config::default_data_dir;
use justmoveit::icon::build_window_icon;
use justmoveit::install;
use justmoveit::ui::{JustMoveItApp, Tab};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let mut data_dir = default_data_dir();
    let mut mock_device_dir: Option<PathBuf> = None;
    let mut initial_pc_source: Option<PathBuf> = None;
    let mut initial_tab = Tab::UsbSync;
    let mut auto_start_wifi = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-v" => {
                println!("JustMoveIt {}", install::APP_VERSION);
                return;
            }
            "--diagnose" => {
                run_diagnose(&data_dir);
                return;
            }
            "--sync-now" => {
                run_cli_sync(&data_dir);
                return;
            }
            "--cleanup-verified-old" => {
                run_cleanup_verified_old(&data_dir);
                return;
            }
            "--install" => match install::install_current_exe() {
                Ok(msg) => {
                    println!("{msg}");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Install failed: {e}");
                    std::process::exit(1);
                }
            },
            "--uninstall" => match install::uninstall_app() {
                Ok(msg) => {
                    println!("{msg}");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Uninstall failed: {e}");
                    std::process::exit(1);
                }
            },
            "--data-dir" => {
                if let Some(val) = args.get(i + 1) {
                    data_dir = PathBuf::from(val);
                    i += 1;
                }
            }
            "--mock-device" => {
                if let Some(val) = args.get(i + 1) {
                    mock_device_dir = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            "--pc-source" => {
                if let Some(val) = args.get(i + 1) {
                    initial_pc_source = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            "--tab" => {
                if let Some(val) = args.get(i + 1) {
                    initial_tab = match val.to_ascii_lowercase().as_str() {
                        "wifi" | "files" => Tab::WifiFiles,
                        "organize" | "pc" => Tab::OrganizePc,
                        "activity" => Tab::Activity,
                        "settings" => Tab::Settings,
                        _ => Tab::UsbSync,
                    };
                    i += 1;
                }
            }
            "--start-wifi" => {
                auto_start_wifi = true;
            }
            _ => {}
        }
        i += 1;
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("JustMoveIt")
            .with_inner_size([900.0, 720.0])
            .with_min_inner_size([760.0, 580.0])
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    let _ = eframe::run_native(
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
    );
}

fn run_diagnose(data_dir: &std::path::Path) {
    use chrono::{Datelike, Local, Utc};
    use justmoveit::config::AppConfig;
    use justmoveit::device::DeviceBackend;
    use justmoveit::manifest::SyncManifest;
    use std::collections::BTreeMap;

    let cfg = AppConfig::load(data_dir);
    let manifest = SyncManifest::load(data_dir);
    println!("Config: mode={:?} filter={:?} dest={}", cfg.mode, cfg.age_filter, cfg.destination_dir.display());
    println!("Manifest total entries: {}", manifest.total_synced_items());

    #[cfg(windows)]
    {
        let mut wpd = match justmoveit::device::wpd::WpdBackend::new() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("WPD init failed: {e}");
                return;
            }
        };
        let devs = match wpd.list_devices() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("list_devices failed: {e}");
                return;
            }
        };
        println!("Connected WPD devices: {}", devs.len());
        for d in &devs {
            println!("  - {} (apple={}, id={})", d.name, d.is_apple, d.id);
        }
        let Some(dev) = devs.first() else {
            return;
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let (info, items) = match wpd.scan_device(&dev.id, &cancel, &mut |_| {}) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("scan_device failed: {e}");
                return;
            }
        };
        println!("Scanned {} total items (state={:?})", items.len(), info.state);

        let now = Utc::now();
        let cutoff = now - chrono::Duration::days(90);
        let mut by_month: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new(); // (total, in_manifest, older_than_90d)
        let mut folder_mismatch_samples = Vec::new();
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
                    let dest_ok = ent.map(|x| std::path::Path::new(&x.dest_path).exists()).unwrap_or(false);
                    if d_flag { older_del_true += 1; } else { older_del_false += 1; }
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
            } else {
                // Check if DCIM folder name looks like an older month (e.g. 202504__) while date is newer!
                let folder_tail = item.relative_folder.rsplit('/').next().unwrap_or("");
                if folder_tail.len() >= 6 && folder_tail[..6].chars().all(|c| c.is_ascii_digit()) {
                    let fy: i32 = folder_tail[..4].parse().unwrap_or(9999);
                    let fm: u32 = folder_tail[4..6].parse().unwrap_or(12);
                    if (fy, fm) < (2026, 9) && folder_mismatch_samples.len() < 20 {
                        folder_mismatch_samples.push(format!(
                            "  {} | folder={} | wpd_date={} | size={} | in_manifest={}",
                            item.name,
                            item.relative_folder,
                            local_dt.format("%Y-%m-%d %H:%M"),
                            item.size,
                            in_m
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
        println!("Breakdown by WPD year-month (total / in_manifest / older_than_90d):");
        for (ym, (tot, inm, old)) in &by_month {
            println!("  {ym}: total={tot}, in_manifest={inm}, older90d={old}");
        }
        if !older_unmatched_samples.is_empty() {
            println!("Sample older-than-90d NOT in manifest:");
            for s in &older_unmatched_samples {
                println!("{s}");
            }
        }
        if !folder_mismatch_samples.is_empty() {
            println!("Sample DCIM folder < 2026-09 whose WPD date is NEWER than 90d:");
            for s in &folder_mismatch_samples {
                println!("{s}");
            }
        }
    }
}

fn run_cli_sync(data_dir: &std::path::Path) {
    use justmoveit::config::AppConfig;
    use justmoveit::device::DeviceBackend;
    use justmoveit::engine::{build_scan_result, execute_transfer};
    use justmoveit::manifest::SyncManifest;
    use justmoveit::model::format_bytes;
    use std::sync::atomic::AtomicBool;

    let cfg = AppConfig::load(data_dir);
    let mut manifest = SyncManifest::load(data_dir);

    #[cfg(windows)]
    {
        let mut wpd = match justmoveit::device::wpd::WpdBackend::new() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("WPD init failed: {e}");
                std::process::exit(1);
            }
        };
        let devs = match wpd.list_devices() {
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
        let (dev, items) = match wpd.scan_device(&devs[0].id, &scan_cancel, &mut |_| {}) {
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
            &mut wpd,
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
    }
}

fn run_cleanup_verified_old(data_dir: &std::path::Path) {
    use chrono::Utc;
    use justmoveit::config::AppConfig;
    use justmoveit::device::DeviceBackend;
    use justmoveit::engine::sha256_file;
    use justmoveit::manifest::SyncManifest;
    use justmoveit::model::format_bytes;

    let _cfg = AppConfig::load(data_dir);
    let manifest = SyncManifest::load(data_dir);

    #[cfg(windows)]
    {
        let mut wpd = justmoveit::device::wpd::WpdBackend::new().expect("WPD init");
        let devs = wpd.list_devices().expect("list_devices");
        let dev = devs.first().expect("no iPhone");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let (_, items) = wpd.scan_device(&dev.id, &cancel, &mut |_| {}).expect("scan");
        let cutoff = Utc::now() - chrono::Duration::days(90);

        let old_items: Vec<_> = items.into_iter().filter(|i| i.created_at <= cutoff).collect();
        println!("Found {} items older than 90 days still on iPhone.", old_items.len());

        // Verify ALL of them are 100% SHA-256 intact on PC first
        let mut verified_on_pc = Vec::new();
        let mut missing_on_pc = Vec::new();
        for item in &old_items {
            if let Some(ent) = manifest.find_existing(item) {
                let p = std::path::Path::new(&ent.dest_path);
                if p.exists() {
                    if let Ok((sz, sha)) = sha256_file(p) {
                        if sz == ent.size && sha == ent.sha256 {
                            verified_on_pc.push(item.clone());
                            continue;
                        }
                    }
                }
            }
            missing_on_pc.push(item.clone());
        }
        println!(
            "PC SSD SHA-256 check: {} verified intact, {} missing/unverified.",
            verified_on_pc.len(),
            missing_on_pc.len()
        );

        // Sort so ORIGINAL media (non-.AAE, non-IMG_E*/HFNAE*/WSGNE*) are deleted FIRST!
        let mut ordered = verified_on_pc.clone();
        ordered.sort_by_key(|i| {
            let upper = i.name.to_ascii_uppercase();
            if upper.ends_with(".AAE") {
                2
            } else if upper.contains("_E") || upper.starts_with("HFNAE") || upper.starts_with("WSGNE") {
                1
            } else {
                0
            }
        });

        // Probe on the first 3 items (1 original + its edit + its AAE) first to verify whether iOS actually removes it!
        if let Some(first) = ordered.first() {
            println!("Testing delete on original first: {} (id={}, size={})", first.name, first.object_id, format_bytes(first.size));
            let res = wpd.delete_item(&dev.id, &first.object_id);
            println!("  Delete result: {:?}", res);
            let (_, after_items) = wpd.scan_device(&dev.id, &cancel, &mut |_| {}).expect("rescan");
            let still_there = after_items.iter().any(|x| x.name == first.name && x.size == first.size);
            println!("  Still on iPhone after rescan? {}", still_there);
            if still_there {
                println!("iOS PTP silently ignored DeleteObject for this edited asset even though it returned Ok(()).");
                return;
            }
        }

        // If original-first actually worked, delete the rest!
        let mut ok_cnt = 1usize;
        let mut err_cnt = 0usize;
        for item in ordered.iter().skip(1) {
            match wpd.delete_item(&dev.id, &item.object_id) {
                Ok(()) => ok_cnt += 1,
                Err(_) => err_cnt += 1,
            }
        }
        let (_, final_items) = wpd.scan_device(&dev.id, &cancel, &mut |_| {}).expect("final rescan");
        let remaining_old = final_items.iter().filter(|i| i.created_at <= cutoff).count();
        println!("Cleanup done: delete_ok={ok_cnt}, delete_err={err_cnt}, remaining_older_90d={remaining_old}");
    }
}
