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

$rules = @(
    @{ Name = "SaveSync TCP 8787"; Protocol = "TCP"; Port = 8787 },
    @{ Name = "SaveSync UDP 8788"; Protocol = "UDP"; Port = 8788 }
)

foreach ($rule in $rules) {
    Remove-NetFirewallRule -DisplayName $rule.Name -ErrorAction SilentlyContinue
    New-NetFirewallRule `
        -DisplayName $rule.Name `
        -Direction Inbound `
        -Action Allow `
        -Protocol $rule.Protocol `
        -LocalPort $rule.Port `
        -Profile Any | Out-Null
    Write-Host "Allowed inbound $($rule.Protocol) $($rule.Port)"
}

Write-Host ""
Write-Host "SaveSync firewall rules installed. Restart Scan LAN on the phone."
Read-Host "Press Enter to close"
