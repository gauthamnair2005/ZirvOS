# ZirvOS Git-Backed OTA Update & App Store Registry Manager (Pure PowerShell 5.1 / .NET — Zero external dependencies!)
# Byte-for-byte compatible with `scripts/ota_server.py` (GitHub Actions Linux) and `crates/zirvos-abi/src/pkg.rs`.
param(
    [ValidateSet("sync", "publish-os", "publish-app", "verify")]
    [string]$Command = "sync",
    [ValidateSet("stable", "beta", "nightly")]
    [string]$Channel = "beta",
    [string]$Version = "v1.5-beta",
    [string]$AppId = "",
    [string]$Notes = "",
    [switch]$BumpSeq,
    [switch]$BumpRev
)

$ErrorActionPreference = "Stop"
$RepoRoot    = (Resolve-Path "$PSScriptRoot\..").Path
$UpdatesDir  = Join-Path $RepoRoot "updates"
$AppsDir     = Join-Path $UpdatesDir "apps"
$PkgDir      = Join-Path $AppsDir "packages"
$ReleasesDir = Join-Path $UpdatesDir "releases"

$GitHubRepo    = "gauthamnair2005/ZirvOS"
$RawPrefix     = "/$GitHubRepo/main/updates"
$OtaBinPrefix  = "/$GitHubRepo/ota-bin"
$ReleaseDlBase = "https://github.com/$GitHubRepo/releases/download"

$csHelper = @'
using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;

public static class ZirvOtaPacker
{
    public const int ZAPP_HDR = 192;
    public const int ZUPD_HDR = 200;

    public static string Sha256Hex(byte[] data)
    {
        using (var sha = SHA256.Create())
        {
            byte[] h = sha.ComputeHash(data);
            var sb = new StringBuilder(64);
            foreach (byte b in h) sb.AppendFormat("{0:x2}", b);
            return sb.ToString();
        }
    }

    public static byte[] Sha256Bytes(byte[] data)
    {
        using (var sha = SHA256.Create()) return sha.ComputeHash(data);
    }

    private static void PutFixed(byte[] dst, int off, int len, string text)
    {
        byte[] b = Encoding.UTF8.GetBytes(text ?? "");
        int n = Math.Min(b.Length, len);
        Buffer.BlockCopy(b, 0, dst, off, n);
    }

    private static void PutU16(byte[] dst, int off, ushort v)
    {
        dst[off] = (byte)(v & 0xFF);
        dst[off + 1] = (byte)((v >> 8) & 0xFF);
    }

    private static void PutU32(byte[] dst, int off, uint v)
    {
        dst[off] = (byte)(v & 0xFF);
        dst[off + 1] = (byte)((v >> 8) & 0xFF);
        dst[off + 2] = (byte)((v >> 16) & 0xFF);
        dst[off + 3] = (byte)((v >> 24) & 0xFF);
    }

    private static byte[] HexToBytes32(string hex, byte[] fallback)
    {
        if (string.IsNullOrEmpty(hex) || hex.Length != 64) return fallback;
        byte[] outb = new byte[32];
        for (int i = 0; i < 32; i++)
        {
            try { outb[i] = Convert.ToByte(hex.Substring(i * 2, 2), 16); }
            catch { return fallback; }
        }
        return outb;
    }

