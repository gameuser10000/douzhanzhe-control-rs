#requires -RunAsAdministrator
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$svc = "DouzhanzheControlDaemon"
$src = Join-Path $root "target\v6\release"
$dst = Join-Path $root "target\release"

Stop-Service -Name $svc -Force -ErrorAction SilentlyContinue
Get-Process dz-ui, dz-daemon -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2

Copy-Item (Join-Path $src "dz-daemon.exe") (Join-Path $dst "dz-daemon.exe") -Force
Copy-Item (Join-Path $src "dz-ui.exe") (Join-Path $dst "dz-ui.exe") -Force

Start-Service -Name $svc
Start-Sleep -Seconds 2
Start-Process (Join-Path $dst "dz-ui.exe")
Get-Service -Name $svc | Format-Table Name, Status -AutoSize
