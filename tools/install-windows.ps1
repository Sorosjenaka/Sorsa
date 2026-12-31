# Install the sorsa-lens CLI and copy the extension to Downloads\Sorsa-Extension.
# No admin rights and no secrets. Safe to run again.
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = if ($env:SORSA_LENS_BIN_DIR) { $env:SORSA_LENS_BIN_DIR } else { Join-Path $env:LOCALAPPDATA "sorsa-lens\bin" }
$ExtDir = if ($env:SORSA_EXTENSION_DIR) { $env:SORSA_EXTENSION_DIR } else { Join-Path $env:USERPROFILE "Downloads\Sorsa-Extension" }
$Files = @(
    "manifest.json",
    "background.js",
    "content.js",
    "content.css",
    "popup.html",
    "popup.js",
    "popup.css",
    "rules.json",
    "lib\core.js",
    "lib\selectors.js",
    "lib\session.js",
    "icons\icon-16.png",
    "icons\icon-32.png",
    "icons\icon-48.png",
    "icons\icon-128.png"
)

function Find-Binary {
    if ($env:SORSA_LENS_BIN -and (Test-Path $env:SORSA_LENS_BIN)) {
        return $env:SORSA_LENS_BIN
    }
    $candidates = @(
        (Join-Path $Root "cli\target\release\sorsa-lens.exe"),
        (Join-Path $Root "sorsa-lens-windows-x64.exe"),
        (Join-Path $Root "sorsa-lens.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) {
            return $candidate
        }
    }
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargo) {
        Write-Host "Building sorsa-lens from source..."
        Push-Location (Join-Path $Root "cli")
        try {
            cargo build --release --locked
        } finally {
            Pop-Location
        }
        return (Join-Path $Root "cli\target\release\sorsa-lens.exe")
    }
    throw "No sorsa-lens binary found. Download a release binary or install Rust, then run this script again."
}

$binary = Find-Binary
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
Copy-Item -Force $binary (Join-Path $BinDir "sorsa-lens.exe")

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not $userPath) { $userPath = "" }
$parts = $userPath.Split(";") | Where-Object { $_ -ne "" }
if ($parts -notcontains $BinDir) {
    $next = if ($userPath.Trim() -eq "") { $BinDir } else { "$userPath;$BinDir" }
    [Environment]::SetEnvironmentVariable("Path", $next, "User")
}
if (($env:Path.Split(";") | Where-Object { $_ -ne "" }) -notcontains $BinDir) {
    $env:Path = "$BinDir;$env:Path"
}

if (Test-Path $ExtDir) {
    Remove-Item -Recurse -Force $ExtDir
}
New-Item -ItemType Directory -Force -Path (Join-Path $ExtDir "lib") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $ExtDir "icons") | Out-Null
foreach ($file in $Files) {
    $source = Join-Path $Root "extension\$file"
    if (-not (Test-Path $source)) {
        throw "Missing extension file: extension\$file"
    }
    Copy-Item -Force $source (Join-Path $ExtDir $file)
}
$manifest = Join-Path $ExtDir "manifest.json"
if (-not (Test-Path $manifest)) {
    throw "Install failed: $manifest is missing."
}

Write-Host ""
Write-Host "CLI installed: $(Join-Path $BinDir 'sorsa-lens.exe')"
Write-Host "Open a new terminal, then run: sorsa-lens --help"
Write-Host ""
Write-Host "Extension folder: $ExtDir"
Write-Host "manifest.json is at the root of that folder."
Write-Host ""
Write-Host "Load unpacked:"
Write-Host "  1. Open brave://extensions or chrome://extensions"
Write-Host "  2. Turn on Developer mode"
Write-Host "  3. Click Load unpacked"
Write-Host "  4. Select this folder, the one that directly contains manifest.json:"
Write-Host "     $ExtDir"
Write-Host "  5. Do not select Downloads, the repo root, or any parent folder."
Write-Host ""
Write-Host "To update later, run this script again, then click Reload on the Sorsa Lens card."

Start-Process explorer.exe $ExtDir