    public static string PackZapp(
        string id, string name, string version, int rev, string author,
        string category, uint perms, string desc, string notes, string gitSha, string outPath)
    {
        string manStr =
            "id=" + id + "\n" +
            "name=" + name + "\n" +
            "version=" + version + "\n" +
            "rev=" + rev + "\n" +
            "author=" + author + "\n" +
            "category=" + category + "\n" +
            "commit=" + gitSha + "\n" +
            "desc=" + desc + "\n" +
            "notes=" + (notes ?? "") + "\n";
        byte[] manBytes = Encoding.UTF8.GetBytes(manStr);
        byte[] payBytes = Encoding.UTF8.GetBytes(
            "ZAPP_SDK_V2_PKG:" + id + ":" + version + ":r" + rev + ":" + gitSha + "\n");
        byte[] paySha = Sha256Bytes(payBytes);

        byte[] hdr = new byte[ZAPP_HDR];
        Buffer.BlockCopy(Encoding.ASCII.GetBytes("ZAPP1\0\0\0"), 0, hdr, 0, 8);
        PutU16(hdr, 8, 1);
        PutU16(hdr, 10, 0);
        PutU32(hdr, 12, perms);
        PutFixed(hdr, 16, 24, id);
        PutFixed(hdr, 40, 16, version);
        PutFixed(hdr, 56, 24, author);
        PutU32(hdr, 80, (uint)ZAPP_HDR);
        PutU32(hdr, 84, (uint)manBytes.Length);
        PutU32(hdr, 88, (uint)(ZAPP_HDR + manBytes.Length));
        PutU32(hdr, 92, (uint)payBytes.Length);
        Buffer.BlockCopy(paySha, 0, hdr, 96, 32);

        byte[] sigIn1 = new byte[128 + manBytes.Length];
        Buffer.BlockCopy(hdr, 0, sigIn1, 0, 128);
        Buffer.BlockCopy(manBytes, 0, sigIn1, 128, manBytes.Length);
        Buffer.BlockCopy(Sha256Bytes(sigIn1), 0, hdr, 128, 32);

        byte[] shaUtf = Encoding.ASCII.GetBytes(gitSha);
        byte[] sigIn2 = new byte[32 + shaUtf.Length];
        Buffer.BlockCopy(paySha, 0, sigIn2, 0, 32);
        Buffer.BlockCopy(shaUtf, 0, sigIn2, 32, shaUtf.Length);
        Buffer.BlockCopy(Sha256Bytes(sigIn2), 0, hdr, 160, 32);

        byte[] blob = new byte[ZAPP_HDR + manBytes.Length + payBytes.Length];
        Buffer.BlockCopy(hdr, 0, blob, 0, ZAPP_HDR);
        Buffer.BlockCopy(manBytes, 0, blob, ZAPP_HDR, manBytes.Length);
        Buffer.BlockCopy(payBytes, 0, blob, ZAPP_HDR + manBytes.Length, payBytes.Length);
        File.WriteAllBytes(outPath, blob);
        return blob.Length + "|" + Sha256Hex(blob);
    }

    public static string PackZupdOverlay(
        string version, string channel, byte chanId, int buildSeq,
        string gitSha, string merkleHex, string utcNow, string notes, string outPath)
    {
        string payStr =
            "# ZirvOS Git-Backed OTA Overlay Bundle\n" +
            "version=" + version + "\n" +
            "channel=" + channel + "\n" +
            "build_seq=" + buildSeq + "\n" +
            "commit=" + gitSha + "\n" +
            "rootfs_merkle=" + merkleHex + "\n" +
            "published_utc=" + utcNow + "\n" +
            "notes=" + (notes ?? "") + "\n";
        byte[] payBytes = Encoding.UTF8.GetBytes(payStr);
        byte[] paySha = Sha256Bytes(payBytes);
        byte[] merkleBytes = HexToBytes32(merkleHex, paySha);

        uint compFlags = (1u << 1) | (1u << 2) | (1u << 3) | (1u << 4) | (1u << 5);
        byte[] hdr = new byte[ZUPD_HDR];
        Buffer.BlockCopy(Encoding.ASCII.GetBytes("ZUPD1\0\0\0"), 0, hdr, 0, 8);
        PutU16(hdr, 8, 1);
        hdr[10] = chanId;
        hdr[11] = 0;
        PutU32(hdr, 12, compFlags);
        PutFixed(hdr, 16, 16, version);
        PutFixed(hdr, 32, 16, "v1.0-beta");
        PutFixed(hdr, 48, 16, "b" + buildSeq + "-" + gitSha);
        PutU32(hdr, 64, (uint)ZUPD_HDR);
        PutU32(hdr, 68, (uint)payBytes.Length);
        Buffer.BlockCopy(merkleBytes, 0, hdr, 72, 32);
        Buffer.BlockCopy(paySha, 0, hdr, 104, 32);

        byte[] hdrPrefix = new byte[136];
        Buffer.BlockCopy(hdr, 0, hdrPrefix, 0, 136);
        Buffer.BlockCopy(Sha256Bytes(hdrPrefix), 0, hdr, 136, 32);

        byte[] tagUtf = Encoding.ASCII.GetBytes(version + ":" + buildSeq);
        byte[] sigIn2 = new byte[32 + tagUtf.Length];
        Buffer.BlockCopy(paySha, 0, sigIn2, 0, 32);
        Buffer.BlockCopy(tagUtf, 0, sigIn2, 32, tagUtf.Length);
        Buffer.BlockCopy(Sha256Bytes(sigIn2), 0, hdr, 168, 32);

        byte[] blob = new byte[ZUPD_HDR + payBytes.Length];
        Buffer.BlockCopy(hdr, 0, blob, 0, ZUPD_HDR);
        Buffer.BlockCopy(payBytes, 0, blob, ZUPD_HDR, payBytes.Length);
        File.WriteAllBytes(outPath, blob);
        return blob.Length + "|" + Sha256Hex(blob);
    }

