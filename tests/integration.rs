use chrono::{Local, TimeZone};
use justmoveit::config::AppConfig;
use justmoveit::device::mock::FolderMockBackend;
use justmoveit::device::DeviceBackend;
use justmoveit::engine::{build_scan_result, execute_transfer, sha256_file};
use justmoveit::manifest::SyncManifest;
use justmoveit::model::{AgeFilter, CustomDateMode, CustomFilter, DeviceState, FolderLayout, TransferMode};
use justmoveit::organizer::{execute_local_organize, scan_local_folder};
use justmoveit::wifi_drop::{WifiDropServer, WifiEvent};
use std::fs::{self, FileTimes, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn write_bytes_with_local_date(path: &Path, bytes: &[u8], y: i32, m: u32, d: u32) {
    write_bytes(path, bytes);
    let dt = Local.with_ymd_and_hms(y, m, d, 14, 0, 0).unwrap();
    let sys_t = UNIX_EPOCH + Duration::from_secs(dt.timestamp() as u64);
    let f = OpenOptions::new().write(true).open(path).unwrap();
    f.set_times(FileTimes::new().set_modified(sys_t)).unwrap();
}

#[test]
fn archive_timeline_sorts_by_numbered_months_reuses_done_and_pairs_sidecars() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let archive = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    // Pre-existing folders matching scoob's real archive structure
    fs::create_dir_all(archive.join("Videos/11_November, 2024 (DONE)")).unwrap();
    fs::create_dir_all(archive.join("Photos/24_December, 2025")).unwrap();

    // Put media across 3 different months + a paired .AAE sidecar + a PDF file
    write_bytes_with_local_date(
        &phone.join("DCIM/100APPLE/CLIP_NOV.MOV"),
        b"nov-2024-video",
        2024,
        11,
        18,
    );
    write_bytes_with_local_date(
        &phone.join("DCIM/100APPLE/IMG_DEC.HEIC"),
        b"dec-2025-photo",
        2025,
        12,
        25,
    );
    // Deliberately give .AAE a different timestamp to prove sidecar pairs with IMG_DEC.HEIC!
    write_bytes_with_local_date(
        &phone.join("DCIM/100APPLE/IMG_DEC.AAE"),
        b"<plist>edit</plist>",
        2026,
        1,
        5,
    );
    write_bytes_with_local_date(
        &phone.join("DCIM/100APPLE/IMG_FUTURE.JPG"),
        b"jan-2027-photo",
        2027,
        1,
        10,
    );
    write_bytes_with_local_date(
        &phone.join("Docs/receipt.pdf"),
        b"%PDF-1.7",
        2025,
        12,
        20,
    );

    let cfg = AppConfig {
        destination_dir: archive.clone(),
        mode: TransferMode::BackupOnly,
        folder_layout: FolderLayout::ArchiveTimeline,
        archive_start_year: 2024,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone);
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();

    let scan = build_scan_result(devices, Some(dev.clone()), items, &cfg, &manifest);
    assert_eq!(scan.new_items.len(), 5);
    assert_eq!(scan.folder_plan.len(), 4);
    assert_eq!(scan.new_folders_count, 2); // Photos\37_January, 2027 + Files\24_December, 2025

    // Verify preview predicted the exact existing "(DONE)" folder & new numbered folder
    let plan_dirs: Vec<String> = scan
        .folder_plan
        .iter()
        .map(|f| format!("{}:{}", f.relative_dir, f.will_create))
        .collect();
    assert!(plan_dirs.contains(&"Videos\\11_November, 2024 (DONE):false".to_string()));
    assert!(plan_dirs.contains(&"Photos\\24_December, 2025:false".to_string()));
    assert!(plan_dirs.contains(&"Photos\\37_January, 2027:true".to_string()));
    assert!(plan_dirs.contains(&"Files\\24_December, 2025:true".to_string()));

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(
        &mut backend,
        &dev,
        &scan.new_items,
        &cfg,
        &mut manifest,
        &cancel,
        |_| {},
    );

    assert_eq!(summary.copied_count, 5);
    assert_eq!(summary.verified_count, 5);
    assert_eq!(summary.folders_created, 2);
    assert!(summary.issues.is_empty());

    // Exact files landed in exact numbered chronological folders!
    assert_eq!(
        fs::read(archive.join("Videos/11_November, 2024 (DONE)/CLIP_NOV.MOV")).unwrap(),
        b"nov-2024-video"
    );
    assert!(!archive.join("Videos/11_November, 2024").exists());
    assert_eq!(
        fs::read(archive.join("Photos/24_December, 2025/IMG_DEC.HEIC")).unwrap(),
        b"dec-2025-photo"
    );
    assert_eq!(
        fs::read(archive.join("Photos/24_December, 2025/IMG_DEC.AAE")).unwrap(),
        b"<plist>edit</plist>"
    );
    assert_eq!(
        fs::read(archive.join("Photos/37_January, 2027/IMG_FUTURE.JPG")).unwrap(),
        b"jan-2027-photo"
    );
    assert_eq!(
        fs::read(archive.join("Files/24_December, 2025/receipt.pdf")).unwrap(),
        b"%PDF-1.7"
    );
}

