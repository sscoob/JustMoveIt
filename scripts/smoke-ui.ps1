param(
    [string]$ExePath = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $ExePath = Join-Path $RepoRoot "dist\JustMoveIt.exe"
}
if (-not (Test-Path $ExePath)) {
    throw "Release binary not found at $ExePath"
}

$OutDir = Join-Path $RepoRoot ".smoke-artifacts"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Prepare isolated mock iPhone, realistic pre-existing numbered archive, and messy PC folder
$TmpRoot = Join-Path $OutDir "sandbox"
if (Test-Path $TmpRoot) { Remove-Item -Recurse -Force $TmpRoot }
$MockPhone = Join-Path $TmpRoot "MockiPhone"
$MessyPc = Join-Path $TmpRoot "MessyDownloads"
$DataDir = Join-Path $TmpRoot "AppData"
$ArchiveDir = Join-Path $TmpRoot "Personal"
New-Item -ItemType Directory -Force -Path `
    (Join-Path $MockPhone "DCIM\100APPLE"), `
    (Join-Path $MessyPc "OldDump"), `
    (Join-Path $ArchiveDir "Photos\08_August, 2024"), `
    (Join-Path $ArchiveDir "Videos\11_November, 2024 (DONE)"), `
    (Join-Path $ArchiveDir "Photos\14_February, 2025"), `
    (Join-Path $ArchiveDir "Photos\17_May, 2025"), `
    (Join-Path $ArchiveDir "Videos\20_August, 2025"), `
    (Join-Path $ArchiveDir "Photos\24_December, 2025"), `
    (Join-Path $ArchiveDir "Videos\24_December, 2025"), `
    (Join-Path $ArchiveDir "Photos\28_April, 2026"), `
    (Join-Path $ArchiveDir "Videos\32_August, 2026"), `
    (Join-Path $ArchiveDir "Files\32_August, 2026"), `
    $DataDir | Out-Null

function New-TimedFile([string]$Path, [int]$Bytes, [datetime]$Date) {
    [System.IO.File]::WriteAllBytes($Path, (New-Object byte[] $Bytes))
    (Get-Item $Path).LastWriteTime = $Date
}

# Pre-existing multi-month archive content (lights up the Activity Archive Storage Spectrum!)
New-TimedFile (Join-Path $ArchiveDir "Photos\08_August, 2024\IMG_1001.HEIC") 4200000 ([datetime]"2024-08-11 10:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\08_August, 2024\IMG_1002.HEIC") 3600000 ([datetime]"2024-08-19 15:00:00")
New-TimedFile (Join-Path $ArchiveDir "Videos\11_November, 2024 (DONE)\CLIP_2024_A.MOV") 22000000 ([datetime]"2024-11-05 18:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\14_February, 2025\IMG_2101.HEIC") 5800000 ([datetime]"2025-02-14 19:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\14_February, 2025\IMG_2102.JPG")  4100000 ([datetime]"2025-02-15 11:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\17_May, 2025\IMG_3010.HEIC") 6400000 ([datetime]"2025-05-21 16:30:00")
New-TimedFile (Join-Path $ArchiveDir "Videos\20_August, 2025\CLIP_2025_SUM.MOV") 16500000 ([datetime]"2025-08-09 13:15:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\24_December, 2025\IMG_4100.HEIC") 4900000 ([datetime]"2025-12-20 09:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\24_December, 2025\IMG_4101.HEIC") 5200000 ([datetime]"2025-12-24 21:00:00")
New-TimedFile (Join-Path $ArchiveDir "Videos\24_December, 2025\CLIP_XMAS.MOV") 28500000 ([datetime]"2025-12-25 12:00:00")
New-TimedFile (Join-Path $ArchiveDir "Photos\28_April, 2026\IMG_5001.HEIC") 7300000 ([datetime]"2026-04-14 08:45:00")
New-TimedFile (Join-Path $ArchiveDir "Videos\32_August, 2026\CLIP_TRIP.MOV") 19200000 ([datetime]"2026-08-27 17:10:00")
New-TimedFile (Join-Path $ArchiveDir "Files\32_August, 2026\BoardingPass.pdf") 1800000 ([datetime]"2026-08-27 07:00:00")

# Realistic multi-month iPhone items (some into existing folders, some creating new numbered folders)
New-TimedFile (Join-Path $MockPhone "DCIM\100APPLE\IMG_4821.HEIC") 2457600 ([datetime]"2025-12-25 14:30:00")
New-TimedFile (Join-Path $MockPhone "DCIM\100APPLE\IMG_4822.JPG")  1843200 ([datetime]"2025-12-26 11:00:00")
New-TimedFile (Join-Path $MockPhone "DCIM\100APPLE\IMG_5102.HEIC") 3145728 ([datetime]"2026-12-10 09:15:00")
New-TimedFile (Join-Path $MockPhone "DCIM\100APPLE\CLIP_2024.MOV") 18874368 ([datetime]"2024-11-18 18:20:00")
New-TimedFile (Join-Path $MockPhone "DCIM\100APPLE\CLIP_2027.MOV") 12582912 ([datetime]"2027-01-04 10:00:00")

# Messy PC folder for Organize PC tab preview
New-TimedFile (Join-Path $MessyPc "OldDump\PIC_01.HEIC") 1500000 ([datetime]"2025-12-12 12:00:00")
New-TimedFile (Join-Path $MessyPc "OldDump\VID_02.MOV")  9437184 ([datetime]"2026-08-22 16:00:00")
New-TimedFile (Join-Path $MessyPc "Notes.pdf")           524288  ([datetime]"2026-12-01 08:00:00")

$ConfigJson = @{
    destination_dir = $ArchiveDir
    mode = "MoveAndFreeSpace"
    folder_layout = "ArchiveTimeline"
    archive_start_year = 2024
    age_filter = "All"
    custom_filter = @{
        date_mode = "BeforeDate"
        older_than_days = 60
        before_date = "2026-09-15"
        from_date = "2025-01-01"
        to_date = "2026-09-15"
        min_size_mb = 0
    }
    include_photos = $true
    include_videos = $true
    include_sidecars = $true
    include_other_files = $true
    keep_awake = $true
    sound_on_complete = $false
    dark_mode = $true
    ui_version = 2
} | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $DataDir "config.json"), $ConfigJson, [System.Text.Encoding]::UTF8)

# Seed realistic activity & manifest records (for already-archived items only, not MockiPhone) so Activity shows full telemetry
$ActLines = @(
    (@{
        timestamp = "2026-12-24T14:22:10Z"
        source = "Apple iPhone"
        action = "Moved & freed space"
        item_count = 13
        bytes_moved = 129500000
        bytes_freed = 129500000
        destination = $ArchiveDir
        warnings = 0
    } | ConvertTo-Json -Compress)
    (@{
        timestamp = "2026-12-20T09:15:00Z"
        source = "Wi-Fi Drop"
        action = "Wi-Fi drop"
        item_count = 4
        bytes_moved = 24800000
        bytes_freed = 0
        destination = $ArchiveDir
        warnings = 0
    } | ConvertTo-Json -Compress)
) -join "`n"
[System.IO.File]::WriteAllText((Join-Path $DataDir "activity.jsonl"), $ActLines + "`n", [System.Text.Encoding]::UTF8)

