use crate::archive::{extract_media_date, ArchiveIndex};
use crate::manifest::SyncManifest;
use crate::model::{sanitize_filename, ActivityRecord, FolderLayout, MediaKind};
use chrono::{Datelike, Local, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct WifiDropInfo {
    pub url: String,
    pub short_url: String,
    pub pin: String,
    pub token: String,
    pub port: u16,
}

#[derive(Debug, Clone)]
pub struct ReceivedFile {
    pub name: String,
    pub size: u64,
    pub saved_path: PathBuf,
    pub relative_folder: String,
    pub received_at: chrono::DateTime<Utc>,
}

pub enum WifiEvent {
    FileReceived(ReceivedFile),
    Error(String),
}

pub struct WifiDropServer {
    pub info: WifiDropInfo,
    pub rx: Receiver<WifiEvent>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WifiDropServer {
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

        let lan_ip = if bind_ip == "127.0.0.1" {
            "127.0.0.1".to_string()
        } else {
            detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string())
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
        };

        let (tx, rx) = mpsc::channel::<WifiEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let tx_c = tx.clone();
                        let dest_c = dest_dir.clone();
                        let data_c = data_dir.clone();
                        let pin_c = pin.clone();
                        let tok_c = token.clone();
                        let ctx_c = repaint_ctx.clone();
                        thread::spawn(move || {
                            if let Err(e) = handle_client(
                                stream,
                                &dest_c,
                                &data_c,
                                layout,
                                archive_start_year,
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
                .map(|v| percent_decode(v))
                .unwrap_or_else(|| "iphone_file.bin".to_string());
            let safe_name = sanitize_filename(&raw_name);

            // Stage on destination volume first so we can read EXIF/MP4 capture date before sorting!
            let staging = dest_dir.join(".jmi-staging");
            if let Err(e) = fs::create_dir_all(&staging) {
                let msg = format!(
                    r#"{{"ok":false,"error":"Cannot create folder: {}"}}"#,
                    escape_json(&e.to_string())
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
                        r#"{{"ok":false,"error":"Cannot write file: {}"}}"#,
                        escape_json(&e.to_string())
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
                                r#"{{"ok":false,"error":"Disk write error: {}"}}"#,
                                escape_json(&e.to_string())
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
                            r#"{{"ok":false,"error":"Upload interrupted: {}"}}"#,
                            escape_json(&e.to_string())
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
            let _sha = hex::encode(hasher.finalize());

            // Determine exact sorted folder using file type + EXIF/MP4 capture date (or today if plain doc)
            let now = Utc::now();
            let file_dt = extract_media_date(&part_path, now);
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
                    r#"{{"ok":false,"error":"Cannot create folder: {}"}}"#,
                    escape_json(&e.to_string())
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }

            let mut final_path = unique_dest_path(&folder.join(&safe_name));
            let mut renamed = false;
            let mut last_err = String::new();
            for _ in 0..5 {
                match fs::rename(&part_path, &final_path) {
                    Ok(()) => {
                        renamed = true;
                        break;
                    }
                    Err(e) => {
                        last_err = e.to_string();
                        final_path = unique_dest_path(&folder.join(&safe_name));
                    }
                }
            }
            if !renamed {
                let _ = fs::remove_file(&part_path);
                let msg = format!(
                    r#"{{"ok":false,"error":"Finalize failed: {}"}}"#,
                    escape_json(&last_err)
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }
            let _ = fs::remove_dir(&staging);

            let mut manifest = SyncManifest::load(data_dir);
            let _ = manifest.record_activity(ActivityRecord {
                timestamp: now,
                source: "iPhone (Wi-Fi Files)".to_string(),
                action: format!("Sorted into {rel_folder}"),
                item_count: 1,
                bytes_moved: total_written,
                bytes_freed: 0,
                destination: folder.to_string_lossy().to_string(),
                warnings: 0,
            });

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
            }));
            if let Some(ctx) = repaint_ctx {
                ctx.request_repaint();
            }

            let resp = format!(
                r#"{{"ok":true,"name":"{}","folder":"{}","size":{}}}"#,
                escape_json(&saved_name),
                escape_json(&rel_folder),
                total_written
            );
            send_response(&mut write_stream, 200, "application/json", resp.as_bytes());
        }
        _ => {
            send_response(&mut write_stream, 404, "text/plain", b"Not Found");
        }
    }

    Ok(())
}

fn unique_dest_path(desired: &Path) -> PathBuf {
    if !desired.exists() {
        return desired.to_path_buf();
    }
    let parent = desired.parent().unwrap_or_else(|| Path::new("."));
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = desired.extension().and_then(|s| s.to_str());
    for n in 2..=9999u32 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem}_{n}.{e}"),
            _ => format!("{stem}_{n}"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    desired.to_path_buf()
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

fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn render_mobile_page(authed: bool, token: &str) -> String {
    let init_token = escape_json(token);
    let init_authed = if authed { "true" } else { "false" };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>JustMoveIt — Send from iPhone</title>
<style>
  * {{ box-sizing: border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }}
  body {{ margin: 0; background: #fff; color: #111; padding: 24px 18px 40px; max-width: 480px; margin-inline: auto; }}
  h1 {{ font-size: 24px; margin: 0 0 6px; letter-spacing: -0.02em; }}
  p {{ margin: 0 0 18px; color: #52525b; font-size: 15px; line-height: 1.45; }}
  .card {{ background: #f5f5f7; border: 1px solid #e4e4e7; border-radius: 16px; padding: 20px; margin-bottom: 16px; }}
  .btn {{ display: block; width: 100%; padding: 16px; border: 0; border-radius: 12px; background: #2563eb; color: #fff; font-size: 17px; font-weight: 600; text-align: center; cursor: pointer; }}
  .btn:active {{ opacity: 0.88; }}
  input[type=text] {{ width: 100%; padding: 14px; font-size: 22px; letter-spacing: 6px; text-align: center; border-radius: 12px; border: 1px solid #d4d4d8; margin-bottom: 12px; }}
  .item {{ display: flex; justify-content: space-between; align-items: center; padding: 10px 0; border-bottom: 1px solid #e4e4e7; font-size: 14px; gap: 10px; }}
  .item:last-child {{ border-bottom: 0; }}
  .name {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1; font-weight: 500; }}
  .ok {{ color: #16a34a; font-weight: 600; }}
  .err {{ color: #dc2626; font-weight: 600; }}
  .bar-bg {{ height: 8px; background: #e4e4e7; border-radius: 99px; overflow: hidden; margin-top: 12px; }}
  .bar {{ height: 100%; width: 0%; background: #2563eb; transition: width 0.1s; }}
  .hidden {{ display: none; }}
</style>
</head>
<body>
  <h1>JustMoveIt</h1>
  <p>Send files, PDFs, ZIPs, or media straight into your sorted Windows archive over local Wi-Fi.</p>

  <div id="pinBox" class="card">
    <p style="margin-bottom:10px;color:#111;font-weight:600;">Enter the 6-digit PIN shown on your PC</p>
    <input id="pinInput" type="text" inputmode="numeric" maxlength="6" placeholder="000000" autocomplete="off">
    <button class="btn" id="pinBtn">Unlock</button>
    <p id="pinErr" class="err" style="margin:10px 0 0;"></p>
  </div>

  <div id="dropBox" class="card hidden">
    <input id="fileInput" type="file" multiple class="hidden">
    <button class="btn" id="pickBtn">Choose Files from iPhone</button>
    <div id="progWrap" class="hidden">
      <div class="bar-bg"><div id="bar" class="bar"></div></div>
      <p id="status" style="margin:10px 0 0;font-size:13px;"></p>
    </div>
  </div>

  <div id="list" class="card hidden"></div>

<script>
let token = "{init_token}";
const authed = {init_authed};
const pinBox = document.getElementById('pinBox');
const dropBox = document.getElementById('dropBox');
const fileInput = document.getElementById('fileInput');
const pickBtn = document.getElementById('pickBtn');
const list = document.getElementById('list');
const progWrap = document.getElementById('progWrap');
const bar = document.getElementById('bar');
const statusEl = document.getElementById('status');

function showDrop() {{
  pinBox.classList.add('hidden');
  dropBox.classList.remove('hidden');
}}
if (authed && token) showDrop();

document.getElementById('pinBtn').onclick = async () => {{
  const pin = document.getElementById('pinInput').value.trim();
  const r = await fetch('/auth', {{ method: 'POST', body: pin }});
  const j = await r.json();
  if (j.ok) {{
    token = j.token;
    showDrop();
  }} else {{
    document.getElementById('pinErr').textContent = j.error || 'Wrong PIN';
  }}
}};

pickBtn.onclick = () => fileInput.click();

fileInput.onchange = async () => {{
  const files = Array.from(fileInput.files || []);
  if (!files.length) return;
  progWrap.classList.remove('hidden');
  list.classList.remove('hidden');
  for (let i = 0; i < files.length; i++) {{
    const f = files[i];
    statusEl.textContent = `Sending ${{i+1}}/${{files.length}}: ${{f.name}}`;
    bar.style.width = '0%';
    const row = document.createElement('div');
    row.className = 'item';
    row.innerHTML = `<span class="name"></span><span>Sending...</span>`;
    row.querySelector('.name').textContent = f.name;
    list.prepend(row);
    try {{
      const res = await uploadOne(f, pct => {{ bar.style.width = pct + '%'; }});
      row.lastElementChild.className = 'ok';
      row.lastElementChild.textContent = res.folder ? ('Saved → ' + res.folder) : 'Saved';
    }} catch (e) {{
      row.lastElementChild.className = 'err';
      row.lastElementChild.textContent = e.message || 'Failed';
    }}
  }}
  statusEl.textContent = 'All done! Your files are sorted in your PC archive.';
  bar.style.width = '100%';
  fileInput.value = '';
}};

function uploadOne(file, onPct) {{
  return new Promise((resolve, reject) => {{
    const xhr = new XMLHttpRequest();
    xhr.open('POST', '/upload');
    xhr.setRequestHeader('X-Token', token);
    xhr.setRequestHeader('X-Filename', encodeURIComponent(file.name));
    xhr.upload.onprogress = e => {{
      if (e.lengthComputable) onPct(Math.round((e.loaded / e.total) * 100));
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
    xhr.send(file);
  }});
}}
</script>
</body>
</html>"#
    )
}
