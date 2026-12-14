use justmoveit::config::AppConfig;
use justmoveit::device::mock::FolderMockBackend;
use justmoveit::device::DeviceBackend;
use justmoveit::engine::{build_scan_result, execute_transfer, sha256_file};
use justmoveit::manifest::SyncManifest;
use justmoveit::model::{DeviceState, FolderLayout, TransferMode};
use justmoveit::wifi_drop::{WifiDropServer, WifiEvent};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, bytes).unwrap();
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
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);

    let devices = backend.list_devices().unwrap();
    assert_eq!(devices.len(), 1);
    let (dev, items) = backend.scan_device(&devices[0].id).unwrap();
    let scan = build_scan_result(devices.clone(), Some(dev.clone()), items, &cfg, &manifest);
    assert_eq!(scan.new_items.len(), 4);
    assert_eq!(scan.photo_count, 1);
    assert_eq!(scan.video_count, 1);
    assert_eq!(scan.sidecar_count, 1);
    assert_eq!(scan.file_count, 1);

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

    // Originals stay on iPhone in BackupOnly mode
    assert!(phone.join("DCIM/100APPLE/IMG_0001.HEIC").exists());
    // Copied into clean type folders
    assert_eq!(
        fs::read(dest.join("Photos/IMG_0001.HEIC")).unwrap(),
        b"photo-bytes-1"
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
    let (dev2, items2) = backend.scan_device(&dev.id).unwrap();
    let scan2 = build_scan_result(devices.clone(), Some(dev2), items2, &cfg, &reloaded);
    assert_eq!(scan2.new_items.len(), 0);
    assert_eq!(scan2.already_synced_count, 4);

    // Add 1 brand new photo -> only that 1 appears
    write_bytes(&phone.join("DCIM/100APPLE/IMG_0003.JPG"), b"brand-new-jpg");
    let (dev3, items3) = backend.scan_device(&dev.id).unwrap();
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
        ..Default::default()
    };

    let mut backend =
        FolderMockBackend::new(phone.clone()).with_fail_delete(vec!["IMG_LOCKED.HEIC".into()]);
    let mut manifest = SyncManifest::load(&data);

    let devices = backend.list_devices().unwrap();
    let (dev, items) = backend.scan_device(&devices[0].id).unwrap();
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

    // Verified file was deleted from phone and exists identically on PC
    assert!(!phone.join("DCIM/100APPLE/IMG_OK.HEIC").exists());
    assert_eq!(
        fs::read(dest.join("DCIM/100APPLE/IMG_OK.HEIC")).unwrap(),
        payload_a
    );

    // Delete-refused file was STILL safely backed up on PC and remains intact on phone
    assert!(phone.join("DCIM/100APPLE/IMG_LOCKED.HEIC").exists());
    assert_eq!(
        fs::read(dest.join("DCIM/100APPLE/IMG_LOCKED.HEIC")).unwrap(),
        payload_b
    );
}

#[test]
fn collision_never_overwrites_different_content_and_dedups_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    write_bytes(&phone.join("DCIM/IMG_DUP.JPG"), b"new-iphone-photo");
    write_bytes(&phone.join("DCIM/IMG_SAME.JPG"), b"exact-same-content");

    // Pre-populate destination with a DIFFERENT IMG_DUP.JPG and an IDENTICAL IMG_SAME.JPG
    write_bytes(&dest.join("Photos/IMG_DUP.JPG"), b"older-different-photo");
    write_bytes(&dest.join("Photos/IMG_SAME.JPG"), b"exact-same-content");

    let cfg = AppConfig {
        destination_dir: dest.clone(),
        mode: TransferMode::BackupOnly,
        folder_layout: FolderLayout::ByType,
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone);
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let (dev, items) = backend.scan_device(&devices[0].id).unwrap();

    let cancel = AtomicBool::new(false);
    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});

    assert_eq!(summary.copied_count, 1);
    assert_eq!(summary.skipped_count, 1);
    assert_eq!(summary.verified_count, 2);

    // Both versions of IMG_DUP.JPG preserved
    assert_eq!(
        fs::read(dest.join("Photos/IMG_DUP.JPG")).unwrap(),
        b"older-different-photo"
    );
    assert_eq!(
        fs::read(dest.join("Photos/IMG_DUP_2.JPG")).unwrap(),
        b"new-iphone-photo"
    );
    // Identical file was NOT duplicated to _2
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
        ..Default::default()
    };

    let mut backend = FolderMockBackend::new(phone.clone());
    let mut manifest = SyncManifest::load(&data);
    let devices = backend.list_devices().unwrap();
    let (dev, items) = backend.scan_device(&devices[0].id).unwrap();

    let cancel = AtomicBool::new(true); // cancel immediately
    let summary = execute_transfer(&mut backend, &dev, &items, &cfg, &mut manifest, &cancel, |_| {});

    assert!(summary.cancelled);
    assert_eq!(summary.deleted_count, 0);
    assert!(phone.join("DCIM/BIG.MOV").exists());

    // Ensure zero leftover .jmi-part files
    if dest.exists() {
        for entry in fs::read_dir(&dest).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(!name.ends_with(".jmi-part"));
        }
    }
}