$ManifestLines = @(
    @{ name = "CLIP_2024_A.MOV"; size = 22000000; ts = 1730829600; freed = $true; rel = "Videos\11_November, 2024 (DONE)\CLIP_2024_A.MOV" }
    @{ name = "CLIP_XMAS.MOV";   size = 28500000; ts = 1766664000; freed = $true; rel = "Videos\24_December, 2025\CLIP_XMAS.MOV" }
    @{ name = "CLIP_TRIP.MOV";   size = 19200000; ts = 1787850600; freed = $true; rel = "Videos\32_August, 2026\CLIP_TRIP.MOV" }
    @{ name = "IMG_4100.HEIC";   size = 4900000;  ts = 1766221200; freed = $true; rel = "Photos\24_December, 2025\IMG_4100.HEIC" }
    @{ name = "IMG_5001.HEIC";   size = 7300000;  ts = 1776156300; freed = $false; rel = "Photos\28_April, 2026\IMG_5001.HEIC" }
) | ForEach-Object {
    @{
        device_id = "mock-iphone"
        persistent_id = "hist-$($_.name)"
        name = $_.name
        size = $_.size
        created_ts = $_.ts
        sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
        dest_path = (Join-Path $ArchiveDir $_.rel)
        deleted_from_device = $_.freed
        synced_at = "2026-12-24T14:22:10Z"
    } | ConvertTo-Json -Compress
}
[System.IO.File]::WriteAllText((Join-Path $DataDir "manifest.jsonl"), (($ManifestLines -join "`n") + "`n"), [System.Text.Encoding]::UTF8)

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;

public static class WinCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);

    [DllImport("user32.dll")]
    public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
}
"@
[void][WinCapture]::SetProcessDpiAwarenessContext([IntPtr](-4))

