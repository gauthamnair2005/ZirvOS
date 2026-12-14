# ZirvOS Dual-Delivery Update Publisher (Full Binary OTA `ota-bin` + Full Bootable ISO)
# Pure PowerShell 5.1 / .NET — Zero external dependencies, D:\ staging only (never touches C:).
#
# Every future ZirvOS code update runs this single command to supply BOTH:
#   1. Full Binary OTA (`ota-bin` single-commit orphan branch + `updates/channels.json` SHA-256s)
#      for existing installed ZirvOS users (zero reinstall, zero new ISO, preserves /mnt/zirvos).
#   2. Full Bootable ISO (`build/dist/zirvos.iso` + GitHub Release ISO) for new ZirvOS users.
param(
    [ValidateSet("stable", "beta", "nightly")]
    [string]$Channel = "beta",
    [string]$Version = "v1.5-beta",
    [string]$Notes = "ZirvOS v1.5 Beta update (full binary OTA + full bootable ISO).",
    [switch]$AllChannels,
    [switch]$BumpSeq,
    [switch]$SkipBuild,
    [switch]$Push,
    [switch]$UpdateGitHubRelease
)

$ErrorActionPreference = "Stop"
$RepoRoot   = (Resolve-Path "$PSScriptRoot\..").Path
$EspDir     = Join-Path $RepoRoot "build\esp"
$DistDir    = Join-Path $RepoRoot "build\dist"
$StageRoot  = "D:\Projects\_tmp\ota-bin-stage"

if (-not $SkipBuild) {
    Write-Host "==> [1/4] Building all 5 ZirvOS targets, UEFI ESP binaries & full bootable ISO..." -ForegroundColor Cyan
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "build.ps1") -Release
    if ($LASTEXITCODE -ne 0) { throw "ZirvOS build failed (exit $LASTEXITCODE)" }
}

$pBoot = Join-Path $EspDir "EFI\BOOT\BOOTX64.EFI"
$pKern = Join-Path $EspDir "boot\zirvium.elf"
$pRf   = Join-Path $EspDir "boot\rootfs.zirvfs"
$pSha  = Join-Path $EspDir "boot\rootfs.sha256"
$pZupd = Join-Path $DistDir "zirvos-update.zupd"
$pIso  = Join-Path $DistDir "zirvos.iso"

foreach ($req in @($pBoot, $pKern, $pRf, $pSha, $pIso)) {
    if (-not (Test-Path $req)) {
        throw "Missing required build artifact: $req (run without -SkipBuild first)"
    }
}

Write-Host "==> [2/4] Updating Git OTA registry (updates/channels.json, SHA-256 digests & .zupd/.zapp)..." -ForegroundColor Cyan
$otaArgs = @(
    "-NoProfile", "-ExecutionPolicy", "Bypass",
    "-File", (Join-Path $PSScriptRoot "ota-server.ps1"),
    "-Version", $Version
)
if ($BumpSeq) {
    $otaArgs += @("-Command", "publish-os", "-Channel", $Channel, "-Notes", $Notes)
} else {
    $otaArgs += @("-Command", "sync")
}
& powershell @otaArgs
if ($LASTEXITCODE -ne 0) { throw "ota-server.ps1 failed (exit $LASTEXITCODE)" }

Write-Host "==> [3/4] Staging clean single-commit orphan branch 'ota-bin' in $StageRoot..." -ForegroundColor Cyan
$objFmt = (& git -C $RepoRoot rev-parse --show-object-format 2>$null | Out-String).Trim()
if (-not $objFmt) { $objFmt = "sha1" }
$remoteUrl = (& git -C $RepoRoot remote get-url origin 2>$null | Out-String).Trim()
$gitSha    = (& git -C $RepoRoot rev-parse --short HEAD 2>$null | Out-String).Trim()
if (-not $gitSha) { $gitSha = "v15beta" }

if (Test-Path $StageRoot) {
    Remove-Item -Recurse -Force $StageRoot
}
New-Item -ItemType Directory -Force -Path $StageRoot | Out-Null

# Preserve existing channels from remote ota-bin if available (only when not refreshing all channels)
$seedAll = $AllChannels.IsPresent
if (-not $seedAll -and $remoteUrl) {
    try {
        & git clone --depth 1 --branch ota-bin --single-branch $remoteUrl $StageRoot 2>$null | Out-Null
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path (Join-Path $StageRoot ".git"))) {
            $seedAll = $true
        } else {
            Remove-Item -Recurse -Force (Join-Path $StageRoot ".git")
        }
    } catch {
        $seedAll = $true
    }
}

$targetChans = if ($seedAll) { @("stable", "beta", "nightly") } else { @($Channel) }
foreach ($ch in $targetChans) {
    $chDir = Join-Path $StageRoot $ch
    New-Item -ItemType Directory -Force -Path $chDir | Out-Null
    Copy-Item -Force $pBoot (Join-Path $chDir "BOOTX64.EFI")
    Copy-Item -Force $pKern (Join-Path $chDir "zirvium.elf")
    Copy-Item -Force $pRf   (Join-Path $chDir "rootfs.zirvfs")
    Copy-Item -Force $pSha  (Join-Path $chDir "rootfs.sha256")
    if (Test-Path $pZupd) {
        Copy-Item -Force $pZupd (Join-Path $chDir "zirvos-update.zupd")
    }
}

