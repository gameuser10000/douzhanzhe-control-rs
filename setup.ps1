<#
.SYNOPSIS
    斗战者控制台 v3 —— 一键安装 / 卸载 / 环境自检。
.DESCRIPTION
    Install 会依次完成：
      1) 把程序复制到固定目录（默认 C:\Program Files\DouzhanzheControl，避免普通用户可改写）
      2) 准备 y-cruncher 烤机组件（优先用安装包内置副本，缺失时从官网下载并校验 SHA256）
      3) 确保 PawnIO 内核驱动已安装（已装则跳过）
      4) 注册并启动 LocalSystem 守护服务
      5) 创建开始菜单 / 桌面快捷方式
      6) 打印就绪状态矩阵，并以普通权限启动界面
    CheckOnly 只做检测、不改动系统，也不需要管理员权限。
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\setup.ps1
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\setup.ps1 -Mode CheckOnly
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\setup.ps1 -Mode Uninstall
#>
[CmdletBinding()]
param(
    [ValidateSet("Install", "Uninstall", "CheckOnly")]
    [string]$Mode = "Install",

    # 安装目标目录。守护服务以 LocalSystem 运行，不要放在普通用户可写的路径
    [string]$InstallDir = (Join-Path $env:ProgramFiles "DouzhanzheControl"),

    # 已手动下载好的 y-cruncher zip；留空则自动使用内置副本或联网下载
    [string]$YCruncherZip,

    # 跳过 y-cruncher / PawnIO 处理（只想更新程序本体时用）
    [switch]$SkipYCruncher,
    [switch]$SkipPawnIO,

    [switch]$NoDesktopShortcut,
    [switch]$NoLaunch
)

$ErrorActionPreference = "Stop"

$ServiceName = "DouzhanzheControlDaemon"
$DisplayName = "Douzhanzhe Control Hardware Daemon (v3)"

# 官方端点与校验值（y-cruncher 许可明确允许自由镜像与再分发）
$YcOfficialUrl  = "https://cdn.numberworld.org/y-cruncher-downloads/y-cruncher%20v0.8.7.9547b.zip"
$YcOfficialSha  = "3BE696C1CC44907F2EA73AAC35DE4A5D45048255308F34ED4410A743163A4F87"
$YcNeeded       = @(
    "05-A64 ~ Kasumi.exe",   # BKT / FPU 单线程（SSE 基线）
    "19-ZN2 ~ Kagari.exe",   # VT3 AVX2
    "22-ZN4 ~ Kizuna.exe",   # VT3 AVX-512 / FPU AVX-512 / 综合验证
    "cilkrts20.dll", "CilkWrapper.dll", "tbb12.dll", "TbbWrapper.dll"
)
$PawnIoUrl = "https://github.com/namazso/PawnIO.Setup/releases/latest/download/PawnIO_setup.exe"

# ---------------------------------------------------------------- 输出helpers

function Write-Step { param([string]$Text) Write-Host "`n==> $Text" -ForegroundColor Cyan }
function Write-Ok   { param([string]$Text) Write-Host "    [OK]   $Text" -ForegroundColor Green }
function Write-Warn { param([string]$Text) Write-Host "    [警告] $Text" -ForegroundColor Yellow }
function Write-Bad  { param([string]$Text) Write-Host "    [缺失] $Text" -ForegroundColor Red }
function Write-Info { param([string]$Text) Write-Host "           $Text" -ForegroundColor DarkGray }

# Copy-Item -LiteralPath 不展开通配符，必须逐文件复制
function Copy-DirFiles([string]$From, [string]$To) {
    New-Item -ItemType Directory -Force -Path $To | Out-Null
    $files = @(Get-ChildItem -LiteralPath $From -File -ErrorAction SilentlyContinue)
    foreach ($f in $files) { Copy-Item -LiteralPath $f.FullName -Destination (Join-Path $To $f.Name) -Force }
    return $files.Count
}

# ---------------------------------------------------------------- 检测helpers

