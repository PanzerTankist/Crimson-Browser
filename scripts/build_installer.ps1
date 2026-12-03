param(
    [switch]$SkipBrowserBuild,
    [switch]$SkipStubBuild
)

$ErrorActionPreference = "Stop"

$vcvars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if ((-not $env:INCLUDE) -and (Test-Path $vcvars)) {
    $envDump = & cmd.exe /d /s /c "call `"$vcvars`" >nul 2>&1 && set"
    foreach ($line in $envDump) {
        if ($line -match "^([^=]+)=(.*)$") {
            [System.Environment]::SetEnvironmentVariable($matches[1], $matches[2], "Process")
        }
    }
}

$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$releaseDir = Join-Path $root "target\release"
$installerDir = Join-Path $root "installer"
$distDir = Join-Path $root "dist"
$payloadZip = Join-Path $installerDir "target\crimson-payload.zip"
$outputExe = Join-Path $distDir "CrimsonBrowserSetup.exe"

# 1. Build Crimson Browser Release binary (unless skipped)
if (-not $SkipBrowserBuild) {
    Write-Host "[1/3] Building Crimson Browser (Release)..." -ForegroundColor Magenta
    & (Join-Path $PSScriptRoot "build.ps1") -Release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

if (-not (Test-Path (Join-Path $releaseDir "crimson-browser.exe"))) {
    throw "Release binary not found at $releaseDir\crimson-browser.exe"
}

# 2. Build native Rust installer stub (Release)
if (-not $SkipStubBuild) {
    Write-Host "[2/3] Building Crimson Setup native Rust UI..." -ForegroundColor Magenta
    Push-Location $installerDir
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally {
        Pop-Location
    }
}

$stubExe = Join-Path $installerDir "target\release\crimson-setup-stub.exe"
if (-not (Test-Path $stubExe)) {
    throw "Installer stub not found at $stubExe"
}

# 3. Pack Chromium 158 + Crimson Browser runtime into compressed SFX payload
Write-Host "[3/3] Packaging standalone CrimsonBrowserSetup.exe..." -ForegroundColor Magenta
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
New-Item -ItemType Directory -Force -Path (Split-Path $payloadZip) | Out-Null
if (Test-Path $payloadZip) { Remove-Item $payloadZip -Force }

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$zip = [System.IO.Compression.ZipFile]::Open($payloadZip, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    $allowedExt = @(".exe", ".dll", ".pak", ".dat", ".bin", ".json")
    $rootFiles = Get-ChildItem -Path $releaseDir -File | Where-Object {
        $allowedExt -contains $_.Extension.ToLowerInvariant()
    }
    foreach ($f in $rootFiles) {
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $zip,
            $f.FullName,
            $f.Name,
            [System.IO.Compression.CompressionLevel]::Optimal
        ) | Out-Null
    }
    $localesDir = Join-Path $releaseDir "locales"
    if (Test-Path $localesDir) {
        $locFiles = Get-ChildItem -Path $localesDir -File -Filter "*.pak"
        foreach ($lf in $locFiles) {
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip,
                $lf.FullName,
                ("locales/" + $lf.Name),
                [System.IO.Compression.CompressionLevel]::Optimal
            ) | Out-Null
        }
    }
} finally {
    $zip.Dispose()
}

# Assemble SFX: [stub_exe bytes] + [payload_zip bytes] + [u64 LE stub_len] + [b"CRMSFX01"]
$stubBytesLen = (Get-Item $stubExe).Length
$outStream = [System.IO.File]::Create($outputExe)
try {
    $s1 = [System.IO.File]::OpenRead($stubExe)
    try { $s1.CopyTo($outStream) } finally { $s1.Dispose() }

    $s2 = [System.IO.File]::OpenRead($payloadZip)
    try { $s2.CopyTo($outStream) } finally { $s2.Dispose() }

    $offsetBytes = [System.BitConverter]::GetBytes([uint64]$stubBytesLen)
    $magicBytes = [System.Text.Encoding]::ASCII.GetBytes("CRMSFX01")
    $outStream.Write($offsetBytes, 0, 8)
    $outStream.Write($magicBytes, 0, 8)
} finally {
    $outStream.Dispose()
}

Remove-Item $payloadZip -Force -ErrorAction SilentlyContinue
$mb = [math]::Round((Get-Item $outputExe).Length / 1MB, 1)
Write-Host "Built standalone installer: $outputExe ($mb MB)" -ForegroundColor Green
