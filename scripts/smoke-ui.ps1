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
    (Join-Path $ArchiveDir "Photos\24_December, 2025"), `
    (Join-Path $ArchiveDir "Videos\11_November, 2024 (DONE)"), `
    $DataDir | Out-Null

function New-TimedFile([string]$Path, [int]$Bytes, [datetime]$Date) {
    [System.IO.File]::WriteAllBytes($Path, (New-Object byte[] $Bytes))
    (Get-Item $Path).LastWriteTime = $Date
}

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
[System.IO.File]::WriteAllText((Join-Path $DataDir "config.json"), $ConfigJson, [System.Text.Encoding]::UTF8)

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
        [string[]]$ExtraArgs
    )

    $argList = @("--data-dir", "`"$DataDir`"", "--mock-device", "`"$MockPhone`"", "--tab", $TabName) + $ExtraArgs
    $proc = Start-Process -FilePath $ExePath -ArgumentList $argList -PassThru
    try {
        $hwnd = [IntPtr]::Zero
        for ($i = 0; $i -lt 50; $i++) {
            Start-Sleep -Milliseconds 150
            $proc.Refresh()
            if ($proc.HasExited) {
                throw "JustMoveIt exited prematurely with code $($proc.ExitCode) on tab $TabName"
            }
            if ($proc.MainWindowHandle -ne [IntPtr]::Zero -and $proc.MainWindowTitle -eq "JustMoveIt") {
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

Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "01-usb-sync.png") -ExtraArgs @()
Capture-AppTab -TabName "wifi" -OutFile (Join-Path $OutDir "02-wifi-files.png") -ExtraArgs @("--start-wifi")
Capture-AppTab -TabName "organize" -OutFile (Join-Path $OutDir "03-organize-pc.png") -ExtraArgs @("--pc-source", "`"$MessyPc`"")
Capture-AppTab -TabName "settings" -OutFile (Join-Path $OutDir "04-settings.png") -ExtraArgs @()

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
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "05-usb-sync-light.png") -ExtraArgs @()

Write-Host "UI visual smoke complete."
