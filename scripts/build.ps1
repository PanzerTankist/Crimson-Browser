param(
    [switch]$Release,
    [switch]$Run
)

$ErrorActionPreference = "Stop"

$vsCMake = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
$vsNinja = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja"
$vcvars  = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"

if (Test-Path $vsCMake) { $env:PATH = "$vsCMake;$env:PATH" }
if (Test-Path $vsNinja) { $env:PATH = "$vsNinja;$env:PATH" }

# Import MSVC environment if vcvars64.bat exists and cl.exe not in PATH
if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue) -and (Test-Path $vcvars)) {
    $envDump = cmd /c "`"$vcvars`" >nul 2>&1 && set"
    foreach ($line in $envDump) {
        if ($line -match "^([^=]+)=(.*)$") {
            [System.Environment]::SetEnvironmentVariable($matches[1], $matches[2], "Process")
        }
    }
}

$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    $argsList = @("build")
    if ($Release) { $argsList += "--release" }
    & cargo @argsList
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $profile = if ($Release) { "release" } else { "debug" }
    $outDir = Join-Path $root "target\$profile"
    $exe = Join-Path $outDir "crimson-browser.exe"
    Write-Host "Built Crimson Browser: $exe" -ForegroundColor Green

    if ($Run) {
        Start-Process -FilePath $exe -WorkingDirectory $outDir
    }
} finally {
    Pop-Location
}
