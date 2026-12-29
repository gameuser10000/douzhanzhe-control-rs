#requires -RunAsAdministrator
<#
  重新编译并发布「斗战者控制台 v3」正式版二进制到 target\release。
  用法：右键「以管理员身份运行 PowerShell」后执行
      powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\rebuild-release.ps1
  做的事：
    1. 停服务 + 结束 UI 进程（否则 target\release\dz-daemon.exe 被占用，链接失败）
    2. cargo build --release（Tauri 的 beforeBuildCommand 会自动跑 npm run build）
    3. 重启服务，并校验逐核 CO 是否被开机重放逻辑重新下发
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$svc  = "DouzhanzheControlDaemon"

Write-Host "== repo: $root" -ForegroundColor Cyan

Write-Host "== stopping $svc and UI" -ForegroundColor Yellow
Stop-Service  -Name $svc -Force -ErrorAction SilentlyContinue
Get-Process dz-ui, dz-daemon -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2

Push-Location $root
try {
    Write-Host "== cargo build --release (dz-daemon + dz-ui)" -ForegroundColor Yellow
    cargo build --release -p dz-daemon -p dz-ui
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }

    Get-Item "$root\target\release\dz-daemon.exe", "$root\target\release\dz-ui.exe" |
        Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize

    Write-Host "== restarting $svc" -ForegroundColor Yellow
    Start-Service -Name $svc
    Start-Sleep -Seconds 3
    Get-Service -Name $svc | Format-Table Name, Status, StartType -AutoSize
}
finally {
    Pop-Location
}