function Test-Admin {
    $id = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    return $id.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-YcBinDir([string]$Root) {
    @(
        (Join-Path $Root "assets\y-cruncher\Binaries"),
        (Join-Path $Root "payload\y-cruncher\Binaries"),
        (Join-Path $Root "y-cruncher\Binaries")
    ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}

function Get-MissingYcFiles([string]$BinDir) {
    if (-not $BinDir) { return $YcNeeded }
    $YcNeeded | Where-Object { -not (Test-Path -LiteralPath (Join-Path $BinDir $_)) }
}

function Test-PawnIoDriver {
    $svc = Get-Service -Name "PawnIO" -ErrorAction SilentlyContinue
    if (-not $svc) { return $false }
    return $svc.Status -eq "Running"
}

function Test-WebView2 {
    $paths = @(
        "$env:ProgramFiles\Microsoft\EdgeWebView\Application",
        "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application"
    )
    foreach ($p in $paths) {
        if ((Test-Path -LiteralPath $p) -and @(Get-ChildItem $p -Directory -ErrorAction SilentlyContinue).Count) { return $true }
    }
    return $false
}

function Get-YcSourceDir {
    # 返回一个已含全部必需文件的 Binaries 目录，找不到返回 $null
    foreach ($root in @($Script:PayloadRoot, (Split-Path -Parent $PSCommandPath))) {
        if (-not $root) { continue }
        $dir = Get-YcBinDir $root
        if ($dir -and -not @(Get-MissingYcFiles $dir).Count) { return $dir }
    }
    return $null
}

# ---------------------------------------------------------------- y-cruncher

function Install-YcFromZip([string]$ZipPath, [string]$DestBinDir) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        $wanted = $YcNeeded | ForEach-Object { [IO.Path]::GetFileName($_) }
        $picked = 0
        foreach ($entry in $archive.Entries) {
            if ($entry.Length -le 0) { continue }
            $leaf = [IO.Path]::GetFileName($entry.FullName)
            if ($wanted -notcontains $leaf) { continue }
            # 只取 Binaries 目录下的同名文件，避免误取 Digits 等
            if ($entry.FullName -notmatch '(^|/)Binaries/') { continue }
            $target = Join-Path $DestBinDir $leaf
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true)
            $picked++
        }
        return $picked
    } finally {
        $archive.Dispose()
    }
}

function Ensure-YCruncher([string]$TargetRoot) {
    Write-Step "准备 y-cruncher 烤机组件"
    $binDir = Join-Path $TargetRoot "assets\y-cruncher\Binaries"

    $existing = Get-YcBinDir $TargetRoot
    if ($existing -and -not @(Get-MissingYcFiles $existing).Count) {
        Write-Ok "已就位：$existing"
        return $true
    }

    $src = Get-YcSourceDir
    if ($src) {
        Write-Info "使用安装包内置副本：$src"
        $n = Copy-DirFiles $src $binDir
        Write-Info "复制 $n 个文件"
        $missing = @(Get-MissingYcFiles $binDir)
        if (-not $missing.Count) {
            Write-Ok "内置副本复制完成（$($YcNeeded.Count) 个文件）"
            return $true
        }
        Write-Warn "内置副本不完整，缺少：$($missing -join ', ')"
    }

    if ($SkipYCruncher) { Write-Warn "已按参数跳过，自动分核寻优将不可用"; return $false }

    # 联网获取官方 zip
    if (-not $YCruncherZip) {
        $YCruncherZip = Join-Path $env:TEMP "y-cruncher-official.zip"
        Write-Info "从官网下载 y-cruncher（约 45 MB），请稍候…"
        try {
            $ProgressPreference = "SilentlyContinue"
            Invoke-WebRequest -Uri $YcOfficialUrl -OutFile $YCruncherZip -UseBasicParsing -TimeoutSec 1800
        } catch {
            Write-Bad "下载失败：$($_.Exception.Message)"
            Write-Info "可手动下载后重试：$YcOfficialUrl"
            return $false
        }
    }

    if (-not (Test-Path -LiteralPath $YCruncherZip)) {
        Write-Bad "找不到 zip：$YCruncherZip"
        return $false
    }

    $hash = (Get-FileHash -LiteralPath $YCruncherZip -Algorithm SHA256).Hash
    if ($hash -ne $YcOfficialSha) {
        Write-Warn "SHA256 与官方记录值不一致（可能官方已更新版本）"
        Write-Info "期望 $YcOfficialSha"
        Write-Info "实际 $hash"
    } else {
        Write-Ok "SHA256 校验通过"
    }

    New-Item -ItemType Directory -Force -Path $binDir | Out-Null
    try {
        $n = Install-YcFromZip $YCruncherZip $binDir
        Write-Info "从 zip 解出 $n 个文件"
    } catch {
        Write-Bad "解压失败：$($_.Exception.Message)"
        return $false
    }

    $missing = @(Get-MissingYcFiles $binDir)
    if ($missing.Count) {
        Write-Bad "仍缺少：$($missing -join ', ')"
        return $false
    }
    Write-Ok "y-cruncher 组件就绪：$binDir"
    return $true
}