    public static string VerifyZapp(string path, string expectedSha)
    {
        byte[] b = File.ReadAllBytes(path);
        if (b.Length < ZAPP_HDR || Encoding.ASCII.GetString(b, 0, 5) != "ZAPP1") return "bad magic/size";
        uint mOff = BitConverter.ToUInt32(b, 80), mLen = BitConverter.ToUInt32(b, 84);
        uint pOff = BitConverter.ToUInt32(b, 88), pLen = BitConverter.ToUInt32(b, 92);
        if (mOff + mLen > b.Length || pOff + pLen > b.Length) return "bounds overflow";
        byte[] pay = new byte[pLen];
        Buffer.BlockCopy(b, (int)pOff, pay, 0, (int)pLen);
        byte[] gotPSha = Sha256Bytes(pay);
        for (int i = 0; i < 32; i++) if (b[96 + i] != gotPSha[i]) return "payload sha256 mismatch";
        if (!string.Equals(Sha256Hex(b), expectedSha, StringComparison.OrdinalIgnoreCase)) return "file sha256 mismatch";
        return "OK";
    }

    public static string VerifyZupd(string path, string expectedSha)
    {
        byte[] b = File.ReadAllBytes(path);
        if (b.Length < ZUPD_HDR || Encoding.ASCII.GetString(b, 0, 5) != "ZUPD1") return "bad magic/size";
        uint pOff = BitConverter.ToUInt32(b, 64), pLen = BitConverter.ToUInt32(b, 68);
        if (pOff + pLen > b.Length) return "bounds overflow";
        byte[] pay = new byte[pLen];
        Buffer.BlockCopy(b, (int)pOff, pay, 0, (int)pLen);
        byte[] gotPSha = Sha256Bytes(pay);
        for (int i = 0; i < 32; i++) if (b[104 + i] != gotPSha[i]) return "payload sha256 mismatch";
        if (!string.Equals(Sha256Hex(b), expectedSha, StringComparison.OrdinalIgnoreCase)) return "file sha256 mismatch";
        return "OK";
    }
}
'@

if (-not ("ZirvOtaPacker" -as [type])) {
    Add-Type -TypeDefinition $csHelper -Language CSharp
}

function Get-GitShortSha {
    try {
        $s = (& git -C $RepoRoot rev-parse --short HEAD 2>$null | Out-String).Trim()
        if ($s) { return $s }
    } catch {}
    return "v15beta"
}

