use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone, Utc};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn month_name(month: u32) -> &'static str {
    MONTH_NAMES
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("January")
}

pub fn month_short(month: u32) -> &'static str {
    MONTH_SHORT
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("Jan")
}

/// Parses a numbered month folder name like:
/// - "03_March, 2024"
/// - "24_December, 2025"
/// - "11_November, 2024 (DONE)"
/// - "105_September, 2032"
///
/// Returns `(sequence_number, year, month)`.
pub fn parse_numbered_month_folder(name: &str) -> Option<(i32, i32, u32)> {
    let trimmed = name.trim();
    let (prefix, rest) = trimmed.split_once('_')?;
    let seq: i32 = prefix.trim().parse().ok()?;
    if seq <= 0 {
        return None;
    }

    let rest_trim = rest.trim_start();
    let mut matched_month: Option<(u32, &str)> = None;
    for (idx, mname) in MONTH_NAMES.iter().enumerate() {
        // `get` (not `[..]`) so non-ASCII folder names never panic on a char boundary.
        if let (Some(head), Some(tail)) = (rest_trim.get(..mname.len()), rest_trim.get(mname.len()..)) {
            if head.eq_ignore_ascii_case(mname) {
                matched_month = Some(((idx + 1) as u32, tail));
                break;
            }
        }
    }
    let (month, after_month) = matched_month?;

    let year_part = after_month
        .trim_start_matches(|c: char| c == ',' || c.is_whitespace() || c == '-' || c == '_');
    let digits: String = year_part.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() != 4 {
        return None;
    }
    let year: i32 = digits.parse().ok()?;
    if !(1970..=2150).contains(&year) {
        return None;
    }

    Some((seq, year, month))
}

/// Natural chronological sort key for relative archive folder paths (e.g. `Photos\24_December, 2025`,
/// `Photos\100_April, 2032`) so `100_` sorts AFTER `99_` instead of before `24_`.
pub fn natural_folder_sort_key(rel_dir: &str) -> (String, u8, i32, i32, u32, String) {
    let (prefix, leaf) = match rel_dir.rsplit_once(['\\', '/']) {
        Some((p, l)) => (p.to_ascii_lowercase(), l),
        None => (String::new(), rel_dir),
    };
    let leaf_lower = leaf.to_ascii_lowercase();
    if let Some((seq, year, month)) = parse_numbered_month_folder(leaf) {
        (prefix, 1, seq, year, month, leaf_lower)
    } else if leaf_lower.starts_with("00_") {
        (prefix, 0, 0, 0, 0, leaf_lower)
    } else {
        (prefix, 2, 0, 0, 0, leaf_lower)
    }
}

/// Index of an archive root (e.g. `D:\iPhone Archive`) containing `Photos`, `Videos`, `Files`.
/// Discovers existing numbered folders (including user-tagged ones like `11_November, 2024 (DONE)`)
/// and infers the exact numbering anchor so new folders seamlessly continue the sequence.
#[derive(Debug, Clone)]
pub struct ArchiveIndex {
    /// Per-category map: category folder ("Photos" | "Videos" | "Files") -> ((year, month) -> existing folder name)
    existing_by_cat: HashMap<String, HashMap<(i32, u32), String>>,
    /// Global sequence offset: `seq = (year * 12 + month) + anchor_offset`.
    /// Default for start_year 2024: `-(2024 * 12)` so Jan 2024 = 1, Dec 2025 = 24, Dec 2026 = 36.
    anchor_offset: i32,
    pub detected_existing_folders: usize,
}

impl ArchiveIndex {
    pub fn scan(base_dir: &Path, fallback_start_year: i32) -> Self {
        let mut existing_by_cat: HashMap<String, HashMap<(i32, u32), String>> = HashMap::new();
        let mut offset_counts: HashMap<i32, usize> = HashMap::new();
        let mut total_detected = 0usize;

        for cat in ["Photos", "Videos", "Files"] {
            let cat_dir = base_dir.join(cat);
            let mut map: HashMap<(i32, u32), String> = HashMap::new();
            if let Ok(entries) = fs::read_dir(&cat_dir) {
                let mut names: Vec<String> = entries
                    .filter_map(Result::ok)
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect();
                names.sort();

                for name in names {
                    if let Some((seq, year, month)) = parse_numbered_month_folder(&name) {
                        let offset = seq - (year * 12 + month as i32);
                        *offset_counts.entry(offset).or_insert(0) += 1;
                        // Prefer keeping the first/canonical or tagged folder for this (year, month)
                        map.entry((year, month)).or_insert(name);
                        total_detected += 1;
                    }
                }
            }
            existing_by_cat.insert(cat.to_string(), map);
        }

        let anchor_offset = offset_counts
            .into_iter()
            // Tie-break on offset so the anchor is deterministic (HashMap order is random).
            .max_by_key(|(offset, count)| (*count, *offset))
            .map(|(offset, _)| offset)
            .unwrap_or(-(fallback_start_year * 12));

        Self {
            existing_by_cat,
            anchor_offset,
            detected_existing_folders: total_detected,
        }
    }

    /// Returns the exact numbered folder name for `(category, year, month)`.
    /// Reuses an existing folder (such as `11_November, 2024 (DONE)`) if one already exists!
    pub fn folder_name_for(&self, category: &str, year: i32, month: u32) -> (String, bool) {
        if let Some(cat_map) = self.existing_by_cat.get(category) {
            if let Some(existing) = cat_map.get(&(year, month)) {
                return (existing.clone(), false);
            }
        }

        let seq = (year * 12 + month as i32) + self.anchor_offset;
        let name = if seq >= 1 {
            format!("{:02}_{}, {}", seq, month_name(month), year)
        } else {
            // Dates older than start year sort cleanly ABOVE 01_January at the very top
            format!("00_{:04}-{:02}_{}", year, month, month_name(month))
        };
        (name, true)
    }