# ---------------------------------------------------------------- PawnIO

function Ensure-PawnIO {
    Write-Step "检查 PawnIO 内核驱动"
    if (Test-PawnIoDriver) {
        Write-Ok "PawnIO 驱动已安装并运行"
        return $true
    }

    $svc = Get-Service -Name "PawnIO" -ErrorAction SilentlyContinue
    if ($svc) {
        Write-Warn "PawnIO 服务存在但未运行，尝试启动"
        try { Start-Service -Name "PawnIO" -ErrorAction Stop; Write-Ok "已启动"; return $true } catch {
            Write-Info "启动失败：$($_.Exception.Message)"
        }
    }

    if ($SkipPawnIO) { Write-Warn "已按参数跳过，功耗/温度/降压功能将不可用"; return $false }

    Write-Warn "本机未安装 PawnIO 驱动，需要先安装它才能读写 EC / SMU / MSR"
    $setup = Join-Path $env:TEMP "PawnIO_setup.exe"
    if (-not (Test-Path -LiteralPath $setup)) {
        Write-Info "从官方仓库下载 PawnIO 安装器…"
        try {
            $ProgressPreference = "SilentlyContinue"
            Invoke-WebRequest -Uri $PawnIoUrl -OutFile $setup -UseBasicParsing -TimeoutSec 600
        } catch {
            Write-Bad "下载失败：$($_.Exception.Message)"
            Write-Info "请手动到 https://pawnio.eu/ 安装后重新运行本脚本"
            return $false
        }
    }

    Write-Info "尝试静默安装…"
    try {
        Start-Process -FilePath $setup -ArgumentList "-silent" -Wait -ErrorAction Stop | Out-Null
    } catch {
        Write-Info "静默安装参数不被支持，改用图形界面"
    }

    if (Test-PawnIoDriver) { Write-Ok "PawnIO 驱动安装完成"; return $true }

    Write-Warn "请在弹出的安装窗口中点击安装（完成后本脚本会自动继续）"
    try { Start-Process -FilePath $setup -ErrorAction Stop | Out-Null } catch {
        Write-Bad "无法启动安装器：$($_.Exception.Message)"
        return $false
    }

    $deadline = (Get-Date).AddMinutes(10)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 3
        if (Test-PawnIoDriver) { Write-Ok "检测到 PawnIO 驱动已运行"; return $true }
    }
    Write-Bad "超时未检测到 PawnIO 驱动，请手动安装后重新运行本脚本"
    return $false
}

# ---------------------------------------------------------------- 服务与快捷方式

function Install-Service([string]$TargetRoot) {
    Write-Step "注册并启动守护服务 $ServiceName"
    $daemon = Join-Path $TargetRoot "dz-daemon.exe"
    if (-not (Test-Path -LiteralPath $daemon)) { throw "目标目录缺少 dz-daemon.exe：$daemon" }

    $existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($existing) {
        # 已存在时先停止并删除，让 install-service.ps1 走全新注册，
        # 顺带把 BinaryPathName 指向新的安装目录（覆盖旧路径）
        Write-Info "服务已存在，先停止进程并移除以便更新路径"
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        # 进程仍持有句柄时 sc.exe delete 会停在 DELETE_PENDING，导致重新注册失败
        Get-Process dz-daemon, dz-ui -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 2
        sc.exe delete $ServiceName | Out-Null
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) { break }
            Start-Sleep -Milliseconds 500
        }
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            throw "旧服务未能完成删除，请重启系统后重试"
        }
    }

    & (Join-Path $TargetRoot "scripts\install-service.ps1") -Action Install -ExePath $daemon
    $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if (-not $svc -or $svc.Status -ne "Running") { throw "服务注册后未能运行，请检查事件查看器" }
    Write-Ok "$ServiceName 状态：$($svc.Status) / 启动类型：$($svc.StartType)"
}

