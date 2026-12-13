# ZirvOS Native PowerShell Site Documentation Compiler
# Mirrors scripts/build_site.py without requiring Python on Windows.
# Compiles all 9 canonical Markdown manuals into site/data/docs.json, site/data/docs-bundle.js,
# and site/data/manifest.json so site/docs.html works both on GitHub Pages and offline.

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$SiteDataDir = Join-Path $RepoRoot "site\data"
New-Item -ItemType Directory -Force -Path $SiteDataDir | Out-Null

$DocSpecs = @(
    @{ id = "getting-started";        title = "Getting Started & Troubleshooting";     path = "docs\getting-started.md" },
    @{ id = "user-guide";             title = "User Guide";                            path = "docs\user-guide.md" },
    @{ id = "zirvsdk-guide";          title = "ZirvSDK & Crystal Glass UI Architecture"; path = "docs\zirvsdk-guide.md" },
    @{ id = "zirvfs-guide";           title = "ZirvFS v2.0 & Disk Admin Manual";       path = "docs\zirvfs-guide.md" },
    @{ id = "zirvnet-guide";          title = "ZirvNet v1.0 Networking Manual";        path = "docs\zirvnet-guide.md" },
    @{ id = "zirvshell-reference";    title = "ZirvShell Command Reference";           path = "docs\zirvshell-reference.md" },
    @{ id = "architecture-reference"; title = "Architecture & Syscall ABI Reference";  path = "docs\architecture-reference.md" },
    @{ id = "developer-guide";        title = "Developer & Kernel Manual";             path = "docs\developer-guide.md" },
    @{ id = "security-architecture";  title = "Security Architecture & Threat Model";  path = "docs\security-architecture.md" },
    @{ id = "security-policy";        title = "Security Policy (SECURITY.md)";         path = "SECURITY.md" }
)

$DocLinkMap = @{
    "getting-started.md"        = "getting-started"
    "user-guide.md"             = "user-guide"
    "zirvsdk-guide.md"          = "zirvsdk-guide"
    "zirvfs-guide.md"           = "zirvfs-guide"
    "zirvnet-guide.md"          = "zirvnet-guide"
    "zirvshell-reference.md"    = "zirvshell-reference"
    "architecture-reference.md" = "architecture-reference"
    "developer-guide.md"        = "developer-guide"
    "security-architecture.md"  = "security-architecture"
    "SECURITY.md"               = "security-policy"
}

function Html-Escape([string]$s) {
    return [System.Net.WebUtility]::HtmlEncode($s)
}

function Slugify([string]$s) {
    $clean = [regex]::Replace($s, '<[^>]+>', '')
    $clean = [regex]::Replace($clean, '[^\w\s-]', '').Trim().ToLowerInvariant()
    $slug = [regex]::Replace($clean, '[-\s]+', '-')
    if (-not $slug) { return "section" }
    return $slug
}