#[test]
fn locked_iphone_surfaces_clear_guidance() {
    let tmp = tempfile::tempdir().unwrap();
    let phone = tmp.path().join("iphone");
    fs::create_dir_all(&phone).unwrap();

    let mut backend = FolderMockBackend::new(phone).with_locked(true);
    let devices = backend.list_devices().unwrap();
    let (dev, items) = backend.scan_device(&devices[0].id).unwrap();
    assert_eq!(dev.state, DeviceState::LockedOrUntrusted);
    assert!(items.is_empty());

    let cfg = AppConfig::default();
    let manifest = SyncManifest::load(tmp.path());
    let scan = build_scan_result(devices, Some(dev), items, &cfg, &manifest);
    assert!(scan.warning.unwrap().contains("Unlock your iPhone"));
}

#[test]
fn wifi_drop_server_auth_and_safe_upload_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("backup");
    let data = tmp.path().join("appdata");

    let mut srv = WifiDropServer::start_on_addr(
        "127.0.0.1",
        Some(0),
        dest.clone(),
        data.clone(),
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

    // 1. Wrong PIN gets 401
    let bad_auth = send_http(
        b"POST /auth HTTP/1.1\r\nHost: localhost\r\nContent-Length: 6\r\n\r\n000000",
    );
    assert!(bad_auth.starts_with("HTTP/1.1 401"));

    // 2. Upload without token gets 401
    let unauthed = send_http(
        b"POST /upload HTTP/1.1\r\nHost: localhost\r\nX-Filename: a.txt\r\nContent-Length: 3\r\n\r\nabc",
    );
    assert!(unauthed.starts_with("HTTP/1.1 401"));

    // 3. Correct PIN returns token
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

    // 4. Valid upload with traversal filename is sanitized and saved safely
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

    // Verify event received & file exists inside dest/iPhone Files/YYYY-MM/Report Final.pdf
    let evt = srv.rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match evt {
        WifiEvent::FileReceived(rf) => {
            assert_eq!(rf.name, "Report Final.pdf");
            assert_eq!(rf.size, body.len() as u64);
            assert!(rf.saved_path.starts_with(dest.join("iPhone Files")));
            assert_eq!(fs::read(&rf.saved_path).unwrap(), body);
            let (_, hash) = sha256_file(&rf.saved_path).unwrap();
            assert_eq!(hash.len(), 64);
        }
        WifiEvent::Error(e) => panic!("unexpected wifi error: {e}"),
    }

    // 5. Second upload with same filename gets collision-safe _2 name
    let upload_resp2 = send_http(&raw);
    assert!(upload_resp2.starts_with("HTTP/1.1 200"));
    let evt2 = srv.rx.recv_timeout(Duration::from_secs(2)).unwrap();
    match evt2 {
        WifiEvent::FileReceived(rf) => {
            assert_eq!(rf.name, "Report Final_2.pdf");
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
    let devices = wpd.list_devices().expect("WPD device enumeration should succeed");
    // May be 0 if no phone plugged in during test, or >=1 if plugged in; either way must not crash
    for dev in devices {
        assert!(!dev.id.is_empty());
    }
}
