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
$cargoVer = "0.3.0"
if ($cargoToml -match '(?m)^\s*version\s*=\s*"(\d+\.\d+\.\d+)"') {
    $cargoVer = $Matches[1]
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
        "ZIRVIUM.ELF"   = Join-Path $espDir "EFI\ZIRVOS\ZIRVIUM.ELF"
        "INIT.ELF"      = Join-Path $espDir "EFI\ZIRVOS\INIT.ELF"
        "ZIRVSHELL.ELF" = Join-Path $espDir "EFI\ZIRVOS\ZIRVSHELL.ELF"
        "ZIRVUI.ELF"    = Join-Path $espDir "EFI\ZIRVOS\ZIRVUI.ELF"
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
    $rawTags = Invoke-Git @("tag", "--list", "v*")
    $semverTags = @()
    foreach ($t in ($rawTags -split "`n")) {
        $t = $t.Trim()
        if ($t -match '^v(\d+)\.(\d+)\.(\d+)$') {
            $semverTags += [PSCustomObject]@{
                Tag = $t
                Ver = [version]::new([int]$Matches[1], [int]$Matches[2], [int]$Matches[3])
            }
        }
    }
    if ($semverTags.Count -gt 0) {
        $Tag = ($semverTags | Sort-Object Ver -Descending | Select-Object -First 1).Tag
    } else {
        $Tag = "v$cargoVer"
    }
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

$svg = @"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1120 215" width="100%" role="img" aria-label="ZirvOS Live Build Telemetry">
  <defs>
    <linearGradient id="tBg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#080d18"/>
      <stop offset="100%" stop-color="#111827"/>
    </linearGradient>
    <linearGradient id="pulseLine" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#38bdf8"/>
      <stop offset="50%" stop-color="#818cf8"/>
      <stop offset="100%" stop-color="#34d399"/>
    </linearGradient>
    <clipPath id="barClip">
      <rect x="40" y="136" width="1040" height="16" rx="8"/>
    </clipPath>
  </defs>
  <style>
    .lbl { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11px; font-weight: 700; letter-spacing: 1.4px; fill: #94a3b8; }
    .val { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 26px; font-weight: 800; fill: #f8fafc; }
    .sub { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11.5px; fill: #cbd5e1; }
    .leg { font-family: "JetBrains Mono", ui-monospace, Consolas, monospace; font-size: 11.5px; fill: #cbd5e1; }
    .live-dot { animation: livePulse 2s ease-in-out infinite; }
    .bar-glow { animation: barBreath 4s ease-in-out infinite; }
    @keyframes livePulse {
      0%, 100% { opacity: 1; }
      50% { opacity: 0.3; }
    }
    @keyframes barBreath {
      0%, 100% { opacity: 0.92; }
      50% { opacity: 1; }
    }
  </style>

  <rect x="2" y="2" width="1116" height="211" rx="16" fill="url(#tBg)" stroke="#334155" stroke-width="1.5"/>
  <rect x="2" y="2" width="1116" height="3" rx="2" fill="url(#pulseLine)"/>

  <!-- Header row -->
  <circle class="live-dot" cx="46" cy="28" r="4.5" fill="#34d399"/>
  <text x="60" y="32" class="lbl">AUTOMATED BUILD TELEMETRY  //  SYNCED $builtDate UTC</text>

  <!-- 4 Metric Cards -->
  <g transform="translate(40, 48)">
    <rect width="246" height="68" rx="10" fill="#0f172a" stroke="#1e293b"/>
    <text x="16" y="22" class="lbl">LATEST RELEASE</text>
    <text x="16" y="52" class="val" fill="#38bdf8">$Tag</text>
  </g>
  <g transform="translate(304, 48)">
    <rect width="246" height="68" rx="10" fill="#0f172a" stroke="#1e293b"/>
    <text x="16" y="22" class="lbl">COMPLETE OS FOOTPRINT</text>
    <text x="16" y="52" class="val">$(Format-MiB $totalBytes)</text>
  </g>
  <g transform="translate(568, 48)">
    <rect width="246" height="68" rx="10" fill="#0f172a" stroke="#1e293b"/>
    <text x="16" y="22" class="lbl">PURE RUST CODEBASE</text>
    <text x="16" y="52" class="val">$locFmt <tspan font-size="14" fill="#94a3b8">LOC</tspan></text>
  </g>
  <g transform="translate(832, 48)">
    <rect width="248" height="68" rx="10" fill="#0f172a" stroke="#1e293b"/>
    <text x="16" y="22" class="lbl">SUPPLY CHAIN</text>
    <text x="16" y="52" class="val" fill="#34d399">$extCrates <tspan font-size="14" fill="#94a3b8">ext crates · $($crateNames.Count) ws</tspan></text>
  </g>

  <!-- Animated Proportional Binary Footprint Bar -->
  <g clip-path="url(#barClip)" class="bar-glow">
    <rect x="$($xUi.ToString("F1", $ic))" y="136" width="$($wUi.ToString("F1", $ic))" height="16" fill="#6366f1"/>
    <rect x="$($xKern.ToString("F1", $ic))" y="136" width="$($wKern.ToString("F1", $ic))" height="16" fill="#38bdf8"/>
    <rect x="$($xShell.ToString("F1", $ic))" y="136" width="$($wShell.ToString("F1", $ic))" height="16" fill="#34d399"/>
    <rect x="$($xInit.ToString("F1", $ic))" y="136" width="$($wInit.ToString("F1", $ic))" height="16" fill="#fbbf24"/>
    <rect x="$($xBoot.ToString("F1", $ic))" y="136" width="$($wBoot.ToString("F1", $ic))" height="16" fill="#f472b6"/>
  </g>

  <!-- Legend -->
  <g transform="translate(40, 174)">
    <rect x="0" y="-9" width="10" height="10" rx="2" fill="#6366f1"/>
    <text x="16" y="0" class="leg">ZIRVUI.ELF $(Format-KiB $binMap["ZIRVUI.ELF"])</text>

    <rect x="216" y="-9" width="10" height="10" rx="2" fill="#38bdf8"/>
    <text x="232" y="0" class="leg">ZIRVIUM.ELF $(Format-KiB $binMap["ZIRVIUM.ELF"])</text>

    <rect x="444" y="-9" width="10" height="10" rx="2" fill="#34d399"/>
    <text x="460" y="0" class="leg">ZIRVSHELL.ELF $(Format-KiB $binMap["ZIRVSHELL.ELF"])</text>

    <rect x="688" y="-9" width="10" height="10" rx="2" fill="#fbbf24"/>
    <text x="704" y="0" class="leg">INIT.ELF $(Format-KiB $binMap["INIT.ELF"])</text>

    <rect x="866" y="-9" width="10" height="10" rx="2" fill="#f472b6"/>
    <text x="882" y="0" class="leg">BOOTX64.EFI $(Format-KiB $binMap["BOOTX64.EFI"])</text>
  </g>

  <text x="40" y="198" class="sub" fill="#64748b">Auto-updated on every code push and release build via GitHub Actions · $($rsFiles.Count) Rust files · $iconCount vector icons</text>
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
        if ($t -match '^v(\d+)\.(\d+)\.(\d+)$') {
            $parsedTags += [PSCustomObject]@{ Tag = $t; Ver = [version]::new([int]$Matches[1], [int]$Matches[2], [int]$Matches[3]) }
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