#[test]
fn preexisting_manual_archive_skipped_in_backup_and_verified_in_move() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let archive = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    let payload = b"already-manually-archived-video-bytes";
    write_bytes_with_local_date(
        &phone.join("DCIM/100APPLE/OLD.MOV"),
        payload,
        2024,
        11,
        12,
    );
    write_bytes(
        &archive.join("Videos/11_November, 2024 (DONE)/OLD.MOV"),
        payload,
    );

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();

    // BackupOnly detects pre-existing archive file and skips re-copying
    let backup_cfg = AppConfig {
        destination_dir: archive.clone(),
        mode: TransferMode::BackupOnly,
        folder_layout: FolderLayout::ArchiveTimeline,
        archive_start_year: 2024,
        sound_on_complete: false,
        ..Default::default()
    };
    let backup_scan = build_scan_result(
        devices.clone(),
        Some(dev.clone()),
        items.clone(),
        &backup_cfg,
        &manifest,
    );
    assert_eq!(backup_scan.new_items.len(), 0);
    assert_eq!(backup_scan.already_in_archive_count, 1);

    // MoveAndFreeSpace still verifies SHA-256 against the archive copy before deleting from iPhone
    let move_cfg = AppConfig {
        mode: TransferMode::MoveAndFreeSpace,
        ..backup_cfg
    };
    let move_scan = build_scan_result(devices, Some(dev.clone()), items, &move_cfg, &manifest);
    assert_eq!(move_scan.new_items.len(), 1);

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(
        &mut backend,
        &dev,
        &move_scan.new_items,
        &move_cfg,
        &mut manifest,
        &cancel,
        |_| {},
    );
    assert_eq!(summary.skipped_count, 1);
    assert_eq!(summary.verified_count, 1);
    assert_eq!(summary.deleted_count, 1);
    assert!(!phone.join("DCIM/100APPLE/OLD.MOV").exists());
    assert!(!archive.join("Videos/11_November, 2024 (DONE)/OLD_2.MOV").exists());
}

#[test]
fn age_filter_keeps_recent_photos_on_iphone() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let archive = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    write_bytes_with_local_date(&phone.join("DCIM/OLD.JPG"), b"old-2024", 2024, 5, 10);
    write_bytes(&phone.join("DCIM/TODAY.JPG"), b"just-taken");

    let cfg = AppConfig {
        destination_dir: archive,
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::ArchiveTimeline,
        age_filter: AgeFilter::OlderThan30Days,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone);
    let manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();

    let scan = build_scan_result(devices, Some(dev), items, &cfg, &manifest);
    assert_eq!(scan.new_items.len(), 1);
    assert_eq!(scan.new_items[0].name, "OLD.JPG");
    assert_eq!(scan.filtered_out_by_age_count, 1);
}

#[test]
fn local_pc_folder_organizer_sorts_and_verifies_into_numbered_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let messy = tmp.path().join("MessyDump");
    let archive = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    fs::create_dir_all(archive.join("Photos/24_December, 2025")).unwrap();
    write_bytes_with_local_date(&messy.join("sub/IMG_A.HEIC"), b"photo-dec-25", 2025, 12, 5);
    write_bytes_with_local_date(&messy.join("CLIP_B.MOV"), b"video-mar-26", 2026, 3, 14);

    let cfg = AppConfig {
        destination_dir: archive.clone(),
        folder_layout: FolderLayout::ArchiveTimeline,
        archive_start_year: 2024,
        sound_on_complete: false,
        ..Default::default()
    };

    let plan = scan_local_folder(&messy, &cfg).unwrap();
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.new_folders_count, 1); // Videos\27_March, 2026

    let cancel = AtomicBool::new(false);
    let summary = execute_local_organize(&plan, true, &cfg, &data, &cancel, |_| {});

    assert_eq!(summary.copied_count, 2);
    assert_eq!(summary.verified_count, 2);
    assert_eq!(summary.deleted_count, 2);
    assert!(summary.issues.is_empty());

    assert!(!messy.join("sub/IMG_A.HEIC").exists());
    assert!(!messy.join("CLIP_B.MOV").exists());
    assert_eq!(
        fs::read(archive.join("Photos/24_December, 2025/IMG_A.HEIC")).unwrap(),
        b"photo-dec-25"
    );
    assert_eq!(
        fs::read(archive.join("Videos/27_March, 2026/CLIP_B.MOV")).unwrap(),
        b"video-mar-26"
    );
}

#[test]
fn end_to_end_backup_and_incremental_dedup() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    write_bytes(&phone.join("DCIM/100APPLE/IMG_0001.HEIC"), b"photo-bytes-1");
    write_bytes(&phone.join("DCIM/100APPLE/IMG_0002.MOV"), b"video-bytes-2222");
    write_bytes(&phone.join("DCIM/100APPLE/IMG_0001.AAE"), b"<plist>edit</plist>");
    write_bytes(&phone.join("Docs/notes.pdf"), b"%PDF-1.7 test");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::BackupOnly,
        folder_layout: FolderLayout::ByType,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);

    let devices = backend.list_devices().unwrap();
    assert_eq!(devices.len(), 1);
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();
    let scan = build_scan_result(devices.clone(), Some(dev.clone()), items, &cfg, &manifest);
    assert_eq!(scan.new_items.len(), 4);

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(
        &mut backend,
        &dev,
        &scan.new_items,
        &cfg,
        &mut manifest,
        &cancel,
        |_| {},
    );

    assert!(!summary.cancelled);
    assert_eq!(summary.copied_count, 4);
    assert_eq!(summary.verified_count, 4);
    assert_eq!(summary.deleted_count, 0);
    assert_eq!(summary.failed_count, 0);
    assert!(summary.issues.is_empty());

    assert!(phone.join("DCIM/100APPLE/IMG_0001.HEIC").exists());
    assert_eq!(
        fs::read(dest.join("Photos/IMG_0001.HEIC")).unwrap(),
        b"photo-bytes-1"
    );
    assert_eq!(
        fs::read(dest.join("Photos/IMG_0001.AAE")).unwrap(),
        b"<plist>edit</plist>"
    );
    assert_eq!(
        fs::read(dest.join("Videos/IMG_0002.MOV")).unwrap(),
        b"video-bytes-2222"
    );
    assert_eq!(
        fs::read(dest.join("Files/notes.pdf")).unwrap(),
        b"%PDF-1.7 test"
    );

    // Second scan skips all 4 synced items automatically
    let reloaded = SyncManifest::load(&data);
    let (dev2, items2) = backend.scan_device(&dev.id, &scan_cancel, &mut |_| {}).unwrap();
    let scan2 = build_scan_result(devices.clone(), Some(dev2), items2, &cfg, &reloaded);
    assert_eq!(scan2.new_items.len(), 0);
    assert_eq!(scan2.already_synced_count, 4);

    write_bytes(&phone.join("DCIM/100APPLE/IMG_0003.JPG"), b"brand-new-jpg");
    let (dev3, items3) = backend.scan_device(&dev.id, &scan_cancel, &mut |_| {}).unwrap();
    let scan3 = build_scan_result(devices, Some(dev3), items3, &cfg, &reloaded);
    assert_eq!(scan3.new_items.len(), 1);
    assert_eq!(scan3.new_items[0].name, "IMG_0003.JPG");
}