$readmeText = @"
ZirvOS Full-Binary OTA Delivery Branch (ota-bin)
================================================
Single-commit orphan branch serving SHA-256 verified UEFI boot & OS binaries directly over
TLS 1.3 via raw.githubusercontent.com/gauthamnair2005/ZirvOS/ota-bin/<channel>/

- Version : $Version
- Commit  : $gitSha
- Channels: $($targetChans -join ', ')
- Files   : BOOTX64.EFI, zirvium.elf, rootfs.zirvfs, rootfs.sha256, zirvos-update.zupd

All binary byte lengths and FIPS 180-4 SHA-256 checksums are pinned in:
  https://raw.githubusercontent.com/gauthamnair2005/ZirvOS/main/updates/channels.json

New users should download the full bootable ISO from GitHub Releases:
  https://github.com/gauthamnair2005/ZirvOS/releases/tag/$Version
"@
$encNoBom = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $StageRoot "README.txt"), $readmeText, $encNoBom)

# Initialize fresh single-commit orphan repo matching main's object format
& git -C $StageRoot init --object-format=$objFmt -b ota-bin | Out-Null
if ($remoteUrl) {
    & git -C $StageRoot remote add origin $remoteUrl
}
$userName  = (& git -C $RepoRoot config user.name 2>$null | Out-String).Trim()
$userEmail = (& git -C $RepoRoot config user.email 2>$null | Out-String).Trim()
if ($userName)  { & git -C $StageRoot config user.name $userName }
if ($userEmail) { & git -C $StageRoot config user.email $userEmail }
& git -C $StageRoot add -A
& git -C $StageRoot commit -m "ota-bin: ZirvOS $Version ($gitSha) [$($targetChans -join ',')]" | Out-Null

$bootSz = (Get-Item $pBoot).Length
$kernSz = (Get-Item $pKern).Length
$rfSz   = (Get-Item $pRf).Length
$isoSz  = (Get-Item $pIso).Length
Write-Host ("    OTA Binaries staged: BOOTX64.EFI={0:N0} B | zirvium.elf={1:N0} B | rootfs.zirvfs={2:N0} B" -f $bootSz, $kernSz, $rfSz) -ForegroundColor Green
Write-Host ("    Full Bootable ISO  : $pIso ({0:N0} B)" -f $isoSz) -ForegroundColor Green

if ($Push) {
    Write-Host "==> [4/4] Publishing 'ota-bin' branch and syncing 'main' OTA registry to GitHub..." -ForegroundColor Cyan
    & git -C $StageRoot push --force origin ota-bin
    if ($LASTEXITCODE -ne 0) { throw "Failed to push ota-bin branch" }

    & git -C $RepoRoot add updates/
    & git -C $RepoRoot diff --cached --quiet -- updates/
    if ($LASTEXITCODE -ne 0) {
        & git -C $RepoRoot commit -m "chore(ota): publish $Version ($Channel) binary OTA + ISO metadata [skip release]"
        if ($LASTEXITCODE -ne 0) { throw "Failed to commit updates/ on main" }
        & git -C $RepoRoot push origin main
        if ($LASTEXITCODE -ne 0) { throw "Failed to push main" }
    } else {
        Write-Host "    updates/ already committed on main." -ForegroundColor Yellow
    }

    if ($UpdateGitHubRelease) {
        $gh = Get-Command gh -ErrorAction SilentlyContinue
        if ($gh) {
            $isoCopy = Join-Path $DistDir "zirvos-$Version.iso"
            Copy-Item -Force $pIso $isoCopy
            $assets = @($isoCopy)
            if (Test-Path $pZupd) { $assets += $pZupd }
            Write-Host "    Refreshing GitHub Release '$Version' full ISO asset..." -ForegroundColor Cyan
            & gh release upload $Version @assets --clobber
            if ($LASTEXITCODE -ne 0) {
                Write-Warning "gh release upload returned exit $LASTEXITCODE (verify 'gh auth status' and release '$Version')."
            }
        } else {
            Write-Host "    ('gh' CLI not installed locally; GitHub Actions will refresh the $Version ISO release automatically.)" -ForegroundColor Yellow
        }
    }
    Write-Host "[OK] Dual delivery complete: OTA (ota-bin + updates/channels.json) & Full ISO ready!" -ForegroundColor Green
} else {
    Write-Host "==> [4/4] Dry-run staged cleanly (pass -Push to publish ota-bin + main to GitHub)." -ForegroundColor Yellow
    Write-Host "    Manual push commands:" -ForegroundColor DarkGray
    Write-Host "      git -C $StageRoot push --force origin ota-bin" -ForegroundColor DarkGray
    Write-Host "      git add updates/ ; git commit -m 'chore(ota): publish $Version [skip release]' ; git push origin main" -ForegroundColor DarkGray
}
