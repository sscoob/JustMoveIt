# JustMoveIt

Ultra-lightweight native Rust Windows 11 app for one-click iPhone photo, video, and file organization, backup, and storage cleanup.

## Highlights
- **Windows-only install**: Install once on Windows 11 — zero iTunes, zero Apple drivers, zero iPhone app needed.
- **Automatic Numbered Month Archive**: Auto-sorts Photos, Videos, and Files into chronological numbered folders (`Photos\03_March, 2024` … `24_December, 2025` … `37_January, 2027`), automatically reuses existing tagged folders like `11_November, 2024 (DONE)`, pairs `.AAE` edit sidecars with their photo/video, and auto-creates future months.
- **Live Sorting Preview**: Shows exact destination folders and `+ NEW` badges before you click Go, plus disk-space safety checks and age filters (`All new`, `Keep this month on iPhone`, `Older than 30/90 days`).
- **True Date Taken (EXIF + Video Atoms)**: Reads embedded EXIF `DateTimeOriginal` (JPEG/HEIC/PNG/DNG/WebP) and MP4/MOV `mvhd` creation timestamps so media lands in the right month even if file dates were altered.
- **Verify-before-delete safety**: Every file streams to a staging `.jmi-part`, computes SHA-256, flushes with `sync_all()`, re-reads from disk to verify size + hash, logs to append-only manifest, and only then deletes from iPhone.
- **Organize PC Folder**: Built-in tab to auto-sort any messy existing PC folder straight into your numbered archive with SHA-256 verification.
- **iPhone Files over Wi-Fi (Built-in QR Drop)**: Move PDFs, ZIPs, Voice Memos, and iOS Files app documents (which Apple hides from USB) straight into your numbered archive via a local PIN-protected QR page.
- **Comfort built in**: Keeps laptop awake during long transfers, optional gentle done chime, Light/Dark mode, 3.55 MB single native binary.

## Install
- Run `dist\JustMoveIt-Setup-1.1.0.exe` (per-user installer, no admin prompt), **or**
- Run `JustMoveIt.exe --install` to install to `%LOCALAPPDATA%\Programs\JustMoveIt` and register a Windows Start Menu / Search shortcut.

## Build from source
```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```
