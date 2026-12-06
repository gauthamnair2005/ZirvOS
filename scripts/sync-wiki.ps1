# ZirvOS /docs -> wiki/ Populator (Native PowerShell)
# Copies all canonical /docs/*.md manuals and SECURITY.md into wiki/ using GitHub Wiki
# page names and rewrites relative cross-document Markdown links to native Wiki links.

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$WikiDir  = Join-Path $RepoRoot "wiki"
New-Item -ItemType Directory -Force -Path $WikiDir | Out-Null

# Remove older short summary filenames replaced by full /docs manual names
$Obsolete = @(
    "Architecture-Overview.md",
    "ZirvFS-Filesystem-and-Disk-Tools.md",
    "ZirvNet-TCP-IP-Stack.md",
    "Security-and-Threat-Model.md"
)
foreach ($old in $Obsolete) {
    $p = Join-Path $WikiDir $old
    if (Test-Path $p) { Remove-Item -Force $p }
}

$DocsMap = [ordered]@{
    "docs\getting-started.md"        = "Getting-Started.md"
    "docs\user-guide.md"             = "User-Guide.md"
    "docs\zirvsdk-guide.md"          = "ZirvSDK-and-UI-Architecture.md"
    "docs\developer-guide.md"        = "Developer-and-Kernel-Manual.md"
    "docs\architecture-reference.md" = "Architecture-and-Syscall-ABI.md"
    "docs\zirvfs-guide.md"           = "ZirvFS-and-Disk-Administration.md"
    "docs\zirvnet-guide.md"          = "ZirvNet-Networking-Manual.md"
    "docs\zirvshell-reference.md"    = "ZirvShell-Command-Reference.md"
    "docs\security-architecture.md"  = "Security-Architecture-and-Threat-Model.md"
    "SECURITY.md"                    = "Security-Policy.md"
}

$LinkRewrites = [ordered]@{
    "getting-started.md"        = "Getting-Started"
    "user-guide.md"             = "User-Guide"
    "zirvsdk-guide.md"          = "ZirvSDK-and-UI-Architecture"
    "developer-guide.md"        = "Developer-and-Kernel-Manual"
    "architecture-reference.md" = "Architecture-and-Syscall-ABI"
    "zirvfs-guide.md"           = "ZirvFS-and-Disk-Administration"
    "zirvnet-guide.md"          = "ZirvNet-Networking-Manual"
    "zirvshell-reference.md"    = "ZirvShell-Command-Reference"
    "security-architecture.md"  = "Security-Architecture-and-Threat-Model"
    "SECURITY.md"               = "Security-Policy"
}

$utf8 = [System.Text.UTF8Encoding]::new($false)

foreach ($srcRel in $DocsMap.Keys) {
    $srcPath = Join-Path $RepoRoot $srcRel
    if (-not (Test-Path $srcPath)) { continue }
    $dstName = $DocsMap[$srcRel]
    $dstPath = Join-Path $WikiDir $dstName

    $txt = [System.IO.File]::ReadAllText($srcPath, $utf8)

    # Rewrite relative Markdown links like (../SECURITY.md), (docs/security-architecture.md#anchor), (user-guide.md)
    $txt = [regex]::Replace($txt, '\[([^\]]+)\]\(([^)]+)\)', {
        param($m)
        $label = $m.Groups[1].Value
        $url   = $m.Groups[2].Value
        if ($url.StartsWith("http://") -or $url.StartsWith("https://") -or $url.StartsWith("#")) {
            return $m.Value
        }
        $parts = $url.Split('#', 2)
        $base  = $parts[0]
        $frag  = if ($parts.Length -gt 1 -and $parts[1]) { "#" + $parts[1] } else { "" }
        foreach ($fname in $LinkRewrites.Keys) {
            if ($base.EndsWith($fname)) {
                return "[$label]($($LinkRewrites[$fname])$frag)"
            }
        }
        return $m.Value
    })

    [System.IO.File]::WriteAllText($dstPath, $txt, $utf8)
    Write-Host "Populated wiki/$dstName from $srcRel ($($txt.Length) chars)"
}

$total = @(Get-ChildItem $WikiDir -Filter *.md).Count
Write-Host "Wiki directory ready with $total total Markdown pages." -ForegroundColor Green