function New-AppShortcut([string]$TargetRoot, [string]$Dir) {
    $ui = Join-Path $TargetRoot "dz-ui.exe"
    $ico = Join-Path $TargetRoot "assets\dz-ui.ico"
    if (-not (Test-Path -LiteralPath $ico)) { $ico = $ui }
    $sh = New-Object -ComObject WScript.Shell
    $lnk = $sh.CreateShortcut((Join-Path $Dir "斗战者控制台.lnk"))
    $lnk.TargetPath = $ui
    $lnk.WorkingDirectory = $TargetRoot
    $lnk.IconLocation = "$ico,0"
    $lnk.Description = "斗战者控制台 v3"
    $lnk.Save()
    return $lnk.FullName
}

# ---------------------------------------------------------------- 模式

$Script:PayloadRoot = Split-Path -Parent $PSCommandPath

if ($Mode -eq "CheckOnly") {
    Write-Host "`n斗战者控制台 v3 —— 环境自检（不改动系统）" -ForegroundColor White
    Write-Host "检测目录：$InstallDir`n" -ForegroundColor DarkGray

    $rows = [System.Collections.Generic.List[object]]::new()

    $admin = Test-Admin
    $rows += [pscustomobject]@{ 组件 = "管理员权限"; 状态 = $(if ($admin) { "已具备" } else { "未提权（安装时需要）" }); 说明 = "注册服务与安装驱动需要" }

    $daemon = Join-Path $InstallDir "dz-daemon.exe"
    $ui = Join-Path $InstallDir "dz-ui.exe"
    $installed = (Test-Path -LiteralPath $daemon) -and (Test-Path -LiteralPath $ui)
    $rows += [pscustomobject]@{ 组件 = "程序本体"; 状态 = $(if ($installed) { "已安装" } else { "未安装" }); 说明 = $InstallDir }

    $bin = Get-YcBinDir $InstallDir
    $missing = @(Get-MissingYcFiles $bin)
    $rows += [pscustomobject]@{
        组件 = "y-cruncher"
        状态 = $(if ($bin -and -not $missing.Count) { "就绪" } elseif ($bin) { "不完整" } else { "缺失" })
        说明 = $(if ($missing.Count) { "缺少 $($missing.Count) 个文件" } else { "自动分核寻优所需烤机程序" })
    }

    $pawn = Test-PawnIoDriver
    $rows += [pscustomobject]@{ 组件 = "PawnIO 驱动"; 状态 = $(if ($pawn) { "运行中" } else { "未安装/未运行" }); 说明 = "EC / SMU / MSR 底层访问" }

    $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    $rows += [pscustomobject]@{
        组件 = "守护服务"
        状态 = $(if ($svc) { $svc.Status } else { "未注册" })
        说明 = $(if ($svc) { "$($svc.StartType) 启动" } else { "需运行 setup.ps1 安装" })
    }

    $wv2 = Test-WebView2
    $rows += [pscustomobject]@{ 组件 = "WebView2 运行时"; 状态 = $(if ($wv2) { "已安装" } else { "缺失" }); 说明 = "Windows 11 自带" }

    $rows | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
    return
}

if (-not (Test-Admin)) {
    Write-Host "本模式需要管理员权限，请右键「以管理员身份运行」或改用 一键安装.bat" -ForegroundColor Red
    exit 1
}

if ($Mode -eq "Uninstall") {
    Write-Step "卸载 $ServiceName"
    $existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if ($existing) {
        Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        sc.exe delete $ServiceName | Out-Null
        Write-Ok "服务已删除"
    } else {
        Write-Info "服务未安装，跳过"
    }
    Get-Process dz-ui -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

    foreach ($lnk in @(
        "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\斗战者控制台.lnk",
        "$([Environment]::GetFolderPath('Desktop'))\斗战者控制台.lnk"
    )) {
        if (Test-Path -LiteralPath $lnk) { Remove-Item -LiteralPath $lnk -Force; Write-Info "已删除快捷方式 $lnk" }
    }

    Write-Host "`n服务与快捷方式已卸载。程序文件仍保留在 $InstallDir，确认无用后可手动删除。" -ForegroundColor Yellow
    Write-Host "PawnIO 驱动如需移除，请使用其自带的 uninstall.exe。" -ForegroundColor DarkGray
    return
}

# ---- Install ----
$arch = [Environment]::Is64BitOperatingSystem
if (-not $arch) { throw "本程序仅支持 64 位 Windows" }

Write-Host "`n斗战者控制台 v3 一键安装" -ForegroundColor White
Write-Host "目标目录：$InstallDir" -ForegroundColor DarkGray

