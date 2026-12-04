param(
    [string]$Bind = "0.0.0.0:8787",
    [string]$Data = "",
    [int]$DiscoveryPort = 8788,
    [string]$Name = "SaveSync",
    [switch]$AllowRegistration,
    [switch]$Build,
    [switch]$NoDiscovery
)

$ErrorActionPreference = "Stop"
$packageExe = Join-Path $PSScriptRoot "savesync-server.exe"
if (Test-Path -LiteralPath $packageExe) {
    $root = $PSScriptRoot
    $exe = $packageExe
} else {
    $root = Split-Path -Parent $PSScriptRoot
    $exe = Join-Path $root "target\release\savesync-server.exe"
}
if (-not $Data) {
    $Data = Join-Path $root "data"
}
if ($Build -or -not (Test-Path -LiteralPath $exe)) {
    Write-Host "Building savesync-server (release)..."
    cargo build --release -p savesync-server --manifest-path (Join-Path $root "Cargo.toml")
}
if (-not (Test-Path -LiteralPath $exe)) {
    throw "savesync-server.exe not found. Run with -Build or build it first."
}

New-Item -ItemType Directory -Force -Path $Data | Out-Null
$tokenFile = Join-Path $Data "admin-token.txt"
if (-not (Test-Path -LiteralPath $tokenFile)) {
    $bytes = New-Object byte[] 24
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $token = ($bytes | ForEach-Object { $_.ToString("x2") }) -join ""
    Set-Content -LiteralPath $tokenFile -Value $token -NoNewline
    Write-Host "Generated admin token: $tokenFile"
}
$token = (Get-Content -LiteralPath $tokenFile -Raw).Trim()

$argsList = @(
    "--bind", $Bind,
    "--data", $Data,
    "--name", $Name,
    "--discovery-port", "$DiscoveryPort",
    "--admin-token", $token,
    "serve"
)
if ($AllowRegistration) { $argsList = @("--allow-registration") + $argsList }
if ($NoDiscovery) { $argsList = @("--no-discovery") + $argsList }

Write-Host ""
Write-Host "SaveSync server starting"
Write-Host "  admin UI: http://127.0.0.1:8787/admin"
Write-Host "  data:     $Data"
Write-Host "  token:    $tokenFile"
Write-Host ""
& $exe @argsList
