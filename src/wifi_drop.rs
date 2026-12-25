use crate::archive::{extract_media_date_for_name, ArchiveIndex};
use crate::engine::{resolve_unique_or_identical, DestResolution};
use crate::manifest::SyncManifest;
use crate::model::{sanitize_filename, ActivityRecord, FolderLayout, MediaKind};
use chrono::{Datelike, Local, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, FileTimes};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct WifiDropTarget {
    pub dest_dir: PathBuf,
    pub layout: FolderLayout,
    pub archive_start_year: i32,
}

#[derive(Debug, Clone)]
pub struct WifiDropInfo {
    pub url: String,
    pub short_url: String,
    pub pin: String,
    pub token: String,
    pub port: u16,
    pub lan_ip_detected: bool,
}

#[derive(Debug, Clone)]
pub struct ReceivedFile {
    pub name: String,
    pub size: u64,
    pub saved_path: PathBuf,
    pub relative_folder: String,
    pub received_at: chrono::DateTime<Utc>,
    pub duplicate: bool,
}

pub enum WifiEvent {
    FileReceived(ReceivedFile),
    Error(String),
}

pub struct WifiDropServer {
    pub info: WifiDropInfo,
    pub rx: Receiver<WifiEvent>,
    target: Arc<RwLock<WifiDropTarget>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WifiDropServer {
    pub fn update_target(&self, dest_dir: PathBuf, layout: FolderLayout, archive_start_year: i32) {
        if let Ok(mut guard) = self.target.write() {
            guard.dest_dir = dest_dir;
            guard.layout = layout;
            guard.archive_start_year = archive_start_year;
        }
    }

    pub fn current_dest_dir(&self) -> PathBuf {
        self.target
            .read()
            .map(|g| g.dest_dir.clone())
            .unwrap_or_default()
    }
    pub fn start(
        dest_dir: PathBuf,
        data_dir: PathBuf,
        layout: FolderLayout,
        archive_start_year: i32,
        repaint_ctx: Option<egui::Context>,
    ) -> Result<Self, String> {
        Self::start_on_addr(
            "0.0.0.0",
            None,
            dest_dir,
            data_dir,
            layout,
            archive_start_year,
            repaint_ctx,
        )
    }

    pub fn start_on_addr(
        bind_ip: &str,
        preferred_port: Option<u16>,
        dest_dir: PathBuf,
        data_dir: PathBuf,
        layout: FolderLayout,
        archive_start_year: i32,
        repaint_ctx: Option<egui::Context>,
    ) -> Result<Self, String> {
        let listener = bind_listener(bind_ip, preferred_port)?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed configuring Wi-Fi listener: {e}"))?;

        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed reading local address: {e}"))?
            .port();

        let (lan_ip, lan_ip_detected) = if bind_ip == "127.0.0.1" {
            ("127.0.0.1".to_string(), true)
        } else if let Some(ip) = detect_lan_ip() {
            (ip, true)
        } else {
            ("127.0.0.1".to_string(), false)
        };

        let mut rng = rand::thread_rng();
        let pin = format!("{:06}", rng.gen_range(100_000..=999_999u32));
        let token_bytes: [u8; 8] = rng.gen();
        let token = hex::encode(token_bytes);

        let short_url = format!("http://{lan_ip}:{port}");
        let url = format!("{short_url}/?t={token}");

        let info = WifiDropInfo {
            url,
            short_url,
            pin: pin.clone(),
            token: token.clone(),
            port,
            lan_ip_detected,
        };

        let (tx, rx) = mpsc::channel::<WifiEvent>();
        let target = Arc::new(RwLock::new(WifiDropTarget {
            dest_dir,
            layout,
            archive_start_year,
        }));
        let target_bg = Arc::clone(&target);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let tx_c = tx.clone();
                        let cur_target = target_bg
                            .read()
                            .map(|g| g.clone())
                            .unwrap_or_else(|e| e.into_inner().clone());
                        let data_c = data_dir.clone();
                        let pin_c = pin.clone();
                        let tok_c = token.clone();
                        let ctx_c = repaint_ctx.clone();
                        thread::spawn(move || {
                            if let Err(e) = handle_client(
                                stream,
                                &cur_target.dest_dir,
                                &data_c,
                                cur_target.layout,
                                cur_target.archive_start_year,
                                &pin_c,
                                &tok_c,
                                &tx_c,
                                ctx_c,
                            ) {
                                let _ = tx_c.send(WifiEvent::Error(e));
                            }
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(60));
                    }
                    Err(e) => {
                        let _ = tx.send(WifiEvent::Error(format!("Wi-Fi accept error: {e}")));
                        thread::sleep(Duration::from_millis(120));
                    }
                }
            }
        });

        Ok(Self {
            info,
            rx,
            target,
            stop,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for WifiDropServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bind_listener(bind_ip: &str, preferred_port: Option<u16>) -> Result<TcpListener, String> {
    if let Some(p) = preferred_port {
        let addr: SocketAddr = format!("{bind_ip}:{p}")
            .parse()
            .map_err(|e| format!("Invalid bind address: {e}"))?;
        return TcpListener::bind(addr)
            .map_err(|e| format!("Could not start Wi-Fi drop on port {p}: {e}"));
    }
    for port in 54821..=54840u16 {
        if let Ok(l) = TcpListener::bind(format!("{bind_ip}:{port}")) {
            return Ok(l);
        }
    }
    TcpListener::bind(format!("{bind_ip}:0"))
        .map_err(|e| format!("Could not bind local Wi-Fi drop port: {e}"))
}

fn detect_lan_ip() -> Option<String> {
    if let Ok(ip) = local_ip_address::local_ip() {
        if !ip.is_loopback() {
            return Some(ip.to_string());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn handle_client(
    stream: TcpStream,
    dest_dir: &Path,
    data_dir: &Path,
    layout: FolderLayout,
    archive_start_year: i32,
    pin: &str,
    token: &str,
    tx: &Sender<WifiEvent>,
    repaint_ctx: Option<egui::Context>,
) -> Result<(), String> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut write_stream = stream
        .try_clone()
        .map_err(|e| format!("Failed cloning stream: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, stream);

    let mut req_line = String::new();
    let n = reader
        .read_line(&mut req_line)
        .map_err(|e| format!("Failed reading request line: {e}"))?;
    if n == 0 {
        return Ok(());
    }

    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        send_response(&mut write_stream, 400, "text/plain", b"Bad Request");
        return Ok(());
    }
    let method = parts[0];
    let target = parts[1];

    let mut headers = HashMap::<String, String>::new();
    let mut header_bytes = 0usize;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed reading headers: {e}"))?;
        header_bytes += read;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if header_bytes > 16 * 1024 {
            send_response(&mut write_stream, 431, "text/plain", b"Headers Too Large");
            return Ok(());
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if headers
        .get("expect")
        .map(|v| v.to_ascii_lowercase().contains("100-continue"))
        .unwrap_or(false)
    {
        let _ = write_stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = write_stream.flush();
    }

    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    match (method, path) {
        ("GET", "/") => {
            let query_token = extract_query_param(query, "t").unwrap_or_default();
            let authed = query_token == token;
            let html = render_mobile_page(authed, if authed { token } else { "" });
            send_response(&mut write_stream, 200, "text/html; charset=utf-8", html.as_bytes());
        }
        ("POST", "/auth") => {
            let content_len: usize = headers
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
                .min(256);
            let mut body = vec![0u8; content_len];
            let _ = reader.read_exact(&mut body);
            let submitted = String::from_utf8_lossy(&body).trim().to_string();
            if submitted == pin {
                let json = format!(r#"{{"ok":true,"token":"{token}"}}"#);
                send_response(&mut write_stream, 200, "application/json", json.as_bytes());
            } else {
                send_response(
                    &mut write_stream,
                    401,
                    "application/json",
                    br#"{"ok":false,"error":"Wrong PIN"}"#,
                );
            }
        }
        ("POST", "/upload") => {
            let req_token = headers.get("x-token").map(String::as_str).unwrap_or("");
            if req_token != token {
                send_response(
                    &mut write_stream,
                    401,
                    "application/json",
                    br#"{"ok":false,"error":"Unauthorized. Scan the QR code or enter the PIN."}"#,
                );
                return Ok(());
            }

            let content_len: u64 = match headers.get("content-length").and_then(|v| v.parse().ok()) {
                Some(len) => len,
                None => {
                    send_response(
                        &mut write_stream,
                        411,
                        "application/json",
                        br#"{"ok":false,"error":"Missing Content-Length"}"#,
                    );
                    return Ok(());
                }
            };

            // Refuse uploads that would fill the destination drive (keep 256 MB headroom)
            if let Some(free) = crate::system::free_disk_space_bytes(dest_dir) {
                if content_len.saturating_add(256 * 1024 * 1024) > free {
                    send_response(
                        &mut write_stream,
                        507,
                        "application/json",
                        br#"{"ok":false,"error":"Not enough free space on the PC drive"}"#,
                    );
                    return Ok(());
                }
            }

            let raw_name = headers
                .get("x-filename")
                .map(|v| percent_decode_strict(v))
                .unwrap_or_else(|| "iphone_file.bin".to_string());
            let safe_name = sanitize_filename(&raw_name);

            // Stage on destination volume first so we can read EXIF/MP4 capture date before sorting!
            let staging = dest_dir.join(".jmi-staging");
            if let Err(e) = fs::create_dir_all(&staging) {
                let msg = format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    json_str(&format!("Cannot create folder: {e}"))
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }

            let rand_id: u32 = rand::thread_rng().gen();
            let part_path = staging.join(format!(".{safe_name}.{rand_id}.jmi-part"));

            let mut out = match File::create(&part_path) {
                Ok(f) => f,
                Err(e) => {
                    let msg = format!(
                        r#"{{"ok":false,"error":{}}}"#,
                        json_str(&format!("Cannot write file: {e}"))
                    );
                    send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                    return Ok(());
                }
            };

            let mut hasher = Sha256::new();
            let mut remaining = content_len;
            let mut buf = vec![0u8; 64 * 1024];
            let mut total_written: u64 = 0;

            while remaining > 0 {
                let to_read = (remaining as usize).min(buf.len());
                match reader.read(&mut buf[..to_read]) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = out.write_all(&buf[..n]) {
                            let _ = fs::remove_file(&part_path);
                            let msg = format!(
                                r#"{{"ok":false,"error":{}}}"#,
                                json_str(&format!("Disk write error: {e}"))
                            );
                            send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                            return Ok(());
                        }
                        hasher.update(&buf[..n]);
                        remaining -= n as u64;
                        total_written += n as u64;
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&part_path);
                        let msg = format!(
                            r#"{{"ok":false,"error":{}}}"#,
                            json_str(&format!("Upload interrupted: {e}"))
                        );
                        send_response(&mut write_stream, 400, "application/json", msg.as_bytes());
                        return Ok(());
                    }
                }
            }

            if total_written != content_len {
                let _ = fs::remove_file(&part_path);
                send_response(
                    &mut write_stream,
                    400,
                    "application/json",
                    br#"{"ok":false,"error":"Incomplete upload"}"#,
                );
                return Ok(());
            }

            if out.flush().and_then(|_| out.sync_all()).is_err() {
                drop(out);
                let _ = fs::remove_file(&part_path);
                send_response(
                    &mut write_stream,
                    500,
                    "application/json",
                    br#"{"ok":false,"error":"Failed flushing file to disk"}"#,
                );
                return Ok(());
            }
            drop(out);
            let sha = hex::encode(hasher.finalize());

            // Determine exact sorted folder using file type + EXIF/MP4 capture date (or filename/today if plain doc)
            let now = Utc::now();
            let file_dt = extract_media_date_for_name(&part_path, &safe_name, now);
            let local_dt = file_dt.with_timezone(&Local);
            let kind = MediaKind::classify(&safe_name);
            let category = kind.folder_name();

            let (folder, rel_folder) = match layout {
                FolderLayout::ArchiveTimeline => {
                    let index = ArchiveIndex::scan(dest_dir, archive_start_year);
                    let (f, r, _) = index.resolve_folder(dest_dir, category, local_dt.year(), local_dt.month());
                    (f, r)
                }
                FolderLayout::YearMonth => {
                    let y = format!("{:04}", local_dt.year());
                    let ym = format!("{:04}-{:02}", local_dt.year(), local_dt.month());
                    (dest_dir.join(&y).join(&ym), format!("{y}\\{ym}"))
                }
                FolderLayout::ByType | FolderLayout::OriginalFolders => {
                    (dest_dir.join(category), category.to_string())
                }
            };

            if let Err(e) = fs::create_dir_all(&folder) {
                let _ = fs::remove_file(&part_path);
                let msg = format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    json_str(&format!("Cannot create folder: {e}"))
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }

            let desired_path = folder.join(&safe_name);
            let mut duplicate = false;
            let mut final_path = desired_path.clone();
            let mut finalized = false;
            let mut last_err = String::new();

            for _ in 0..5 {
                match resolve_unique_or_identical(&desired_path, total_written, &sha) {
                    Ok(DestResolution::AlreadyIdentical(existing)) => {
                        let _ = fs::remove_file(&part_path);
                        final_path = existing;
                        duplicate = true;
                        finalized = true;
                        break;
                    }
                    Ok(DestResolution::WriteTo(target)) => match fs::rename(&part_path, &target) {
                        Ok(()) => {
                            let secs = file_dt.timestamp().max(0) as u64;
                            if let Some(sys_t) = UNIX_EPOCH.checked_add(Duration::from_secs(secs)) {
                                if let Ok(f) = fs::OpenOptions::new().write(true).open(&target) {
                                    let _ = f.set_times(FileTimes::new().set_modified(sys_t));
                                }
                            }
                            final_path = target;
                            finalized = true;
                            break;
                        }
                        Err(e) => {
                            last_err = e.to_string();
                        }
                    },
                    Err(e) => {
                        last_err = e;
                        break;
                    }
                }
            }

            if !finalized {
                let _ = fs::remove_file(&part_path);
                let msg = format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    json_str(&format!("Finalize failed: {last_err}"))
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }
            let _ = fs::remove_dir(&staging);

            if !duplicate {
                let _ = SyncManifest::append_activity(
                    data_dir,
                    &ActivityRecord {
                        timestamp: now,
                        source: "iPhone (Wi-Fi Files)".to_string(),
                        action: format!("Sorted into {rel_folder}"),
                        item_count: 1,
                        bytes_moved: total_written,
                        bytes_freed: 0,
                        destination: folder.to_string_lossy().to_string(),
                        warnings: 0,
                    },
                );
            }

            let saved_name = final_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&safe_name)
                .to_string();

            let _ = tx.send(WifiEvent::FileReceived(ReceivedFile {
                name: saved_name.clone(),
                size: total_written,
                saved_path: final_path,
                relative_folder: rel_folder.clone(),
                received_at: now,
                duplicate,
            }));
            if let Some(ctx) = repaint_ctx {
                ctx.request_repaint();
            }

            let resp = format!(
                r#"{{"ok":true,"name":{},"folder":{},"size":{},"duplicate":{}}}"#,
                json_str(&saved_name),
                json_str(&rel_folder),
                total_written,
                duplicate
            );
            send_response(&mut write_stream, 200, "application/json", resp.as_bytes());
        }
        _ => {
            send_response(&mut write_stream, 404, "text/plain", b"Not Found");
        }
    }

    Ok(())
}

fn send_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        411 => "Length Required",
        431 => "Request Header Fields Too Large",
        507 => "Insufficient Storage",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn extract_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn percent_decode_strict(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn render_mobile_page(authed: bool, token: &str) -> String {
    let init_token = json_str(token);
    let init_authed = if authed { "true" } else { "false" };
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="theme-color" content="#141416">
<title>JustMoveIt — Send from iPhone</title>
<style>
  :root {{ color-scheme:dark; --signal:#18f260; --orange:#ff581a; --muted:#acafb9; --rim:#303036; --well:#19191d; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:auto; max-width:520px; padding:calc(env(safe-area-inset-top) + 26px) max(16px,env(safe-area-inset-left)) calc(env(safe-area-inset-bottom) + 28px) max(16px,env(safe-area-inset-right)); background:#141416; color:#f5f5f7; font:16px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif; font-variant-numeric:tabular-nums; }}
  header,.line,.actions {{ display:flex; align-items:center; gap:10px; }}
  header {{ margin:0 4px 22px; font-weight:700; font-size:18px; }}
  header::before {{ content:"→"; background:var(--signal); color:black; font-size:24px; border-radius:10px; width:36px; text-align:center; }}
  .tag {{ margin-left:auto; font-size:11px; letter-spacing:.1em; color:var(--muted); }}
  .tag::before {{ content:""; display:inline-block; background:var(--signal); box-shadow:0 0 9px #18f26088; border-radius:50%; width:7px; height:7px; margin-right:8px; }}
  main {{ background:#070709; border:1px solid var(--rim); border-radius:20px; padding:22px 18px; box-shadow:inset 0 1px #ffffff14; transition:border-color .15s; }}
  main.drag {{ border-color:var(--signal); }}
  main::before {{ content:""; display:block; width:36px; height:3px; margin:-23px 0 22px; border-radius:2px; background:var(--signal); }}
  h1 {{ font-size:28px; letter-spacing:-.035em; margin:0; }}
  p {{ margin:6px 0 18px; color:var(--muted); font-size:15px; overflow-wrap:anywhere; }}
  button,input {{ width:100%; min-height:54px; font:inherit; border:0; border-radius:12px; }}
  button {{ cursor:pointer; touch-action:manipulation; font-weight:700; color:#000; background:var(--signal); }}
  button:active {{ opacity:.85; }}
  button:disabled {{ background:var(--well); color:var(--muted); }}
  #cancelBtn {{ width:auto; min-width:104px; padding:0 18px; background:var(--orange); color:#000; }}
  :focus-visible {{ outline:2px solid white; outline-offset:3px; }}
  #pinInput {{ color:white; background:var(--well); text-align:center; font-size:24px; letter-spacing:.28em; border:1px solid var(--rim); margin-bottom:12px; }}
  #totals {{ margin-top:22px; font-size:22px; font-weight:650; letter-spacing:-.02em; }}
  #status,#pinErr {{ margin:4px 0 0; }}
  .item {{ border-top:1px solid var(--rim); padding-top:16px; margin-top:16px; font-size:14px; }}
  .name {{ flex:1; min-width:0; font-weight:600; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }}
  .size {{ color:var(--muted); }}
  .result {{ overflow-wrap:anywhere; color:var(--signal); font-size:13px; }}
  .err,.err .result {{ color:#ff7948; }}
  .track {{ margin:9px 0 6px; height:7px; overflow:hidden; background:var(--well); border-radius:4px; }}
  .bar {{ height:100%; width:0; background:var(--signal); }}
  .err .bar {{ background:var(--orange); }}
</style>
</head>
<body>
  <header>JustMoveIt <span class="tag">WI-FI DROP</span></header>
  <main id="card">
    <form id="pinBox">
      <h1>Connect to your PC</h1>
      <p><label for="pinInput">Enter the 6-digit PIN shown in Wi-Fi Files.</label></p>
      <input id="pinInput" type="text" required inputmode="numeric" maxlength="6" pattern="[0-9]{{6}}" placeholder="000000" autocomplete="one-time-code">
      <button id="pinBtn">Unlock</button>
      <p id="pinErr" class="err" role="alert"></p>
    </form>
    <section id="dropBox" hidden>
      <h1>Send to PC</h1>
      <p>Choose photos, videos or files to send now. Keep this page open until they’re saved.</p>
      <input id="fileInput" type="file" multiple hidden>
      <div class="actions">
        <button id="pickBtn">Choose files</button>
        <button id="cancelBtn" type="button" hidden>Cancel</button>
      </div>
      <div id="totals"></div>
      <p id="status" role="status"></p>
      <div id="list"></div>
    </section>
  </main>

<script>
let token = {init_token};
const authed = {init_authed};
const byId = id => document.getElementById(id);
const pinBox = byId('pinBox');
const pickBtn = byId('pickBtn');
const cancelBtn = byId('cancelBtn');
const fileInput = byId('fileInput');
const list = byId('list');
const statusEl = byId('status');
const card = byId('card');
let activeXhr = null;
let stopRequested = false;

function showDrop() {{
  pinBox.hidden = true;
  byId('dropBox').hidden = false;
}}
if (authed && token) showDrop();

pinBox.onsubmit = async event => {{
  event.preventDefault();
  const button = byId('pinBtn');
  const error = byId('pinErr');
  button.disabled = true;
  error.textContent = '';
  try {{
    const response = await fetch('/auth', {{method:'POST', body:byId('pinInput').value.trim()}});
    const data = await response.json();
    if (response.ok && data.ok && data.token) {{
      token = data.token;
      showDrop();
    }} else {{
      error.textContent = data.error || 'Check your PIN and try again.';
    }}
  }} catch {{
    error.textContent = 'Can’t reach your PC. Check Wi-Fi and try again.';
  }} finally {{
    button.disabled = false;
  }}
}};

function formatSize(bytes) {{
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (bytes >= 1024 && i < units.length - 1) {{
    bytes /= 1024;
    i++;
  }}
  return bytes.toFixed(i ? 1 : 0) + ' ' + units[i];
}}

cancelBtn.onclick = () => {{
  stopRequested = true;
  if (activeXhr) activeXhr.abort();
}};

pickBtn.onclick = () => fileInput.click();
fileInput.onchange = () => handleFiles(Array.from(fileInput.files || []));

card.addEventListener('dragover', e => {{
  if (!byId('dropBox').hidden) {{ e.preventDefault(); card.classList.add('drag'); }}
}});
card.addEventListener('dragleave', () => card.classList.remove('drag'));
card.addEventListener('drop', e => {{
  card.classList.remove('drag');
  if (byId('dropBox').hidden) return;
  e.preventDefault();
  handleFiles(Array.from(e.dataTransfer?.files || []));
}});

async function handleFiles(files) {{
  if (!files.length || pickBtn.disabled) return;
  pickBtn.disabled = true;
  cancelBtn.hidden = false;
  stopRequested = false;
  list.replaceChildren();
  const total = files.reduce((sum, file) => sum + file.size, 0);
  byId('totals').textContent = files.length + (files.length === 1 ? ' file' : ' files') + ' · ' + formatSize(total);
  statusEl.className = '';
  let saved = 0;
  let processed = 0;
  for (const [i, file] of files.entries()) {{
    if (stopRequested) break;
    processed = i + 1;
    pickBtn.textContent = 'Sending ' + processed + ' of ' + files.length;
    statusEl.textContent = saved + ' saved · ' + (i - saved) + ' failed';
    const row = document.createElement('div');
    row.className = 'item';
    row.innerHTML = '<div class="line"><span class="name"></span><span class="size"></span></div>' +
      '<div class="track" role="progressbar"><div class="bar"></div></div><div class="result"></div>';
    row.querySelector('.name').textContent = file.name;
    row.querySelector('.size').textContent = formatSize(file.size);
    const track = row.querySelector('.track');
    const bar = row.querySelector('.bar');
    const result = row.querySelector('.result');
    track.setAttribute('aria-label', file.name);
    list.prepend(row);
    const started = performance.now();
    function progress(pct, loaded) {{
      track.setAttribute('aria-valuenow', pct);
      bar.style.width = pct + '%';
      if (pct === 100) {{
        result.textContent = 'Verifying & sorting on PC…';
      }} else {{
        const secs = (performance.now() - started) / 1000;
        const speed = secs > 0.25 && loaded ? ' · ' + formatSize(loaded / secs) + '/s' : '';
        result.textContent = pct + '%' + speed;
      }}
    }}
    progress(0, 0);
    try {{
      const response = await uploadOne(file, progress);
      progress(100, file.size);
      result.textContent = response.duplicate
        ? (response.folder ? 'Already saved in ' + response.folder : 'Already saved')
        : (response.folder ? 'Saved to ' + response.folder : 'Saved');
      saved++;
    }} catch (error) {{
      row.classList.add('err');
      result.textContent = error.message || 'Upload failed';
    }}
  }}
  activeXhr = null;
  cancelBtn.hidden = true;
  const failed = processed - saved;
  statusEl.className = (failed || stopRequested) ? 'err' : '';
  statusEl.textContent = stopRequested
    ? ('Cancelled · ' + saved + ' of ' + files.length + ' saved')
    : (saved + ' of ' + files.length + ' saved' + (failed ? ' · ' + failed + ' failed' : ' to your PC'));
  fileInput.value = '';
  pickBtn.disabled = false;
  pickBtn.textContent = 'Choose more files';
}}

function uploadOne(file, onPct) {{
  return new Promise((resolve, reject) => {{
    const xhr = new XMLHttpRequest();
    activeXhr = xhr;
    xhr.open('POST', '/upload');
    xhr.setRequestHeader('X-Token', token);
    xhr.setRequestHeader('X-Filename', encodeURIComponent(file.name));
    xhr.upload.onprogress = e => {{
      if (e.lengthComputable && e.total) onPct(Math.floor((e.loaded / e.total) * 100), e.loaded);
    }};
    xhr.onload = () => {{
      try {{
        const j = JSON.parse(xhr.responseText);
        if (xhr.status === 200 && j.ok) resolve(j);
        else reject(new Error(j.error || ('HTTP ' + xhr.status)));
      }} catch {{
        reject(new Error('HTTP ' + xhr.status));
      }}
    }};
    xhr.onerror = () => reject(new Error('Network error'));
    xhr.onabort = () => reject(new Error('Upload cancelled'));
    xhr.send(file);
  }});
}}
</script>
</body>
</html>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_percent_decode_preserves_plus_in_filenames() {
        assert_eq!(percent_decode_strict("C++%20Notes.pdf"), "C++ Notes.pdf");
        assert_eq!(percent_decode_strict("IMG%2B1%20(2).HEIC"), "IMG+1 (2).HEIC");
    }

    #[test]
    fn json_str_escapes_control_chars_and_quotes() {
        let encoded = json_str("line1\r\n\"quoted\"\\path");
        let decoded: String = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, "line1\r\n\"quoted\"\\path");
    }
}
