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

# Prepare isolated mock iPhone & isolated app data (never touches user's real %LOCALAPPDATA%\JustMoveIt)
$TmpRoot = Join-Path $OutDir "sandbox"
if (Test-Path $TmpRoot) { Remove-Item -Recurse -Force $TmpRoot }
$MockPhone = Join-Path $TmpRoot "MockiPhone"
$DataDir = Join-Path $TmpRoot "AppData"
$DestDir = Join-Path $TmpRoot "BackupDest"
New-Item -ItemType Directory -Force -Path (Join-Path $MockPhone "DCIM\100APPLE"), $DataDir, $DestDir | Out-Null

# Populate realistic mock media
[System.IO.File]::WriteAllBytes((Join-Path $MockPhone "DCIM\100APPLE\IMG_4821.HEIC"), (New-Object byte[] 2457600))
[System.IO.File]::WriteAllBytes((Join-Path $MockPhone "DCIM\100APPLE\IMG_4822.JPG"), (New-Object byte[] 1843200))
[System.IO.File]::WriteAllBytes((Join-Path $MockPhone "DCIM\100APPLE\IMG_4823.MOV"), (New-Object byte[] 18874368))
[System.IO.File]::WriteAllBytes((Join-Path $MockPhone "DCIM\100APPLE\IMG_4821.AAE"), [System.Text.Encoding]::UTF8.GetBytes("<plist/>"))

$ConfigJson = @{
    destination_dir = $DestDir
    mode = "MoveAndFreeSpace"
    folder_layout = "YearMonth"
    include_photos = $true
    include_videos = $true
    include_sidecars = $true
    include_other_files = $true
    dark_mode = $false
} | ConvertTo-Json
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
# Make capture script Per-Monitor DPI v2 aware so GetWindowRect & PrintWindow capture 100% of the physical window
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

        # Wait briefly for scan + GPU frame paint
        Start-Sleep -Milliseconds 900

        $rect = New-Object WinCapture+RECT
        [void][WinCapture]::GetWindowRect($hwnd, [ref]$rect)
        $w = [Math]::Max(1, $rect.Right - $rect.Left)
        $h = [Math]::Max(1, $rect.Bottom - $rect.Top)

        $bmp = New-Object System.Drawing.Bitmap($w, $h)
        $gfx = [System.Drawing.Graphics]::FromImage($bmp)
        $hdc = $gfx.GetHdc()
        # PW_RENDERFULLCONTENT = 2 captures OpenGL/DWM window content cleanly without stealing focus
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
Capture-AppTab -TabName "activity" -OutFile (Join-Path $OutDir "03-activity.png") -ExtraArgs @()
Capture-AppTab -TabName "settings" -OutFile (Join-Path $OutDir "04-settings.png") -ExtraArgs @()

# Also capture dark mode on USB Sync
$DarkConfig = @{
    destination_dir = $DestDir
    mode = "MoveAndFreeSpace"
    folder_layout = "YearMonth"
    include_photos = $true
    include_videos = $true
    include_sidecars = $true
    include_other_files = $true
    dark_mode = $true
} | ConvertTo-Json
[System.IO.File]::WriteAllText((Join-Path $DataDir "config.json"), $DarkConfig, [System.Text.Encoding]::UTF8)
Capture-AppTab -TabName "usb" -OutFile (Join-Path $OutDir "05-usb-sync-dark.png") -ExtraArgs @()

Write-Host "UI visual smoke complete."
