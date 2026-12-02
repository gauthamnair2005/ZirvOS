# ZirvOS Local Build, Packaging & Automated Release Helper (Windows PowerShell)
param(
    [ValidateSet("auto", "patch", "minor", "major")]
    [string]$Bump = "auto",
    [string]$Message = "",
    [switch]$PackageOnly,
    [switch]$Push,
    [string]$RustRoot = "D:\Rust"
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
if (Test-Path "D:\Git\cmd\git.exe") {
    $env:PATH = "D:\Git\cmd;$env:PATH"
}

Push-Location $RepoRoot
try {
    Write-Host "==> Building ZirvOS release targets..." -ForegroundColor Cyan
    & (Join-Path $RepoRoot "scripts\build.ps1") -Release -RustRoot $RustRoot -SyncReadme

    $manifest = Get-Content -Raw (Join-Path $RepoRoot "docs\build-manifest.json") | ConvertFrom-Json
    $tag = $manifest.version

    # Package local ESP zip & SHA-256 checksums into build/dist
    $distDir = Join-Path $RepoRoot "build\dist"
    $espDir  = Join-Path $RepoRoot "build\esp"
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null
    $zipPath = Join-Path $distDir "zirvos-$tag-esp.zip"
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    Compress-Archive -Path (Join-Path $espDir "EFI") -DestinationPath $zipPath -CompressionLevel Optimal
    Copy-Item (Join-Path $RepoRoot "docs\build-manifest.json") (Join-Path $distDir "build-manifest.json") -Force

    $hashes = @()
    foreach ($f in @($zipPath, (Join-Path $distDir "build-manifest.json"))) {
        $h = (Get-FileHash -Algorithm SHA256 $f).Hash.ToLowerInvariant()
        $hashes += "$h  $(Split-Path $f -Leaf)"
    }
    Set-Content -Path (Join-Path $distDir "SHA256SUMS.txt") -Value ($hashes -join "`n") -Encoding ascii

    Write-Host "==> Packaged local release archive: $zipPath" -ForegroundColor Green
    Get-ChildItem $distDir | Format-Table Name, Length -AutoSize

    if ($PackageOnly) { return }

    if ($Push) {
        $bumpHint = switch ($Bump) {
            "major" { " [major]" }
            "minor" { " [minor]" }
            "patch" { " [patch]" }
            default { "" }
        }
        $commitMsg = if ($Message) { "$Message$bumpHint" } else { "chore: release build$bumpHint" }
        & git add -A
        $status = (& git status --porcelain)
        if ($status) {
            & git commit -m $commitMsg
        }
        Write-Host "==> Pushing to origin/main to trigger automated GitHub Release workflow..." -ForegroundColor Cyan
        & git push origin main
    } else {
        Write-Host "Tip: Run '.\scripts\release.ps1 -Push -Message `"feat: ...`"' (or simply 'git push origin main') to automatically publish a new GitHub Release." -ForegroundColor Yellow
    }
} finally {
    Pop-Location
}