    /// Returns `(full_folder_path, relative_display_path, will_be_created)`.
    pub fn resolve_folder(
        &self,
        base_dir: &Path,
        category: &str,
        year: i32,
        month: u32,
    ) -> (PathBuf, String, bool) {
        let (folder_name, is_new_in_index) = self.folder_name_for(category, year, month);
        let full = base_dir.join(category).join(&folder_name);
        let rel = format!("{category}\\{folder_name}");
        let will_create = is_new_in_index && !full.exists();
        (full, rel, will_create)
    }

    /// Returns the inferred start year (where month `01` = January of that year).
    pub fn inferred_start_year(&self) -> i32 {
        (-self.anchor_offset).div_euclid(12)
    }
}

/// Ensures numbered month folders exist from `(start_year, start_month)` through `(end_year, end_month)`
/// for Photos, Videos, and Files without ever duplicating existing tagged folders like `(DONE)`.
/// Returns number of newly created folders.
pub fn precreate_month_folders(
    base_dir: &Path,
    start_year: i32,
    start_month: u32,
    end_year: i32,
    end_month: u32,
    categories: &[&str],
) -> Result<usize, String> {
    let index = ArchiveIndex::scan(base_dir, start_year);
    let mut created = 0usize;

    let mut y = start_year;
    let mut m = start_month.clamp(1, 12);
    let end_key = end_year * 12 + end_month.clamp(1, 12) as i32;

    while y * 12 + m as i32 <= end_key {
        for &cat in categories {
            let (full, _, will_create) = index.resolve_folder(base_dir, cat, y, m);
            if will_create || !full.exists() {
                fs::create_dir_all(&full)
                    .map_err(|e| format!("Failed creating {}: {e}", full.display()))?;
                created += 1;
            }
        }
        if m == 12 {
            y += 1;
            m = 1;
        } else {
            m += 1;
        }
    }

    Ok(created)
}

/// Monthly storage summary across `Photos`, `Videos`, and `Files` in the user's archive.
#[derive(Debug, Clone)]
pub struct ArchiveMonthStat {
    pub seq: i32,
    pub year: i32,
    pub month: u32,
    pub label: String,
    pub short_label: String,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub photo_bytes: u64,
    pub video_bytes: u64,
    pub file_bytes: u64,
    pub total_bytes: u64,
    pub primary_folder: PathBuf,
}

/// Complete snapshot of the archive directory for the Activity storage spectrum and health tiles.
#[derive(Debug, Clone, Default)]
pub struct ArchiveSnapshot {
    pub root: PathBuf,
    pub months: Vec<ArchiveMonthStat>,
    pub total_files: usize,
    pub total_bytes: u64,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub photo_bytes: u64,
    pub video_bytes: u64,
    pub file_bytes: u64,
}

