<#
.SYNOPSIS
    Douzhanzhe Control v3 - in-app updater helper.
.DESCRIPTION
    Machine-readable protocol: every line printed by this script is prefixed with
    "#DZ#" and carries a single JSON object. The UI host forwards those lines to the
    frontend as events. Keep this file ASCII-only: PowerShell 5.1 decodes .ps1 files
    without a BOM using the ANSI codepage, so multibyte characters corrupt parsing.

    Actions:
      Check     resolve the newest published release and compare it with -CurrentVersion
      Download  fetch the release archive, verify SHA256, unpack it into the work dir

    Network access deliberately goes through PowerShell instead of an embedded HTTP
    client: Invoke-WebRequest / HttpWebRequest honour the system (WinINET) proxy and
    the OS certificate store, which a statically linked Rust client typically does not.
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\update.ps1 -Action Check -CurrentVersion 3.0.1
#>
[CmdletBinding()]
param(
    [ValidateSet("Check", "Download")]
    [string]$Action = "Check",

    # Version the caller is running right now, e.g. 3.0.1
    [string]$CurrentVersion = "0.0.0",

    [string]$Repo = "gameuser10000/douzhanzhe-control-rs",

    # Scratch directory for the downloaded archive and the unpacked payload
    [string]$WorkDir,

    # Re-download even when a previously unpacked payload is already present
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
# Emit UTF-8 *without* a preamble: a leading BOM would break the "#DZ#" prefix
# the Rust host parses off the very first line.
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }
try { $OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }

[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$UserAgent = "DouzhanzheControl-Updater"
if (-not $WorkDir) { $WorkDir = Join-Path $env:TEMP "DouzhanzheControlUpdate" }
$ArchivePath = Join-Path $WorkDir "update.zip"
$ExtractDir = Join-Path $WorkDir "extracted"

# -------------------------------------------------------------------- helpers

function Write-Dz {
    param([hashtable]$Payload)
    Write-Output ("#DZ#" + ($Payload | ConvertTo-Json -Compress -Depth 6))
}

function Write-DzProgress {
    param([string]$Stage, [int]$Percent, [string]$Message)
    Write-Dz @{ type = "progress"; stage = $Stage; percent = $Percent; message = $Message }
}

function Write-DzResult {
    param([hashtable]$Payload)
    $copy = @{}
    foreach ($k in $Payload.Keys) { $copy[$k] = $Payload[$k] }
    $copy["type"] = "result"
    Write-Dz $copy
}

function Write-DzError {
    param([string]$Message)
    Write-Dz @{ type = "error"; error = $Message }
}

# "v3.0.1" / "3.0.1-beta.2" -> comparable int array plus a prerelease flag
function Split-Version {
    param([string]$Text)
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $core = $Text.Trim() -replace '^[vV]', ''
    $prerelease = ""
    if ($core -match '-(.+)$') {
        $prerelease = $Matches[1]
        $core = $core -replace '-.*$', ''
    }
    $parts = @($core -split '[._-]+' | Where-Object { $_ -match '^\d+$' } | ForEach-Object { [int]$_ })
    if (-not $parts.Count) { return $null }
    while ($parts.Count -lt 4) { $parts += 0 }
    return [pscustomobject]@{ Parts = $parts; Prerelease = $prerelease }
}

# > 0 when $New is newer than $Old, 0 when equal, < 0 when older.
# A prerelease tag always sorts below the matching stable release.
function Compare-Versions {
    param([string]$Old, [string]$New)
    $a = Split-Version $Old
    $b = Split-Version $New
    if (-not $a -or -not $b) { return 0 }
    for ($i = 0; $i -lt 4; $i++) {
        if ($b.Parts[$i] -gt $a.Parts[$i]) { return 1 }
        if ($b.Parts[$i] -lt $a.Parts[$i]) { return -1 }
    }
    if ($b.Prerelease -eq $a.Prerelease) { return 0 }
    if ([string]::IsNullOrWhiteSpace($b.Prerelease)) { return 1 }
    if ([string]::IsNullOrWhiteSpace($a.Prerelease)) { return -1 }
    return [string]::CompareOrdinal($b.Prerelease, $a.Prerelease)
}

function Get-LatestRelease {
    param([string]$Repository, [switch]$Prerelease)
    $uri = if ($Prerelease) {
        "https://api.github.com/repos/$Repository/releases?per_page=10"
    } else {
        "https://api.github.com/repos/$Repository/releases/latest"
    }
    $resp = Invoke-RestMethod -Uri $uri -Headers @{ "User-Agent" = $UserAgent; "Accept" = "application/vnd.github+json" } -TimeoutSec 60
    $list = @($resp)
    $picked = $null
    foreach ($r in $list) {
        if ($r.draft) { continue }
        if (-not $Prerelease -and $r.prerelease) { continue }
        $picked = $r
        break
    }
    if (-not $picked) { throw "no published release found in $Repository" }

    # Prefer the Windows x64 bundle over the auto-generated source archives.
    $assets = @($picked.assets | Where-Object { $_.name -like '*.zip' })
    $asset = $assets | Where-Object { $_.name -match 'win-x64' } | Select-Object -First 1
    if (-not $asset) { $asset = $assets | Select-Object -First 1 }
    if (-not $asset) { throw "release $($picked.tag_name) has no zip asset" }

    $digest = ""
    if ($asset.digest -and $asset.digest -match 'sha256[:/]?([0-9a-fA-F]{64})') { $digest = $Matches[1].ToLowerInvariant() }

    return [pscustomobject]@{
        Tag         = [string]$picked.tag_name
        Name        = [string]$picked.name
        Notes       = [string]$picked.body
        PublishedAt = [string]$picked.published_at
        HtmlUrl     = [string]$picked.html_url
        AssetName   = [string]$asset.name
        AssetUrl    = [string]$asset.browser_download_url
        SizeBytes   = [int64]$asset.size
        Sha256      = $digest
    }
}

function Get-ExpectedSha256 {
    param([string]$Path, [string]$Known)
    if ($Known) { return $Known.ToLowerInvariant() }
    # Fall back to a SHA256SUMS.txt sitting next to the archive, if the API
    # did not publish a digest for this asset.
    $sums = Join-Path (Split-Path -Parent $Path) "SHA256SUMS.txt"
    if (-not (Test-Path -LiteralPath $sums)) { return "" }
    $leaf = Split-Path -Leaf $Path
    foreach ($line in @(Get-Content -LiteralPath $sums -ErrorAction SilentlyContinue)) {
        if ($line -match '([0-9a-fA-F]{64})\s+\*?' + [regex]::Escape($leaf) + '\s*$') {
            return $Matches[1].ToLowerInvariant()
        }
    }
    return ""
}

# ---------------------------------------------------------------------- Check

function Invoke-Check {
    param([string]$Repository, [string]$Current)
    Write-DzProgress "check" 5 "querying GitHub releases"
    $rel = Get-LatestRelease -Repository $Repository
    $latest = $rel.Tag -replace '^[vV]', ''
    $delta = Compare-Versions -Old $Current -New $latest
    Write-DzResult @{
        ok          = $true
        available   = ($delta -gt 0)
        current     = $Current
        latest      = $latest
        tag         = $rel.Tag
        name        = $rel.Name
        notes       = if ($rel.Notes.Length -gt 4000) { $rel.Notes.Substring(0, 4000) } else { $rel.Notes }
        publishedAt = $rel.PublishedAt
        htmlUrl     = $rel.HtmlUrl
        assetName   = $rel.AssetName
        assetUrl    = $rel.AssetUrl
        sizeBytes   = $rel.SizeBytes
        sha256      = $rel.Sha256
    }
}

# ------------------------------------------------------------------- Download

function Invoke-Download {
    param([string]$Repository, [string]$Current, [bool]$Overwrite)
    New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
    $rel = Get-LatestRelease -Repository $Repository
    $latest = $rel.Tag -replace '^[vV]', ''

    $delta = Compare-Versions -Old $Current -New $latest
    if ($delta -le 0 -and -not $Overwrite) {
        Write-DzResult @{ ok = $true; available = $false; current = $Current; latest = $latest }
        return
    }

    $marker = Join-Path $WorkDir ("prepared-" + $latest + ".json")
    if ((Test-Path -LiteralPath $marker) -and -not $Overwrite) {
        # ReadAllText honours UTF-8; Get-Content would assume the ANSI codepage
        # for a BOM-less file and mangle the release name.
        $cached = ([IO.File]::ReadAllText($marker)).Trim()
        # Only trust the marker while the unpacked payload is still on disk;
        # a temp cleaner would otherwise leave us pointing at nothing.
        try {
            $obj = $cached | ConvertFrom-Json
            $ready = (Test-Path -LiteralPath $obj.setupScript) -and
                     (Test-Path -LiteralPath (Join-Path $obj.packageDir "install.bat"))
            if ($ready) {
                Write-DzProgress "ready" 100 "reusing the already downloaded package"
                Write-Output ("#DZ#" + $cached)
                return
            }
            Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue
        } catch {
            Remove-Item -LiteralPath $marker -Force -ErrorAction SilentlyContinue
        }
    }

    $ArchivePath = Join-Path $WorkDir $rel.AssetName

    Write-DzProgress "download" 0 ("fetching " + $rel.AssetName)
    $req = [System.Net.HttpWebRequest]::Create($rel.AssetUrl)
    $req.UserAgent = $UserAgent
    $req.AllowAutoRedirect = $true
    $req.Timeout = 10000000
    $req.ReadWriteTimeout = 60000
    $req.Proxy = [System.Net.WebRequest]::DefaultWebProxy
    $total = [int64]$rel.SizeBytes
    $lastReport = 0
    try {
        $resp = $req.GetResponse()
        if ($resp.ContentLength -gt 0) { $total = $resp.ContentLength }
        $rs = $resp.GetResponseStream()
        $fs = [System.IO.File]::Create($ArchivePath)
        try {
            $buffer = New-Object byte[] 131072
            $got = [int64]0
            while ($true) {
                $n = $rs.Read($buffer, 0, $buffer.Length)
                if ($n -le 0) { break }
                $fs.Write($buffer, 0, $n)
                $got += $n
                $percent = if ($total -gt 0) { [int](100 * $got / $total) } else { 0 }
                if ($percent -ge ($lastReport + 5) -or ($percent -eq 100 -and $lastReport -lt 100)) {
                    $lastReport = $percent
                    Write-DzProgress "download" $percent ("{0:N1} / {1:N1} MB" -f ($got / 1MB), ($total / 1MB))
                }
            }
        } finally {
            $fs.Dispose()
            $rs.Dispose()
            $resp.Dispose()
        }
    } catch {
        throw ("download failed: " + $_.Exception.Message)
    }

    Write-DzProgress "verify" 90 "checking SHA256"
    $actual = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    $expected = Get-ExpectedSha256 -Path $ArchivePath -Known $rel.Sha256
    if ($expected -and $actual -ne $expected) {
        Remove-Item -LiteralPath $ArchivePath -Force -ErrorAction SilentlyContinue
        throw ("SHA256 mismatch, expected $expected got $actual")
    }
    if (-not $expected) { Write-DzProgress "verify" 92 "no published digest, skipped verification" }

    Write-DzProgress "extract" 95 "unpacking archive"
    if (Test-Path -LiteralPath $ExtractDir) { Remove-Item -LiteralPath $ExtractDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $ExtractDir | Out-Null
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($ArchivePath, $ExtractDir)

    # The bundle is zipped with its base directory included, so locate the
    # installer rather than assuming a fixed depth.
    $setup = @(Get-ChildItem -LiteralPath $ExtractDir -Recurse -Filter "setup.ps1" -File -ErrorAction SilentlyContinue) |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.Directory.FullName "install.bat") } |
        Select-Object -First 1
    if (-not $setup) { throw "unpacked archive contains no install.bat / setup.ps1 pair" }
    $ui = @(Get-ChildItem -LiteralPath $setup.Directory.FullName -Recurse -Filter "dz-ui.exe" -File -ErrorAction SilentlyContinue) |
        Select-Object -First 1
    if (-not $ui) { throw "unpacked archive contains no dz-ui.exe" }

    Write-DzProgress "ready" 100 "update package is ready"
    $result = [ordered]@{
        ok           = $true
        available    = $true
        current      = $Current
        latest       = $latest
        tag          = $rel.Tag
        name         = $rel.Name
        publishedAt  = $rel.PublishedAt
        htmlUrl      = $rel.HtmlUrl
        assetName    = $rel.AssetName
        sizeBytes    = $rel.SizeBytes
        sha256       = $actual
        archivePath  = $ArchivePath
        packageDir   = $setup.Directory.FullName
        setupScript  = $setup.FullName
    }
    $json = ConvertTo-Json ([hashtable]$result + @{ type = "result" }) -Compress -Depth 6
    # UTF-8 without a preamble: a BOM would break the "#DZ#" prefix on replay.
    [IO.File]::WriteAllText($marker, $json, (New-Object System.Text.UTF8Encoding($false)))
    Write-Output ("#DZ#" + $json)
}

# ----------------------------------------------------------------------- main

try {
    switch ($Action) {
        "Check" { Invoke-Check -Repository $Repo -Current $CurrentVersion }
        "Download" { Invoke-Download -Repository $Repo -Current $CurrentVersion -Overwrite ([bool]$Force) }
    }
    exit 0
} catch {
    Write-DzError $_.Exception.Message
    exit 1
}