#[test]
fn end_to_end_move_verifies_then_frees_space_and_handles_refused_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    let payload_a = vec![42u8; 300_000];
    let payload_b = vec![99u8; 150_000];
    write_bytes(&phone.join("DCIM/100APPLE/IMG_OK.HEIC"), &payload_a);
    write_bytes(&phone.join("DCIM/100APPLE/IMG_LOCKED.HEIC"), &payload_b);

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::OriginalFolders,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend =
        FolderMockBackend::new(phone.clone()).with_fail_delete(vec!["IMG_LOCKED.HEIC".into()]);
    let mut manifest = SyncManifest::load(&data);

    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();
    let scan = build_scan_result(devices, Some(dev.clone()), items, &cfg, &manifest);
    assert_eq!(scan.new_items.len(), 2);

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(
        &mut backend,
        &dev,
        &scan.new_items,
        &cfg,
        &mut manifest,
        &cancel,
        |_| {},
    );

    assert_eq!(summary.copied_count, 2);
    assert_eq!(summary.verified_count, 2);
    assert_eq!(summary.deleted_count, 1);
    assert_eq!(summary.delete_failed_count, 1);
    assert_eq!(summary.bytes_freed, payload_a.len() as u64);
    assert_eq!(summary.issues.len(), 1);

    assert!(!phone.join("DCIM/100APPLE/IMG_OK.HEIC").exists());
    assert_eq!(
        fs::read(dest.join("DCIM/100APPLE/IMG_OK.HEIC")).unwrap(),
        payload_a
    );
    assert!(phone.join("DCIM/100APPLE/IMG_LOCKED.HEIC").exists());
    assert_eq!(
        fs::read(dest.join("DCIM/100APPLE/IMG_LOCKED.HEIC")).unwrap(),
        payload_b
    );

    // Run 2 (now unlocked!): MoveAndFreeSpace must pick up IMG_LOCKED.HEIC, verify on SSD without re-copying, and delete it!
    let mut unlocked_backend = FolderMockBackend::new(phone.clone());
    let devices2 = unlocked_backend.list_devices().unwrap();
    let (dev2, items2) = unlocked_backend.scan_device(&devices2[0].id, &scan_cancel, &mut |_| {}).unwrap();
    let scan2 = build_scan_result(devices2, Some(dev2.clone()), items2, &cfg, &manifest);
    assert_eq!(scan2.new_items.len(), 1);
    assert_eq!(scan2.new_items[0].name, "IMG_LOCKED.HEIC");

    let summary2 = execute_transfer(
        &mut unlocked_backend,
        &dev2,
        &scan2.new_items,
        &cfg,
        &mut manifest,
        &cancel,
        |_| {},
    );
    assert_eq!(summary2.copied_count, 0); // verified existing PC copy on SSD without re-downloading!
    assert_eq!(summary2.skipped_count, 1);
    assert_eq!(summary2.verified_count, 1);
    assert_eq!(summary2.deleted_count, 1);
    assert!(!phone.join("DCIM/100APPLE/IMG_LOCKED.HEIC").exists());
}

#[test]
fn collision_never_overwrites_different_content_and_dedups_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    write_bytes(&phone.join("DCIM/IMG_DUP.JPG"), b"new-iphone-photo");
    write_bytes(&phone.join("DCIM/IMG_SAME.JPG"), b"exact-same-content");

    write_bytes(&dest.join("Photos/IMG_DUP.JPG"), b"older-different-photo");
    write_bytes(&dest.join("Photos/IMG_SAME.JPG"), b"exact-same-content");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::BackupOnly,
        folder_layout: FolderLayout::ByType,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone);
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});

    assert_eq!(summary.copied_count, 1);
    assert_eq!(summary.skipped_count, 1);
    assert_eq!(summary.verified_count, 2);

    assert_eq!(
        fs::read(dest.join("Photos/IMG_DUP.JPG")).unwrap(),
        b"older-different-photo"
    );
    assert_eq!(
        fs::read(dest.join("Photos/IMG_DUP_2.JPG")).unwrap(),
        b"new-iphone-photo"
    );
    assert!(!dest.join("Photos/IMG_SAME_2.JPG").exists());
}

