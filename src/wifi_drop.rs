use crate::archive::{extract_media_date_for_name, ArchiveIndex};
use crate::engine::{
    resolve_unique_or_identical, set_open_file_modified_time, DestResolution,
    DISK_SPACE_BUFFER_BYTES,
};
use crate::manifest::SyncManifest;
use crate::model::{sanitize_filename, ActivityRecord, FolderLayout, MediaKind};
use crate::system::{detect_lan_adapters, LanAdapter};
use chrono::{Datelike, Local, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_ACTIVE_CONNS: usize = 12;
const MAX_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const HEADER_DEADLINE: Duration = Duration::from_secs(10);
const MAX_PIN_FAILS: u32 = 5;
const PIN_LOCKOUT_SECS: u64 = 30;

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
    pub active_ip: String,
    pub adapters: Vec<LanAdapter>,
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

#[derive(Default)]
struct AuthRateLimiter {
    per_ip: HashMap<IpAddr, (u32, Option<Instant>)>,
    global_fails: u32,
    global_lock_until: Option<Instant>,
}

impl AuthRateLimiter {
    fn check_locked(&mut self, ip: IpAddr, now: Instant) -> Option<u64> {
        if let Some(until) = self.global_lock_until {
            if now < until {
                return Some((until - now).as_secs().max(1));
            }
            self.global_lock_until = None;
            self.global_fails = 0;
        }
        if let Some((fails, lock_opt)) = self.per_ip.get_mut(&ip) {
            if let Some(until) = *lock_opt {
                if now < until {
                    return Some((until - now).as_secs().max(1));
                }
                *lock_opt = None;
                *fails = 0;
            }
        }
        None
    }

    fn record_failure(&mut self, ip: IpAddr, now: Instant) {
        self.global_fails = self.global_fails.saturating_add(1);
        if self.global_fails >= MAX_PIN_FAILS * 3 {
            self.global_lock_until = Some(now + Duration::from_secs(PIN_LOCKOUT_SECS * 2));
        }
        let entry = self.per_ip.entry(ip).or_insert((0, None));
        entry.0 = entry.0.saturating_add(1);
        if entry.0 >= MAX_PIN_FAILS {
            let mult = 1u64 << ((entry.0 - MAX_PIN_FAILS).min(3));
            let secs = (PIN_LOCKOUT_SECS * mult).min(300);
            entry.1 = Some(now + Duration::from_secs(secs));
        }
    }

    fn record_success(&mut self, ip: IpAddr) {
        self.per_ip.remove(&ip);
        self.global_fails = 0;
        self.global_lock_until = None;
    }
}

struct CachedIndex {
    key: (PathBuf, i32),
    index: ArchiveIndex,
    refreshed_at: Instant,
}

struct SharedState {
    target: RwLock<WifiDropTarget>,
    data_dir: PathBuf,
    pin: String,
    token: String,
    active_conns: AtomicUsize,
    reserved_bytes: AtomicU64,
    rate_limiter: Mutex<AuthRateLimiter>,
    archive_cache: Mutex<Option<CachedIndex>>,
    tx: SyncSender<WifiEvent>,
    repaint_ctx: Option<egui::Context>,
}

struct ConnGuard<'a> {
    counter: &'a AtomicUsize,
}

impl Drop for ConnGuard<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

struct SpaceReservationGuard<'a> {
    reserved: &'a AtomicU64,
    amount: u64,
}

impl Drop for SpaceReservationGuard<'_> {
    fn drop(&mut self) {
        self.reserved.fetch_sub(self.amount, Ordering::AcqRel);
    }
}

pub struct WifiDropServer {
    pub info: WifiDropInfo,
    pub rx: Receiver<WifiEvent>,
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    wake_addr: SocketAddr,
    handle: Option<JoinHandle<()>>,
}

impl WifiDropServer {
    pub fn update_target(&self, dest_dir: PathBuf, layout: FolderLayout, archive_start_year: i32) {
        if let Ok(mut guard) = self.shared.target.write() {
            guard.dest_dir = dest_dir;
            guard.layout = layout;
            guard.archive_start_year = archive_start_year;
        }
        if let Ok(mut cache) = self.shared.archive_cache.lock() {
            *cache = None;
        }
    }

    pub fn current_dest_dir(&self) -> PathBuf {
        self.shared
            .target
            .read()
            .map(|g| g.dest_dir.clone())
            .unwrap_or_default()
    }

