<#
.SYNOPSIS
    一键安装/卸载 DouzhanzheControlDaemon (dz-daemon.exe) Windows 系统服务。
.EXAMPLE
    .\scripts\install-service.ps1 -Action Install
    .\scripts\install-service.ps1 -Action Uninstall
#>
param(
    [ValidateSet("Install", "Uninstall")]
    [string]$Action = "Install",
    [string]$ExePath = "$PSScriptRoot\..\target\release\dz-daemon.exe"
)

$ServiceName = "DouzhanzheControlDaemon"
$DisplayName = "Douzhanzhe Control Hardware Daemon (v3)"

if ($Action -eq "Uninstall") {
    sc.exe stop $ServiceName | Out-Null
    sc.exe delete $ServiceName
    Write-Host "服务 $ServiceName 已卸载。" -ForegroundColor Yellow
    exit 0
}

$resolved = Resolve-Path $ExePath -ErrorAction Stop
sc.exe create $ServiceName binPath= "`"$resolved`" --service" start= auto DisplayName= "`"$DisplayName`""
sc.exe description $ServiceName "斗战者控制台轻量 Rust 硬件控制守护服务（Named Pipe IPC）"
# 配置退出后 500ms 自动重启，实现无 UAC 热更新重启
sc.exe failure $ServiceName reset= 0 actions= restart/500/restart/500/restart/500
sc.exe start $ServiceName
Write-Host "服务 $ServiceName 安装并启动完成（已启用自动热重启）。" -ForegroundColor Green