function Render-Inline([string]$text) {
    $codeSlots = New-Object System.Collections.Generic.List[string]
    $text = [regex]::Replace($text, '`([^`]+)`', {
        param($m)
        $idx = $codeSlots.Count
        $codeSlots.Add("<code>$(Html-Escape $m.Groups[1].Value)</code>")
        return "`0CODE$idx`0"
    })
    $text = $text.Replace("&amp;", "&")
    $text = Html-Escape $text

    $text = [regex]::Replace($text, '\[([^\]]+)\]\(([^)]+)\)', {
        param($m)
        $label = $m.Groups[1].Value
        $url = $m.Groups[2].Value
        if ($url.StartsWith("http://") -or $url.StartsWith("https://")) {
            return "<a href=`"$url`" target=`"_blank`" rel=`"noopener`">$label</a>"
        }
        $parts = $url.Split('#', 2)
        $base = $parts[0]
        $frag = if ($parts.Length -gt 1 -and $parts[1]) { "#" + $parts[1] } else { "" }
        foreach ($fname in $DocLinkMap.Keys) {
            if ($base.EndsWith($fname)) {
                return "<a href=`"docs.html?doc=$($DocLinkMap[$fname])$frag`">$label</a>"
            }
        }
        return "<a href=`"$url`">$label</a>"
    })

    $text = [regex]::Replace($text, '\*\*([^*]+)\*\*', '<strong>$1</strong>')
    $text = [regex]::Replace($text, '\*([^*]+)\*', '<em>$1</em>')
    $text = $text.Replace(":white_check_mark:", "Active").Replace(":x:", "EOL")

    for ($i = 0; $i -lt $codeSlots.Count; $i++) {
        $text = $text.Replace("`0CODE$i`0", $codeSlots[$i])
    }
    return $text
}

function Render-Markdown([string]$mdText, [string]$docId, [string]$docTitle) {
    $lines = $mdText.Replace("`r`n", "`n").Split("`n")
    $out = New-Object System.Collections.Generic.List[string]
    $toc = New-Object System.Collections.Generic.List[object]
    $search = New-Object System.Collections.Generic.List[object]

    $curAnchor = ""
    $curHeading = $docTitle
    $curBuf = New-Object System.Collections.Generic.List[string]

    $flushSearch = {
        if ($curBuf.Count -gt 0) {
            $joined = [regex]::Replace(($curBuf -join " "), '\s+', ' ').Trim()
            if ($joined) {
                $snip = if ($joined.Length -gt 220) { $joined.Substring(0, 220) } else { $joined }
                $search.Add([ordered]@{
                    doc      = $docId
                    docTitle = $docTitle
                    anchor   = $curAnchor
                    title    = $curHeading
                    snippet  = $snip
                })
            }
            $curBuf.Clear()
        }
    }

    $i = 0
    $n = $lines.Length
    while ($i -lt $n) {
        $line = $lines[$i]
        $st = $line.Trim()
        if (-not $st) { $i++; continue }

        # Fenced code block
        if ($st.StartsWith('```')) {
            $lang = $st.Substring(3).Trim()
            $code = New-Object System.Collections.Generic.List[string]
            $i++
            while ($i -lt $n -and -not $lines[$i].Trim().StartsWith('```')) {
                $code.Add($lines[$i])
                $i++
            }
            $i++
            $cls = if ($lang) { " class=`"lang-$(Html-Escape $lang)`"" } else { "" }
            $out.Add("<pre><code$cls>$(Html-Escape ($code -join "`n"))</code></pre>")
            continue
        }

        # Horizontal rule
        if ($st -match '^(-{3,}|\*{3,})$') {
            $out.Add("<hr/>")
            $i++; continue
        }

        # Headings
        if ($st -match '^(#{1,4})\s+(.+)$') {
            $lvl = $Matches[1].Length
            $rawH = $Matches[2].Trim()
            & $flushSearch
            $anchor = Slugify $rawH
            $curAnchor = $anchor
            $curHeading = [regex]::Replace($rawH, '[`*]', '')
            if ($lvl -eq 2 -or $lvl -eq 3) {
                $toc.Add([ordered]@{ level = $lvl; id = $anchor; text = $curHeading })
            }
            $out.Add("<h$lvl id=`"$anchor`">$(Render-Inline $rawH)</h$lvl>")
            $i++; continue
        }

        # Blockquote
        if ($st.StartsWith('>')) {
            $qLines = New-Object System.Collections.Generic.List[string]
            while ($i -lt $n -and $lines[$i].Trim().StartsWith('>')) {
                $qLines.Add($lines[$i].Trim().TrimStart('>').Trim())
                $i++
            }
            $curBuf.Add(($qLines -join " "))
            $out.Add("<blockquote>$(Render-Inline ($qLines -join ' '))</blockquote>")
            continue
        }

        # Table
        if ($st.StartsWith('|') -and ($i + 1) -lt $n -and $lines[$i + 1].Trim() -match '^\|[\s:-]+\|') {
            $hdrCells = ($st.Trim('|').Split('|') | ForEach-Object { $_.Trim() })
            $i += 2
            $rows = New-Object System.Collections.Generic.List[object]
            while ($i -lt $n -and $lines[$i].Trim().StartsWith('|')) {
                $rows.Add(($lines[$i].Trim().Trim('|').Split('|') | ForEach-Object { $_.Trim() }))
                $i++
            }
            $sb = New-Object System.Text.StringBuilder
            [void]$sb.Append("<table><thead><tr>")
            foreach ($h in $hdrCells) { [void]$sb.Append("<th>$(Render-Inline $h)</th>") }
            [void]$sb.Append("</tr></thead><tbody>")
            foreach ($r in $rows) {
                [void]$sb.Append("<tr>")
                foreach ($c in $r) {
                    [void]$sb.Append("<td>$(Render-Inline $c)</td>")
                    $curBuf.Add($c)
                }
                [void]$sb.Append("</tr>")
            }
            [void]$sb.Append("</tbody></table>")
            $out.Add($sb.ToString())
            continue
        }

        # Unordered list
        if ($st -match '^[-*]\s+(.+)$') {
            $items = New-Object System.Collections.Generic.List[string]
            while ($i -lt $n -and $lines[$i].Trim() -match '^[-*]\s+(.+)$') {
                $it = $Matches[1]
                $items.Add("<li>$(Render-Inline $it)</li>")
                $curBuf.Add($it)
                $i++
            }
            $out.Add("<ul>$($items -join '')</ul>")
            continue
        }

        # Ordered list
        if ($st -match '^\d+\.\s+(.+)$') {
            $items = New-Object System.Collections.Generic.List[string]
            while ($i -lt $n -and $lines[$i].Trim() -match '^\d+\.\s+(.+)$') {
                $it = $Matches[1]
                $items.Add("<li>$(Render-Inline $it)</li>")
                $curBuf.Add($it)
                $i++
            }
            $out.Add("<ol>$($items -join '')</ol>")
            continue
        }

        # Paragraph
        $pLines = New-Object System.Collections.Generic.List[string]
        while ($i -lt $n) {
            $t = $lines[$i].Trim()
            if (-not $t -or $t.StartsWith('#') -or $t.StartsWith('```') -or $t.StartsWith('>') -or $t.StartsWith('|') -or ($t -match '^[-*]\s+') -or ($t -match '^\d+\.\s+') -or ($t -match '^-{3,}$')) {
                break
            }
            $pLines.Add($t)
            $i++
        }
        $pTxt = $pLines -join " "
        $curBuf.Add($pTxt)
        $out.Add("<p>$(Render-Inline $pTxt)</p>")
    }

    & $flushSearch
    return @{
        html   = ($out -join "`n")
        toc    = $toc
        search = $search
    }
}

$docsMap = [ordered]@{}
$searchAll = New-Object System.Collections.Generic.List[object]

foreach ($spec in $DocSpecs) {
    $full = Join-Path $RepoRoot $spec.path
    if (-not (Test-Path $full)) { continue }
    $md = [System.IO.File]::ReadAllText($full, [System.Text.UTF8Encoding]::new($false))
    # Tokenize OS release version references so site/version.js governs docs globally
    $md = [regex]::Replace($md, 'zirvos-v1\.\d+(?:\.\d+)?(?:-beta)?\.iso', '{{ISO}}')
    $md = [regex]::Replace($md, 'zirvos-v1\.\d+(?:\.\d+)?(?:-beta)?-uefi\.img', '{{IMG}}')
    $md = [regex]::Replace($md, 'v1\.\d+ Beta', '{{FULL}}')
    $md = [regex]::Replace($md, 'v1\.\d+-beta', '{{TAG}}')
    $res = Render-Markdown $md $spec.id $spec.title
    $docsMap[$spec.id] = [ordered]@{
        id    = $spec.id
        title = $spec.title
        html  = $res.html
        toc   = $res.toc
    }
    foreach ($s in $res.search) { $searchAll.Add($s) }
}

$bundle = [ordered]@{
    docs   = $docsMap
    search = $searchAll
}

$json = $bundle | ConvertTo-Json -Depth 6 -Compress
$utf8 = [System.Text.UTF8Encoding]::new($false)
[System.IO.File]::WriteAllText((Join-Path $SiteDataDir "docs.json"), $json, $utf8)
[System.IO.File]::WriteAllText((Join-Path $SiteDataDir "docs-bundle.js"), "window.ZIRVOS_DOCS = $json;`n", $utf8)

$manifestSrc = Join-Path $RepoRoot "docs\build-manifest.json"
if (Test-Path $manifestSrc) {
    Copy-Item -Force $manifestSrc (Join-Path $SiteDataDir "manifest.json")
}

Write-Host "Built site/data docs bundle: $($docsMap.Count) manuals, $($searchAll.Count) searchable sections." -ForegroundColor Green
