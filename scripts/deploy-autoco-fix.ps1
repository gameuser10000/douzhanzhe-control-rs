<#
.SYNOPSIS
    Deploy the AutoCo conflict-skip fix into the dev install (target\release).
.DESCRIPTION
    Replaces the running dev binaries in target\release with freshly built ones
    and restarts the daemon service. Refuses to run if an AutoCo stress test is
    currently running (so a test is never aborted by deployment). Keeps a full
    backup of the previous exes next to the repo.
.PARAMETER SourceDir
    Directory holding freshly built dz-daemon.exe / dz-ui.exe.
    Defaults to CARGO_TARGET_DIR\release when set, else repo target\release.
#>
[CmdletBinding()]
param(
    [string]$SourceDir
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
if (-not $SourceDir) {
    if ($env:CARGO_TARGET_DIR) {
        $SourceDir = Join-Path $env:CARGO_TARGET_DIR "release"
    } else {
        $SourceDir = Join-Path $root "target\release"
    }
}

$targetDir = Join-Path $root "target\release"
$svcName = "DouzhanzheControlDaemon"

# Self-elevate if launched from a non-admin shell without -File elevation
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($id)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList @(
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"",
        "-SourceDir", "`"$SourceDir`""
    )
    return
}

$logFile = Join-Path $env:TEMP "dz-autoco-deploy.log"
$doneFlag = Join-Path $env:TEMP "dz-autoco-deploy.done"
Remove-Item $doneFlag -Force -ErrorAction SilentlyContinue
Start-Transcript -Path $logFile -Force | Out-Null
try {


foreach ($name in @("dz-daemon.exe", "dz-ui.exe")) {
    $src = Join-Path $SourceDir $name
    if (-not (Test-Path -LiteralPath $src)) {
        throw "Missing built binary: $src"
    }
    if ((Resolve-Path $src).Path -eq (Resolve-Path (Join-Path $targetDir $name) -ErrorAction SilentlyContinue).Path) {
        throw "SourceDir is the live target directory ($targetDir); binaries would overwrite themselves while running."
    }
}

# Refuse to deploy while a stress run is active
Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.IO.Pipes;
using System.Text;
public static class DzPipeProbe {
    public static string Ask(string inner) {
        using (var c = new NamedPipeClientStream(".", "DouzhanzheControlV3", PipeDirection.InOut, PipeOptions.None)) {
            c.Connect(3000);
            var b = Encoding.UTF8.GetBytes("{\"id\":1,\"request\":" + inner + "}\n");
            c.Write(b, 0, b.Length);
            c.Flush();
            using (var sr = new StreamReader(c, Encoding.UTF8)) return sr.ReadLine();
        }
    }
}
"@
try {
    $raw = [DzPipeProbe]::Ask('{"op":"get_auto_co_status"}')
    $st = ($raw | ConvertFrom-Json).data
    if ($st -and $st.running) {
        throw "AutoCo is currently running ($($st.message)). Pause or let it finish before deploying."
    }
} catch {
    if ($_.Exception.Message -like "AutoCo is currently running*") { throw }
    Write-Host "  (pipe probe skipped: $($_.Exception.Message))"
}

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$backupDir = Join-Path $root "backup-autoco-ipc-$stamp"
New-Item -ItemType Directory -Force -Path $backupDir | Out-Null

Write-Host "== Stopping service and UI ==" -ForegroundColor Cyan
Stop-Service -Name $svcName -Force -ErrorAction SilentlyContinue
Get-Process dz-ui, dz-daemon -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

$deadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $deadline) {
    $p = Get-Process dz-daemon -ErrorAction SilentlyContinue
    if (-not $p) { break }
    Start-Sleep -Milliseconds 300
}
Start-Sleep -Seconds 1

foreach ($name in @("dz-daemon.exe", "dz-ui.exe")) {
    $dst = Join-Path $targetDir $name
    if (Test-Path -LiteralPath $dst) {
        Copy-Item -LiteralPath $dst -Destination (Join-Path $backupDir $name) -Force
    }
}
Write-Host "== Backup saved to $backupDir ==" -ForegroundColor DarkGray

foreach ($name in @("dz-daemon.exe", "dz-ui.exe")) {
    Copy-Item -LiteralPath (Join-Path $SourceDir $name) -Destination (Join-Path $targetDir $name) -Force
}
$wvSrc = Join-Path $SourceDir "WebView2Loader.dll"
$wvDst = Join-Path $targetDir "WebView2Loader.dll"
if ((Test-Path -LiteralPath $wvSrc) -and -not (Test-Path -LiteralPath $wvDst)) {
    Copy-Item -LiteralPath $wvSrc -Destination $wvDst -Force
}

Write-Host "== Starting service ==" -ForegroundColor Cyan
Start-Service -Name $svcName
$deadline = (Get-Date).AddSeconds(20)
$version = "?"
while ((Get-Date) -lt $deadline) {
    try {
        $pong = [DzPipeProbe]::Ask('{"op":"ping"}') | ConvertFrom-Json
        if ($pong.ok) { $version = $pong.data.version; break }
    } catch { Start-Sleep -Milliseconds 500 }
}
Write-Host ("== Daemon running, version={0} ==" -f $version) -ForegroundColor Green

Start-Process explorer.exe -ArgumentList ('"{0}"' -f (Join-Path $targetDir "dz-ui.exe"))
Write-Host "== UI relaunched. Done. ==" -ForegroundColor Green
} catch {
    Write-Host ("DEPLOY FAILED: " + $_.Exception.Message) -ForegroundColor Red
    Stop-Transcript | Out-Null
    Set-Content -LiteralPath $doneFlag -Value ("fail: " + $_.Exception.Message) -Encoding UTF8
    exit 1
}
Stop-Transcript | Out-Null
Set-Content -LiteralPath $doneFlag -Value ("ok version=$version") -Encoding ASCII
exit 0
