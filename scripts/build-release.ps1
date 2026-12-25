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
$AppVer = (Select-String -Path (Join-Path $RepoRoot "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
$SetupName = "JustMoveIt-Setup-$AppVer.exe"
$SetupPath = Join-Path $DistDir $SetupName

# Clean stale setup binaries from previous versions so dist\ stays tidy
Get-ChildItem -Path $DistDir -Filter "JustMoveIt-Setup-*.exe" -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -ne $SetupName } |
    Remove-Item -Force -ErrorAction SilentlyContinue

if ($Iscc) {
    Write-Host "[4/4] Building Inno Setup installer..."
    & $Iscc (Join-Path $RepoRoot "installer\JustMoveIt.iss")
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed" }
} else {
    Write-Host "[4/4] Inno Setup (ISCC.exe) not found; skipped installer build."
}

# Generate SHA256SUMS.txt for release artifacts
$SumLines = @()
if (Test-Path $SetupPath) {
    $h = (Get-FileHash $SetupPath -Algorithm SHA256).Hash.ToLower()
    $SumLines += "$h  $SetupName"
}
$hExe = (Get-FileHash $DistExe -Algorithm SHA256).Hash.ToLower()
$SumLines += "$hExe  JustMoveIt.exe"
[System.IO.File]::WriteAllText(
    (Join-Path $DistDir "SHA256SUMS.txt"),
    (($SumLines -join "`n") + "`n"),
    (New-Object System.Text.UTF8Encoding($false))
)
Write-Host "Wrote dist\SHA256SUMS.txt"

Write-Host "Release build complete."