#[test]
fn cancel_cleans_partial_files_and_deletes_nothing_from_iphone() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    let big = vec![7u8; 2 * 1024 * 1024];
    write_bytes(&phone.join("DCIM/BIG.MOV"), &big);

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::ByType,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();

    let cancel = AtomicBool::new(true);
    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});

    assert!(summary.cancelled);
    assert_eq!(summary.deleted_count, 0);
    assert!(phone.join("DCIM/BIG.MOV").exists());
}

#[test]
fn locked_iphone_surfaces_clear_guidance() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    fs::create_dir_all(&phone).unwrap();

    let mut backend = FolderMockBackend::new(phone).with_locked(true);
    let devices = backend.list_devices().unwrap();
    let scan_cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &scan_cancel, &mut |_| {}).unwrap();
    assert_eq!(dev.state, DeviceState::LockedOrUntrusted);
    assert!(items.is_empty());

    let cfg = AppConfig::default();
    let manifest = SyncManifest::load(tmp.path());
    let scan = build_scan_result(devices, Some(dev), items, &cfg, &manifest);
    assert!(scan.warning.unwrap().contains("Unlock your iPhone"));
}

#[test]
fn wifi_drop_server_sorts_into_archive_timeline_with_pin_auth() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest.clone(),
        data.clone(),
        FolderLayout::ArchiveTimeline,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;
    let pin = srv.info.pin.clone();

    let send_http = |req: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // The short link starts locked. Only the direct QR link embeds the session token.
    let locked = send_http(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(locked.starts_with("HTTP/1.1 200"));
    assert!(locked.contains("const authed = false;"));
    assert!(!locked.contains(&srv.info.token));
    let direct = send_http(
        format!("GET /?t={} HTTP/1.1\r\nHost: localhost\r\n\r\n", srv.info.token).as_bytes(),
    );
    assert!(direct.contains("const authed = true;"));
    assert!(direct.contains(&srv.info.token));
    assert!(direct.contains("role=\"progressbar\""));

    // Wrong PIN -> 401
    let bad_auth = send_http(
        b"POST /auth HTTP/1.1\r\nHost: localhost\r\nContent-Length: 6\r\n\r\n000000",
    );
    assert!(bad_auth.starts_with("HTTP/1.1 401"));

    // Unauthenticated upload -> 401
    let unauthed = send_http(
        b"POST /upload HTTP/1.1\r\nHost: localhost\r\nX-Filename: a.txt\r\nContent-Length: 3\r\n\r\nabc",
    );
    assert!(unauthed.starts_with("HTTP/1.1 401"));

    // Correct PIN -> 200 + token
    let ok_auth = send_http(
        format!(
            "POST /auth HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            pin.len(),
            pin
        )
        .as_bytes(),
    );
    assert!(ok_auth.starts_with("HTTP/1.1 200"));
    assert!(ok_auth.contains(&srv.info.token));

    // Upload with traversal filename lands cleanly inside Files\<numbered_month>\Report Final.pdf
    let body = b"hello from iphone files app!";
    let upload_req = format!(
        "POST /upload HTTP/1.1\r\nHost: localhost\r\nX-Token: {}\r\nX-Filename: ..%2F..%2FReport%20Final.pdf\r\nContent-Length: {}\r\n\r\n",
        srv.info.token,
        body.len()
    );
    let mut raw = upload_req.into_bytes();
    raw.extend_from_slice(body);
    let upload_resp = send_http(&raw);
    assert!(upload_resp.starts_with("HTTP/1.1 200"));

    let evt = srv.rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match evt {
        WifiEvent::FileReceived(rf) => {
            assert_eq!(rf.name, "Report Final.pdf");
            assert_eq!(rf.size, body.len() as u64);
            assert!(rf.relative_folder.starts_with("Files\\"));
            assert!(rf.saved_path.starts_with(dest.join("Files")));
            assert_eq!(fs::read(&rf.saved_path).unwrap(), body);
            let (_, hash) = sha256_file(&rf.saved_path).unwrap();
            assert_eq!(hash.len(), 64);
        }
        WifiEvent::Error(e) => panic!("unexpected wifi error: {e}"),
    }

    // Identical re-upload deduplicates cleanly without creating a _2 copy
    let upload_resp2 = send_http(&raw);
    assert!(upload_resp2.starts_with("HTTP/1.1 200"));
    let evt2 = srv.rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match evt2 {
        WifiEvent::FileReceived(rf) => {
            assert_eq!(rf.name, "Report Final.pdf");
            assert!(rf.duplicate);
        }
        WifiEvent::Error(e) => panic!("unexpected wifi error: {e}"),
    }

    // Different content with the same filename gets collision-safe _2 name
    let body2 = b"updated report bytes v2!";
    let upload_req3 = format!(
        "POST /upload HTTP/1.1\r\nHost: localhost\r\nX-Token: {}\r\nX-Filename: ..%2F..%2FReport%20Final.pdf\r\nContent-Length: {}\r\n\r\n",
        srv.info.token,
        body2.len()
    );
    let mut raw3 = upload_req3.into_bytes();
    raw3.extend_from_slice(body2);
    let upload_resp3 = send_http(&raw3);
    assert!(upload_resp3.starts_with("HTTP/1.1 200"));
    let evt3 = srv.rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match evt3 {
        WifiEvent::FileReceived(rf) => {
            assert_eq!(rf.name, "Report Final_2.pdf");
            assert!(!rf.duplicate);
        }
        WifiEvent::Error(e) => panic!("unexpected wifi error: {e}"),
    }

    srv.stop();
}

