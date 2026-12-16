$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

Write-Host "[1/4] Running strict Clippy and full test suite..."
cargo clippy --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "Clippy failed" }
cargo test
if ($LASTEXITCODE -ne 0) { throw "Tests failed" }

Write-Host "[2/4] Building optimized release binary..."
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "Release build failed" }

$ReleaseExe = Join-Path $RepoRoot "target\release\JustMoveIt.exe"
if (-not (Test-Path $ReleaseExe)) { throw "Missing $ReleaseExe" }

$DistDir = Join-Path $RepoRoot "dist"
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
$DistExe = Join-Path $DistDir "JustMoveIt.exe"
Copy-Item -Force $ReleaseExe $DistExe

$ExeInfo = Get-Item $DistExe
Write-Host ("[3/4] Packaged portable binary: {0} ({1:N2} MB)" -f $DistExe, ($ExeInfo.Length / 1MB))

$IsccCandidates = @(
    $env:ISCC_PATH,
    (Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe",
    (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
    (Join-Path (Split-Path -Parent (Split-Path -Parent $RepoRoot)) "_Tools\InnoSetup\ISCC.exe")
) | Where-Object { $_ -and (Test-Path $_) }
$Iscc = $IsccCandidates | Select-Object -First 1
if ($Iscc) {
    Write-Host "[4/4] Building Inno Setup installer..."
    & $Iscc (Join-Path $RepoRoot "installer\JustMoveIt.iss")
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed" }
} else {
    Write-Host "[4/4] Inno Setup (ISCC.exe) not found; skipped installer build."
}

Write-Host "Release build complete."