/// Scans `base_dir` to build a chronological monthly breakdown of the user's archive.
/// Supports both Numbered Months (`Photos/24_December, 2025`) and Year/Month (`2025/2025-12`).
pub fn scan_archive_snapshot(base_dir: &Path) -> ArchiveSnapshot {
    use crate::model::MediaKind;
    use std::collections::BTreeMap;

    let mut snap = ArchiveSnapshot {
        root: base_dir.to_path_buf(),
        ..ArchiveSnapshot::default()
    };
    if !base_dir.is_dir() {
        return snap;
    }

    struct Acc {
        seq: i32,
        label: String,
        photo_count: usize,
        video_count: usize,
        file_count: usize,
        photo_bytes: u64,
        video_bytes: u64,
        file_bytes: u64,
        total_bytes: u64,
        primary_folder: PathBuf,
        primary_bytes: u64,
    }

    let mut by_month: BTreeMap<(i32, u32), Acc> = BTreeMap::new();

    let mut ingest_folder =
        |year: i32, month: u32, seq: i32, label: String, folder: &Path| -> bool {
            let Ok(entries) = fs::read_dir(folder) else {
                return false;
            };
            let mut dir_bytes = 0u64;
            let mut dir_photos = 0usize;
            let mut dir_videos = 0usize;
            let mut dir_files = 0usize;
            let mut dir_photo_bytes = 0u64;
            let mut dir_video_bytes = 0u64;
            let mut dir_file_bytes = 0u64;
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name.ends_with(".jmi-part") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let sz = meta.len();
                dir_bytes = dir_bytes.saturating_add(sz);
                match MediaKind::classify(&name) {
                    MediaKind::Photo | MediaKind::Sidecar => {
                        dir_photos += 1;
                        dir_photo_bytes = dir_photo_bytes.saturating_add(sz);
                        snap.photo_count += 1;
                        snap.photo_bytes = snap.photo_bytes.saturating_add(sz);
                    }
                    MediaKind::Video => {
                        dir_videos += 1;
                        dir_video_bytes = dir_video_bytes.saturating_add(sz);
                        snap.video_count += 1;
                        snap.video_bytes = snap.video_bytes.saturating_add(sz);
                    }
                    MediaKind::File => {
                        dir_files += 1;
                        dir_file_bytes = dir_file_bytes.saturating_add(sz);
                        snap.file_count += 1;
                        snap.file_bytes = snap.file_bytes.saturating_add(sz);
                    }
                }
            }

            let dir_count = dir_photos + dir_videos + dir_files;
            if dir_count == 0 {
                return false;
            }
            snap.total_files += dir_count;
            snap.total_bytes = snap.total_bytes.saturating_add(dir_bytes);

            by_month
                .entry((year, month))
                .and_modify(|acc| {
                    acc.photo_count += dir_photos;
                    acc.video_count += dir_videos;
                    acc.file_count += dir_files;
                    acc.photo_bytes = acc.photo_bytes.saturating_add(dir_photo_bytes);
                    acc.video_bytes = acc.video_bytes.saturating_add(dir_video_bytes);
                    acc.file_bytes = acc.file_bytes.saturating_add(dir_file_bytes);
                    acc.total_bytes = acc.total_bytes.saturating_add(dir_bytes);
                    if dir_bytes > acc.primary_bytes {
                        acc.primary_bytes = dir_bytes;
                        acc.primary_folder = folder.to_path_buf();
                    }
                })
                .or_insert_with(|| Acc {
                    seq,
                    label,
                    photo_count: dir_photos,
                    video_count: dir_videos,
                    file_count: dir_files,
                    photo_bytes: dir_photo_bytes,
                    video_bytes: dir_video_bytes,
                    file_bytes: dir_file_bytes,
                    total_bytes: dir_bytes,
                    primary_folder: folder.to_path_buf(),
                    primary_bytes: dir_bytes,
                });
            true
        };

    // 1. Primary layout: Photos / Videos / Files -> numbered month folders
    let mut found_primary = false;
    for cat in ["Photos", "Videos", "Files"] {
        let cat_dir = base_dir.join(cat);
        let Ok(entries) = fs::read_dir(&cat_dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some((seq, year, month)) = parse_numbered_month_folder(&name) {
                if ingest_folder(year, month, seq, name, &entry.path()) {
                    found_primary = true;
                }
            }
        }
    }

    // 2. Fallback layout: Year/YYYY-MM if no numbered month folders held files
    if !found_primary {
        if let Ok(year_entries) = fs::read_dir(base_dir) {
            for y_entry in year_entries.filter_map(Result::ok) {
                if !y_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let y_name = y_entry.file_name().to_string_lossy().to_string();
                let Ok(year) = y_name.parse::<i32>() else {
                    continue;
                };
                if !(1970..=2150).contains(&year) {
                    continue;
                }
                if let Ok(m_entries) = fs::read_dir(y_entry.path()) {
                    for m_entry in m_entries.filter_map(Result::ok) {
                        if !m_entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                            continue;
                        }
                        let m_name = m_entry.file_name().to_string_lossy().to_string();
                        if let Some((yy, mm)) = m_name.split_once('-') {
                            if yy.parse::<i32>().ok() == Some(year) {
                                if let Ok(month) = mm.parse::<u32>() {
                                    if (1..=12).contains(&month) {
                                        let lbl = format!("{}, {}", month_name(month), year);
                                        ingest_folder(year, month, 0, lbl, &m_entry.path());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    snap.months = by_month
        .into_iter()
        .map(|((year, month), acc)| ArchiveMonthStat {
            seq: acc.seq,
            year,
            month,
            label: acc.label,
            short_label: format!("{} '{:02}", month_short(month), year.rem_euclid(100)),
            photo_count: acc.photo_count,
            video_count: acc.video_count,
            file_count: acc.file_count,
            photo_bytes: acc.photo_bytes,
            video_bytes: acc.video_bytes,
            file_bytes: acc.file_bytes,
            total_bytes: acc.total_bytes,
            primary_folder: acc.primary_folder,
        })
        .collect();

    snap
}

/// A group of byte-for-byte identical (SHA-256 verified) files inside an archive.
#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub file_size: u64,
    /// Canonical file that is ALWAYS preserved.
    pub keep: PathBuf,
    /// Exact duplicate copies safe to send to the Recycle Bin.
    pub duplicates: Vec<PathBuf>,
}

impl DuplicateGroup {
    pub fn wasted_bytes(&self) -> u64 {
        self.file_size.saturating_mul(self.duplicates.len() as u64)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DuplicateAuditProgress {
    pub stage: String,
    pub scanned_files: usize,
    pub hashed_files: usize,
    pub candidates_total: usize,
}

#[derive(Debug, Clone, Default)]
pub struct DuplicateAuditResult {
    pub root: PathBuf,
    pub scanned_files: usize,
    pub hashed_candidates: usize,
    pub groups: Vec<DuplicateGroup>,
    pub duplicate_file_count: usize,
    pub reclaimable_bytes: u64,
    pub cancelled: bool,
}

/// Fast 2-pass exact duplicate scanner across an archive directory:
/// - Pass 1 indexes non-empty files by byte size (zero file reads for unique sizes).
/// - Pass 2 uses a quick 64 KB head+tail pre-filter for large files, then full SHA-256 readback.
///
/// Never modifies or deletes any file.
pub fn scan_archive_duplicates(
    base_dir: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: &mut dyn FnMut(DuplicateAuditProgress),
) -> DuplicateAuditResult {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let mut result = DuplicateAuditResult {
        root: base_dir.to_path_buf(),
        ..DuplicateAuditResult::default()
    };
    if !base_dir.is_dir() {
        return result;
    }

    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut stack = vec![base_dir.to_path_buf()];
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    on_progress(DuplicateAuditProgress {
        stage: "Indexing archive file sizes...".to_string(),
        ..DuplicateAuditProgress::default()
    });

    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            return result;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name.ends_with(".jmi-part") {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let sz = meta.len();
                if sz == 0 {
                    continue;
                }
                result.scanned_files += 1;
                by_size.entry(sz).or_default().push(entry.path());

                if last_emit.elapsed() >= Duration::from_millis(75) {
                    last_emit = Instant::now();
                    on_progress(DuplicateAuditProgress {
                        stage: "Indexing archive file sizes...".to_string(),
                        scanned_files: result.scanned_files,
                        ..DuplicateAuditProgress::default()
                    });
                }
            }
        }
    }

    // Collect size-collision buckets (2+ files with identical byte size)
    let size_buckets: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .collect();
    let candidates_total: usize = size_buckets.iter().map(|(_, p)| p.len()).sum();

    on_progress(DuplicateAuditProgress {
        stage: "SHA-256 verifying size matches...".to_string(),
        scanned_files: result.scanned_files,
        hashed_files: 0,
        candidates_total,
    });

    let mut io_buf = vec![0u8; 1024 * 1024];
    let mut hashed_files = 0usize;

    for (file_size, paths) in size_buckets {
        if cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            return result;
        }

        // Quick 64 KB head + 64 KB tail pre-filter for large files (> 256 KB) to skip full reads of distinct videos
        let sub_buckets: Vec<Vec<PathBuf>> = if file_size > 256 * 1024 {
            let mut quick: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
            for p in paths {
                if cancel.load(Ordering::Relaxed) {
                    result.cancelled = true;
                    return result;
                }
                if let Some(fp) = quick_head_tail_hash(&p, file_size) {
                    quick.entry(fp).or_default().push(p);
                }
            }
            quick.into_values().filter(|v| v.len() >= 2).collect()
        } else {
            vec![paths]
        };

        for bucket in sub_buckets {
            let mut by_sha: HashMap<String, Vec<PathBuf>> = HashMap::new();
            for p in bucket {
                if cancel.load(Ordering::Relaxed) {
                    result.cancelled = true;
                    return result;
                }
                if let Ok((actual_sz, sha)) = crate::engine::sha256_file_with_buf(&p, &mut io_buf) {
                    if actual_sz == file_size {
                        by_sha.entry(sha).or_default().push(p);
                    }
                }
                hashed_files += 1;
                result.hashed_candidates = hashed_files;
                if last_emit.elapsed() >= Duration::from_millis(75) {
                    last_emit = Instant::now();
                    on_progress(DuplicateAuditProgress {
                        stage: "SHA-256 verifying size matches...".to_string(),
                        scanned_files: result.scanned_files,
                        hashed_files,
                        candidates_total,
                    });
                }
            }

            for (sha256, mut dup_paths) in by_sha {
                if dup_paths.len() < 2 {
                    continue;
                }
                dup_paths.sort_by_key(|p| canonical_keeper_rank(p));
                let keep = dup_paths.remove(0);
                let wasted = file_size.saturating_mul(dup_paths.len() as u64);
                result.duplicate_file_count += dup_paths.len();
                result.reclaimable_bytes = result.reclaimable_bytes.saturating_add(wasted);
                result.groups.push(DuplicateGroup {
                    sha256,
                    file_size,
                    keep,
                    duplicates: dup_paths,
                });
            }
        }
    }

    // Show highest-reclaim duplicate groups first
    result.groups.sort_by(|a, b| {
        b.wasted_bytes()
            .cmp(&a.wasted_bytes())
            .then_with(|| a.keep.cmp(&b.keep))
    });
    result
}

fn quick_head_tail_hash(path: &Path, file_size: u64) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut f = File::open(path).ok()?;
    let mut chunk = [0u8; 64 * 1024];
    let mut hasher = Sha256::new();
    let n1 = f.read(&mut chunk).ok()?;
    hasher.update(&chunk[..n1]);
    if file_size > (64 * 1024) as u64 {
        f.seek(SeekFrom::Start(file_size - (64 * 1024) as u64))
            .ok()?;
        let n2 = f.read(&mut chunk).ok()?;
        hasher.update(&chunk[..n2]);
    }
    Some(hasher.finalize().into())
}

/// Ranks duplicate paths so the cleanest original copy sorts FIRST and is preserved as `keep`:
/// 1. Original filename (no `_2`..`_9999` collision suffix) before suffixed copies
/// 2. Inside a `(DONE)`-tagged folder before untagged duplicates
/// 3. Shorter path, then earliest lexicographical path (oldest numbered month first)
fn canonical_keeper_rank(path: &Path) -> (bool, bool, usize, String) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let has_collision_suffix = stem
        .rsplit_once('_')
        .and_then(|(_, num)| num.parse::<u32>().ok())
        .is_some_and(|n| (2..=9999).contains(&n));
    let full = path.to_string_lossy().to_string();
    let in_done_folder = full.to_ascii_uppercase().contains("(DONE)");
    (has_collision_suffix, !in_done_folder, full.len(), full)
}

/// Extracts the true capture date from a local photo (EXIF DateTimeOriginal for JPEG/HEIC/PNG/TIFF/WebP/DNG)
/// or video (Apple QuickTime `com.apple.quicktime.creationdate` or ISO-BMFF `mvhd` atom),
/// then checks conservative filename date patterns (e.g. `IMG_20251224_143000.jpg`, `Screenshot 2025-12-24`),
/// falling back to `fallback`.
pub fn extract_media_date(path: &Path, fallback: DateTime<Utc>) -> DateTime<Utc> {
    let original_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    extract_media_date_for_name(path, original_name, fallback)
}

/// Like `extract_media_date`, but uses `original_name` for extension dispatch and filename date fallback.
/// Essential when reading from staged `.jmi-part` temp files whose on-disk extension is `.jmi-part`!
pub fn extract_media_date_for_name(
    path: &Path,
    original_name: &str,
    fallback: DateTime<Utc>,
) -> DateTime<Utc> {
    let ext = Path::new(original_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "jpg" | "jpeg" | "heic" | "heif" | "tif" | "tiff" | "png" | "webp" | "dng" | "avif" => {
            if let Some(dt) = read_exif_datetime(path) {
                return dt;
            }
        }
        "mov" | "mp4" | "m4v" | "3gp" => {
            if let Some(dt) = read_mp4_datetime(path) {
                return dt;
            }
        }
        _ => {}
    }

    if let Some(dt) = extract_filename_date(original_name) {
        return dt;
    }

    fallback
}

/// Conservative capture-date extraction from common date-stamped filenames (e.g. `IMG_20251224_143012.jpg`,
/// `VID_20251224_143012.mp4`, `Screenshot 2025-12-24 143012.png`, `WhatsApp Image 2025-12-24 at ...`).
/// Strictly validates calendar dates (`2000..=2099`) and ignores plain sequence numbers like `IMG_4821.HEIC`.
pub fn extract_filename_date(filename: &str) -> Option<DateTime<Utc>> {
    use chrono::NaiveDate;
    let stem = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let bytes = stem.as_bytes();

    // 1. Separated YYYY-MM-DD or YYYY_MM_DD or YYYY.MM.DD (bounded by non-digits)
    if bytes.len() >= 10 {
        for i in 0..=bytes.len() - 10 {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 10 < bytes.len() && bytes[i + 10].is_ascii_digit();
            if prev_digit || next_digit {
                continue;
            }
            let sep1 = bytes[i + 4];
            let sep2 = bytes[i + 7];
            if sep1 == sep2 && matches!(sep1, b'-' | b'_' | b'.') {
                if let (Ok(y), Ok(m), Ok(d)) = (
                    std::str::from_utf8(&bytes[i..i + 4]).ok()?.parse::<i32>(),
                    std::str::from_utf8(&bytes[i + 5..i + 7]).ok()?.parse::<u32>(),
                    std::str::from_utf8(&bytes[i + 8..i + 10]).ok()?.parse::<u32>(),
                ) {
                    if (2000..=2099).contains(&y) {
                        if let Some(nd) = NaiveDate::from_ymd_opt(y, m, d) {
                            let ndt = nd.and_hms_opt(12, 0, 0)?;
                            return Some(
                                Local
                                    .from_local_datetime(&ndt)
                                    .earliest()
                                    .map(|dt| dt.with_timezone(&Utc))
                                    .unwrap_or_else(|| Utc.from_utc_datetime(&ndt)),
                            );
                        }
                    }
                }
            }
        }
    }

    // 2. Compact YYYYMMDD (must be bounded by non-digits AND preceded by start/prefix or followed by time/sep)
    if bytes.len() >= 8 {
        for i in 0..=bytes.len() - 8 {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 8 < bytes.len() && bytes[i + 8].is_ascii_digit();
            if prev_digit || next_digit {
                continue;
            }
            if !bytes[i..i + 8].iter().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let y: i32 = std::str::from_utf8(&bytes[i..i + 4]).ok()?.parse().ok()?;
            let m: u32 = std::str::from_utf8(&bytes[i + 4..i + 6]).ok()?.parse().ok()?;
            let d: u32 = std::str::from_utf8(&bytes[i + 6..i + 8]).ok()?.parse().ok()?;
            if (2000..=2099).contains(&y) {
                if let Some(nd) = NaiveDate::from_ymd_opt(y, m, d) {
                    let ndt = nd.and_hms_opt(12, 0, 0)?;
                    return Some(
                        Local
                            .from_local_datetime(&ndt)
                            .earliest()
                            .map(|dt| dt.with_timezone(&Utc))
                            .unwrap_or_else(|| Utc.from_utc_datetime(&ndt)),
                    );
                }
            }
        }
    }

    None
}

fn read_exif_datetime(path: &Path) -> Option<DateTime<Utc>> {
    let file = File::open(path).ok()?;
    let mut bufreader = BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut bufreader).ok()?;

    for tag in [
        exif::Tag::DateTimeOriginal,
        exif::Tag::DateTimeDigitized,
        exif::Tag::DateTime,
    ] {
        if let Some(field) = exif.get_field(tag, exif::In::PRIMARY) {
            let s = field.display_value().to_string();
            if let Some(dt) = parse_exif_date_string(&s) {
                return Some(dt);
            }
        }
    }
    None
}

fn parse_exif_date_string(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim().trim_matches('"');
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y:%m:%d %H:%M:%S"] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            let local_dt = Local
                .from_local_datetime(&ndt)
                .earliest()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&ndt));
            return Some(local_dt);
        }
    }
    None
}

