# JustMoveIt

Ultra-lightweight native Rust Windows 11 app for one-click iPhone photo, video, and file backup and storage cleanup.

## Highlights
- **Windows-only install**: Install once on Windows 11 — zero iTunes, zero Apple drivers, zero iPhone app needed.
- **One-click USB Sync (Native WPD)**: Plug in your iPhone via USB, unlock, tap Trust, and click one button to either **Move & Free Space** or **Backup Only**.
- **Verify-before-delete safety**: Every file streams to a temp file, computes SHA-256, flushes to disk, re-reads from disk to verify size + hash, and only then removes the original from your iPhone.
- **Incremental dedup**: Tracks every synced file in an append-only manifest (`%LOCALAPPDATA%\JustMoveIt\manifest.jsonl`) so plugging in again only transfers new items.
- **iPhone Files over Wi-Fi (Built-in QR Drop)**: Move PDFs, ZIPs, Voice Memos, and iOS Files app documents (which Apple hides from USB) via a local PIN-protected QR page on your Wi-Fi.
- **Tiny footprint**: Single native Rust binary (~3–5 MB), minimal RAM, 0% idle CPU.

## Install
- Run `dist\JustMoveIt-Setup-1.0.0.exe` (per-user installer, no admin prompt), **or**
- Run `JustMoveIt.exe --install` to install to `%LOCALAPPDATA%\Programs\JustMoveIt` and register a Windows Start Menu / Search shortcut.

## Build from source
```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```