function Capture-AppTab {
    param(
        [string]$TabName,
        [string]$OutFile,
        [string[]]$ExtraArgs,
        [bool]$UseMock = $true
    )

    $argList = @("--data-dir", "`"$DataDir`"", "--tab", $TabName)
    if ($UseMock) {
        $argList += @("--mock-device", "`"$MockPhone`"")
    }
    $argList += $ExtraArgs
    $proc = Start-Process -FilePath $ExePath -ArgumentList $argList -PassThru
    try {
        $hwnd = [IntPtr]::Zero
        for ($i = 0; $i -lt 120; $i++) {
            Start-Sleep -Milliseconds 150
            $proc.Refresh()
            if ($proc.HasExited) {
                throw "JustMoveIt exited prematurely with code $($proc.ExitCode) on tab $TabName"
            }
            if ($proc.MainWindowHandle -ne [IntPtr]::Zero -and $proc.MainWindowTitle -like "JustMoveIt*") {
                if ([WinCapture]::IsWindowVisible($proc.MainWindowHandle)) {
                    $hwnd = $proc.MainWindowHandle
                    break
                }
            }
        }
        if ($hwnd -eq [IntPtr]::Zero) {
            throw "Timed out waiting for JustMoveIt window on tab $TabName"
        }

        Start-Sleep -Milliseconds 1000

        $rect = New-Object WinCapture+RECT
        [void][WinCapture]::GetWindowRect($hwnd, [ref]$rect)
        $w = [Math]::Max(1, $rect.Right - $rect.Left)
        $h = [Math]::Max(1, $rect.Bottom - $rect.Top)

        $bmp = New-Object System.Drawing.Bitmap($w, $h)
        $gfx = [System.Drawing.Graphics]::FromImage($bmp)
        $hdc = $gfx.GetHdc()
        [void][WinCapture]::PrintWindow($hwnd, $hdc, 2)
        $gfx.ReleaseHdc($hdc)
        $gfx.Dispose()

        $bmp.Save($OutFile, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()

        $proc.Refresh()
        $memMb = [Math]::Round($proc.WorkingSet64 / 1MB, 1)
        Write-Host ("Captured {0} ({1}x{2}, RAM: {3} MB) -> {4}" -f $TabName, $w, $h, $memMb, $OutFile)
    }
    finally {
        if (-not $proc.HasExited) {
            $null = $proc.CloseMainWindow()
            if (-not $proc.WaitForExit(3000)) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "00-usb-standby.png") -ExtraArgs @("--window-size", "1060x700") -UseMock:$false
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "01-usb-sync.png") -ExtraArgs @("--window-size", "1060x700")
Capture-AppTab -TabName "wifi" -OutFile (Join-Path $OutDir "02-wifi-files.png") -ExtraArgs @("--start-wifi", "--window-size", "1060x700")
Capture-AppTab -TabName "organize" -OutFile (Join-Path $OutDir "03-organize-pc.png") -ExtraArgs @("--pc-source", "`"$MessyPc`"", "--window-size", "1060x700")
Capture-AppTab -TabName "activity" -OutFile (Join-Path $OutDir "04-activity.png") -ExtraArgs @("--window-size", "1060x700")
Capture-AppTab -TabName "settings" -OutFile (Join-Path $OutDir "05-settings.png") -ExtraArgs @("--window-size", "1060x700")
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "08-usb-standby-wide.png") -ExtraArgs @("--window-size", "1600x920") -UseMock:$false
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "09-usb-sync-wide.png") -ExtraArgs @("--window-size", "1600x920")

$CustomConfig = @{
    destination_dir = $ArchiveDir
    recent_destinations = @($ArchiveDir, (Join-Path $TmpRoot "ExternalSSD"))
    mode = "MoveAndFreeSpace"
    folder_layout = "ArchiveTimeline"
    archive_start_year = 2024
    age_filter = "Custom"
    custom_filter = @{
        date_mode = "BeforeDate"
        older_than_days = 60
        before_date = "2026-09-15"
        from_date = "2025-01-01"
        to_date = "2026-09-15"
        min_size_mb = 0
    }
    include_photos = $true
    include_videos = $true
    include_sidecars = $true
    include_other_files = $true
    keep_awake = $true
    sound_on_complete = $false
    dark_mode = $true
    ui_version = 2
} | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $DataDir "config.json"), $CustomConfig, [System.Text.Encoding]::UTF8)
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "06-usb-custom-filter.png") -ExtraArgs @("--window-size", "1060x700")

$LightConfig = @{
    destination_dir = $ArchiveDir
    mode = "MoveAndFreeSpace"
    folder_layout = "ArchiveTimeline"
    archive_start_year = 2024
    age_filter = "All"
    include_photos = $true
    include_videos = $true
    include_sidecars = $true
    include_other_files = $true
    keep_awake = $true
    sound_on_complete = $false
    dark_mode = $false
    ui_version = 2
} | ConvertTo-Json
[System.IO.File]::WriteAllText((Join-Path $DataDir "config.json"), $LightConfig, [System.Text.Encoding]::UTF8)
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "07-usb-sync-light.png") -ExtraArgs @("--window-size", "1060x700")

Write-Host "UI visual smoke complete."