/// Reads video capture timestamp from a QuickTime / MP4 container:
/// prefers Apple's timezone-aware `moov -> meta -> com.apple.quicktime.creationdate`,
/// falling back to `moov -> mvhd` creation time (seconds since 1904-01-01 UTC).
fn read_mp4_datetime(path: &Path) -> Option<DateTime<Utc>> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut qt_date: Option<DateTime<Utc>> = None;
    let mut mvhd_date: Option<DateTime<Utc>> = None;
    scan_mp4_boxes(&mut f, 0, file_len, 0, &mut qt_date, &mut mvhd_date);
    qt_date.or(mvhd_date)
}

fn scan_mp4_boxes(
    f: &mut File,
    start: u64,
    end: u64,
    depth: usize,
    qt_date: &mut Option<DateTime<Utc>>,
    mvhd_date: &mut Option<DateTime<Utc>>,
) {
    if depth > 4 || start + 8 > end || qt_date.is_some() {
        return;
    }

    let mut pos = start;
    let mut hdr = [0u8; 8];
    while pos + 8 <= end {
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut hdr).is_err() {
            return;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = &hdr[4..8];

        let (box_size, header_len) = if size32 == 1 {
            if pos + 16 > end {
                return;
            }
            let mut ext = [0u8; 8];
            if f.read_exact(&mut ext).is_err() {
                return;
            }
            (u64::from_be_bytes(ext), 16u64)
        } else if size32 == 0 {
            (end - pos, 8u64)
        } else {
            (size32, 8u64)
        };

        if box_size < header_len || pos + box_size > end {
            return;
        }

        let payload_start = pos + header_len;
        let box_end = pos + box_size;

        if kind == b"moov" {
            scan_mp4_boxes(f, payload_start, box_end, depth + 1, qt_date, mvhd_date);
            if qt_date.is_some() {
                return;
            }
        } else if kind == b"meta" && qt_date.is_none() {
            let payload_len = box_end.saturating_sub(payload_start);
            if payload_len > 8 && payload_len <= 2 * 1024 * 1024 {
                let mut buf = vec![0u8; payload_len as usize];
                if f.seek(SeekFrom::Start(payload_start)).is_ok() && f.read_exact(&mut buf).is_ok()
                {
                    if let Some(dt) = parse_quicktime_meta_creation_date(&buf) {
                        *qt_date = Some(dt);
                        return;
                    }
                }
            }
        } else if kind == b"mvhd"
            && mvhd_date.is_none()
            && payload_start + 12 <= box_end
            && f.seek(SeekFrom::Start(payload_start)).is_ok()
        {
            let mut version_flags = [0u8; 4];
            if f.read_exact(&mut version_flags).is_ok() {
                let version = version_flags[0];
                let qt_secs: Option<u64> = if version == 1 {
                    let mut b8 = [0u8; 8];
                    f.read_exact(&mut b8).ok().map(|_| u64::from_be_bytes(b8))
                } else {
                    let mut b4 = [0u8; 4];
                    f.read_exact(&mut b4)
                        .ok()
                        .map(|_| u32::from_be_bytes(b4) as u64)
                };
                // Seconds between 1904-01-01 and 1970-01-01
                const QT_TO_UNIX: u64 = 2_082_844_800;
                if let Some(secs) = qt_secs {
                    if secs > QT_TO_UNIX + 946_684_800 {
                        let unix_secs = (secs - QT_TO_UNIX) as i64;
                        if let Some(dt) = DateTime::from_timestamp(unix_secs, 0) {
                            if dt.year() >= 2000 && dt.year() <= 2100 {
                                *mvhd_date = Some(dt);
                            }
                        }
                    }
                }
            }
        }

        pos = pos.saturating_add(box_size);
    }
}

