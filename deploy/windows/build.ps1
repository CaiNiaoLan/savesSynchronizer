$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Push-Location $root
try {
    npm --prefix admin run build
    New-Item -ItemType Directory -Force -Path "dist\windows" | Out-Null
    $env:CGO_ENABLED = "0"
    $env:GOOS = "windows"
    go build -trimpath -ldflags="-s -w" -o "dist\windows\savesync-server.exe" .\cmd\savesync-server
    $maker = Get-Command makensis -ErrorAction SilentlyContinue
    if ($maker) {
        & $maker.Source "deploy\windows\savesync-server.nsi"
        Write-Host "Installer created in deploy\windows"
    } else {
        Write-Warning "makensis not found. Install NSIS to build the installer."
    }
} finally {
    Pop-Location
}