function Get-UtcNow {
    return (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
}

function Get-RootfsMerkle {
    $p = Join-Path $RepoRoot "build\esp\boot\rootfs.sha256"
    if (Test-Path $p) {
        $t = (Get-Content -Raw $p).Trim().ToLowerInvariant()
        if ($t.Length -eq 64) { return $t }
    }
    return ("0" * 64)
}

function Get-EspBinaryMeta {
    $pBoot = Join-Path $RepoRoot "build\esp\EFI\BOOT\BOOTX64.EFI"
    $pKern = Join-Path $RepoRoot "build\esp\boot\zirvium.elf"
    $pRf   = Join-Path $RepoRoot "build\esp\boot\rootfs.zirvfs"
    if ((Test-Path $pBoot) -and (Test-Path $pKern) -and (Test-Path $pRf)) {
        $bBoot = [IO.File]::ReadAllBytes($pBoot)
        $bKern = [IO.File]::ReadAllBytes($pKern)
        $bRf   = [IO.File]::ReadAllBytes($pRf)
        return @{
            available       = $true
            boot_efi_bytes  = $bBoot.Length
            boot_efi_sha256 = [ZirvOtaPacker]::Sha256Hex($bBoot)
            kernel_bytes    = $bKern.Length
            kernel_sha256   = [ZirvOtaPacker]::Sha256Hex($bKern)
            rootfs_bytes    = $bRf.Length
            rootfs_sha256   = [ZirvOtaPacker]::Sha256Hex($bRf)
        }
    }
    return @{ available = $false }
}

function Write-Utf8NoBom([string]$Path, [string]$Text) {
    $enc = New-Object System.Text.UTF8Encoding($false)
    [IO.File]::WriteAllText($Path, $Text, $enc)
}

$DefaultApps = @(
    @{ id="zirv-office";    name="ZirvOffice Suite"; version="1.5.0"; rev=1; author="ZirvOS Team";       category="productivity"; perms=65;  desc="Docs, formula spreadsheets, and Modern Metro slide decks.";                  notes="Unified v1.5 Beta engine release with ZirvFS persistent saves." },
    @{ id="zirv-web";       name="ZirvWeb Browser";  version="1.5.0"; rev=1; author="ZirvOS Team";       category="internet";     perms=76;  desc="Native HTML5/CSS layout engine and ZirvJS runtime over TLS 1.3.";            notes="TLS 1.3 ChaCha20-Poly1305 browser engine synced to v1.5 Beta." },
    @{ id="zirv-codepad";   name="CodePad SDK";      version="1.5.0"; rev=1; author="ZirvOS Developers"; category="productivity"; perms=65;  desc="Developer scratchpad, .zapp manifest inspector & ZirvSDK sandbox.";          notes="Includes ZAPP1 v1 validator and live ZirvSDK preview templates." },
    @{ id="zirv-netdiag";   name="NetPulse Radar";   version="1.5.0"; rev=1; author="ZirvOS Network";    category="internet";     perms=12;  desc="Wi-Fi signal meter, Bluetooth device radar, clock sync & speed monitor.";    notes="Supports 32-entry Wi-Fi/Bluetooth radar scanning & SNTP drift check." },
    @{ id="zirv-3d-studio"; name="Zirv3D Studio";    version="1.5.0"; rev=1; author="Zirv3D Graphics";   category="creative";     perms=33;  desc="Hardware PBR scene viewer, lighting studio & VirGL/iGPU shader tester.";     notes="Anti-aliased Zirv3D pipeline tuned for UHD 610 GT1 & VirtIO-GPU." },
    @{ id="zirv-synthwave"; name="SynthWave Deck";   version="1.5.0"; rev=1; author="ZirvAudio Lab";     category="creative";     perms=48;  desc="Real-time beat sequencer, HDA synth studio & Bluetooth audio caster.";       notes="Low-latency HDA + Bluetooth A2DP audio casting preset pack." }
)

function Verify-Registry {
    $chPath  = Join-Path $UpdatesDir "channels.json"
    $catPath = Join-Path $AppsDir "catalog.json"
    if (-not (Test-Path $chPath) -or -not (Test-Path $catPath)) { throw "Missing channels.json or catalog.json" }
    $chBytes  = (Get-Item $chPath).Length
    $catBytes = (Get-Item $catPath).Length
    if ($chBytes -gt 15360)  { throw "channels.json ($chBytes B) exceeds 15 KiB TLS buffer" }
    if ($catBytes -gt 15360) { throw "catalog.json ($catBytes B) exceeds 15 KiB TLS buffer" }

    $chDoc  = Get-Content -Raw $chPath | ConvertFrom-Json
    $catDoc = Get-Content -Raw $catPath | ConvertFrom-Json
    foreach ($chName in @("stable", "beta", "nightly")) {
        $c = $chDoc.channels.$chName
        $zfile = Join-Path $ReleasesDir "$($c.version)\delta-overlay.zupd"
        $res = [ZirvOtaPacker]::VerifyZupd($zfile, $c.zupd_sha256)
        if ($res -ne "OK") { throw "Channel '$chName' verify failed: $res" }
    }
    foreach ($a in $catDoc.apps) {
        $pfile = Join-Path $PkgDir "$($a.id).zapp"
        $res = [ZirvOtaPacker]::VerifyZapp($pfile, $a.sha256)
        if ($res -ne "OK") { throw "App '$($a.id)' verify failed: $res" }
    }
    Write-Host "[OK] Verified ZirvOS Git OTA Registry: 3 channels ($chBytes B), $($catDoc.apps.Count) .zapp apps ($catBytes B)" -ForegroundColor Green
}

if ($Command -eq "verify") {
    Verify-Registry
    exit 0
}

$gitSha  = Get-GitShortSha
$merkle  = Get-RootfsMerkle
$espMeta = Get-EspBinaryMeta
$nowUtc  = Get-UtcNow

New-Item -ItemType Directory -Force -Path $UpdatesDir, $AppsDir, $PkgDir, $ReleasesDir | Out-Null

# Load existing catalog if present
$catPath = Join-Path $AppsDir "catalog.json"
$appsList = @()
$existingApps = @{}
if (Test-Path $catPath) {
    $oldCat = Get-Content -Raw $catPath | ConvertFrom-Json
    foreach ($oa in $oldCat.apps) { $existingApps[$oa.id] = $oa }
}
foreach ($ba in $DefaultApps) {
    $cur = $ba.Clone()
    if ($existingApps.ContainsKey($ba.id)) {
        $oa = $existingApps[$ba.id]
        $cur.version = $oa.version
        $cur.rev     = [int]$oa.rev
        if ($oa.notes) { $cur.notes = $oa.notes }
    }
    $appsList += $cur
}

# Load existing channels if present
$chPath = Join-Path $UpdatesDir "channels.json"
$chState = @{
    stable  = @{ version=$Version; build_seq=1; commit=$gitSha; min_from="v1.0-beta"; live_ram_ok=$true; requires_reboot=$false; rootfs_merkle=$merkle; boot_efi_bytes=0; boot_efi_sha256=""; kernel_bytes=0; kernel_sha256=""; rootfs_bytes=0; rootfs_sha256=""; notes="ZirvOS v1.5 Beta unified release baseline." }
    beta    = @{ version=$Version; build_seq=1; commit=$gitSha; min_from="v1.0-beta"; live_ram_ok=$true; requires_reboot=$false; rootfs_merkle=$merkle; boot_efi_bytes=0; boot_efi_sha256=""; kernel_bytes=0; kernel_sha256=""; rootfs_bytes=0; rootfs_sha256=""; notes="ZirvOS v1.5 Beta: bootable UEFI ESP installer, persistent ZirvFS v2.0 & full binary Git OTA." }
    nightly = @{ version=$Version; build_seq=1; commit=$gitSha; min_from="v1.0-beta"; live_ram_ok=$true; requires_reboot=$false; rootfs_merkle=$merkle; boot_efi_bytes=0; boot_efi_sha256=""; kernel_bytes=0; kernel_sha256=""; rootfs_bytes=0; rootfs_sha256=""; notes="Latest main branch development build (full binary OTA + ISO)." }
}
if (Test-Path $chPath) {
    $oldCh = Get-Content -Raw $chPath | ConvertFrom-Json
    foreach ($k in @("stable", "beta", "nightly")) {
        $oc = $oldCh.channels.$k
        if ($oc) {
            $chState[$k].version   = $oc.version
            $chState[$k].build_seq = [int]$oc.build_seq
            $chState[$k].commit    = $oc.commit
            $chState[$k].notes     = $oc.notes
            if ($oc.rootfs_merkle)   { $chState[$k].rootfs_merkle   = $oc.rootfs_merkle }
            if ($oc.boot_efi_bytes)  { $chState[$k].boot_efi_bytes  = [int]$oc.boot_efi_bytes }
            if ($oc.boot_efi_sha256) { $chState[$k].boot_efi_sha256 = $oc.boot_efi_sha256 }
            if ($oc.kernel_bytes)    { $chState[$k].kernel_bytes    = [int]$oc.kernel_bytes }
            if ($oc.kernel_sha256)   { $chState[$k].kernel_sha256   = $oc.kernel_sha256 }
            if ($oc.rootfs_bytes)    { $chState[$k].rootfs_bytes    = [int]$oc.rootfs_bytes }
            if ($oc.rootfs_sha256)   { $chState[$k].rootfs_sha256   = $oc.rootfs_sha256 }
        }
    }
}

function Apply-EspMetaToChannel([hashtable]$ch) {
    if ($espMeta.available) {
        $ch.boot_efi_bytes  = [int]$espMeta.boot_efi_bytes
        $ch.boot_efi_sha256 = $espMeta.boot_efi_sha256
        $ch.kernel_bytes    = [int]$espMeta.kernel_bytes
        $ch.kernel_sha256   = $espMeta.kernel_sha256
        $ch.rootfs_bytes    = [int]$espMeta.rootfs_bytes
        $ch.rootfs_sha256   = $espMeta.rootfs_sha256
        $ch.rootfs_merkle   = $merkle
    }
}

if ($Command -eq "sync") {
    foreach ($k in @("stable", "beta", "nightly")) {
        $chState[$k].commit = $gitSha
        Apply-EspMetaToChannel $chState[$k]
        if ($BumpSeq) { $chState[$k].build_seq = [int]$chState[$k].build_seq + 1 }
    }
} elseif ($Command -eq "publish-os") {
    $chState[$Channel].version = $Version
    $chState[$Channel].commit  = $gitSha
    Apply-EspMetaToChannel $chState[$Channel]
    $chState[$Channel].build_seq = [int]$chState[$Channel].build_seq + 1
    if ($Notes) { $chState[$Channel].notes = $Notes }
    # Seed any uninitialized channels so full binary OTA is ready across all channels
    foreach ($k in @("stable", "beta", "nightly")) {
        if ($chState[$k].boot_efi_bytes -eq 0) { Apply-EspMetaToChannel $chState[$k] }
    }
} elseif ($Command -eq "publish-app") {
    if (-not $AppId) { throw "Specify -AppId <app-id>" }
    $matched = $false
    foreach ($a in $appsList) {
        if ($a.id -eq $AppId) {
            $a.version = $Version
            $a.rev = [int]$a.rev + 1
            if ($Notes) { $a.notes = $Notes }
            $matched = $true
        }
    }
    if (-not $matched) { throw "Unknown AppId: $AppId" }
}

# 1. Pack all .zapp binaries + catalog.json
$catOutApps = @()
foreach ($a in $appsList) {
    $pfile = Join-Path $PkgDir "$($a.id).zapp"
    $res = [ZirvOtaPacker]::PackZapp($a.id, $a.name, $a.version, [int]$a.rev, $a.author, $a.category, [uint32]$a.perms, $a.desc, $a.notes, $gitSha, $pfile)
    $parts = $res.Split('|')
    $catOutApps += [ordered]@{
        id         = $a.id
        name       = $a.name
        version    = $a.version
        rev        = [int]$a.rev
        author     = $a.author
        category   = $a.category
        perms      = [int]$a.perms
        size_bytes = [int]$parts[0]
        sha256     = $parts[1]
        zapp_path  = "$RawPrefix/apps/packages/$($a.id).zapp"
        desc       = $a.desc
        notes      = $a.notes
    }
}
$catalogObj = [ordered]@{
    schema      = 1
    repo        = $GitHubRepo
    updated_utc = $nowUtc
    commit      = $gitSha
    apps        = $catOutApps
}
Write-Utf8NoBom $catPath (($catalogObj | ConvertTo-Json -Depth 6) + "`n")

# 2. Pack per-version delta-overlay.zupd + manifest.json + channels.json
$chanIdMap = @{ stable = [byte]0; beta = [byte]1; nightly = [byte]2 }
$writtenVers = @{}
foreach ($k in @("stable", "beta", "nightly")) {
    $c = $chState[$k]
    $ver = $c.version
    $rdir = Join-Path $ReleasesDir $ver
    New-Item -ItemType Directory -Force -Path $rdir | Out-Null
    $zfile = Join-Path $rdir "delta-overlay.zupd"
    if (-not $writtenVers.ContainsKey($ver) -or $k -eq "beta") {
        $res = [ZirvOtaPacker]::PackZupdOverlay($ver, $k, $chanIdMap[$k], [int]$c.build_seq, $c.commit, $c.rootfs_merkle, $nowUtc, $c.notes, $zfile)
        $parts = $res.Split('|')
        $manObj = [ordered]@{
            schema        = 1
            version       = $ver
            channel       = $k
            build_seq     = [int]$c.build_seq
            commit        = $c.commit
            published_utc = $nowUtc
            rootfs_merkle = $c.rootfs_merkle
            ota_binaries  = [ordered]@{
                bin_base_path   = "$OtaBinPrefix/$k"
                boot_efi_bytes  = [int]$c.boot_efi_bytes
                boot_efi_sha256 = $c.boot_efi_sha256
                kernel_bytes    = [int]$c.kernel_bytes
                kernel_sha256   = $c.kernel_sha256
                rootfs_bytes    = [int]$c.rootfs_bytes
                rootfs_sha256   = $c.rootfs_sha256
            }
            delta_zupd    = [ordered]@{
                path       = "$RawPrefix/releases/$ver/delta-overlay.zupd"
                size_bytes = [int]$parts[0]
                sha256     = $parts[1]
            }
            full_zupd_url = "$ReleaseDlBase/$ver/zirvos-update.zupd"
            iso_url       = "$ReleaseDlBase/$ver/zirvos-$ver.iso"
            notes         = $c.notes
        }
        Write-Utf8NoBom (Join-Path $rdir "manifest.json") (($manObj | ConvertTo-Json -Depth 6) + "`n")
        $writtenVers[$ver] = $parts
    }
}

$outChannels = [ordered]@{}
foreach ($k in @("stable", "beta", "nightly")) {
    $c = $chState[$k]
    $ver = $c.version
    $zparts = $writtenVers[$ver]
    $outChannels[$k] = [ordered]@{
        version         = $ver
        build_seq       = [int]$c.build_seq
        commit          = $c.commit
        min_from        = $c.min_from
        live_ram_ok     = [bool]$c.live_ram_ok
        requires_reboot = [bool]$c.requires_reboot
        rootfs_merkle   = $c.rootfs_merkle
        bin_base_path   = "$OtaBinPrefix/$k"
        boot_efi_bytes  = [int]$c.boot_efi_bytes
        boot_efi_sha256 = $c.boot_efi_sha256
        kernel_bytes    = [int]$c.kernel_bytes
        kernel_sha256   = $c.kernel_sha256
        rootfs_bytes    = [int]$c.rootfs_bytes
        rootfs_sha256   = $c.rootfs_sha256
        zupd_path       = "$RawPrefix/releases/$ver/delta-overlay.zupd"
        zupd_sha256     = $zparts[1]
        zupd_bytes      = [int]$zparts[0]
        full_zupd_url   = "$ReleaseDlBase/$ver/zirvos-update.zupd"
        iso_url         = "$ReleaseDlBase/$ver/zirvos-$ver.iso"
        notes           = $c.notes
    }
}
$channelsObj = [ordered]@{
    schema      = 1
    repo        = $GitHubRepo
    updated_utc = $nowUtc
    channels    = $outChannels
}
Write-Utf8NoBom $chPath (($channelsObj | ConvertTo-Json -Depth 6) + "`n")

Verify-Registry