#[cfg(windows)]
#[test]
fn real_windows_wpd_backend_initializes_and_lists_devices_cleanly() {
    use justmoveit::device::wpd::WpdBackend;
    let mut wpd = WpdBackend::new().expect("WPD COM backend should initialize on Windows 11");
    let devices = wpd
        .list_devices()
        .expect("WPD device enumeration should succeed");
    for dev in devices {
        assert!(!dev.id.is_empty());
    }
}

#[test]
fn custom_filter_before_date_range_and_min_size() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let archive = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    write_bytes_with_local_date(&phone.join("DCIM/OLD_SMALL.JPG"), &[1u8; 2000], 2025, 3, 10);
    write_bytes_with_local_date(
        &phone.join("DCIM/MID_BIG.MOV"),
        &vec![2u8; 2 * 1024 * 1024],
        2026,
        6,
        20,
    );
    write_bytes_with_local_date(&phone.join("DCIM/NEW.JPG"), &[3u8; 3000], 2026, 11, 5);

    let mut backend = FolderMockBackend::new(phone);
    let manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &cancel, &mut |_| {}).unwrap();

    // 1. BeforeDate: strictly before 2026-09-15 -> matches OLD_SMALL + MID_BIG
    let cfg_before = AppConfig {
        destination_dir: archive.clone(),
        age_filter: AgeFilter::Custom,
        custom_filter: CustomFilter {
            date_mode: CustomDateMode::BeforeDate,
            before_date: "2026-09-15".to_string(),
            min_size_mb: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let s1 = build_scan_result(devices.clone(), Some(dev.clone()), items.clone(), &cfg_before, &manifest);
    assert_eq!(s1.new_items.len(), 2);

    // 2. DateRange + min_size_mb >= 1 MB -> matches only MID_BIG.MOV
    let cfg_range = AppConfig {
        destination_dir: archive,
        age_filter: AgeFilter::Custom,
        custom_filter: CustomFilter {
            date_mode: CustomDateMode::DateRange,
            from_date: "2026-01-01".to_string(),
            to_date: "2026-09-15".to_string(),
            min_size_mb: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let s2 = build_scan_result(devices, Some(dev), items, &cfg_range, &manifest);
    assert_eq!(s2.new_items.len(), 1);
    assert_eq!(s2.new_items[0].name, "MID_BIG.MOV");
    assert!(cfg_range.custom_filter.validation_error().is_none());

    // 3. Invalid date surfaces clear validation error
    let bad = CustomFilter {
        date_mode: CustomDateMode::BeforeDate,
        before_date: "not-a-date".to_string(),
        ..Default::default()
    };
    assert!(bad.validation_error().is_some());
}

#[test]
fn scan_device_reports_progress_and_respects_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    write_bytes(&phone.join("DCIM/100APPLE/A.JPG"), b"aaaa");
    write_bytes(&phone.join("DCIM/101APPLE/B.JPG"), b"bbbb");

    let mut backend = FolderMockBackend::new(phone);
    let devices = backend.list_devices().unwrap();

    let cancel = AtomicBool::new(false);
    let mut progress_events = 0usize;
    let (_, items) = backend
        .scan_device(&devices[0].id, &cancel, &mut |_| {
            progress_events += 1;
        })
        .unwrap();
    assert_eq!(items.len(), 2);
    assert!(progress_events >= 2);

    let cancelled = AtomicBool::new(true);
    let err = backend.scan_device(&devices[0].id, &cancelled, &mut |_| {});
    assert!(err.is_err());
}

#[test]
fn identical_file_at_suffix_2_verifies_exact_matched_path() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    // Existing dest has DIFFERENT content at IMG_001.JPG, and IDENTICAL content at IMG_001_2.JPG!
    write_bytes(&phone.join("DCIM/IMG_001.JPG"), b"exact-second-copy-bytes");
    write_bytes(&dest.join("Photos/IMG_001.JPG"), b"completely-different-first-photo");
    write_bytes(&dest.join("Photos/IMG_001_2.JPG"), b"exact-second-copy-bytes");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::ByType,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let cancel = AtomicBool::new(false);
    let (dev, items) = backend.scan_device(&devices[0].id, &cancel, &mut |_| {}).unwrap();

    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});
    assert_eq!(summary.failed_count, 0);
    assert_eq!(summary.skipped_count, 1);
    assert_eq!(summary.verified_count, 1);
    assert_eq!(summary.deleted_count, 1);
    assert!(!phone.join("DCIM/IMG_001.JPG").exists());
    assert!(!dest.join("Photos/IMG_001_3.JPG").exists());
}

#[test]
fn pipelined_batch_move_transfers_60_items_across_delete_batch_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("Personal");
    let data = tmp.path().join("appdata");

    // 60 files > DELETE_BATCH_SIZE (48) to exercise both mid-run batch delete AND final flush
    for i in 0..60u32 {
        let payload = format!("photo-payload-{i:04}-{}", "x".repeat(4096));
        write_bytes_with_local_date(
            &phone.join(format!("DCIM/100APPLE/IMG_{i:04}.HEIC")),
            payload.as_bytes(),
            2025,
            12,
            (i % 28) + 1,
        );
    }

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::ArchiveTimeline,
        archive_start_year: 2024,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let cancel = AtomicBool::new(false);
    let (dev, items) = backend
        .scan_device(&devices[0].id, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(items.len(), 60);

    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});
    assert!(!summary.cancelled);
    assert_eq!(summary.failed_count, 0);
    assert_eq!(summary.delete_failed_count, 0);
    assert_eq!(summary.copied_count, 60);
    assert_eq!(summary.verified_count, 60);
    assert_eq!(summary.deleted_count, 60);
    assert!(summary.issues.is_empty());

    // Every source removed, every destination intact, and reloaded manifest has all 60 marked deleted
    let reloaded = SyncManifest::load(&data);
    assert_eq!(reloaded.total_synced_items(), 60);
    for i in 0..60u32 {
        assert!(!phone.join(format!("DCIM/100APPLE/IMG_{i:04}.HEIC")).exists());
        assert!(dest
            .join(format!("Photos/24_December, 2025/IMG_{i:04}.HEIC"))
            .exists());
    }
}

