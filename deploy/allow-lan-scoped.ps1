$ErrorActionPreference = "Stop"

$principal = New-Object Security.Principal.WindowsPrincipal(
    [Security.Principal.WindowsIdentity]::GetCurrent()
)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host "Requesting administrator rights..."
    Start-Process powershell.exe -Verb RunAs -ArgumentList @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", "`"$PSCommandPath`""
    )
    exit
}

$names = @(
    "SaveSync TCP 8787",
    "SaveSync UDP 8788",
    "SaveSync LAN TCP 8787",
    "SaveSync LAN UDP 8788"
)
foreach ($name in $names) {
    Remove-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue
}

New-NetFirewallRule `
    -DisplayName "SaveSync LAN TCP 8787" `
    -Direction Inbound `
    -Action Allow `
    -Protocol TCP `
    -LocalPort 8787 `
    -RemoteAddress LocalSubnet `
    -Profile Any | Out-Null

New-NetFirewallRule `
    -DisplayName "SaveSync LAN UDP 8788" `
    -Direction Inbound `
    -Action Allow `
    -Protocol UDP `
    -LocalPort 8788 `
    -RemoteAddress LocalSubnet `
    -Profile Any | Out-Null

Write-Host ""
Write-Host "Installed scoped rules:"
Write-Host "  TCP 8787 from LocalSubnet only"
Write-Host "  UDP 8788 from LocalSubnet only"
Write-Host ""
Write-Host "The public internet is still blocked. This only allows devices on the same LAN/hotspot subnet."
Read-Host "Press Enter to close"
