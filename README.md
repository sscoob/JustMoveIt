<div align="center">

# JustMoveIt

**Ultra-lightweight native Rust Windows 11 app for one-click iPhone photo, video, and file backup, chronological auto-sorting, and storage cleanup.**

[![Release](https://img.shields.io/github/v/release/sscoob/JustMoveIt?style=flat-square&color=3B82F6&labelColor=0E0F12)](https://github.com/sscoob/JustMoveIt/releases/latest)
[![Windows CI](https://img.shields.io/github/actions/workflow/status/sscoob/JustMoveIt/ci.yml?style=flat-square&label=Windows%20CI&labelColor=0E0F12)](https://github.com/sscoob/JustMoveIt/actions)
[![License: MIT](https://img.shields.io/badge/License-MIT-white?style=flat-square&labelColor=0E0F12)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-3.95%20MB%20single%20exe-3B82F6?style=flat-square&labelColor=0E0F12)](#why-justmoveit)

**Zero iTunes · Zero Apple drivers · Zero iPhone app · Zero Electron/WebView2**

<br/>

<img src="docs/screenshots/usb-sync-oled.png" alt="JustMoveIt v2.0.0 Swiss Monochrome Utility UI (Dark)" width="820" />

<br/>

<img src="docs/screenshots/usb-sync-wide.png" alt="JustMoveIt v2.0.0 Wide Two-Column Split Workbench" width="820" />

<br/>

<img src="docs/screenshots/archive-spectrum-oled.png" alt="JustMoveIt v2.0.0 Activity & Archive Storage Spectrum" width="820" />

</div>

---

## Download & Install (Windows 11)

Grab the latest release from **[GitHub Releases](https://github.com/sscoob/JustMoveIt/releases/latest)**:

| Option | File | Best For |
| :--- | :--- | :--- |
| **Windows Installer (Recommended)** | `JustMoveIt-Setup-2.0.0.exe` | Per-user install (no admin UAC), adds Start Menu & Windows Search shortcut + Settings → Apps entry |
| **Portable Single Exe** | `JustMoveIt.exe` (~3.95 MB) | Run anywhere, or run `JustMoveIt.exe --install` to register in Start Menu |

---

## Why JustMoveIt?

Manually dragging photos off an iPhone on Windows is slow, disorganized, and unreliable — and freeing iPhone storage safely without losing anything shouldn't require bloated software or paid subscriptions.

JustMoveIt talks directly to your plugged-in iPhone using native **Windows Portable Devices (WPD / PTP)** COM APIs in pure Rust (~75 MB RAM, 0% idle CPU) and turns iPhone backup + cleanup into one click.

### Key Features

- **Pipelined High-Speed Engine (Sustained Throughput)**:
  - **Concurrent Background Verifier**: Streams the next file over USB while a dedicated background thread parses EXIF/MP4 dates, moves files, and runs full disk SHA-256 verification concurrently — keeping the USB pipe saturated.
  - **Batched iOS PTP Deletes + Auto Session Refresh**: Batches up to 48 verified deletes per WPD call (avoiding per-file iOS SQLite thrash) and refreshes the WPD/PTP handle every 400 deletes to prevent long-run USB throttling.
  - **Zero-Alloc Buffered I/O**: Cached WPD COM interfaces, reusable 1–2 MB I/O buffers, NTFS extent pre-allocation, persistent buffered `manifest.jsonl` writes, `opt-level = 3` SHA-256 hashing, and a 5-second sliding-window live speed meter.
- **Automatic Numbered Chronological Archive**: Splits `Photos\`, `Videos\`, and `Files\` into oldest-to-newest numbered month folders (`03_March, 2024` → `24_December, 2025` → `37_January, 2027`), automatically reuses existing tagged folders like `11_November, 2024 (DONE)`, pairs `.AAE`/`.XMP` edit sidecars with their matching media, and auto-creates future months.
- **True Capture Date (EXIF + Apple QuickTime `creationdate` + MP4 `mvhd` + Filename Fallback)**: Reads embedded EXIF `DateTimeOriginal` (`.HEIC`, `.JPG`, `.PNG`, `.DNG`, `.WebP`, `.AVIF`), Apple's timezone-aware `com.apple.quicktime.creationdate`, ISO-BMFF `mvhd` creation atoms, and date-stamped filenames (`Screenshot 2025-12-24`, `IMG_20251224_143000.jpg`) directly on staged USB & Wi-Fi Drop files so media always lands in the exact right month.
- **Verify-Before-Delete Safety**: Every file streams to a same-volume `.jmi-part` staging file, computes SHA-256, flushes with `sync_all()` in Move mode, atomically renames (collision-safe `_2`/`_3`), independently re-reads from SSD to verify size + SHA-256, logs to `%LOCALAPPDATA%\JustMoveIt\manifest.jsonl`, and **only then** deletes from iPhone (originals before `IMG_E*` edits and `.AAE` sidecars).
- **Swiss Monochrome Utility UI (v2.0.0 Overhaul)**: Calm matte dark (`#0E0F12`) and warm alabaster light (`#F6F6F4`) surfaces with ONE refined Swiss Cobalt (`#3B82F6` / `#2563EB`) accent color, fixed left navigation rail with custom `1.5px` vector stroke icons + persistent iPhone/archive status footer, responsive bounded layout (centered Standby empty state + automatic two-column split workbench on wide/maximized monitors), and zero nested card clutter.
- **Native Windows 11 Integration (`DWM` + `ITaskbarList3` + Single-Instance Guard)**: Seamless native Win11 titlebar sync (`#121317` dark / `#F6F6F4` light), live Taskbar icon progress bar + live window-title progress (`% · MB/s · ETA`) during transfers, subtle unfocused taskbar flash on finish, and a data-dir-scoped Win32 single-instance guard that focuses the running window instead of causing WPD `ERROR_BUSY` device conflicts.
- **Interactive Archive Storage Spectrum, 2-Pass SHA-256 Duplicate Audit & CSV Export**: Live monthly OLED bar chart on the **Activity** tab stacked by exact byte share (Photos green / Videos orange / Files silver — hover to inspect, click to open month in Explorer), a fast 2-pass size + SHA-256 **Duplicate Audit** that preserves canonical originals (`[KEEP]`) and safely moves exact duplicates to the **Windows Recycle Bin** (`FOF_ALLOWUNDO`, 100% recoverable), plus one-click **Export CSV** for your full transfer audit log.
- **Self-Compacting Sync Memory & Remembered Window Size**: Deduplicated manifest storage with automatic & one-click compaction + health telemetry in **Settings**, expandable transfer receipt warnings, and remembered window dimensions across restarts.
- **Live Reclaim Projection, Calibrated Pre-Transfer ETA & Expandable Folder Inspector**: Ruler-ticked iPhone Storage gauge projects exact `Before → After FREE (+GB FREED)` space with a glowing hatched neon reclaim zone, paired with an inline Media Mix strip + calibrated pre-transfer USB ETA (`~Xm est.`), a **Recent Archives** quick-switcher dropdown, natural 100+ month sorting with a **`Chronological` / `Largest First`** preview toggle, proportional per-folder storage underlines, and expandable `▸` top-5 largest file inspection before transferring.
- **Live Stage Pipeline & Verified Transfer Receipt**: Active transfers display a 3-step OLED pipeline (`01 COPY → 02 SHA-256 VERIFY → 03 FREE SPACE`) and oscilloscope throughput sparkline with live peak `MB/s`, finishing with a 3-tile Verified Transfer Receipt (elapsed time, peak speed, created folders, and one-click **Copy Receipt**).
- **Smart & Custom Filters (Instant <10ms Preview)**: Presets (`All new items`, `Keep this month`, `Older than 30d`, `Older than 90d`) + **`Custom`** (`Older than N days`, `Before date`, `Date range`, `Any date`, `Min file size MB`), instant `Photos / Videos / Files` toggles, one-click **`Heavy Videos ≥50MB`** storage-buster preset, and multi-device USB selector when multiple Apple devices are connected.
- **Wi-Fi Files Drop & Hardened Organize PC Folder**: Built-in local PIN + QR server (crisp single-frame quiet-zone QR) for iOS **Files** app documents (zero iPhone app) with live destination/layout sync, SHA-256 duplicate detection, EXIF capture timestamp preservation, live `MB/s` + Cancel + drag-and-drop on the OLED mobile page, and one-click Private-network Windows Firewall setup — plus an instant same-volume PC folder auto-organizer with 1-click Windows Known Folder quick picks (`Downloads`, `Pictures`, `Desktop`, OneDrive-aware) and symlink/junction + depth-cap safety.

---

## Quick Start

1. Plug your iPhone into your Windows 11 PC via USB.
2. Unlock your iPhone and tap **Trust** if prompted.
3. Open **JustMoveIt** from Windows Search.
4. Watch the live scan bar finish, review your **Chronological Sorting Preview**, pick **Backup Only** or **Move & Free Space**, and click **Move & Sort**.

> **Tip for big cleanups**: Set **iPhone Settings → Display & Brightness → Auto-Lock → Never** temporarily during multi-gigabyte Move runs so iOS doesn't lock mid-session and block deletes. You can safely click **Stop Safely** anytime and resume later — completed files are already verified and logged.

---

## Build From Source

### Requirements
- Windows 11 (x64)
- [Rust toolchain](https://rustup.rs/) (stable)
- Optional: [Inno Setup 6](https://jrsoftware.org/isinfo.php) (to package `JustMoveIt-Setup-*.exe`)

### Commands
```powershell
# Run strict Clippy + all unit & integration tests + release binary + installer
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

### Useful CLI Flags
- `JustMoveIt.exe --help` / `--version` — print CLI usage or version
- `JustMoveIt.exe --install` / `--uninstall` — per-user Start Menu + Uninstall registry setup
- `JustMoveIt.exe --mock-device <folder>` — test UI against a local folder instead of a physical iPhone
- `JustMoveIt.exe --diagnose` — print connected WPD device & archive diagnostic summary
- `JustMoveIt.exe --audit` — run fast 2-pass SHA-256 duplicate audit across your archive

---

## License

[MIT](LICENSE)
