param(
    [int]$Port = 8787
)

$ErrorActionPreference = "Stop"

$adb = $null
$command = Get-Command adb -ErrorAction SilentlyContinue
if ($command) {
    $adb = $command.Source
} else {
    $candidates = @(
        "$env:ANDROID_HOME\platform-tools\adb.exe",
        "$env:ANDROID_SDK_ROOT\platform-tools\adb.exe",
        "E:\Android\Sdk\platform-tools\adb.exe",
        "D:\platform-tools\adb.exe"
    )
    $adb = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (-not $adb) {
    throw "adb not found. Install Android platform-tools or set ANDROID_HOME."
}

& $adb devices
& $adb reverse "tcp:$Port" "tcp:$Port"
if ($LASTEXITCODE -ne 0) {
    throw "adb reverse failed. Enable USB debugging, authorize this PC, and reconnect the phone."
}

Write-Host ""
Write-Host "USB reverse tunnel is active: phone 127.0.0.1:$Port -> this PC 127.0.0.1:$Port"
Write-Host "In SaveSync, set Server URL to: http://127.0.0.1:$Port"
Write-Host "The server may stay bound to 127.0.0.1; no LAN firewall rule is needed."
Write-Host ""

try {
    $info = Invoke-RestMethod "http://127.0.0.1:$Port/api/v1/info" -TimeoutSec 3
    Write-Host "Server check: $($info.name) $($info.version)"
} catch {
    Write-Warning "Tunnel is set, but the local server did not answer. Start the server first."
}
