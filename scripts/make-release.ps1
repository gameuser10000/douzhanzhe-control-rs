<#
.SYNOPSIS
    组装斗战者控制台 v3 的发布包：内置 y-cruncher 的 zip + SHA256SUMS。
.DESCRIPTION
    产物布局与 setup.ps1 的探测路径一致：
      DouzhanzheControl\
        dz-daemon.exe / dz-ui.exe / WebView2Loader.dll
        setup.ps1 / install.bat
        scripts\install-service.ps1
        assets\PawnIO\*              (LGPL-2.1, namazso/PawnIO.Modules)
        assets\y-cruncher\Binaries\  (自动寻优所需 3 exe + 4 dll)
        LICENSE / README.md / THIRD-PARTY-NOTICES.md
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-release.ps1 -BinDir 'D:\CodexBuild\dz-v301-target\release'
#>
[CmdletBinding()]
param(
    # 编译产物目录（cargo build --release 的输出）
    [Parameter(Mandatory = $true)]
    [string]$BinDir,

    # 发布版本号，默认读 workspace 版本
    [string]$Version,

    # 输出根目录
    [string]$OutDir = (Join-Path $env:TEMP "dz-release"),

    # y-cruncher 来源：auto = 优先用仓库内已有副本，缺失则用官方 zip
    [ValidateSet("auto", "skip")]
    [string]$YCruncher = "auto"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

if (-not $Version) {
    $line = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1
    if (-not $line) { throw "无法从 Cargo.toml 读取版本号" }
    $Version = $line.Matches[0].Groups[1].Value
}

$YcUrl  = "https://cdn.numberworld.org/y-cruncher-downloads/y-cruncher%20v0.8.7.9547b.zip"
$YcSha  = "3BE696C1CC44907F2EA73AAC35DE4A5D45048255308F34ED4410A743163A4F87"
$YcNeeded = @(
    "05-A64 ~ Kasumi.exe", "19-ZN2 ~ Kagari.exe", "22-ZN4 ~ Kizuna.exe",
    "cilkrts20.dll", "CilkWrapper.dll", "tbb12.dll", "TbbWrapper.dll"
)

function Copy-IfExists([string]$From, [string]$To) {
    if (-not (Test-Path -LiteralPath $From)) { return $false }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $To) | Out-Null
    Copy-Item -LiteralPath $From -Destination $To -Force
    return $true
}

# Copy-Item -LiteralPath 不会展开通配符，必须逐文件复制
function Copy-DirFiles([string]$From, [string]$To) {
    if (-not (Test-Path -LiteralPath $From)) { return 0 }
    New-Item -ItemType Directory -Force -Path $To | Out-Null
    $files = @(Get-ChildItem -LiteralPath $From -File -ErrorAction SilentlyContinue)
    foreach ($f in $files) {
        Copy-Item -LiteralPath $f.FullName -Destination (Join-Path $To $f.Name) -Force
    }
    return $files.Count
}

$stageName = "DouzhanzheControl"
$stage = Join-Path $OutDir $stageName
Write-Host "== 清理暂存目录 $stage" -ForegroundColor Cyan
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Write-Host "== 复制主程序 (v$Version, 来自 $BinDir)" -ForegroundColor Cyan
foreach ($exe in "dz-daemon.exe", "dz-ui.exe", "WebView2Loader.dll") {
    $src = Join-Path $BinDir $exe
    if (-not (Test-Path -LiteralPath $src)) { throw "缺少 $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $stage $exe) -Force
    "  {0,-20} {1,10:N0} B" -f $exe, (Get-Item $src).Length
}

Write-Host "== 复制脚本与文档" -ForegroundColor Cyan
foreach ($rel in "setup.ps1", "install.bat", "scripts\install-service.ps1", "LICENSE", "README.md") {
    if (-not (Copy-IfExists (Join-Path $root $rel) (Join-Path $stage $rel))) { throw "缺少 $rel" }
    "  $rel"
}

Write-Host "== 复制 PawnIO 模块 (LGPL-2.1)" -ForegroundColor Cyan
$modSrc = Join-Path $root "assets\PawnIO"
$modDst = Join-Path $stage "assets\PawnIO"
$modCount = Copy-DirFiles $modSrc $modDst
if ($modCount -lt 20) { throw "PawnIO 模块复制异常：只有 $modCount 个文件" }
"  $modCount 个文件"

Write-Host "== 复制图标 (供快捷方式使用)" -ForegroundColor Cyan
$ico = Join-Path $root "crates\dz-ui\icons\icon.ico"
if (Copy-IfExists $ico (Join-Path $stage "assets\dz-ui.ico")) {
    "  assets\dz-ui.ico  $((Get-Item (Join-Path $stage 'assets\dz-ui.ico')).Length) B"
} else {
    Write-Warning "未找到 $ico"
}

if ($YCruncher -ne "skip") {
    Write-Host "== 内置 y-cruncher 组件" -ForegroundColor Cyan
    $ycDst = Join-Path $stage "assets\y-cruncher\Binaries"
    New-Item -ItemType Directory -Force -Path $ycDst | Out-Null

    $repoBin = Join-Path $root "assets\y-cruncher\Binaries"
    $missing = @($YcNeeded | Where-Object { -not (Test-Path -LiteralPath (Join-Path $repoBin $_)) })
    if ($missing.Count -eq 0) {
        Write-Host "  使用仓库内已有副本"
        foreach ($f in $YcNeeded) { Copy-Item -LiteralPath (Join-Path $repoBin $f) -Destination (Join-Path $ycDst $f) -Force }
    } else {
        Write-Host "  仓库副本不完整（缺 $($missing -join ', ')），改用官方 zip"
        $zip = Join-Path $env:TEMP "y-cruncher-official.zip"
        if (-not (Test-Path -LiteralPath $zip)) {
            $ProgressPreference = "SilentlyContinue"
            Invoke-WebRequest -Uri $YcUrl -OutFile $zip -UseBasicParsing -TimeoutSec 1800
        }
        $h = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        if ($h -ne $YcSha) { throw "y-cruncher zip SHA256 不匹配：$h" }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $a = [System.IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($e in $a.Entries) {
                if ($e.Length -le 0) { continue }
                if ($e.FullName -notmatch '(^|/)Binaries/') { continue }
                $leaf = [IO.Path]::GetFileName($e.FullName)
                if ($YcNeeded -notcontains $leaf) { continue }
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, (Join-Path $ycDst $leaf), $true)
            }
        } finally { $a.Dispose() }
    }
    $stillMissing = @($YcNeeded | Where-Object { -not (Test-Path -LiteralPath (Join-Path $ycDst $_)) })
    if ($stillMissing.Count) { throw "y-cruncher 仍缺少: $($stillMissing -join ', ')" }
    $ycBytes = (Get-ChildItem $ycDst -File | Measure-Object Length -Sum).Sum
    "  7 个文件，共 $("{0:N0}" -f $ycBytes) B"
}

