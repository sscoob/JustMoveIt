<div align="center">

# JustMoveIt

**Ultra-lightweight native Rust Windows 11 app for one-click iPhone photo, video, and file backup, chronological auto-sorting, and storage cleanup.**

[![Release](https://img.shields.io/github/v/release/sscoob/JustMoveIt?style=flat-square&color=18F260&labelColor=0D0D10)](https://github.com/sscoob/JustMoveIt/releases/latest)
[![Windows CI](https://img.shields.io/github/actions/workflow/status/sscoob/JustMoveIt/ci.yml?style=flat-square&label=Windows%20CI&labelColor=0D0D10)](https://github.com/sscoob/JustMoveIt/actions)
[![License: MIT](https://img.shields.io/badge/License-MIT-white?style=flat-square&labelColor=0D0D10)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-3.65%20MB%20single%20exe-orange?style=flat-square&labelColor=0D0D10)](#why-justmoveit)

**Zero iTunes Â· Zero Apple drivers Â· Zero iPhone app Â· Zero Electron/WebView2**

<br/>

<img src="docs/screenshots/usb-sync-oled.png" alt="JustMoveIt OLED Hardware UI" width="820" />

</div>

---

## Download & Install (Windows 11)

Grab the latest release from **[GitHub Releases](https://github.com/sscoob/JustMoveIt/releases/latest)**:

| Option | File | Best For |
| :--- | :--- | :--- |
| **Windows Installer (Recommended)** | `JustMoveIt-Setup-1.2.1.exe` | Per-user install (no admin UAC), adds Start Menu & Windows Search shortcut + Settings â†’ Apps entry |
| **Portable Single Exe** | `JustMoveIt.exe` (~3.65 MB) | Run anywhere, or run `JustMoveIt.exe --install` to register in Start Menu |

---

## Why JustMoveIt?

Manually dragging photos off an iPhone on Windows is slow, disorganized, and unreliable â€” and freeing iPhone storage safely without losing anything shouldn't require bloated software or paid subscriptions.

JustMoveIt talks directly to your plugged-in iPhone using native **Windows Portable Devices (WPD / PTP)** COM APIs in pure Rust (~75 MB RAM, 0% idle CPU) and turns iPhone backup + cleanup into one click.

### Key Features

- **Automatic Numbered Chronological Archive**: Splits `Photos\`, `Videos\`, and `Files\` into oldest-to-newest numbered month folders (`03_March, 2024` â†’ `24_December, 2025` â†’ `37_January, 2027`), automatically reuses existing tagged folders like `11_November, 2024 (DONE)`, pairs `.AAE`/`.XMP` edit sidecars with their matching media, and auto-creates future months.
- **True Capture Date (EXIF + Video Atoms)**: Reads embedded EXIF `DateTimeOriginal` (`.HEIC`, `.JPG`, `.PNG`, `.DNG`, `.WebP`, `.AVIF`) and QuickTime/MP4 `mvhd` creation atoms in local time so media always lands in the exact right month.
- **Verify-Before-Delete Safety**:
  1. Streams from iPhone to a same-volume `.jmi-part` staging file while computing SHA-256.
  2. Flushes to SSD with `sync_all()` and atomically renames into the destination folder (never overwrites collisions â€” auto-renames to `_2`, `_3`, etc.).
  3. Independently re-reads the final file from disk and verifies exact byte size + SHA-256 hash.
  4. Logs to append-only `%LOCALAPPDATA%\JustMoveIt\manifest.jsonl` and **only then** deletes from iPhone (deleting original media before `IMG_E*` edits and `.AAE` sidecars so iOS PTP removes edited triples cleanly).
- **Live Progress Bars Everywhere**: Determinate folder-by-folder progress bar with live item/GB counters and **Cancel** during USB iPhone scanning, plus tall ruler-ticked progress bars with `MB/s`, `ETA`, `Verified`, and `Freed` telemetry during transfers and PC folder organization.
- **Smart & Custom Filters (Instant <10ms Preview)**:
  - Presets: `All new items`, `Keep this month`, `Older than 30d`, `Older than 90d`, and **`Custom`**.
  - Custom rules: **Older than N days**, **Before date** (`YYYY-MM-DD`), **Date range** (`From` â†’ `To`), or **Any date** â€” combine with **Min File Size (MB)** (great for clearing huge videos first) and one-click **Photos / Videos / Files** toggles.
- **Wi-Fi Files Drop (Built-in QR Server)**: Apple's USB PTP only exposes Camera Roll (`DCIM`), never the iOS **Files** app. Start the built-in local PIN + QR server, scan with your iPhone Camera, and send PDFs, ZIPs, Voice Memos, or docs straight into your sorted archive â€” zero iPhone app needed.
- **Organize PC Folder**: Point JustMoveIt at any messy existing folder on your PC to auto-sort it into your numbered archive with full SHA-256 verification.
- **Built-in Comfort & Guards**: 256 MB free-space safety guard before starting, Windows Keep-Awake during long transfers, optional completion chime, and OLED Dark / Light themes.

---

## Quick Start

1. Plug your iPhone into your Windows 11 PC via USB.
2. Unlock your iPhone and tap **Trust** if prompted.
3. Open **JustMoveIt** from Windows Search.
4. Watch the live scan bar finish, review your **Chronological Sorting Preview**, pick **Backup Only** or **Move & Free Space**, and click **Move & Sort**.

> **Tip for big cleanups**: Set **iPhone Settings â†’ Display & Brightness â†’ Auto-Lock â†’ Never** temporarily during multi-gigabyte Move runs so iOS doesn't lock mid-session and block deletes. You can safely click **Stop Safely** anytime and resume later â€” completed files are already verified and logged.

---

## Build From Source

### Requirements
- Windows 11 (x64)
- [Rust toolchain](https://rustup.rs/) (stable)
- Optional: [Inno Setup 6](https://jrsoftware.org/isinfo.php) (to package `JustMoveIt-Setup-*.exe`)

### Commands
```powershell
# Run strict Clippy + all 24 unit & integration tests + release binary + installer
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

### Useful CLI Flags
- `JustMoveIt.exe --version` â€” print version
- `JustMoveIt.exe --install` / `--uninstall` â€” per-user Start Menu + Uninstall registry setup
- `JustMoveIt.exe --mock-device <folder>` â€” test UI against a local folder instead of a physical iPhone
- `JustMoveIt.exe --diagnose` â€” print connected WPD device & archive diagnostic summary

---

## License

[MIT](LICENSE)
