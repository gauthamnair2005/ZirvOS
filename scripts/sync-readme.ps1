# ZirvOS Native PowerShell README Telemetry & Animated SVG Synchronizer
# Mirrors scripts/update_readme.py sync-readme without requiring Python on Windows.
param(
    [string]$Tag = "",
    [string]$ManifestPath = "",
    [string]$RepoSlug = "gauthamnair2005/ZirvOS",
    [string]$RustRoot = "D:\Rust"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path

if (Test-Path "$RustRoot\.cargo\bin\rustc.exe") {
    $env:RUSTUP_HOME = "$RustRoot\.rustup"
    $env:CARGO_HOME  = "$RustRoot\.cargo"
    $env:PATH        = "$RustRoot\.cargo\bin;$env:PATH"
}
if (Test-Path "D:\Git\cmd\git.exe") {
    $env:PATH = "D:\Git\cmd;$env:PATH"
}

function Invoke-Git {
    param([string[]]$GitArgs)
    try {
        $out = & git -C $RepoRoot @GitArgs 2>$null
        if ($LASTEXITCODE -eq 0 -and $null -ne $out) {
            return ($out -join "`n").Trim()
        }
    } catch {}
    return ""
}

function Format-KiB([long]$Bytes) {
    return "{0:N1} KiB" -f ($Bytes / 1024.0)
}
function Format-MiB([long]$Bytes) {
    return "{0:N2} MiB" -f ($Bytes / 1048576.0)
}

# Collect live codebase metrics
$crateDirs = Get-ChildItem (Join-Path $RepoRoot "crates") -Directory | Where-Object { Test-Path (Join-Path $_.FullName "Cargo.toml") } | Sort-Object Name
$crateNames = @($crateDirs | ForEach-Object { $_.Name })
$rsFiles = @(Get-ChildItem -Recurse (Join-Path $RepoRoot "crates") -Filter *.rs -File)
$loc = 0
foreach ($f in $rsFiles) {
    $loc += ([System.IO.File]::ReadAllLines($f.FullName)).Length
}
$extCrates = 0
$lockFile = Join-Path $RepoRoot "Cargo.lock"
if (Test-Path $lockFile) {
    $lockText = Get-Content -Raw $lockFile
    $extCrates = ([regex]::Matches($lockText, '(?m)^source\s*=\s*"')).Count
}
$iconsDir = Join-Path $RepoRoot "assets\icons"
$iconCount = if (Test-Path $iconsDir) { @(Get-ChildItem $iconsDir -Filter *.svg -File).Count } else { 0 }

# Determine version from Cargo.toml if Tag not supplied
$cargoToml = Get-Content -Raw (Join-Path $RepoRoot "Cargo.toml")
$cargoTag = "v1.0-beta"
if ($cargoToml -match '(?m)^\s*version\s*=\s*"(\d+)\.(\d+)\.(\d+)(?:-([A-Za-z0-9.]+))?"') {
    $maj = $Matches[1]; $min = $Matches[2]; $pat = $Matches[3]; $pre = $Matches[4]
    if ($pre -and $pat -eq "0" -and $pre.ToLowerInvariant() -eq "beta") {
        $cargoTag = "v$maj.$min-beta"
    } elseif ($pre) {
        $cargoTag = "v$maj.$min.$pat-$pre"
    } else {
        $cargoTag = "v$maj.$min.$pat"
    }
}

$docsManifestPath = Join-Path $RepoRoot "docs\build-manifest.json"
$espDir = Join-Path $RepoRoot "build\esp"

$binMap = [ordered]@{
    "BOOTX64.EFI"   = 10752L
    "ZIRVIUM.ELF"   = 534880L
    "INIT.ELF"      = 30128L
    "ZIRVSHELL.ELF" = 162736L
    "ZIRVUI.ELF"    = 851480L
}

$rustcVer = "rustc stable"
if (Get-Command rustc -ErrorAction SilentlyContinue) {
    $rustcVer = (& rustc --version).Trim()
}
$commitSha = Invoke-Git @("rev-parse", "--short", "HEAD")
if (-not $commitSha) { $commitSha = "main" }
$builtUtc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

# Prefer explicit manifest, else live build/esp binaries, else existing docs/build-manifest.json
if ($ManifestPath -and (Test-Path $ManifestPath)) {
    $loaded = Get-Content -Raw $ManifestPath | ConvertFrom-Json
    foreach ($k in @($binMap.Keys)) {
        if ($loaded.binaries.$k) { $binMap[$k] = [long]$loaded.binaries.$k }
    }
    if (-not $Tag -and $loaded.version) { $Tag = $loaded.version }
    if ($loaded.built_at_utc) { $builtUtc = $loaded.built_at_utc }
    if ($loaded.rustc) { $rustcVer = $loaded.rustc }
} elseif (Test-Path (Join-Path $espDir "EFI\BOOT\BOOTX64.EFI")) {
    $paths = @{
        "BOOTX64.EFI"   = Join-Path $espDir "EFI\BOOT\BOOTX64.EFI"
        "ZIRVIUM.ELF"   = Join-Path $espDir "boot\zirvium.elf"
        "INIT.ELF"      = Join-Path $RepoRoot "target\x86_64-unknown-none\release\zirvos-init"
        "ZIRVSHELL.ELF" = Join-Path $RepoRoot "target\x86_64-unknown-none\release\zirv-shell"
        "ZIRVUI.ELF"    = Join-Path $RepoRoot "target\x86_64-unknown-none\release\zirv-ui"
    }
    foreach ($k in @($binMap.Keys)) {
        if (Test-Path $paths[$k]) {
            $binMap[$k] = (Get-Item $paths[$k]).Length
        }
    }
} elseif (Test-Path $docsManifestPath) {
    $loaded = Get-Content -Raw $docsManifestPath | ConvertFrom-Json
    foreach ($k in @($binMap.Keys)) {
        if ($loaded.binaries.$k) { $binMap[$k] = [long]$loaded.binaries.$k }
    }
    if (-not $Tag -and $loaded.version) { $Tag = $loaded.version }
}

if (-not $Tag) {
    $Tag = $cargoTag
}

$totalBytes = 0L
foreach ($v in $binMap.Values) { $totalBytes += [long]$v }

$manifestObj = [ordered]@{
    version      = $Tag
    commit       = $commitSha
    profile      = "release"
    rustc        = $rustcVer
    built_at_utc = $builtUtc
    binaries     = $binMap
    total_bytes  = $totalBytes
    codebase     = [ordered]@{
        crates          = $crateNames
        crate_count     = $crateNames.Count
        rs_files        = $rsFiles.Count
        loc             = $loc
        external_crates = $extCrates
        icon_count      = $iconCount
    }
}

New-Item -ItemType Directory -Force -Path (Split-Path $docsManifestPath) | Out-Null
[System.IO.File]::WriteAllText($docsManifestPath, (($manifestObj | ConvertTo-Json -Depth 5) + "`n"), [System.Text.UTF8Encoding]::new($false))

# Render animated telemetry-strip.svg
$builtDate = $builtUtc.Substring(0, 10)
$bUi    = [double]$binMap["ZIRVUI.ELF"]
$bKern  = [double]$binMap["ZIRVIUM.ELF"]
$bShell = [double]$binMap["ZIRVSHELL.ELF"]
$bInit  = [double]$binMap["INIT.ELF"]
$bBoot  = [double]$binMap["BOOTX64.EFI"]
$tot    = [math]::Max(1.0, $bUi + $bKern + $bShell + $bInit + $bBoot)

$barW   = 1040.0
$wUi    = [math]::Max(12.0, $barW * $bUi / $tot)
$wKern  = [math]::Max(12.0, $barW * $bKern / $tot)
$wShell = [math]::Max(12.0, $barW * $bShell / $tot)
$wInit  = [math]::Max(10.0, $barW * $bInit / $tot)
$wBoot  = [math]::Max(8.0,  $barW - ($wUi + $wKern + $wShell + $wInit))

$xUi    = 40.0
$xKern  = $xUi + $wUi
$xShell = $xKern + $wKern
$xInit  = $xShell + $wShell
$xBoot  = $xInit + $wInit

$ic = [System.Globalization.CultureInfo]::InvariantCulture
$locFmt = "{0:N0}" -f $loc

$isBeta = $Tag -match '(?i)beta'
$baseVer = [regex]::Replace($Tag, '(?i)[- ]?beta.*$', '')
if (-not $baseVer) { $baseVer = "v1.0" }
$verSvg = if ($isBeta) {
    "<text x=`"16`" y=`"52`" class=`"val`" fill=`"#1D4ED8`">$baseVer</text><rect x=`"86`" y=`"32`" width=`"54`" height=`"22`" rx=`"6`" fill=`"#EA580C`"/><text x=`"113`" y=`"47`" text-anchor=`"middle`" font-family=`"Inter,Segoe UI,sans-serif`" font-size=`"11.5`" font-weight=`"800`" letter-spacing=`"0.8`" fill=`"#FFFFFF`">BETA</text>"
} else {
    "<text x=`"16`" y=`"52`" class=`"val`" fill=`"#1D4ED8`">$Tag</text>"
}

$svg = @"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1120 215" width="100%" role="img" aria-label="ZirvOS Live Build Telemetry">
  <defs>
    <linearGradient id="tBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#FFFFFF"/>
      <stop offset="100%" stop-color="#F8FAFC"/>
    </linearGradient>
    <linearGradient id="pulseLine" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#0F294A"/>
      <stop offset="55%" stop-color="#1D4ED8"/>
      <stop offset="100%" stop-color="#3B82F6"/>
    </linearGradient>
    <clipPath id="barClip">
      <rect x="40" y="136" width="1040" height="14" rx="7"/>
    </clipPath>
  </defs>
  <style>
    .lbl { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 10.5px; font-weight: 700; letter-spacing: 1.2px; fill: #64748B; }
    .val { font-family: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 25px; font-weight: 800; fill: #0F172A; }
    .sub { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11px; fill: #64748B; }
    .leg { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11px; fill: #334155; font-weight: 600; }
    .live-dot { animation: livePulse 2.4s ease-in-out infinite; }
    @keyframes livePulse {
      0%, 100% { opacity: 1; }
      50% { opacity: 0.4; }
    }
  </style>

  <rect x="2" y="2" width="1116" height="211" rx="14" fill="url(#tBg)" stroke="#CBD5E1" stroke-width="1.5"/>
  <rect x="2" y="2" width="1116" height="4" rx="2" fill="url(#pulseLine)"/>

  <!-- Header row -->
  <circle class="live-dot" cx="46" cy="28" r="4" fill="#047857"/>
  <text x="58" y="32" class="lbl">AUTOMATED BUILD TELEMETRY  ·  SYNCED $builtDate UTC</text>

  <!-- 4 Executive Metric Cards -->
  <g transform="translate(40, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">LATEST RELEASE</text>
    $verSvg
  </g>
  <g transform="translate(304, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">COMPLETE OS FOOTPRINT</text>
    <text x="16" y="52" class="val">$(Format-MiB $totalBytes)</text>
  </g>
  <g transform="translate(568, 48)">
    <rect width="246" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">PURE RUST CODEBASE</text>
    <text x="16" y="52" class="val">$locFmt <tspan font-size="13" fill="#64748B">LOC</tspan></text>
  </g>
  <g transform="translate(832, 48)">
    <rect width="248" height="68" rx="9" fill="#F8FAFC" stroke="#E2E8F0"/>
    <text x="16" y="22" class="lbl">SUPPLY CHAIN</text>
    <text x="16" y="52" class="val" fill="#047857">$extCrates <tspan font-size="13" fill="#64748B">ext crates · $($crateNames.Count) ws</tspan></text>
  </g>

  <!-- Proportional Binary Footprint Bar -->
  <g clip-path="url(#barClip)">
    <rect x="$($xUi.ToString("F1", $ic))" y="136" width="$($wUi.ToString("F1", $ic))" height="14" fill="#1D4ED8"/>
    <rect x="$($xKern.ToString("F1", $ic))" y="136" width="$($wKern.ToString("F1", $ic))" height="14" fill="#334155"/>
    <rect x="$($xShell.ToString("F1", $ic))" y="136" width="$($wShell.ToString("F1", $ic))" height="14" fill="#047857"/>
    <rect x="$($xInit.ToString("F1", $ic))" y="136" width="$($wInit.ToString("F1", $ic))" height="14" fill="#0F766E"/>
    <rect x="$($xBoot.ToString("F1", $ic))" y="136" width="$($wBoot.ToString("F1", $ic))" height="14" fill="#B45309"/>
  </g>

  <!-- Legend -->
  <g transform="translate(40, 174)">
    <rect x="0" y="-9" width="10" height="10" rx="2" fill="#1D4ED8"/>
    <text x="16" y="0" class="leg">ZIRVUI.ELF $(Format-KiB $binMap["ZIRVUI.ELF"])</text>

    <rect x="216" y="-9" width="10" height="10" rx="2" fill="#334155"/>
    <text x="232" y="0" class="leg">ZIRVIUM.ELF $(Format-KiB $binMap["ZIRVIUM.ELF"])</text>

    <rect x="444" y="-9" width="10" height="10" rx="2" fill="#047857"/>
    <text x="460" y="0" class="leg">ZIRVSHELL.ELF $(Format-KiB $binMap["ZIRVSHELL.ELF"])</text>

    <rect x="688" y="-9" width="10" height="10" rx="2" fill="#0F766E"/>
    <text x="704" y="0" class="leg">INIT.ELF $(Format-KiB $binMap["INIT.ELF"])</text>

    <rect x="866" y="-9" width="10" height="10" rx="2" fill="#B45309"/>
    <text x="882" y="0" class="leg">BOOTX64.EFI $(Format-KiB $binMap["BOOTX64.EFI"])</text>
  </g>

  <text x="40" y="198" class="sub">Auto-updated on every code push and release build via GitHub Actions · $($rsFiles.Count) Rust files · $iconCount vector icons</text>
</svg>
"@

$svgPath = Join-Path $RepoRoot "docs\assets\telemetry-strip.svg"
New-Item -ItemType Directory -Force -Path (Split-Path $svgPath) | Out-Null
[System.IO.File]::WriteAllText($svgPath, ($svg + "`n"), [System.Text.UTF8Encoding]::new($false))

# Update README.md markers if present
$readmePath = Join-Path $RepoRoot "README.md"
if (Test-Path $readmePath) {
    $readme = [System.IO.File]::ReadAllText($readmePath, [System.Text.UTF8Encoding]::new($false))

    $telemetryLines = @(
        '<p align="center"><img src="docs/assets/telemetry-strip.svg" alt="ZirvOS Live Build Telemetry" width="100%"/></p>',
        '',
        '| Binary | Target | Subsystem | Release Size |',
        '| :--- | :--- | :--- | ---: |',
        "| ``BOOTX64.EFI`` | ``x86_64-unknown-uefi`` | Pure-Rust UEFI Bootloader (64 TiB 1G/2M Paging) | **$(Format-KiB $binMap["BOOTX64.EFI"])** |",
        "| ``ZIRVIUM.ELF`` | ``x86_64-unknown-none`` | Zirvium Hybrid Kernel · ZirvNet v1.0 · Drivers | **$(Format-KiB $binMap["ZIRVIUM.ELF"])** |",
        "| ``INIT.ELF`` | ``x86_64-unknown-none`` | Ring-3 Capability & IPC Bootstrap Verifier | **$(Format-KiB $binMap["INIT.ELF"])** |",
        "| ``ZIRVSHELL.ELF`` | ``x86_64-unknown-none`` | Standalone Non-POSIX Structured Pipe Shell | **$(Format-KiB $binMap["ZIRVSHELL.ELF"])** |",
        "| ``ZIRVUI.ELF`` | ``x86_64-unknown-none`` | ZirvUI Desktop · ZirvFlux · Zirv3D v2.0 · Games | **$(Format-KiB $binMap["ZIRVUI.ELF"])** |",
        "| **Total OS** | **5 Binaries (``$Tag``)** | **``$($rsFiles.Count)`` ``.rs`` files · ``$locFmt`` LOC · ``$extCrates`` external crates** | **$(Format-MiB $totalBytes)** |",
        '',
        "> ⚡ **Latest Automated Build:** [``$Tag``](https://github.com/$RepoSlug/releases/tag/$Tag) · Commit ``$commitSha`` · Synced ``$builtDate`` · [Download UEFI Disk Image & ESP Zip](https://github.com/$RepoSlug/releases/latest)"
    ) -join "`n"

    $relRows = New-Object System.Collections.Generic.List[string]
    $relRows.Add("| Release | Date | Commit | Summary | Download |")
    $relRows.Add("| :--- | :--- | :---: | :--- | :---: |")

    $rawTags = Invoke-Git @("tag", "--list", "v*")
    $parsedTags = @()
    foreach ($t in ($rawTags -split "`n")) {
        $t = $t.Trim()
        if ($t -match '^v(\d+)\.(\d+)(?:\.(\d+))?(?:-([A-Za-z0-9.]+))?$') {
            $p3 = if ($Matches[3]) { [int]$Matches[3] } else { 0 }
            $preRank = if ($Matches[4]) { 0 } else { 1 }
            $parsedTags += [PSCustomObject]@{ Tag = $t; Ver = [version]::new([int]$Matches[1], [int]$Matches[2], $p3, $preRank) }
        }
    }
    $sortedTags = @($parsedTags | Sort-Object Ver -Descending | Select-Object -First 6)
    if ($sortedTags.Count -gt 0) {
        foreach ($st in $sortedTags) {
            $meta = Invoke-Git @("log", "-1", "--pretty=%h`t%ad`t%s", "--date=short", $st.Tag)
            $parts = $meta -split "`t"
            if ($parts.Count -ge 3) {
                $rSha = $parts[0]; $rDate = $parts[1]; $rSubj = ($parts[2] -replace '\|', '\|')
            } else {
                $rSha = $commitSha; $rDate = $builtDate; $rSubj = "Automated release build"
            }
            $relRows.Add("| [``$($st.Tag)``](https://github.com/$RepoSlug/releases/tag/$($st.Tag)) | ``$rDate`` | ``$rSha`` | $rSubj | [Assets](https://github.com/$RepoSlug/releases/tag/$($st.Tag)) |")
        }
    } else {
        $relRows.Add("| [``$Tag``](https://github.com/$RepoSlug/releases/latest) | ``$builtDate`` | ``$commitSha`` | Automated CI release pipeline enabled | [Releases](https://github.com/$RepoSlug/releases) |")
    }
    $releasesMd = $relRows -join "`n"

    $patTel = '(?s)<!-- ZIRVOS:LIVE_TELEMETRY_START -->.*?<!-- ZIRVOS:LIVE_TELEMETRY_END -->'
    $patRel = '(?s)<!-- ZIRVOS:RECENT_RELEASES_START -->.*?<!-- ZIRVOS:RECENT_RELEASES_END -->'

    if ($readme -match $patTel) {
        $readme = [regex]::Replace($readme, $patTel, [System.Text.RegularExpressions.MatchEvaluator]{ param($m) "<!-- ZIRVOS:LIVE_TELEMETRY_START -->`n$telemetryLines`n<!-- ZIRVOS:LIVE_TELEMETRY_END -->" }, 1)
    }
    if ($readme -match $patRel) {
        $readme = [regex]::Replace($readme, $patRel, [System.Text.RegularExpressions.MatchEvaluator]{ param($m) "<!-- ZIRVOS:RECENT_RELEASES_START -->`n$releasesMd`n<!-- ZIRVOS:RECENT_RELEASES_END -->" }, 1)
    }
    [System.IO.File]::WriteAllText($readmePath, $readme, [System.Text.UTF8Encoding]::new($false))
}

Write-Host "Synced ZirvOS telemetry ($Tag, $(Format-MiB $totalBytes), $locFmt LOC across $($rsFiles.Count) Rust files)." -ForegroundColor Green