/// Parses `com.apple.quicktime.creationdate` from a `moov -> meta` payload (both QuickTime raw `meta`
/// and ISO-BMFF fullbox 4-byte-prefixed `meta`).
fn parse_quicktime_meta_creation_date(meta_payload: &[u8]) -> Option<DateTime<Utc>> {
    // QuickTime `.mov` starts child atoms at offset 0; ISO-BMFF `.mp4` has 4 bytes version+flags first.
    let start_offset = if meta_payload.len() >= 8
        && matches!(&meta_payload[4..8], b"hdlr" | b"keys" | b"ilst")
    {
        0
    } else if meta_payload.len() >= 12
        && matches!(&meta_payload[8..12], b"hdlr" | b"keys" | b"ilst")
    {
        4
    } else {
        0
    };

    let mut target_key_idx: Option<u32> = None;
    let mut ilst_slice: Option<&[u8]> = None;

    let mut pos = start_offset;
    while pos + 8 <= meta_payload.len() {
        let sz = u32::from_be_bytes([
            meta_payload[pos],
            meta_payload[pos + 1],
            meta_payload[pos + 2],
            meta_payload[pos + 3],
        ]) as usize;
        if sz < 8 || pos + sz > meta_payload.len() {
            break;
        }
        let tag = &meta_payload[pos + 4..pos + 8];
        let body = &meta_payload[pos + 8..pos + sz];
        if tag == b"keys" && body.len() >= 8 {
            let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
            let mut kpos = 8usize;
            for idx in 1..=count {
                if kpos + 8 > body.len() {
                    break;
                }
                let ksz = u32::from_be_bytes([
                    body[kpos],
                    body[kpos + 1],
                    body[kpos + 2],
                    body[kpos + 3],
                ]) as usize;
                if ksz < 8 || kpos + ksz > body.len() {
                    break;
                }
                let key_name = &body[kpos + 8..kpos + ksz];
                if key_name == b"com.apple.quicktime.creationdate" {
                    target_key_idx = Some(idx);
                    break;
                }
                kpos += ksz;
            }
        } else if tag == b"ilst" {
            ilst_slice = Some(body);
        }
        pos += sz;
    }

    let (key_idx, ilst) = (target_key_idx?, ilst_slice?);
    let mut ipos = 0usize;
    while ipos + 8 <= ilst.len() {
        let isz =
            u32::from_be_bytes([ilst[ipos], ilst[ipos + 1], ilst[ipos + 2], ilst[ipos + 3]])
                as usize;
        if isz < 8 || ipos + isz > ilst.len() {
            break;
        }
        let item_idx = u32::from_be_bytes([
            ilst[ipos + 4],
            ilst[ipos + 5],
            ilst[ipos + 6],
            ilst[ipos + 7],
        ]);
        if item_idx == key_idx {
            let item_body = &ilst[ipos + 8..ipos + isz];
            let mut dpos = 0usize;
            while dpos + 16 <= item_body.len() {
                let dsz = u32::from_be_bytes([
                    item_body[dpos],
                    item_body[dpos + 1],
                    item_body[dpos + 2],
                    item_body[dpos + 3],
                ]) as usize;
                if dsz < 16 || dpos + dsz > item_body.len() {
                    break;
                }
                if &item_body[dpos + 4..dpos + 8] == b"data" {
                    let raw = std::str::from_utf8(&item_body[dpos + 16..dpos + dsz]).ok()?;
                    return parse_quicktime_iso_date(raw);
                }
                dpos += dsz;
            }
        }
        ipos += isz;
    }
    None
}