Write-Host "== 生成第三方许可说明" -ForegroundColor Cyan
$notice = Join-Path $stage "THIRD-PARTY-NOTICES.md"
@"
# 第三方组件说明

本程序包含或依赖以下第三方组件，各自遵循其原始许可证。

| 组件 | 许可证 | 来源 | 分发方式 |
| :--- | :--- | :--- | :--- |
| PawnIO 内核驱动 | GPL-2.0 | https://github.com/namazso/PawnIO | 安装时从官方地址获取，本包不内置 |
| PawnIO 模块 (assets/PawnIO) | LGPL-2.1 | https://github.com/namazso/PawnIO.Modules | 随包分发 |
| y-cruncher (assets/y-cruncher) | 自定义许可，明确允许自由镜像与再分发 | https://www.numberworld.org/y-cruncher/ | 随包分发 |
| WebView2 运行时 | 微软免费再分发协议 | https://developer.microsoft.com/microsoft-edge/webview2/ | 系统已装，本包不内置 |

## y-cruncher 许可摘录

> Copyright 2008-2019 by Alexander J. Yee
> You may mirror and distribute this software free of charge for any purpose.
> You may use this software free of charge for any non-commercial purpose.
> 全文见 https://www.numberworld.org/y-cruncher/license.html

本包内置的 y-cruncher 版本为 v0.8.7.9547b，官方 zip 的 SHA256：

``$YcSha``

## PawnIO 说明

PawnIO 以 DeviceIoControl 接口与本程序通信，符合其 GPL-2.0 附加例外条款中对独立模块的授权范围。
驱动本身不由本项目分发，请在安装时按提示从 https://pawnio.eu/ 安装。
"@ | Set-Content -LiteralPath $notice -Encoding UTF8
"  THIRD-PARTY-NOTICES.md"

Write-Host "== 打包 zip" -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$zip = Join-Path $OutDir "DouzhanzheControl-v$Version-win-x64.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [System.IO.Compression.CompressionLevel]::Optimal, $true) | Out-Null
$zipItem = Get-Item -LiteralPath $zip
"  $zip"
"  大小 $("{0:N1}" -f ($zipItem.Length / 1MB)) MB"

# 打包完整性自检：确认关键文件确实进了 zip
Add-Type -AssemblyName System.IO.Compression.FileSystem
$check = [System.IO.Compression.ZipFile]::OpenRead($zip)
try {
    $names = @($check.Entries | Where-Object { $_.Length -gt 0 } | ForEach-Object { $_.FullName })
    foreach ($must in @("dz-daemon.exe", "dz-ui.exe", "WebView2Loader.dll", "setup.ps1", "install.bat")) {
        if (-not ($names | Where-Object { $_ -like "*\$must" } | Select-Object -First 1) -and $names -notcontains $must) {
            throw "zip 内缺少 $must"
        }
    }
    $pawnInZip = @($names | Where-Object { $_ -match 'PawnIO.*\.bin$' })
    if ($pawnInZip.Count -lt 20) { throw "zip 内 PawnIO 模块只有 $($pawnInZip.Count) 个" }
    $ycInZip = @($names | Where-Object { $_ -match 'y-cruncher.*Binaries' })
    if ($ycInZip.Count -lt $YcNeeded.Count) { throw "zip 内 y-cruncher 只有 $($ycInZip.Count) 个文件" }
    "  自检通过：PawnIO $($pawnInZip.Count) 个 + y-cruncher $($ycInZip.Count) 个"
} finally { $check.Dispose() }

$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
$sums = Join-Path $OutDir "SHA256SUMS.txt"
"$hash *$(Split-Path -Leaf $zip)" | Set-Content -LiteralPath $sums -Encoding ASCII
"  SHA256 $hash"

[pscustomobject]@{
    Zip    = $zip
    Size   = $zipItem.Length
    Sha256 = $hash
    Sums   = $sums
    Stage  = $stage
}
