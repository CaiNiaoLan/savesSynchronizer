param(
    [Parameter(Mandatory = $true)][string]$InstallDir,
    [Parameter(Mandatory = $true)][string]$AdminDir,
    [string]$DataDir = "$env:ProgramData\SaveSync\data",
    [ValidateSet("Dedicated", "LocalSystem")][string]$AccountMode = "Dedicated"
)

$ErrorActionPreference = "Stop"
$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "install-service.ps1 must run as administrator"
}

$exe = Join-Path $InstallDir "savesync-server.exe"
if (-not (Test-Path -LiteralPath $exe)) {
    throw "savesync-server.exe not found at $exe"
}
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
New-Item -ItemType Directory -Force -Path $AdminDir | Out-Null

$serviceName = "SaveSync"
$old = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
if ($old) {
    Stop-Service -Name $serviceName -Force -ErrorAction SilentlyContinue
    & sc.exe delete $serviceName | Out-Null
    Start-Sleep -Milliseconds 500
}

$binPath = "`"$exe`" --data-dir `"$DataDir`" --listen 0.0.0.0:8787 --admin-dir `"$AdminDir`""
if ($AccountMode -eq "LocalSystem") {
    & sc.exe create $serviceName binPath= $binPath start= auto DisplayName= "SaveSync" | Out-Null
} else {
    $account = "SaveSyncSvc"
    $password = -join ((48..57) + (65..90) + (97..122) | Get-Random -Count 40 | ForEach-Object { [char]$_ })
    $secure = ConvertTo-SecureString $password -AsPlainText -Force
    $user = Get-LocalUser -Name $account -ErrorAction SilentlyContinue
    if ($user) {
        Set-LocalUser -Name $account -Password $secure
    } else {
        New-LocalUser -Name $account -Password $secure -PasswordNeverExpires -Description "SaveSync service account" | Out-Null
    }
    & icacls $DataDir /grant "${account}:(OI)(CI)MF" /T /C | Out-Null
    & sc.exe create $serviceName binPath= $binPath obj= ".\$account" password= $password start= auto DisplayName= "SaveSync" | Out-Null
}

& sc.exe description $serviceName "Self-hosted SaveSync server" | Out-Null
& sc.exe failure $serviceName reset= 86400 actions= restart/3000/restart/10000/none/0 | Out-Null

if (-not [System.Diagnostics.EventLog]::SourceExists("SaveSync")) {
    New-EventLog -LogName Application -Source "SaveSync" -ErrorAction SilentlyContinue
}

Start-Service -Name $serviceName
Write-Host "SaveSync service installed and started."
Write-Host "Data directory: $DataDir"
Write-Host "Admin URL: http://127.0.0.1:8787/admin (use HTTPS reverse proxy in production)"