Write-Step "停止正在运行的程序"
# 必须在复制之前完成：dz-ui.exe / dz-daemon.exe 一旦被进程持有，
# 下面的 -Force 覆盖会报“文件正由另一进程使用”，升级直接失败。
Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
Get-Process dz-daemon, dz-ui -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1

Write-Step "复制程序文件"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$copyRoot = $Script:PayloadRoot
$copied = 0
foreach ($name in @("dz-daemon.exe", "dz-ui.exe", "WebView2Loader.dll")) {
    $s = Join-Path $copyRoot $name
    if (-not (Test-Path -LiteralPath $s)) { throw "安装包缺少 $name" }
    Copy-Item -LiteralPath $s -Destination (Join-Path $InstallDir $name) -Force
    $copied++
}
foreach ($rel in @("scripts\install-service.ps1", "LICENSE", "README.md")) {
    $s = Join-Path $copyRoot $rel
    if (Test-Path -LiteralPath $s) {
        $d = Join-Path $InstallDir $rel
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $d) | Out-Null
        Copy-Item -LiteralPath $s -Destination $d -Force
    }
}
# PawnIO 模块（内置，LGPL-2.1，来自 namazso/PawnIO.Modules）
$modSrc = Join-Path $copyRoot "assets\PawnIO"
if (Test-Path -LiteralPath $modSrc) {
    $modCount = Copy-DirFiles $modSrc (Join-Path $InstallDir "assets\PawnIO")
    if ($modCount -lt 20) { throw "PawnIO 模块复制异常：只有 $modCount 个文件" }
    Write-Ok "已复制 $copied 个主程序文件与 $modCount 个 PawnIO 模块"
} else {
    Write-Warn "安装包内未找到 assets\PawnIO，底层访问可能失败"
}
# 界面图标单独放一份，供快捷方式使用
$iconSrc = Get-ChildItem -LiteralPath $copyRoot -Recurse -Filter "icon.ico" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($iconSrc) {
    New-Item -ItemType Directory -Force -Path (Join-Path $InstallDir "assets") | Out-Null
    Copy-Item -LiteralPath $iconSrc.FullName -Destination (Join-Path $InstallDir "assets\dz-ui.ico") -Force
}

$ycOk = $false
if (-not $SkipYCruncher) { $ycOk = Ensure-YCruncher $InstallDir }

$pawnOk = Ensure-PawnIO

Install-Service $InstallDir

Write-Step "创建快捷方式"
try {
    $startMenu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs"
    $p1 = New-AppShortcut $InstallDir $startMenu
    Write-Ok "开始菜单：$p1"
    if (-not $NoDesktopShortcut) {
        $desk = [Environment]::GetFolderPath("Desktop")
        $p2 = New-AppShortcut $InstallDir $desk
        Write-Ok "桌面：$p2"
    }
} catch {
    Write-Warn "快捷方式创建失败：$($_.Exception.Message)"
}

if (-not (Test-WebView2)) {
    Write-Warn "未检测到 WebView2 运行时，界面可能无法显示。Windows 11 自带；Windows 10 请安装微软官方 Evergreen 运行库。"
}

Write-Step "安装结果"
$svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
$summary = @(
    [pscustomobject]@{ 项目 = "守护服务"; 结果 = $(if ($svc -and $svc.Status -eq "Running") { "运行中" } else { "异常" }) }
    [pscustomobject]@{ 项目 = "PawnIO 驱动"; 结果 = $(if ($pawnOk) { "就绪" } else { "未就绪" }) }
    [pscustomobject]@{ 项目 = "自动分核寻优"; 结果 = $(if ($ycOk) { "可用" } else { "需手动补 y-cruncher" }) }
    [pscustomobject]@{ 项目 = "手动逐核降压"; 结果 = $(if ($pawnOk) { "可用" } else { "需先装 PawnIO" }) }
    [pscustomobject]@{ 项目 = "安装目录"; 结果 = $InstallDir }
)
$summary | Format-Table -AutoSize | Out-String -Width 200 | Write-Host

if (-not $NoLaunch) {
    Write-Step "启动界面"
    # 经 explorer 中转，让界面以普通权限运行（守护服务才是 LocalSystem）
    Start-Process explorer.exe -ArgumentList "`"$(Join-Path $InstallDir 'dz-ui.exe')`"" | Out-Null
    Write-Ok "已请求启动斗战者控制台"
}

Write-Host "`n提示：降压寻优过程中可能死机重启，请先保存文件并关闭占用 CPU 的程序。" -ForegroundColor Yellow