    /// Switches the advertised LAN IP & QR code URL (server already binds `0.0.0.0`, so no restart needed).
    pub fn select_adapter_ip(&mut self, ip: &str) {
        self.info.active_ip = ip.to_string();
        self.info.short_url = format!("http://{}:{}", ip, self.info.port);
        self.info.url = format!("{}/?t={}", self.info.short_url, self.info.token);
        self.info.lan_ip_detected = ip != "127.0.0.1";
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
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("Failed reading local address: {e}"))?;
        let port = local_addr.port();
        let wake_addr = SocketAddr::from(([127, 0, 0, 1], port));

        let (adapters, lan_ip, lan_ip_detected) = if bind_ip == "127.0.0.1" {
            (Vec::new(), "127.0.0.1".to_string(), true)
        } else {
            let list = detect_lan_adapters();
            if let Some(best) = list.first() {
                let ip = best.ip.clone();
                (list, ip, true)
            } else {
                (list, "127.0.0.1".to_string(), false)
            }
        };

        let mut rng = rand::thread_rng();
        let pin = format!("{:06}", rng.gen_range(100_000..=999_999u32));
        let token_bytes: [u8; 16] = rng.gen();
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
            active_ip: lan_ip,
            adapters,
        };

        let (tx, rx) = mpsc::sync_channel::<WifiEvent>(256);
        let shared = Arc::new(SharedState {
            target: RwLock::new(WifiDropTarget {
                dest_dir,
                layout,
                archive_start_year,
            }),
            data_dir,
            pin,
            token,
            active_conns: AtomicUsize::new(0),
            reserved_bytes: AtomicU64::new(0),
            rate_limiter: Mutex::new(AuthRateLimiter::default()),
            archive_cache: Mutex::new(None),
            tx,
            repaint_ctx,
        });
        let shared_bg = Arc::clone(&shared);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            loop {
                match listener.accept() {
                    Ok((mut stream, peer_addr)) => {
                        if stop_bg.load(Ordering::Acquire) {
                            break;
                        }
                        let prev = shared_bg.active_conns.fetch_add(1, Ordering::AcqRel);
                        if prev >= MAX_ACTIVE_CONNS {
                            shared_bg.active_conns.fetch_sub(1, Ordering::AcqRel);
                            send_response(
                                &mut stream,
                                503,
                                "text/plain",
                                b"Server busy, please retry.",
                            );
                            continue;
                        }
                        let st = Arc::clone(&shared_bg);
                        thread::spawn(move || {
                            let _guard = ConnGuard {
                                counter: &st.active_conns,
                            };
                            if let Err(e) = handle_client(stream, peer_addr.ip(), &st) {
                                let _ = st.tx.try_send(WifiEvent::Error(e));
                            }
                        });
                    }
                    Err(e) => {
                        if stop_bg.load(Ordering::Acquire) {
                            break;
                        }
                        let _ = shared_bg
                            .tx
                            .try_send(WifiEvent::Error(format!("Wi-Fi accept error: {e}")));
                        thread::sleep(Duration::from_millis(150));
                    }
                }
            }
        });

        Ok(Self {
            info,
            rx,
            shared,
            stop,
            wake_addr,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Unblock blocking accept() cleanly with zero idle polling
        let _ = TcpStream::connect_timeout(&self.wake_addr, Duration::from_millis(200));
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

/// Constant-time string comparison (prevents timing leaks on PIN / session token).
fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut diff = ab.len() ^ bb.len();
    let len = ab.len().min(bb.len());
    for i in 0..len {
        diff |= (ab[i] ^ bb[i]) as usize;
    }
    diff == 0
}

fn read_line_limited<R: BufRead>(reader: &mut R, limit: usize) -> Result<Option<String>, String> {
    let mut buf = Vec::with_capacity(128);
    let mut limited = reader.take((limit + 1) as u64);
    let n = limited
        .read_until(b'\n', &mut buf)
        .map_err(|e| format!("Failed reading request line: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > limit {
        return Err("Request header line too large".to_string());
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn get_or_scan_archive_index(state: &SharedState, dest_dir: &Path, start_year: i32) -> ArchiveIndex {
    if let Ok(mut guard) = state.archive_cache.lock() {
        let now = Instant::now();
        if let Some(cached) = guard.as_ref() {
            if cached.key.0 == dest_dir
                && cached.key.1 == start_year
                && now.duration_since(cached.refreshed_at) < Duration::from_secs(30)
            {
                return cached.index.clone();
            }
        }
        let scanned = ArchiveIndex::scan(dest_dir, start_year);
        *guard = Some(CachedIndex {
            key: (dest_dir.to_path_buf(), start_year),
            index: scanned.clone(),
            refreshed_at: now,
        });
        return scanned;
    }
    ArchiveIndex::scan(dest_dir, start_year)
}

fn origin_matches_host(headers: &HashMap<String, String>) -> bool {
    if let Some(sfs) = headers.get("sec-fetch-site") {
        let lower = sfs.to_ascii_lowercase();
        if lower == "cross-site" {
            return false;
        }
    }
    if let Some(origin) = headers.get("origin") {
        let origin_host = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .unwrap_or(origin)
            .split('/')
            .next()
            .unwrap_or("");
        if let Some(host) = headers.get("host") {
            if !origin_host.eq_ignore_ascii_case(host) {
                return false;
            }
        }
    }
    true
}

fn handle_client(stream: TcpStream, peer_ip: IpAddr, state: &SharedState) -> Result<(), String> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut write_stream = stream
        .try_clone()
        .map_err(|e| format!("Failed cloning stream: {e}"))?;
    let mut reader = BufReader::with_capacity(64 * 1024, stream);

    let header_started = Instant::now();
    let Some(req_line) = read_line_limited(&mut reader, MAX_LINE_BYTES)? else {
        return Ok(());
    };

    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        send_response(&mut write_stream, 400, "text/plain", b"Bad Request");
        return Ok(());
    }
    let method = parts[0];
    let target_uri = parts[1];

    let mut headers = HashMap::<String, String>::new();
    let mut header_bytes = req_line.len();
    loop {
        if header_started.elapsed() > HEADER_DEADLINE {
            send_response(&mut write_stream, 408, "text/plain", b"Request Timeout");
            return Ok(());
        }
        let line = match read_line_limited(&mut reader, MAX_LINE_BYTES) {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(_) => {
                send_response(&mut write_stream, 431, "text/plain", b"Headers Too Large");
                return Ok(());
            }
        };
        header_bytes += line.len();
        if line == "\r\n" || line == "\n" {
            break;
        }
        if header_bytes > MAX_HEADER_BYTES {
            send_response(&mut write_stream, 431, "text/plain", b"Headers Too Large");
            return Ok(());
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let wants_continue = headers
        .get("expect")
        .map(|v| v.to_ascii_lowercase().contains("100-continue"))
        .unwrap_or(false);

    let (path, query) = target_uri.split_once('?').unwrap_or((target_uri, ""));

    match (method, path) {
        ("GET", "/") => {
            let query_token = extract_query_param(query, "t").unwrap_or_default();
            let authed = ct_eq(&query_token, &state.token);
            let html = render_mobile_page(authed, if authed { &state.token } else { "" });
            send_html_response(&mut write_stream, html.as_bytes());
        }
        ("POST", "/auth") => {
            if !origin_matches_host(&headers) {
                send_response(
                    &mut write_stream,
                    403,
                    "application/json",
                    br#"{"ok":false,"error":"Cross-site auth blocked"}"#,
                );
                return Ok(());
            }
            let now = Instant::now();
            if let Ok(mut rl) = state.rate_limiter.lock() {
                if let Some(wait_secs) = rl.check_locked(peer_ip, now) {
                    let msg = format!(
                        r#"{{"ok":false,"error":"Too many wrong PINs. Wait {wait_secs}s and try again."}}"#
                    );
                    send_response(&mut write_stream, 429, "application/json", msg.as_bytes());
                    return Ok(());
                }
            }
            let content_len: usize = headers
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
                .min(256);
            if wants_continue {
                let _ = write_stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                let _ = write_stream.flush();
            }
            let mut body = vec![0u8; content_len];
            if content_len > 0 && reader.read_exact(&mut body).is_err() {
                send_response(
                    &mut write_stream,
                    400,
                    "application/json",
                    br#"{"ok":false,"error":"Incomplete PIN payload"}"#,
                );
                return Ok(());
            }
            let submitted = String::from_utf8_lossy(&body).trim().to_string();
            if ct_eq(&submitted, &state.pin) {
                if let Ok(mut rl) = state.rate_limiter.lock() {
                    rl.record_success(peer_ip);
                }
                let json = format!(r#"{{"ok":true,"token":"{}"}}"#, state.token);
                send_response(&mut write_stream, 200, "application/json", json.as_bytes());
            } else {
                if let Ok(mut rl) = state.rate_limiter.lock() {
                    rl.record_failure(peer_ip, Instant::now());
                }
                send_response(
                    &mut write_stream,
                    401,
                    "application/json",
                    br#"{"ok":false,"error":"Wrong PIN"}"#,
                );
            }
        }
        ("POST", "/upload") => {
            if !origin_matches_host(&headers) {
                send_response(
                    &mut write_stream,
                    403,
                    "application/json",
                    br#"{"ok":false,"error":"Cross-site upload blocked"}"#,
                );
                return Ok(());
            }
            let req_token = headers.get("x-token").map(String::as_str).unwrap_or("");
            if !ct_eq(req_token, &state.token) {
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

            let cur_target = state
                .target
                .read()
                .map(|g| g.clone())
                .unwrap_or_else(|e| e.into_inner().clone());
            let dest_dir = &cur_target.dest_dir;

            // Reserve space atomically across concurrent uploads so parallel files can't race past 256 MB buffer
            let prev_reserved = state
                .reserved_bytes
                .fetch_add(content_len, Ordering::AcqRel);
            let _space_guard = SpaceReservationGuard {
                reserved: &state.reserved_bytes,
                amount: content_len,
            };
            if let Some(free) = crate::system::free_disk_space_bytes(dest_dir) {
                let needed = prev_reserved
                    .saturating_add(content_len)
                    .saturating_add(DISK_SPACE_BUFFER_BYTES);
                if needed > free {
                    send_response(
                        &mut write_stream,
                        507,
                        "application/json",
                        br#"{"ok":false,"error":"Not enough free space on the PC drive"}"#,
                    );
                    return Ok(());
                }
            }

            // Only send 100-Continue AFTER auth, Content-Length, and free-space checks pass!
            if wants_continue {
                let _ = write_stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                let _ = write_stream.flush();
            }

            // Allow generous per-chunk read timeout once upload body begins
            let _ = reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(45)));

            let raw_name = headers
                .get("x-filename")
                .map(|v| percent_decode_strict(v))
                .unwrap_or_else(|| "iphone_file.bin".to_string());
            let safe_name = sanitize_filename(&raw_name);

            // Stage on destination volume with a short unique filename so deep archive paths never hit MAX_PATH
            let staging = dest_dir.join(".jmi-staging");
            if let Err(e) = fs::create_dir_all(&staging) {
                let msg = format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    json_str(&format!("Cannot create folder: {e}"))
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }

            let rand_id: u64 = rand::thread_rng().gen();
            let part_path = staging.join(format!(".{rand_id:016x}.jmi-part"));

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

            // Determine exact sorted folder using file type + EXIF/MP4 capture date
            // (falling back to browser file.lastModified via X-Last-Modified before today's clock).
            let now = Utc::now();
            let client_fallback_dt = parse_client_last_modified(
                headers.get("x-last-modified").map(String::as_str),
                now,
            );
            let file_dt = extract_media_date_for_name(&part_path, &safe_name, client_fallback_dt);
            let local_dt = file_dt.with_timezone(&Local);
            let kind = MediaKind::classify(&safe_name);
            let category = kind.folder_name();

            let (folder, rel_folder) = match cur_target.layout {
                FolderLayout::ArchiveTimeline => {
                    let index =
                        get_or_scan_archive_index(state, dest_dir, cur_target.archive_start_year);
                    let (f, r, _) =
                        index.resolve_folder(dest_dir, category, local_dt.year(), local_dt.month());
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

            let folder_existed = folder.exists();
            if let Err(e) = fs::create_dir_all(&folder) {
                let _ = fs::remove_file(&part_path);
                let msg = format!(
                    r#"{{"ok":false,"error":{}}}"#,
                    json_str(&format!("Cannot create folder: {e}"))
                );
                send_response(&mut write_stream, 500, "application/json", msg.as_bytes());
                return Ok(());
            }
            if !folder_existed {
                if let Ok(mut cache) = state.archive_cache.lock() {
                    *cache = None;
                }
            }

            // Set modified timestamp on staged file before atomic rename
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&part_path) {
                set_open_file_modified_time(&f, file_dt);
            }

            let desired_path = folder.join(&safe_name);
            let mut duplicate = false;
            let mut final_path = desired_path.clone();
            let mut finalized = false;
            let mut last_err = String::new();

            for attempt in 0..5u64 {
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
                            final_path = target;
                            finalized = true;
                            break;
                        }
                        Err(e) => {
                            last_err = e.to_string();
                            if attempt < 4 {
                                thread::sleep(Duration::from_millis(50 * (attempt + 1)));
                            }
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
                    &state.data_dir,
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

            let _ = state.tx.try_send(WifiEvent::FileReceived(ReceivedFile {
                name: saved_name.clone(),
                size: total_written,
                saved_path: final_path,
                relative_folder: rel_folder.clone(),
                received_at: now,
                duplicate,
            }));
            if let Some(ctx) = &state.repaint_ctx {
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

fn send_html_response(stream: &mut TcpStream, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Frame-Options: DENY\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn send_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        411 => "Length Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Frame-Options: DENY\r\n\r\n",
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
                return Some(percent_decode_inner(v, true));
            }
        }
    }
    None
}

fn percent_decode_strict(input: &str) -> String {
    percent_decode_inner(input, false)
}

fn percent_decode_inner(input: &str, plus_as_space: bool) -> String {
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
        } else if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// Parses optional `X-Last-Modified` header (Unix ms from browser `file.lastModified`),
/// rejecting out-of-range values (< 2000-01-01 or > now + 24h) and safely falling back to `now`.
fn parse_client_last_modified(
    raw: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> chrono::DateTime<Utc> {
    const MIN_MS: i64 = 946_684_800_000; // 2000-01-01T00:00:00Z
    let Some(s) = raw else {
        return now;
    };
    let Ok(ms) = s.trim().parse::<i64>() else {
        return now;
    };
    let max_ms = now.timestamp_millis().saturating_add(86_400_000);
    if !(MIN_MS..=max_ms).contains(&ms) {
        return now;
    }
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or(now)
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
<meta name="theme-color" content="#0e0f12">
<title>JustMoveIt — Send from iPhone</title>
<style>
  :root {{ color-scheme:dark; --accent:#3b82f6; --caution:#ea9a3e; --muted:#9ca1ae; --rim:#262932; --well:#1c1e24; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:auto; max-width:520px; padding:calc(env(safe-area-inset-top) + 26px) max(16px,env(safe-area-inset-left)) calc(env(safe-area-inset-bottom) + 28px) max(16px,env(safe-area-inset-right)); background:#0e0f12; color:#f3f4f6; font:16px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif; font-variant-numeric:tabular-nums; }}
  header,.line,.actions {{ display:flex; align-items:center; gap:10px; }}
  header {{ margin:0 4px 22px; font-weight:600; font-size:17px; }}
  header::before {{ content:"→"; background:#181b22; border:1px solid #383d4a; color:var(--accent); font-size:20px; border-radius:9px; width:34px; height:34px; line-height:32px; text-align:center; }}
  .tag {{ margin-left:auto; font-size:12px; color:var(--muted); }}
  .tag::before {{ content:""; display:inline-block; background:var(--accent); border-radius:50%; width:7px; height:7px; margin-right:8px; }}
  main {{ background:#16181d; border:1px solid var(--rim); border-radius:14px; padding:24px 20px; transition:border-color .15s; }}
  main.drag {{ border-color:var(--accent); }}
  h1 {{ font-size:24px; letter-spacing:-.025em; margin:0; font-weight:600; }}
  p {{ margin:6px 0 18px; color:var(--muted); font-size:14.5px; overflow-wrap:anywhere; }}
  button,input {{ width:100%; min-height:50px; font:inherit; border:0; border-radius:10px; }}
  button {{ cursor:pointer; touch-action:manipulation; font-weight:600; color:#fff; background:var(--accent); }}
  button:active {{ opacity:.88; }}
  button:disabled {{ background:var(--well); color:var(--muted); }}
  #cancelBtn,#retryBtn {{ width:auto; min-width:96px; padding:0 18px; background:var(--well); border:1px solid var(--rim); color:#f3f4f6; }}
  :focus-visible {{ outline:2px solid var(--accent); outline-offset:3px; }}
  #pinInput {{ color:white; background:var(--well); text-align:center; font-size:24px; letter-spacing:.28em; border:1px solid var(--rim); margin-bottom:12px; }}
  #totals {{ margin-top:20px; font-size:19px; font-weight:600; letter-spacing:-.015em; }}
  #status,#pinErr {{ margin:4px 0 0; }}
  .item {{ border-top:1px solid var(--rim); padding-top:14px; margin-top:14px; font-size:14px; }}
  .name {{ flex:1; min-width:0; font-weight:500; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }}
  .size {{ color:var(--muted); }}
  .result {{ overflow-wrap:anywhere; color:var(--accent); font-size:13px; }}
  .err,.err .result {{ color:#ef5350; }}
  .track {{ margin:8px 0 6px; height:6px; overflow:hidden; background:var(--well); border-radius:3px; }}
  .bar {{ height:100%; width:0; background:var(--accent); }}
  .err .bar {{ background:#ef5350; }}
</style>
</head>
<body>
  <header>JustMoveIt <span class="tag">Wi-Fi Files</span></header>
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
        <button id="retryBtn" type="button" hidden>Retry failed</button>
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
const retryBtn = byId('retryBtn');
const fileInput = byId('fileInput');
const list = byId('list');
const statusEl = byId('status');
const card = byId('card');
let activeXhr = null;
let stopRequested = false;
let failedQueue = [];

function showDrop() {{
  pinBox.hidden = true;
  byId('dropBox').hidden = false;
}}
if (authed && token) {{
  showDrop();
  if (history.replaceState && location.search.includes('t=')) {{
    history.replaceState(null, '', '/');
  }}
}}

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

retryBtn.onclick = () => {{
  if (failedQueue.length) handleFiles(failedQueue.slice());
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
  retryBtn.hidden = true;
  stopRequested = false;
  failedQueue = [];
  list.replaceChildren();
  const total = files.reduce((sum, file) => sum + file.size, 0);
  byId('totals').textContent = files.length + (files.length === 1 ? ' file' : ' files') + ' · ' + formatSize(total);
  statusEl.className = '';
  let saved = 0;
  let processed = 0;
  for (const [i, file] of files.entries()) {{
    if (stopRequested) {{
      failedQueue.push(...files.slice(i));
      break;
    }}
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
      failedQueue.push(file);
    }}
  }}
  activeXhr = null;
  cancelBtn.hidden = true;
  retryBtn.hidden = failedQueue.length === 0;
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
    xhr.timeout = 300000;
    xhr.setRequestHeader('X-Token', token);
    xhr.setRequestHeader('X-Filename', encodeURIComponent(file.name));
    if (typeof file.lastModified === 'number' && isFinite(file.lastModified) && file.lastModified > 0) {{
      xhr.setRequestHeader('X-Last-Modified', String(Math.floor(file.lastModified)));
    }}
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
    xhr.ontimeout = () => reject(new Error('Upload timed out — check Wi-Fi'));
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

    #[test]
    fn constant_time_compare_and_pin_lockout_work() {
        assert!(ct_eq("123456", "123456"));
        assert!(!ct_eq("123456", "123457"));
        assert!(!ct_eq("123456", "12345"));

        let mut rl = AuthRateLimiter::default();
        let ip: IpAddr = "192.168.1.9".parse().unwrap();
        let now = Instant::now();
        for _ in 0..MAX_PIN_FAILS {
            assert!(rl.check_locked(ip, now).is_none());
            rl.record_failure(ip, now);
        }
        assert!(rl.check_locked(ip, now).is_some());
        rl.record_success(ip);
        assert!(rl.check_locked(ip, now).is_none());
    }

    #[test]
    fn parse_client_last_modified_accepts_valid_ms_and_rejects_garbage() {
        let now = chrono::DateTime::from_timestamp(1_766_664_000, 0).unwrap();
        let nov_2024_ms = 1_731_924_000_000i64; // 2024-11-18T10:00:00Z
        let parsed = parse_client_last_modified(Some(&nov_2024_ms.to_string()), now);
        assert_eq!(parsed.timestamp_millis(), nov_2024_ms);

        // Epoch 0, pre-2000, far future, and non-numeric values safely fall back to `now`
        assert_eq!(parse_client_last_modified(Some("0"), now), now);
        assert_eq!(parse_client_last_modified(Some("500000000000"), now), now);
        assert_eq!(parse_client_last_modified(Some("9999999999999"), now), now);
        assert_eq!(parse_client_last_modified(Some("not-a-number"), now), now);
        assert_eq!(parse_client_last_modified(None, now), now);
    }
}