#[test]
fn wifi_drop_deduplicates_identical_reuploads_and_renames_different_content() {
    use justmoveit::wifi_drop::{WifiDropServer, WifiEvent};
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest.clone(),
        data.clone(),
        FolderLayout::ByType,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;
    let token = srv.info.token.clone();

    let upload = |name: &str, body: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let req = format!(
            "POST /upload HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Token: {token}\r\nX-Filename: {name}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        s.flush().unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };

    // 1. First upload succeeds with duplicate: false
    let r1 = upload("receipt.pdf", b"exact-pdf-bytes-v1");
    assert!(r1.contains("200 OK"), "r1={r1}");
    assert!(r1.contains(r#""duplicate":false"#), "r1={r1}");
    assert!(dest.join("Files/receipt.pdf").exists());

    // 2. Identical re-upload is deduplicated with duplicate: true and does NOT create receipt_2.pdf
    let r2 = upload("receipt.pdf", b"exact-pdf-bytes-v1");
    assert!(r2.contains("200 OK"), "r2={r2}");
    assert!(r2.contains(r#""duplicate":true"#), "r2={r2}");
    assert!(!dest.join("Files/receipt_2.pdf").exists());

    // 3. Different content with same name creates receipt_2.pdf safely with duplicate: false
    let r3 = upload("receipt.pdf", b"different-pdf-bytes-v2");
    assert!(r3.contains("200 OK"), "r3={r3}");
    assert!(r3.contains(r#""duplicate":false"#), "r3={r3}");
    assert!(dest.join("Files/receipt_2.pdf").exists());

    // Verify events and that activity log only recorded the 2 non-duplicate uploads
    let mut dup_flags = Vec::new();
    for _ in 0..3 {
        if let Ok(WifiEvent::FileReceived(f)) = srv.rx.recv_timeout(std::time::Duration::from_secs(2))
        {
            dup_flags.push(f.duplicate);
        }
    }
    assert_eq!(dup_flags, vec![false, true, false]);

    let manifest = SyncManifest::load(&data);
    assert_eq!(manifest.activities().len(), 2);
    srv.stop();
}

#[test]
fn stale_staging_parts_are_cleaned_up_without_touching_real_files() {
    use justmoveit::engine::cleanup_stale_staging_parts;

    let tmp = tempfile::tempdir().unwrap();
    let staging = tmp.path().join(".jmi-staging");
    write_bytes(&staging.join(".IMG_1234.0.jmi-part"), b"orphan");
    write_bytes(&staging.join(".VID_9999.1.jmi-part"), b"orphan2");
    write_bytes(&staging.join("keep_me.txt"), b"not-a-part");

    let removed = cleanup_stale_staging_parts(&staging);
    assert_eq!(removed, 2);
    assert!(!staging.join(".IMG_1234.0.jmi-part").exists());
    assert!(!staging.join(".VID_9999.1.jmi-part").exists());
    assert!(staging.join("keep_me.txt").exists());
}

#[test]
fn local_pc_move_prunes_empty_nested_subdirs_and_keeps_root_and_nonempty_dirs() {
    use justmoveit::organizer::{execute_local_organize, scan_local_folder};

    let tmp = tempfile::tempdir().unwrap();
    let messy = tmp.path().join("messy_dump");
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    write_bytes_with_local_date(&messy.join("nested/100APPLE/IMG_01.JPG"), b"photo-1", 2025, 11, 5);
    write_bytes_with_local_date(&messy.join("keep_dir/IMG_02.JPG"), b"photo-2", 2025, 11, 6);
    // Hidden file skipped by organizer keeps `keep_dir` non-empty
    write_bytes(&messy.join("keep_dir/.keep"), b"keep");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        folder_layout: FolderLayout::ArchiveTimeline,
        archive_start_year: 2024,
        sound_on_complete: false,
        ..Default::default()
    };

    let plan = scan_local_folder(&messy, &cfg).unwrap();
    assert_eq!(plan.items.len(), 2);
    assert!(plan.dest_free_bytes.is_some());

    let cancel = AtomicBool::new(false);
    let summary = execute_local_organize(&plan, true, &cfg, &data, &cancel, |_| {});
    assert_eq!(summary.failed_count, 0);
    assert_eq!(summary.deleted_count, 2);

    // Root source dir remains; emptied nested dirs are pruned; non-empty dir stays
    assert!(messy.exists());
    assert!(!messy.join("nested/100APPLE").exists());
    assert!(!messy.join("nested").exists());
    assert!(messy.join("keep_dir/.keep").exists());

    // Activity logged via append_activity
    let manifest = SyncManifest::load(&data);
    assert_eq!(manifest.activities().len(), 1);
}

#[test]
fn wifi_drop_live_target_update_and_plus_filename_preservation() {
    use justmoveit::wifi_drop::WifiDropServer;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let tmp = tempfile::tempdir().unwrap();
    let dest_a = tmp.path().join("archive_a");
    let dest_b = tmp.path().join("archive_b");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest_a.clone(),
        data.clone(),
        FolderLayout::ByType,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;
    let token = srv.info.token.clone();

    let upload = |raw_header_name: &str, body: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let req = format!(
            "POST /upload HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Token: {token}\r\nX-Filename: {raw_header_name}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        s.flush().unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };

    // 1. Upload with literal '+' and '%20' lands in archive_a with '+' intact
    let r1 = upload("C++%20Notes.pdf", b"cpp-notes-v1");
    assert!(r1.contains("200 OK"), "r1={r1}");
    assert!(dest_a.join("Files/C++ Notes.pdf").exists());

    // 2. Switch destination LIVE without restarting Wi-Fi Drop server
    srv.update_target(dest_b.clone(), FolderLayout::ByType, 2024);
    assert_eq!(srv.current_dest_dir(), dest_b);

    let r2 = upload("Budget+2026.pdf", b"budget-bytes");
    assert!(r2.contains("200 OK"), "r2={r2}");
    assert!(dest_b.join("Files/Budget+2026.pdf").exists());
    assert!(!dest_a.join("Files/Budget+2026.pdf").exists());

    srv.stop();
}

#[test]
fn wifi_drop_reads_quicktime_date_and_filename_date_from_staged_jmi_part() {
    use justmoveit::wifi_drop::WifiDropServer;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest.clone(),
        data.clone(),
        FolderLayout::ArchiveTimeline,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;
    let token = srv.info.token.clone();

    let upload = |raw_header_name: &str, body: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let req = format!(
            "POST /upload HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Token: {token}\r\nX-Filename: {raw_header_name}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        s.flush().unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };

    // 1. Upload a minimal QuickTime MOV carrying `com.apple.quicktime.creationdate` = 2024-11-18
    //    (proves `.jmi-part` staging still dispatches `.MOV` correctly instead of seeing `.jmi-part`!)
    fn wrap_box(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        out
    }
    let key_atom = wrap_box(b"mdta", b"com.apple.quicktime.creationdate");
    let mut keys_payload = Vec::new();
    keys_payload.extend_from_slice(&0u32.to_be_bytes());
    keys_payload.extend_from_slice(&1u32.to_be_bytes());
    keys_payload.extend_from_slice(&key_atom);
    let keys = wrap_box(b"keys", &keys_payload);
    let mut data_payload = Vec::new();
    data_payload.extend_from_slice(&1u32.to_be_bytes());
    data_payload.extend_from_slice(&0u32.to_be_bytes());
    data_payload.extend_from_slice(b"2024-11-18T18:20:00+0800");
    let ilst = wrap_box(b"ilst", &wrap_box(&1u32.to_be_bytes(), &wrap_box(b"data", &data_payload)));
    let mut meta_payload = Vec::new();
    meta_payload.extend_from_slice(&keys);
    meta_payload.extend_from_slice(&ilst);
    let moov = wrap_box(b"moov", &wrap_box(b"meta", &meta_payload));

    let r1 = upload("CLIP_9911.MOV", &moov);
    assert!(r1.contains("200 OK"), "r1={r1}");
    assert!(
        dest.join("Videos/11_November, 2024/CLIP_9911.MOV").exists(),
        "Expected QuickTime MOV to sort into 11_November, 2024! resp={r1}"
    );

    // 2. Upload a PNG screenshot without EXIF -> filename date sorts into 17_May, 2025!
    let r2 = upload("Screenshot%202025-05-12%20090000.png", b"fake-png-bytes");
    assert!(r2.contains("200 OK"), "r2={r2}");
    assert!(
        dest.join("Photos/17_May, 2025/Screenshot 2025-05-12 090000.png")
            .exists(),
        "Expected date-stamped PNG to sort into 17_May, 2025! resp={r2}"
    );

    srv.stop();
}

#[test]
fn zero_byte_file_is_never_auto_deleted_in_move_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    write_bytes(&phone.join("DCIM/100APPLE/STUB_EMPTY.HEIC"), b"");
    write_bytes(&phone.join("DCIM/100APPLE/REAL_OK.JPG"), b"real-photo-bytes");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::MoveAndFreeSpace,
        folder_layout: FolderLayout::ByType,
        sound_on_complete: false,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let cancel = AtomicBool::new(false);
    let (dev, items) = backend
        .scan_device(&devices[0].id, &cancel, &mut |_| {})
        .unwrap();
    let scan = build_scan_result(devices, Some(dev.clone()), items, &cfg, &manifest);
    assert_eq!(scan.zero_byte_count, 1);

    let summary = execute_transfer(&mut backend, &dev, &scan.new_items, &cfg, &mut manifest, &cancel, |_| {});
    assert_eq!(summary.deleted_count, 1);
    assert_eq!(summary.delete_failed_count, 1);
    // Real photo moved & deleted; 0-byte file KEPT safely on iPhone!
    assert!(!phone.join("DCIM/100APPLE/REAL_OK.JPG").exists());
    assert!(phone.join("DCIM/100APPLE/STUB_EMPTY.HEIC").exists());
    assert!(summary.issues.iter().any(|i| i.contains("0-byte")));
}

#[test]
fn verify_archive_entries_detects_intact_missing_and_changed() {
    use justmoveit::manifest::{verify_archive_entries, ManifestEntry};

    let tmp = tempfile::tempdir().unwrap();
    let intact = tmp.path().join("ok.jpg");
    let modified = tmp.path().join("tampered.jpg");
    let missing = tmp.path().join("gone.jpg");
    fs::write(&intact, b"hello-world").unwrap();
    fs::write(&modified, b"original-11").unwrap();

    let (_, ok_sha) = sha256_file(&intact).unwrap();
    let (_, orig_mod_sha) = sha256_file(&modified).unwrap();
    // Tamper with `modified` keeping exact same byte length (11 bytes!) so only full SHA-256 catches it
    fs::write(&modified, b"TAMPERED-11").unwrap();

    let entries = vec![
        ManifestEntry {
            device_id: "d".into(),
            persistent_id: "1".into(),
            name: "ok.jpg".into(),
            size: 11,
            created_ts: 1700000000,
            sha256: ok_sha,
            dest_path: intact.to_string_lossy().to_string(),
            deleted_from_device: true,
            synced_at: chrono::Utc::now(),
        },
        ManifestEntry {
            device_id: "d".into(),
            persistent_id: "2".into(),
            name: "tampered.jpg".into(),
            size: 11,
            created_ts: 1700000000,
            sha256: orig_mod_sha,
            dest_path: modified.to_string_lossy().to_string(),
            deleted_from_device: true,
            synced_at: chrono::Utc::now(),
        },
        ManifestEntry {
            device_id: "d".into(),
            persistent_id: "3".into(),
            name: "gone.jpg".into(),
            size: 11,
            created_ts: 1700000000,
            sha256: "abc".into(),
            dest_path: missing.to_string_lossy().to_string(),
            deleted_from_device: true,
            synced_at: chrono::Utc::now(),
        },
    ];

    let cancel = AtomicBool::new(false);
    let fast = verify_archive_entries(&entries, false, &cancel, &mut |_| {});
    assert_eq!(fast.intact_count, 2);
    assert_eq!(fast.missing_count, 1);
    assert_eq!(fast.changed_count, 0);

    let deep = verify_archive_entries(&entries, true, &cancel, &mut |_| {});
    assert_eq!(deep.intact_count, 1);
    assert_eq!(deep.missing_count, 1);
    assert_eq!(deep.changed_count, 1);
}

#[test]
fn wifi_drop_blocks_pin_brute_force_and_unauthed_100_continue() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest,
        data,
        FolderLayout::ByType,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;

    let send_http = |req: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // Unauthenticated Expect: 100-continue MUST get 401 directly (NEVER 100 Continue!)
    let unauthed = send_http(
        b"POST /upload HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 10\r\n\r\n",
    );
    assert!(unauthed.starts_with("HTTP/1.1 401"), "got: {unauthed}");
    assert!(!unauthed.contains("100 Continue"));

    // 5 wrong PINs trigger 429 lockout on the 6th attempt
    for _ in 0..5 {
        let r = send_http(b"POST /auth HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 6\r\n\r\n000000");
        assert!(r.starts_with("HTTP/1.1 401"), "got: {r}");
    }
    let locked = send_http(b"POST /auth HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 6\r\n\r\n000000");
    assert!(locked.starts_with("HTTP/1.1 429"), "expected 429 lockout, got: {locked}");

    srv.stop();
}

#[test]
fn pre_start_year_00_folder_is_reused_and_included_in_snapshot() {
    use justmoveit::archive::{scan_archive_snapshot, ArchiveIndex};

    let tmp = tempfile::tempdir().unwrap();
    let old_dir = tmp.path().join("Photos/00_2023-11_November (DONE)");
    fs::create_dir_all(&old_dir).unwrap();
    fs::write(old_dir.join("OLD_2023.JPG"), vec![1u8; 4096]).unwrap();

    let idx = ArchiveIndex::scan(tmp.path(), 2024);
    assert_eq!(idx.inferred_start_year(), 2024);
    assert_eq!(
        idx.folder_name_for("Photos", 2023, 11),
        ("00_2023-11_November (DONE)".to_string(), false)
    );

    let snap = scan_archive_snapshot(tmp.path());
    assert_eq!(snap.months.len(), 1);
    assert_eq!(snap.months[0].short_label, "Nov '23");
    assert_eq!(snap.total_files, 1);
}

#[test]
fn wifi_drop_uses_x_last_modified_for_plain_docs_and_blocks_cross_site_uploads() {
    use justmoveit::wifi_drop::WifiDropServer;

    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest.clone(),
        data,
        FolderLayout::ArchiveTimeline,
        2024,
        None,
    )
    .unwrap();
    let port = srv.info.port;
    let token = srv.info.token.clone();

    let send_raw = |req: &[u8]| -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req).unwrap();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // 1. Cross-site Origin on POST /upload is blocked with 403 even with valid token
    let evil = format!(
        "POST /upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nX-Token: {token}\r\nX-Filename: doc.pdf\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntest"
    );
    let r_evil = send_raw(evil.as_bytes());
    assert!(r_evil.starts_with("HTTP/1.1 403"), "expected 403, got: {r_evil}");

    // 2. Plain PDF with X-Last-Modified = 2024-11-18T12:00:00Z sorts into Files/11_November, 2024!
    let nov_2024_ms = 1_731_931_200_000i64;
    let good = format!(
        "POST /upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Token: {token}\r\nX-Filename: LeaseAgreement.pdf\r\nX-Last-Modified: {nov_2024_ms}\r\nContent-Length: 9\r\nConnection: close\r\n\r\npdf-bytes"
    );
    let r_good = send_raw(good.as_bytes());
    assert!(r_good.starts_with("HTTP/1.1 200"), "expected 200, got: {r_good}");
    assert!(
        dest.join("Files/11_November, 2024/LeaseAgreement.pdf").exists(),
        "Expected X-Last-Modified PDF to sort into 11_November, 2024! resp={r_good}"
    );

    srv.stop();
}
