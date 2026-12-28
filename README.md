<div align="center">

# JustMoveIt

**Ultra-lightweight native Rust Windows 11 app for one-click iPhone photo, video, and file backup, chronological auto-sorting, and storage cleanup.**

[![Release](https://img.shields.io/github/v/release/sscoob/JustMoveIt?style=flat-square&color=3B82F6&labelColor=0E0F12)](https://github.com/sscoob/JustMoveIt/releases/latest)
[![Windows CI](https://img.shields.io/github/actions/workflow/status/sscoob/JustMoveIt/ci.yml?style=flat-square&label=Windows%20CI&labelColor=0E0F12)](https://github.com/sscoob/JustMoveIt/actions)
[![License: MIT](https://img.shields.io/badge/License-MIT-white?style=flat-square&labelColor=0E0F12)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-4.06%20MB%20single%20exe-3B82F6?style=flat-square&labelColor=0E0F12)](#why-justmoveit)

**Zero iTunes · Zero Apple drivers · Zero iPhone app · Zero Electron/WebView2**

<br/>

<img src="docs/screenshots/usb-sync-oled.png" alt="JustMoveIt v2.2.0 Swiss Monochrome Utility UI (Dark)" width="820" />

<br/>

<img src="docs/screenshots/usb-sync-wide.png" alt="JustMoveIt v2.2.0 Wide Two-Column Split Workbench" width="820" />

<br/>

<img src="docs/screenshots/archive-spectrum-oled.png" alt="JustMoveIt v2.2.0 Activity, Archive Storage Spectrum & Integrity Check" width="820" />

</div>

---

## Download & Install (Windows 11)

Grab the latest release from **[GitHub Releases](https://github.com/sscoob/JustMoveIt/releases/latest)**:

| Option | File | Best For |
| :--- | :--- | :--- |
| **Windows Installer (Recommended)** | `JustMoveIt-Setup-2.2.0.exe` | Per-user install (no admin UAC), adds Start Menu & Windows Search shortcut + Settings → Apps entry |
| **Portable Single Exe** | `JustMoveIt.exe` (~4.06 MB) | Run anywhere, or run `JustMoveIt.exe --install` to register in Start Menu |

---

## Why JustMoveIt?

Manually dragging photos off an iPhone on Windows is slow, disorganized, and unreliable — and freeing iPhone storage safely without losing anything shouldn't require bloated software or paid subscriptions.

JustMoveIt talks directly to your plugged-in iPhone using native **Windows Portable Devices (WPD / PTP)** COM APIs in pure Rust (~70 MB RAM, 0% idle CPU) and turns iPhone backup + cleanup into one click.

### Key Features

- **Pipelined High-Speed WPD Engine (Bulk Scan + Sustained Throughput)**:
  - **Bulk WPD Scanning**: Uses `IPortableDevicePropertiesBulk` (with automatic `GetValues` fallback) + 256-object folder enumeration batches and immediate `S_FALSE` EOF breaks for faster scans and stream reads.
  - **Concurrent Background Verifier**: Streams the next file over USB while a dedicated background thread parses EXIF/MP4 dates, moves files, and verifies concurrently — keeping the USB pipe saturated.
  - **Batched iOS PTP Deletes + Auto Session Refresh**: Batches up to 48 verified deletes per WPD call with fail-closed per-item error checking and refreshes the WPD/PTP handle every 400 deletes to prevent long-run USB throttling.
- **Verify-Before-Delete Safety & iOS Edge-Case Protection**:
  - **Durable Manifest + SHA-256 Readback**: Streams to a same-volume `.jmi-part` staging file, computes SHA-256, flushes with `sync_all()` + durable `sync_data()` manifest commits before deleting anything from iPhone, and keeps strict rank barriers so originals delete before `IMG_E*` edits and `.AAE` sidecars.
  - **Zero-Byte & iOS `Automatic` Transcode Guards**: Never auto-deletes 0-byte items (possible iCloud placeholders), detects iOS `Automatic` HEIC→JPG / MOV→MP4 transcoding mismatches with instant **Keep Originals** guidance, warns when iPhone has `< 500 MB` free before copying, reminds you to empty **Recently Deleted** after Move runs, and flags slow `< 8 MB/s` transfers with a read-only USB/Defender tip.
- **Automatic Numbered Chronological Archive & True Capture Dates**:
  - Splits `Photos\`, `Videos\`, and `Files\` into oldest-to-newest numbered month folders (`00_2023-11_November` → `03_March, 2024` → `24_December, 2025` → `37_January, 2027`), reuses existing tagged folders like `11_November, 2024 (DONE)`, couples Live Photo `.HEIC`/`.MOV` pairs and `IMG_O`/`IMG_E` `.AAE` sidecars to the exact extracted EXIF date, and auto-creates future months.
  - Reads EXIF `DateTimeOriginal` + `OffsetTimeOriginal` (`.HEIC`, `.JPG`, `.PNG`, `.DNG`, `.CR2`, `.NEF`, `.ARW`, `.WebP`, `.AVIF`), Apple QuickTime `com.apple.quicktime.creationdate`, `udta`/`©day` atoms, ISO-BMFF `mvhd` atoms, and validated filename dates (`Screenshot 2025-12-24`, `IMG_20251224_143000.jpg`, `FB_IMG_<ms>`).
- **Swiss Monochrome Utility UI (Refined v2.2.0)**:
  - Calm matte dark (`#0E0F12`) and warm alabaster light (`#F6F6F4`) surfaces with ONE Swiss Cobalt (`#3B82F6` / `#2563EB`) accent, real `Segoe UI Semibold` + optically matched `CascadiaMono`, fixed left navigation rail (`62px` icon rail below `850px`), proportional storage reclaim bar, clickable **Folder Preview** rows with **per-folder skip checkboxes** (instant live recalculation of item count, media mix, storage reclaim & ETA), and responsive 2-column split workbench on wide monitors.
- **Archive Integrity Check, Storage Spectrum & 2-Pass Duplicate Audit**:
  - **Verify Archive** on **Activity** (archive-scoped so switching drives never triggers false missing alarms) and `--verify` / `--verify --deep` CLI: re-checks every file in `manifest.jsonl` for missing or altered files (fast size+presence check or full SHA-256 readback).
  - **Interactive Archive Storage Spectrum**: Stacked monthly byte chart with calibrated Y-axis (`Peak` / `50%` / `0`), Archive Health badges (0-byte / unreadable / orphan sidecars), hover inspection, and click-to-open in Explorer.
  - **2-Pass SHA-256 Duplicate Audit & COM `IFileOperation` Recycle Bin**: Preserves canonical originals (recognizing real camera numbers like `IMG_4821.HEIC`, paired `.AAE`/Live `.MOV` siblings, `(DONE)` folders, and chronological month order) and moves duplicates safely to the Windows Recycle Bin with `FOFX_RECYCLEONDELETE` (long-path safe, never permanently deletes if Recycle Bin is disabled).
- **Hardened Wi-Fi Files Drop & Organize PC Folder**:
  - Built-in local PIN + QR HTTP server with **Physical LAN Adapter Picker** (auto-ranks real Wi-Fi/Ethernet ahead of WSL2, Hyper-V, Tailscale & VPN adapters with a live switcher when 2+ adapters exist), real capture-date sorting for non-EXIF docs/screenshots via browser `X-Last-Modified`, 128-bit token, constant-time auth + PIN brute-force lockout, cross-site `Origin` protection on auth and uploads, bounded connections/headers, cached `ArchiveIndex`, mobile upload timeout + Retry Failed button, and injection-free UAC Private-network Firewall helper.
  - Drag-and-drop **Organize PC** auto-organizer with per-folder skip checkboxes, instant same-volume moves (NTFS mount-point aware via `GetVolumePathNameW`), 1-click OneDrive-aware Known Folder quick picks (`Downloads`, `Pictures`, `Desktop`), and automatic pruning of emptied nested subdirectories.

---

## Quick Start

1. Plug your iPhone into your Windows 11 PC via USB.
2. Unlock your iPhone and tap **Trust** if prompted.
3. On iPhone, set **Settings → Photos → Transfer to Mac or PC → Keep Originals** (recommended for maximum speed and zero transcoding errors).
4. Open **JustMoveIt** from Windows Search, review your **Folder preview**, pick **Move & Free Space** or **Backup Only**, and click **Move & Sort**.

> **Tip for big cleanups**: Set **iPhone Settings → Display & Brightness → Auto-Lock → Never** temporarily during multi-gigabyte Move runs so iOS doesn't lock mid-session and block deletes. After Move finishes, empty **Photos → Albums → Recently Deleted → Delete All** on your iPhone to reclaim the storage immediately.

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
- `JustMoveIt.exe --diagnose` — print connected WPD device & archive diagnostic summary
- `JustMoveIt.exe --audit` — run fast 2-pass SHA-256 duplicate audit across your archive
- `JustMoveIt.exe --verify [--deep]` — verify every file recorded in your sync manifest (`--deep` runs full SHA-256)
- `JustMoveIt.exe --sync-now` — run a headless USB transfer using saved settings (exits non-zero on errors)
- `JustMoveIt.exe --mock-device <folder>` — test UI against a local folder instead of a physical iPhone
- `JustMoveIt.exe --window-size <WxH>` — override initial window size (e.g. `1280x800`)

---

## License

[MIT](LICENSE)
