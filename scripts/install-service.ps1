<#
.SYNOPSIS
    一键安装/卸载 DouzhanzheControlDaemon (dz-daemon.exe) Windows 系统服务。需要管理员权限。
.EXAMPLE
    .\scripts\install-service.ps1 -Action Install
    .\scripts\install-service.ps1 -Action Uninstall
#>
param(
    [ValidateSet("Install", "Uninstall")]
    [string]$Action = "Install",
    # 默认依次查找：下载版（脚本上级目录）、源码编译版（target\release）
    [string]$ExePath
)

$ErrorActionPreference = "Stop"
$ServiceName = "DouzhanzheControlDaemon"
$DisplayName = "Douzhanzhe Control Hardware Daemon (v3)"

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host "请以管理员身份运行 PowerShell 后再执行本脚本。" -ForegroundColor Red
    exit 1
}

$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue

if ($Action -eq "Uninstall") {
    if (-not $existing) { Write-Host "服务 $ServiceName 未安装。"; exit 0 }
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    sc.exe delete $ServiceName | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "卸载服务失败（sc.exe 返回 $LASTEXITCODE）" }
    Write-Host "服务 $ServiceName 已卸载。" -ForegroundColor Yellow
    exit 0
}

if ($existing) {
    Write-Host "服务 $ServiceName 已存在。如需更换路径，请先执行 -Action Uninstall。" -ForegroundColor Yellow
    exit 1
}

if (-not $ExePath) {
    $root = Split-Path -Parent $PSScriptRoot
    $ExePath = @("$root\dz-daemon.exe", "$root\target\release\dz-daemon.exe") |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $ExePath) { throw "未找到 dz-daemon.exe，请用 -ExePath 指定路径" }
}
$resolved = (Resolve-Path -LiteralPath $ExePath).Path

New-Service -Name $ServiceName -DisplayName $DisplayName -StartupType Automatic `
    -BinaryPathName "`"$resolved`" --service" `
    -Description "斗战者控制台轻量 Rust 硬件控制守护服务（Named Pipe IPC）" | Out-Null
# 异常退出后 500ms 自动重启
sc.exe failure $ServiceName reset= 0 actions= restart/500/restart/500/restart/500 | Out-Null
Start-Service -Name $ServiceName
Write-Host "服务 $ServiceName 安装并启动完成。" -ForegroundColor Green