fn parse_quicktime_iso_date(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim().trim_matches('\0');
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        if (2000..=2100).contains(&dt.year()) {
            return Some(dt.with_timezone(&Utc));
        }
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%dT%H:%M:%S%.f%z"] {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            if (2000..=2100).contains(&dt.year()) {
                return Some(dt.with_timezone(&Utc));
            }
        }
    }
    parse_exif_date_string(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbered_month_folders_with_and_without_tags() {
        assert_eq!(parse_numbered_month_folder("03_March, 2024"), Some((3, 2024, 3)));
        assert_eq!(parse_numbered_month_folder("24_December, 2025"), Some((24, 2025, 12)));
        assert_eq!(
            parse_numbered_month_folder("11_November, 2024 (DONE)"),
            Some((11, 2024, 11))
        );
        assert_eq!(parse_numbered_month_folder("36_December, 2026"), Some((36, 2026, 12)));
        assert_eq!(parse_numbered_month_folder("random folder"), None);
        // Non-ASCII names must not panic on char-boundary slicing
        assert_eq!(parse_numbered_month_folder("05_Ñoño"), None);
        assert_eq!(parse_numbered_month_folder("01_日本の写真"), None);
        assert_eq!(parse_numbered_month_folder("02_Mayé"), None);
    }

    #[test]
    fn archive_index_reuses_done_folders_and_continues_sequence() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("Videos/11_November, 2024 (DONE)")).unwrap();
        fs::create_dir_all(tmp.path().join("Videos/24_December, 2025")).unwrap();
        fs::create_dir_all(tmp.path().join("Photos/03_March, 2024")).unwrap();

        let idx = ArchiveIndex::scan(tmp.path(), 2024);
        assert_eq!(idx.inferred_start_year(), 2024);

        // Reuses existing "(DONE)" folder instead of making a duplicate!
        assert_eq!(
            idx.folder_name_for("Videos", 2024, 11),
            ("11_November, 2024 (DONE)".to_string(), false)
        );
        // Matches existing December 2025
        assert_eq!(
            idx.folder_name_for("Videos", 2025, 12),
            ("24_December, 2025".to_string(), false)
        );
        // Creates future January 2027 seamlessly as 37_January, 2027
        assert_eq!(
            idx.folder_name_for("Photos", 2027, 1),
            ("37_January, 2027".to_string(), true)
        );
        // Handles pre-2024 date cleanly at the top (00_ prefix, no negative numbers)
        assert_eq!(
            idx.folder_name_for("Photos", 2023, 11),
            ("00_2023-11_November".to_string(), true)
        );
    }

    #[test]
    fn precreate_month_folders_skips_existing_tagged_folders() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("Videos/11_November, 2024 (DONE)")).unwrap();

        let created = precreate_month_folders(
            tmp.path(),
            2024,
            11,
            2025,
            1,
            &["Photos", "Videos"],
        )
        .unwrap();

        // 3 months * 2 cats = 6 total, minus 1 existing "(DONE)" = 5 created
        assert_eq!(created, 5);
        assert!(tmp.path().join("Videos/11_November, 2024 (DONE)").exists());
        assert!(!tmp.path().join("Videos/11_November, 2024").exists());
        assert!(tmp.path().join("Photos/11_November, 2024").exists());
        assert!(tmp.path().join("Videos/13_January, 2025").exists());
    }

    #[test]
    fn scan_archive_snapshot_aggregates_months_chronologically() {
        let tmp = tempfile::tempdir().unwrap();
        let nov_vid = tmp.path().join("Videos/11_November, 2024 (DONE)");
        let dec_pic = tmp.path().join("Photos/24_December, 2025");
        let dec_vid = tmp.path().join("Videos/24_December, 2025");
        let empty_mo = tmp.path().join("Photos/25_January, 2026");
        fs::create_dir_all(&nov_vid).unwrap();
        fs::create_dir_all(&dec_pic).unwrap();
        fs::create_dir_all(&dec_vid).unwrap();
        fs::create_dir_all(&empty_mo).unwrap();

        fs::write(nov_vid.join("CLIP_1.MOV"), vec![0u8; 5000]).unwrap();
        fs::write(dec_pic.join("IMG_1.HEIC"), vec![0u8; 1200]).unwrap();
        fs::write(dec_pic.join("IMG_2.JPG"), vec![0u8; 800]).unwrap();
        fs::write(dec_vid.join("CLIP_2.MOV"), vec![0u8; 9000]).unwrap();
        fs::write(dec_pic.join(".hidden.jmi-part"), vec![0u8; 9999]).unwrap();

        let snap = scan_archive_snapshot(tmp.path());
        assert_eq!(snap.months.len(), 2);
        assert_eq!(snap.total_files, 4);
        assert_eq!(snap.total_bytes, 16_000);
        assert_eq!(snap.photo_count, 2);
        assert_eq!(snap.video_count, 2);
        assert_eq!(snap.photo_bytes, 2_000);
        assert_eq!(snap.video_bytes, 14_000);

        assert_eq!(snap.months[0].short_label, "Nov '24");
        assert_eq!(snap.months[0].total_bytes, 5_000);
        assert_eq!(snap.months[1].short_label, "Dec '25");
        assert_eq!(snap.months[1].photo_count, 2);
        assert_eq!(snap.months[1].video_count, 1);
        assert_eq!(snap.months[1].total_bytes, 11_000);
        // Primary folder for Dec 25 should point to Videos since 9000 > 2000
        assert_eq!(snap.months[1].primary_folder, dec_vid);
    }

    #[test]
    fn duplicate_audit_finds_exact_matches_and_preserves_canonical_original() {
        let tmp = tempfile::tempdir().unwrap();
        let dec = tmp.path().join("Photos/24_December, 2025");
        let nov_done = tmp.path().join("Videos/11_November, 2024 (DONE)");
        let aug = tmp.path().join("Videos/32_August, 2026");
        fs::create_dir_all(&dec).unwrap();
        fs::create_dir_all(&nov_done).unwrap();
        fs::create_dir_all(&aug).unwrap();

        // Exact duplicate photo with `_2` suffix -> must keep IMG_001.JPG
        let photo_bytes = vec![42u8; 4096];
        fs::write(dec.join("IMG_001.JPG"), &photo_bytes).unwrap();
        fs::write(dec.join("IMG_001_2.JPG"), &photo_bytes).unwrap();

        // Same-size DIFFERENT photo -> must NOT be flagged as duplicate
        let diff_bytes = vec![99u8; 4096];
        fs::write(dec.join("IMG_002.JPG"), &diff_bytes).unwrap();

        // Large video (> 256 KB to exercise head+tail pre-filter) duplicated across folders -> must keep (DONE) folder copy
        let mut vid_bytes = vec![7u8; 300 * 1024];
        vid_bytes[150_000] = 200;
        fs::write(nov_done.join("CLIP.MOV"), &vid_bytes).unwrap();
        fs::write(aug.join("CLIP.MOV"), &vid_bytes).unwrap();

        // Same-size large video differing ONLY in the middle (identical head & tail!) -> must NOT falsely match
        let mut vid_mid_diff = vid_bytes.clone();
        vid_mid_diff[150_000] = 201;
        fs::write(aug.join("CLIP_OTHER.MOV"), &vid_mid_diff).unwrap();

        let cancel = std::sync::atomic::AtomicBool::new(false);
        let audit = scan_archive_duplicates(tmp.path(), &cancel, &mut |_| {});

        assert!(!audit.cancelled);
        assert_eq!(audit.scanned_files, 6);
        assert_eq!(audit.groups.len(), 2);
        assert_eq!(audit.duplicate_file_count, 2);
        assert_eq!(audit.reclaimable_bytes, (300 * 1024 + 4096) as u64);

        // Biggest reclaim first (the 300 KB video)
        assert_eq!(audit.groups[0].keep, nov_done.join("CLIP.MOV"));
        assert_eq!(audit.groups[0].duplicates, vec![aug.join("CLIP.MOV")]);

        // Second group keeps canonical non-suffixed photo
        assert_eq!(audit.groups[1].keep, dec.join("IMG_001.JPG"));
        assert_eq!(audit.groups[1].duplicates, vec![dec.join("IMG_001_2.JPG")]);
    }

    #[test]
    fn quicktime_creationdate_takes_priority_over_mvhd_and_works_on_staged_jmi_part() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = tmp.path().join(".CLIP_TEST.MOV.0.jmi-part");

        // Build a valid minimal QuickTime `moov` containing:
        // - `mvhd` with year 2026-08-01
        // - `meta` -> `keys` ("com.apple.quicktime.creationdate") + `ilst` ("2024-11-18T18:20:00+0800")
        fn wrap_box(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(payload);
            out
        }

        // mvhd version 0: 4B ver/flags + 4B creation_time (2026-08-01 UTC) + 4B mod_time
        let mvhd_unix: u64 = 1_785_542_400; // 2026-08-01
        let mvhd_qt: u32 = (mvhd_unix + 2_082_844_800) as u32;
        let mut mvhd_payload = vec![0u8; 12];
        mvhd_payload[4..8].copy_from_slice(&mvhd_qt.to_be_bytes());
        let mvhd = wrap_box(b"mvhd", &mvhd_payload);

        // keys box: 4B ver/flags + 4B entry_count(1) + key atom ("mdta" + "com.apple.quicktime.creationdate")
        let key_atom = wrap_box(b"mdta", b"com.apple.quicktime.creationdate");
        let mut keys_payload = Vec::new();
        keys_payload.extend_from_slice(&0u32.to_be_bytes());
        keys_payload.extend_from_slice(&1u32.to_be_bytes());
        keys_payload.extend_from_slice(&key_atom);
        let keys = wrap_box(b"keys", &keys_payload);

        // ilst box: entry key index 1 -> data box (4B type=1 utf8 + 4B locale=0 + date string)
        let mut data_payload = Vec::new();
        data_payload.extend_from_slice(&1u32.to_be_bytes());
        data_payload.extend_from_slice(&0u32.to_be_bytes());
        data_payload.extend_from_slice(b"2024-11-18T18:20:00+0800");
        let data_box = wrap_box(b"data", &data_payload);
        let ilst_item = wrap_box(&1u32.to_be_bytes(), &data_box);
        let ilst = wrap_box(b"ilst", &ilst_item);

        let mut meta_payload = Vec::new();
        meta_payload.extend_from_slice(&keys);
        meta_payload.extend_from_slice(&ilst);
        let meta = wrap_box(b"meta", &meta_payload);

        let mut moov_payload = Vec::new();
        moov_payload.extend_from_slice(&mvhd);
        moov_payload.extend_from_slice(&meta);
        let moov = wrap_box(b"moov", &moov_payload);
        fs::write(&staged, &moov).unwrap();

        let fallback = Utc::now();
        let extracted = extract_media_date_for_name(&staged, "CLIP_TEST.MOV", fallback);
        let local = extracted.with_timezone(&Local);
        assert_eq!((local.year(), local.month(), local.day()), (2024, 11, 18));
    }

    #[test]
    fn filename_date_fallback_parses_real_dates_and_ignores_sequence_numbers() {
        let d1 = extract_filename_date("IMG_20251224_143012.jpg").unwrap();
        assert_eq!((d1.with_timezone(&Local).year(), d1.with_timezone(&Local).month()), (2025, 12));

        let d2 = extract_filename_date("Screenshot 2024-03-19 091200.png").unwrap();
        assert_eq!((d2.with_timezone(&Local).year(), d2.with_timezone(&Local).month()), (2024, 3));

        let d3 = extract_filename_date("WhatsApp Image 2025-07-04 at 18.22.11.jpeg").unwrap();
        assert_eq!((d3.with_timezone(&Local).year(), d3.with_timezone(&Local).month()), (2025, 7));

        // Plain iPhone sequence numbers & invalid dates must return None
        assert!(extract_filename_date("IMG_4821.HEIC").is_none());
        assert!(extract_filename_date("IMG_99991231.JPG").is_none());
        assert!(extract_filename_date("CLIP_20251345.MOV").is_none());
        assert!(extract_filename_date("123456789012.png").is_none());
    }

    #[test]
    fn natural_folder_sort_orders_100_after_99_and_00_first() {
        let mut names = vec![
            "Photos\\100_April, 2032",
            "Photos\\24_December, 2025",
            "Photos\\03_March, 2024",
            "Photos\\00_2023-11_November",
            "Photos\\99_March, 2032",
        ];
        names.sort_by_key(|n| natural_folder_sort_key(n));
        assert_eq!(
            names,
            vec![
                "Photos\\00_2023-11_November",
                "Photos\\03_March, 2024",
                "Photos\\24_December, 2025",
                "Photos\\99_March, 2032",
                "Photos\\100_April, 2032",
            ]
        );
    }
}
