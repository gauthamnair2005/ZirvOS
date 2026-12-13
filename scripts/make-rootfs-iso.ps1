# ZirvOS Offline Sealed ZirvFS v2.0 RootFS Packer + Bootable UEFI ISO 9660 Builder
# Pure PowerShell 5.1 / .NET — Zero external tools (no xorriso / mkisofs / python required!)
param(
    [string]$ProfileDir = "release",
    [string]$Tag = "v1.2-beta"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$EspDir   = Join-Path $RepoRoot "build\esp"
$DistDir  = Join-Path $RepoRoot "build\dist"
New-Item -ItemType Directory -Force -Path (Join-Path $EspDir "EFI\BOOT"), (Join-Path $EspDir "boot"), $DistDir | Out-Null

# Compile tiny in-memory C# helper for fast CRC32C, ZirvFS v2.0 packing, FAT16+LFN ESP & El Torito UEFI ISO
$csCode = @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;

public static class ZirvImageBuilder
{
    private const int BLOCK_SIZE = 4096;
    private const uint CRC32C_POLY = 0x82F63B78u;

    public static uint Crc32c(byte[] data, int offset, int count)
    {
        uint crc = 0xFFFFFFFFu;
        for (int i = 0; i < count; i++)
        {
            crc ^= data[offset + i];
            for (int b = 0; b < 8; b++)
            {
                uint mask = (crc & 1u) != 0 ? 0xFFFFFFFFu : 0u;
                crc = (crc >> 1) ^ (CRC32C_POLY & mask);
            }
        }
        return ~crc;
    }

    public static byte[] Sha256Bytes(byte[] data)
    {
        using (var sha = SHA256.Create())
            return sha.ComputeHash(data);
    }

    private static void WriteU16(MemoryStream ms, ushort v)
    {
        ms.WriteByte((byte)(v & 0xFF));
        ms.WriteByte((byte)((v >> 8) & 0xFF));
    }

    private static void WriteU32(MemoryStream ms, uint v)
    {
        ms.WriteByte((byte)(v & 0xFF));
        ms.WriteByte((byte)((v >> 8) & 0xFF));
        ms.WriteByte((byte)((v >> 16) & 0xFF));
        ms.WriteByte((byte)((v >> 24) & 0xFF));
    }

    private static void WriteU64(MemoryStream ms, ulong v)
    {
        WriteU32(ms, (uint)(v & 0xFFFFFFFFUL));
        WriteU32(ms, (uint)(v >> 32));
    }

    private static void WriteStr(MemoryStream ms, string s)
    {
        byte[] b = Encoding.UTF8.GetBytes(s);
        WriteU16(ms, (ushort)b.Length);
        ms.Write(b, 0, b.Length);
    }

    private static void PutU32(byte[] dst, int off, uint v)
    {
        dst[off]     = (byte)(v & 0xFF);
        dst[off + 1] = (byte)((v >> 8) & 0xFF);
        dst[off + 2] = (byte)((v >> 16) & 0xFF);
        dst[off + 3] = (byte)((v >> 24) & 0xFF);
    }

    private static void PutU16(byte[] dst, int off, ushort v)
    {
        dst[off]     = (byte)(v & 0xFF);
        dst[off + 1] = (byte)((v >> 8) & 0xFF);
    }

    private static void PutU64(byte[] dst, int off, ulong v)
    {
        PutU32(dst, off, (uint)(v & 0xFFFFFFFFUL));
        PutU32(dst, off + 4, (uint)(v >> 32));
    }

    private static void PutFixed(byte[] dst, int off, int len, string s)
    {
        byte[] b = Encoding.ASCII.GetBytes(s);
        int n = Math.Min(b.Length, len);
        Buffer.BlockCopy(b, 0, dst, off, n);
    }

    private class FsNodeSpec
    {
        public string Path;
        public bool IsDir;
        public byte[] Data;
        public byte[] Sha256;
        public List<Tuple<ulong, ushort, uint>> Extents = new List<Tuple<ulong, ushort, uint>>();
    }

    /// <summary>
    /// Pack a Sealed Read-Only ZirvFS v2.0 root filesystem image (`rootfs.zirvfs`) + return hex SHA-256 Merkle root.
    /// </summary>
    public static string BuildZirvFsRootImage(string[] dirs, string[] filePaths, byte[][] fileDatas, string outPath)
    {
        var nodes = new List<FsNodeSpec>();
        foreach (var d in dirs)
            nodes.Add(new FsNodeSpec { Path = d, IsDir = true });

        var dataBlocks = new List<byte[]>();
        ulong nextBlock = 2; // Blocks 0 and 1 are outer Uberblocks

        for (int i = 0; i < filePaths.Length; i++)
        {
            byte[] data = fileDatas[i];
            var node = new FsNodeSpec
            {
                Path = filePaths[i],
                IsDir = false,
                Data = data,
                Sha256 = Sha256Bytes(data)
            };

            int numBlocks = data.Length == 0 ? 1 : (data.Length + BLOCK_SIZE - 1) / BLOCK_SIZE;
            for (int b = 0; b < numBlocks; b++)
            {
                byte[] blk = new byte[BLOCK_SIZE];
                int start = b * BLOCK_SIZE;
                int chunk = start < data.Length ? Math.Min(BLOCK_SIZE, data.Length - start) : 0;
                if (chunk > 0) Buffer.BlockCopy(data, start, blk, 0, chunk);
                uint crc = Crc32c(blk, 0, BLOCK_SIZE);
                node.Extents.Add(Tuple.Create(nextBlock, (ushort)chunk, crc));
                dataBlocks.Add(blk);
                nextBlock++;
            }
            nodes.Add(node);
        }

        // Serialize ZIRVMET1 v2 checkpoint matching persist.rs byte-for-byte
        byte[] metaBytes;
        using (var ms = new MemoryStream())
        {
            byte[] magic = Encoding.ASCII.GetBytes("ZIRVMET1");
            ms.Write(magic, 0, 8);
            WriteU32(ms, 2u);                 // META_VER = 2
            WriteU32(ms, 2u);                 // next_commit_id
            WriteU32(ms, (uint)nodes.Count);  // node_count
            WriteU32(ms, 1u);                 // branch_count
            WriteU32(ms, 0u);                 // commit_count

            foreach (var n in nodes)
            {
                WriteStr(ms, n.Path);
                ms.WriteByte(n.IsDir ? (byte)1 : (byte)0);
                ms.WriteByte(0x0B); // FILE_FLAG_READONLY | FILE_FLAG_IMMUTABLE | FILE_FLAG_SYSTEM_SEALED
                WriteU32(ms, 0u);   // active_ver_idx
                if (n.IsDir)
                {
                    WriteU32(ms, 0u); // ver_count
                }
                else
                {
                    WriteU32(ms, 1u); // ver_count
                    WriteU32(ms, 1u); // version = 1
                    WriteU64(ms, 1UL); // txg = 1
                    WriteU64(ms, 0UL); // timestamp_ms
                    WriteU32(ms, (uint)n.Data.Length);
                    ms.WriteByte(0);  // redundancy = Single
                    ms.WriteByte(0);  // encrypted = false
                    ms.Write(n.Sha256, 0, 32);
                    WriteU32(ms, (uint)n.Extents.Count);
                    foreach (var ext in n.Extents)
                    {
                        WriteU64(ms, ext.Item1); // data_block
                        WriteU64(ms, 0UL);       // mirror_block
                        WriteU64(ms, 0UL);       // parity_block
                        WriteU64(ms, 0UL);       // stripe_peers[0]
                        WriteU64(ms, 0UL);       // stripe_peers[1]
                        WriteU16(ms, ext.Item2); // byte_len
                        WriteU32(ms, ext.Item3); // crc32c
                        ms.WriteByte(0);         // redundancy = Single
                        ms.WriteByte(0);         // encrypted = false
                        ms.Write(new byte[16], 0, 16); // aead_tag
                        WriteU64(ms, 0UL);       // nonce_txg
                    }
                }
            }

            // 1 branch: "main" -> commit #1
            WriteStr(ms, "main");
            WriteU32(ms, 1u);
            metaBytes = ms.ToArray();
        }

        byte[] metaSha = Sha256Bytes(metaBytes);
        ulong metaStartBlock = nextBlock;
        uint metaBlockCount = (uint)Math.Max(1, (metaBytes.Length + BLOCK_SIZE - 1) / BLOCK_SIZE);
        ulong totalBlocks = Math.Max(32UL, metaStartBlock + metaBlockCount + 2UL);

        // Compute root_merkle matching volume.rs::compute_root_merkle() byte-for-byte
        byte[] rootMerkle;
        using (var ms = new MemoryStream())
        {
            byte[] br = Encoding.ASCII.GetBytes("main");
            ms.Write(br, 0, br.Length);
            WriteU64(ms, 1UL); // txg = 1
            foreach (var n in nodes)
            {
                byte[] pb = Encoding.UTF8.GetBytes(n.Path);
                ms.Write(pb, 0, pb.Length);
                if (n.IsDir)
                {
                    ms.WriteByte(1);
                }
                else
                {
                    ms.WriteByte(0);
                    ms.Write(n.Sha256, 0, 32);
                }
            }
            rootMerkle = Sha256Bytes(ms.ToArray());
        }

        // Build 4096-byte ZirvFS v2.0 Uberblock
        byte[] ub = new byte[BLOCK_SIZE];
        Buffer.BlockCopy(Encoding.ASCII.GetBytes("ZIRVFS1\0"), 0, ub, 0, 8);
        PutU32(ub, 8, 2u);           // version = 2
        PutU32(ub, 12, 1u);          // active_commit_id = 1
        PutU64(ub, 16, 1UL);         // txg = 1
        PutU64(ub, 24, totalBlocks); // total_blocks
        ub[32] = 0;                  // redundancy = Single
        ub[33] = 2;                  // media_profile = Hybrid
        Buffer.BlockCopy(rootMerkle, 0, ub, 36, 32);
        PutFixed(ub, 68, 24, "main");
        PutFixed(ub, 92, 24, "ZirvOS-RootFS");
        PutU32(ub, 116, Crc32c(ub, 0, 116));
        PutU32(ub, 120, 0x09u);      // FS_VOL_READONLY (1) | FS_VOL_SEALED (8)
        PutU32(ub, 124, metaBlockCount);
        PutU64(ub, 128, metaStartBlock);
        PutU64(ub, 136, (ulong)metaBytes.Length);
        Buffer.BlockCopy(metaSha, 0, ub, 176, 32);
        PutU64(ub, 208, 0UL);        // part_lba_offset
        PutU32(ub, 216, 0u);         // kdf_iterations
        PutU32(ub, 252, Crc32c(ub, 0, 252));

        // Assemble full volume image
        byte[] image = new byte[totalBlocks * (ulong)BLOCK_SIZE];
        Buffer.BlockCopy(ub, 0, image, 0, BLOCK_SIZE);
        Buffer.BlockCopy(ub, 0, image, BLOCK_SIZE, BLOCK_SIZE);
        Buffer.BlockCopy(ub, 0, image, (int)((totalBlocks - 2) * (ulong)BLOCK_SIZE), BLOCK_SIZE);
        Buffer.BlockCopy(ub, 0, image, (int)((totalBlocks - 1) * (ulong)BLOCK_SIZE), BLOCK_SIZE);

        for (int i = 0; i < dataBlocks.Count; i++)
            Buffer.BlockCopy(dataBlocks[i], 0, image, (2 + i) * BLOCK_SIZE, BLOCK_SIZE);

        Buffer.BlockCopy(metaBytes, 0, image, (int)(metaStartBlock * (ulong)BLOCK_SIZE), metaBytes.Length);

        File.WriteAllBytes(outPath, image);

        var sb = new StringBuilder(64);
        foreach (byte b in rootMerkle) sb.AppendFormat("{0:x2}", b);
        return sb.ToString();
    }

    // -------------------------------------------------------------------------
    // Spec-Compliant FAT16 + VFAT LFN EFI System Partition Builder (`efiboot.img`)
    // -------------------------------------------------------------------------
    private static byte LfnChecksum(byte[] shortName11)
    {
        byte sum = 0;
        for (int i = 0; i < 11; i++)
            sum = (byte)(((sum & 1) << 7) + (sum >> 1) + shortName11[i]);
        return sum;
    }

    private static byte[] MakeShortName83(string name, out bool needsLfn)
    {
        byte[] s = new byte[11];
        for (int i = 0; i < 11; i++) s[i] = (byte)' ';
        int dot = name.LastIndexOf('.');
        string basePart = dot >= 0 ? name.Substring(0, dot) : name;
        string extPart  = dot >= 0 ? name.Substring(dot + 1) : "";
        bool simple = basePart.Length <= 8 && extPart.Length <= 3 && name == name.ToUpperInvariant() && !name.Contains(" ");
        needsLfn = !simple;
        if (simple)
        {
            for (int i = 0; i < basePart.Length; i++) s[i] = (byte)basePart[i];
            for (int i = 0; i < extPart.Length; i++) s[8 + i] = (byte)extPart[i];
        }
        else
        {
            string bUp = basePart.ToUpperInvariant().Replace(".", "").Replace(" ", "");
            string eUp = extPart.ToUpperInvariant().Replace(".", "").Replace(" ", "");
            string bShort = bUp.Length <= 6 ? bUp + "~1" : bUp.Substring(0, 6) + "~1";
            for (int i = 0; i < Math.Min(8, bShort.Length); i++) s[i] = (byte)bShort[i];
            for (int i = 0; i < Math.Min(3, eUp.Length); i++) s[8 + i] = (byte)eUp[i];
        }
        return s;
    }

    private static void WriteDirEntryWithLfn(byte[] dirBuf, ref int pos, string name, byte attr, ushort firstCluster, uint size)
    {
        bool needsLfn;
        byte[] short83 = MakeShortName83(name, out needsLfn);
        if (needsLfn)
        {
            byte csum = LfnChecksum(short83);
            int numEntries = (name.Length + 12) / 13;
            for (int seq = numEntries; seq >= 1; seq--)
            {
                int off = pos;
                pos += 32;
                dirBuf[off] = (byte)(seq | (seq == numEntries ? 0x40 : 0x00));
                dirBuf[off + 11] = 0x0F;
                dirBuf[off + 12] = 0x00;
                dirBuf[off + 13] = csum;
                dirBuf[off + 26] = 0x00;
                dirBuf[off + 27] = 0x00;

                int[] charOffsets = { 1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30 };
                int baseIdx = (seq - 1) * 13;
                for (int ci = 0; ci < 13; ci++)
                {
                    int ni = baseIdx + ci;
                    ushort ch;
                    if (ni < name.Length) ch = (ushort)name[ni];
                    else if (ni == name.Length) ch = 0x0000;
                    else ch = 0xFFFF;
                    PutU16(dirBuf, off + charOffsets[ci], ch);
                }
            }
        }
        int eoff = pos;
        pos += 32;
        Buffer.BlockCopy(short83, 0, dirBuf, eoff, 11);
        dirBuf[eoff + 11] = attr;
        PutU16(dirBuf, eoff + 26, firstCluster);
        PutU32(dirBuf, eoff + 28, size);
    }

    public static byte[] BuildFat16EspImage(byte[] bootEfi, byte[] zirviumElf, byte[] rootfsImg, byte[] rootfsSha)
    {
        // 8 MiB FAT16 ESP (16384 sectors x 512B, 2 sectors/cluster = 1 KiB clusters -> ~8142 clusters: pure FAT16!)
        const int BPS = 512;
        const int SPC = 2;
        const int CLUS_BYTES = BPS * SPC; // 1024
        const int TOTAL_SECS = 16384;
        const int RSVD_SECS = 4;
        const int NUM_FATS = 2;
        const int ROOT_ENTS = 512;
        const int ROOT_SECS = (ROOT_ENTS * 32) / BPS; // 32
        const int FAT_SECS = 32; // 32 * 512 / 2 = 8192 FAT16 entries
        const int DATA_START = RSVD_SECS + NUM_FATS * FAT_SECS + ROOT_SECS; // 100

        byte[] img = new byte[TOTAL_SECS * BPS];
        // VBR
        img[0] = 0xEB; img[1] = 0x3C; img[2] = 0x90;
        PutFixed(img, 3, 8, "ZIRVOS  ");
        PutU16(img, 11, BPS);
        img[13] = SPC;
        PutU16(img, 14, RSVD_SECS);
        img[16] = NUM_FATS;
        PutU16(img, 17, ROOT_ENTS);
        PutU16(img, 19, TOTAL_SECS);
        img[21] = 0xF8;
        PutU16(img, 22, FAT_SECS);
        PutU16(img, 24, 63);
        PutU16(img, 26, 255);
        img[36] = 0x80;
        img[38] = 0x29;
        PutU32(img, 39, 0x5A495256u);
        PutFixed(img, 43, 11, "ZIRVOS_ESP ");
        PutFixed(img, 54, 8, "FAT16   ");
        img[510] = 0x55; img[511] = 0xAA;

        ushort[] fat = new ushort[FAT_SECS * BPS / 2];
        fat[0] = 0xFFF8;
        fat[1] = 0xFFFF;
        ushort nextClus = 2;

        Func<int, ushort> allocChain = (int byteLen) =>
        {
            int cnt = Math.Max(1, (byteLen + CLUS_BYTES - 1) / CLUS_BYTES);
            ushort first = nextClus;
            for (int i = 0; i < cnt; i++)
            {
                ushort cur = nextClus++;
                fat[cur] = (i + 1 < cnt) ? nextClus : (ushort)0xFFFF;
            }
            return first;
        };

        Action<ushort, byte[]> writeClusterData = (ushort first, byte[] data) =>
        {
            ushort cur = first;
            int off = 0;
            while (cur >= 2 && cur < 0xFFF8 && off < data.Length)
            {
                int lba = DATA_START + (cur - 2) * SPC;
                int take = Math.Min(CLUS_BYTES, data.Length - off);
                Buffer.BlockCopy(data, off, img, lba * BPS, take);
                off += take;
                cur = fat[cur];
            }
        };

        // Allocate directory clusters: EFI, EFI/BOOT, boot
        ushort clusEfi     = allocChain(CLUS_BYTES);
        ushort clusEfiBoot = allocChain(CLUS_BYTES);
        ushort clusBoot    = allocChain(CLUS_BYTES);

        // Allocate file clusters
        ushort clusBootX64 = allocChain(bootEfi.Length);    writeClusterData(clusBootX64, bootEfi);
        ushort clusKernel  = allocChain(zirviumElf.Length); writeClusterData(clusKernel, zirviumElf);
        ushort clusRootFs  = allocChain(rootfsImg.Length);  writeClusterData(clusRootFs, rootfsImg);
        ushort clusSha     = allocChain(rootfsSha.Length);  writeClusterData(clusSha, rootfsSha);

        // Root directory
        int rpos = (RSVD_SECS + NUM_FATS * FAT_SECS) * BPS;
        // Volume label entry
        PutFixed(img, rpos, 11, "ZIRVOS_ESP ");
        img[rpos + 11] = 0x08;
        rpos += 32;
        WriteDirEntryWithLfn(img, ref rpos, "EFI",  0x10, clusEfi,  0);
        WriteDirEntryWithLfn(img, ref rpos, "boot", 0x10, clusBoot, 0);

        // EFI directory
        byte[] efiDir = new byte[CLUS_BYTES];
        int p = 0;
        PutFixed(efiDir, p, 11, ".          "); efiDir[p + 11] = 0x10; PutU16(efiDir, p + 26, clusEfi); p += 32;
        PutFixed(efiDir, p, 11, "..         "); efiDir[p + 11] = 0x10; PutU16(efiDir, p + 26, 0); p += 32;
        WriteDirEntryWithLfn(efiDir, ref p, "BOOT", 0x10, clusEfiBoot, 0);
        writeClusterData(clusEfi, efiDir);

        // EFI/BOOT directory
        byte[] efiBootDir = new byte[CLUS_BYTES];
        p = 0;
        PutFixed(efiBootDir, p, 11, ".          "); efiBootDir[p + 11] = 0x10; PutU16(efiBootDir, p + 26, clusEfiBoot); p += 32;
        PutFixed(efiBootDir, p, 11, "..         "); efiBootDir[p + 11] = 0x10; PutU16(efiBootDir, p + 26, clusEfi); p += 32;
        WriteDirEntryWithLfn(efiBootDir, ref p, "BOOTX64.EFI", 0x20, clusBootX64, (uint)bootEfi.Length);
        writeClusterData(clusEfiBoot, efiBootDir);

        // boot directory
        byte[] bootDir = new byte[CLUS_BYTES];
        p = 0;
        PutFixed(bootDir, p, 11, ".          "); bootDir[p + 11] = 0x10; PutU16(bootDir, p + 26, clusBoot); p += 32;
        PutFixed(bootDir, p, 11, "..         "); bootDir[p + 11] = 0x10; PutU16(bootDir, p + 26, 0); p += 32;
        WriteDirEntryWithLfn(bootDir, ref p, "zirvium.elf",   0x20, clusKernel, (uint)zirviumElf.Length);
        WriteDirEntryWithLfn(bootDir, ref p, "rootfs.zirvfs", 0x20, clusRootFs, (uint)rootfsImg.Length);
        WriteDirEntryWithLfn(bootDir, ref p, "rootfs.sha256", 0x20, clusSha,    (uint)rootfsSha.Length);
        writeClusterData(clusBoot, bootDir);

        // Write FAT1 & FAT2
        byte[] fatBytes = new byte[FAT_SECS * BPS];
        for (int i = 0; i < fat.Length; i++) PutU16(fatBytes, i * 2, fat[i]);
        Buffer.BlockCopy(fatBytes, 0, img, RSVD_SECS * BPS, fatBytes.Length);
        Buffer.BlockCopy(fatBytes, 0, img, (RSVD_SECS + FAT_SECS) * BPS, fatBytes.Length);
        return img;
    }

    // -------------------------------------------------------------------------
    // Spec-Compliant ISO 9660 + El Torito UEFI Bootable ISO Writer (`zirvos.iso`)
    // -------------------------------------------------------------------------
    private static void PutBoth16(byte[] dst, int off, ushort v)
    {
        dst[off]     = (byte)(v & 0xFF);
        dst[off + 1] = (byte)(v >> 8);
        dst[off + 2] = (byte)(v >> 8);
        dst[off + 3] = (byte)(v & 0xFF);
    }

    private static void PutBoth32(byte[] dst, int off, uint v)
    {
        dst[off]     = (byte)(v & 0xFF);
        dst[off + 1] = (byte)((v >> 8) & 0xFF);
        dst[off + 2] = (byte)((v >> 16) & 0xFF);
        dst[off + 3] = (byte)((v >> 24) & 0xFF);
        dst[off + 4] = (byte)((v >> 24) & 0xFF);
        dst[off + 5] = (byte)((v >> 16) & 0xFF);
        dst[off + 6] = (byte)((v >> 8) & 0xFF);
        dst[off + 7] = (byte)(v & 0xFF);
    }

    private static byte[] MakeIsoDirRec(byte[] nameId, uint lba, uint len, byte flags)
    {
        int recLen = 33 + nameId.Length;
        if ((recLen & 1) != 0) recLen++;
        byte[] r = new byte[recLen];
        r[0] = (byte)recLen;
        PutBoth32(r, 2, lba);
        PutBoth32(r, 10, len);
        r[18] = 126; r[19] = 12; r[20] = 5; // 2026-12-05
        r[25] = flags;
        PutBoth16(r, 28, 1);
        r[32] = (byte)nameId.Length;
        Buffer.BlockCopy(nameId, 0, r, 33, nameId.Length);
        return r;
    }

    public static void BuildBootableUefiIso(byte[] espImg, string outIsoPath)
    {
        const int ISO_SEC = 2048;
        uint espSectors2048 = (uint)((espImg.Length + ISO_SEC - 1) / ISO_SEC);
        uint espSectors512  = (uint)(espImg.Length / 512);

        // Layout:
        // 0..15:  System area
        // 16:     Primary Volume Descriptor (PVD)
        // 17:     El Torito Boot Record Volume Descriptor
        // 18:     Volume Descriptor Set Terminator
        // 19:     El Torito Boot Catalog (UEFI Platform 0xEF -> LBA 23)
        // 20:     ISO 9660 Root Directory
        // 21:     L-Path Table
        // 22:     M-Path Table
        // 23..:   Embedded FAT16 EFI System Partition (`efiboot.img`)
        const uint LBA_CATALOG = 19;
        const uint LBA_ROOTDIR = 20;
        const uint LBA_PTL     = 21;
        const uint LBA_PTM     = 22;
        const uint LBA_ESP     = 23;
        uint totalSectors = LBA_ESP + espSectors2048;

        byte[] iso = new byte[totalSectors * ISO_SEC];

        // Build Root Directory (LBA 20)
        var rootRecs = new List<byte[]>();
        rootRecs.Add(MakeIsoDirRec(new byte[] { 0x00 }, LBA_ROOTDIR, ISO_SEC, 0x02));
        rootRecs.Add(MakeIsoDirRec(new byte[] { 0x01 }, LBA_ROOTDIR, ISO_SEC, 0x02));
        rootRecs.Add(MakeIsoDirRec(Encoding.ASCII.GetBytes("EFIBOOT.IMG;1"), LBA_ESP, (uint)espImg.Length, 0x00));
        int rOff = (int)(LBA_ROOTDIR * ISO_SEC);
        foreach (var rec in rootRecs)
        {
            Buffer.BlockCopy(rec, 0, iso, rOff, rec.Length);
            rOff += rec.Length;
        }

        // L-Path Table (LBA 21) & M-Path Table (LBA 22)
        int ptlOff = (int)(LBA_PTL * ISO_SEC);
        iso[ptlOff] = 1; PutU32(iso, ptlOff + 2, LBA_ROOTDIR); PutU16(iso, ptlOff + 6, 1);
        int ptmOff = (int)(LBA_PTM * ISO_SEC);
        iso[ptmOff] = 1;
        iso[ptmOff + 2] = (byte)(LBA_ROOTDIR >> 24); iso[ptmOff + 3] = (byte)(LBA_ROOTDIR >> 16);
        iso[ptmOff + 4] = (byte)(LBA_ROOTDIR >> 8);  iso[ptmOff + 5] = (byte)(LBA_ROOTDIR & 0xFF);
        iso[ptmOff + 6] = 0; iso[ptmOff + 7] = 1;

        // Primary Volume Descriptor (LBA 16)
        int pvd = 16 * ISO_SEC;
        iso[pvd] = 0x01;
        PutFixed(iso, pvd + 1, 5, "CD001");
        iso[pvd + 6] = 0x01;
        for (int i = 8; i < 72; i++) iso[pvd + i] = (byte)' ';
        PutFixed(iso, pvd + 8, 32, "ZIRVOS                          ");
        PutFixed(iso, pvd + 40, 32, "ZIRVOS_LIVE_ISO                 ");
        PutBoth32(iso, pvd + 80, totalSectors);
        PutBoth16(iso, pvd + 120, 1);
        PutBoth16(iso, pvd + 124, 1);
        PutBoth16(iso, pvd + 128, ISO_SEC);
        PutBoth32(iso, pvd + 132, 10); // Path table size
        PutU32(iso, pvd + 140, LBA_PTL);
        iso[pvd + 148] = (byte)(LBA_PTM >> 24); iso[pvd + 149] = (byte)(LBA_PTM >> 16);
        iso[pvd + 150] = (byte)(LBA_PTM >> 8);  iso[pvd + 151] = (byte)(LBA_PTM & 0xFF);
        byte[] rootInPvd = MakeIsoDirRec(new byte[] { 0x00 }, LBA_ROOTDIR, ISO_SEC, 0x02);
        Buffer.BlockCopy(rootInPvd, 0, iso, pvd + 156, rootInPvd.Length);
        iso[pvd + 881] = 0x01;

        // El Torito Boot Record Volume Descriptor (LBA 17)
        int brvd = 17 * ISO_SEC;
        iso[brvd] = 0x00;
        PutFixed(iso, brvd + 1, 5, "CD001");
        iso[brvd + 6] = 0x01;
        PutFixed(iso, brvd + 7, 32, "EL TORITO SPECIFICATION");
        PutU32(iso, brvd + 71, LBA_CATALOG);

        // Volume Descriptor Set Terminator (LBA 18)
        int term = 18 * ISO_SEC;
        iso[term] = 0xFF;
        PutFixed(iso, term + 1, 5, "CD001");
        iso[term + 6] = 0x01;

        // El Torito Boot Catalog (LBA 19)
        int cat = (int)(LBA_CATALOG * ISO_SEC);
        // Validation Entry (32B): Platform 0xEF = UEFI
        iso[cat + 0] = 0x01;
        iso[cat + 1] = 0xEF;
        PutFixed(iso, cat + 4, 24, "ZirvOS UEFI");
        iso[cat + 30] = 0x55;
        iso[cat + 31] = 0xAA;
        uint sum16 = 0;
        for (int i = 0; i < 16; i++)
        {
            if (i == 14) continue;
            sum16 += (ushort)(iso[cat + i * 2] | (iso[cat + i * 2 + 1] << 8));
        }
        ushort csum = (ushort)((0x10000 - (sum16 & 0xFFFF)) & 0xFFFF);
        PutU16(iso, cat + 28, csum);

        // Initial/Default Boot Entry (32B): Bootable (0x88), No Emulation (0x00), UEFI ESP image
        int def = cat + 32;
        iso[def + 0] = 0x88;
        iso[def + 1] = 0x00;
        PutU16(iso, def + 2, 0x0000);
        iso[def + 4] = 0xEF; // System Type = EFI System Partition
        PutU16(iso, def + 6, (ushort)Math.Min(espSectors512, 0xFFFFu));
        PutU32(iso, def + 8, LBA_ESP);

        // Copy embedded FAT16 ESP image at LBA 23
        Buffer.BlockCopy(espImg, 0, iso, (int)(LBA_ESP * ISO_SEC), espImg.Length);

        File.WriteAllBytes(outIsoPath, iso);
    }
}
'@

if (-not ("ZirvImageBuilder" -as [type])) {
    Add-Type -TypeDefinition $csCode -Language CSharp
}

$bootEfiPath    = Join-Path $RepoRoot "target\x86_64-unknown-uefi\$ProfileDir\zirvos-boot.efi"
$zirviumPath    = Join-Path $RepoRoot "target\x86_64-unknown-none\$ProfileDir\zirvium"
$initPath       = Join-Path $RepoRoot "target\x86_64-unknown-none\$ProfileDir\zirvos-init"
$shellPath      = Join-Path $RepoRoot "target\x86_64-unknown-none\$ProfileDir\zirv-shell"
$uiPath         = Join-Path $RepoRoot "target\x86_64-unknown-none\$ProfileDir\zirv-ui"

foreach ($p in @($bootEfiPath, $zirviumPath, $initPath, $shellPath, $uiPath)) {
    if (-not (Test-Path $p)) { throw "Missing compiled binary: $p" }
}

$osRelease = @"
NAME="ZirvOS"
VERSION="$Tag"
ID=zirvos
KERNEL="Zirvium x86_64 Hybrid Microkernel"
ROOTFS="ZirvFS v2.0 (Sealed Read-Only)"
SECURITY="SMEP+SMAP+NXE+UMIP+ChaCha20-Poly1305+SHA256-Merkle"
"@

$fstab = @"
# ZirvOS Static Filesystem Mount Table (/etc/fstab)
# <device>       <mountpoint>  <type>     <options>
iso-rootfs       /             zirvfs-ro  ro,sealed,merkle-verify
ram              /tmp          tmpfs      rw,size=16M,no-wear
ram              /run          tmpfs      rw,size=4M,no-wear
# Attached SATA/NVMe drives (ZirvFS v2.0 or Microsoft exFAT) auto-mount under /mnt/<drive>
"@

$secConf = @"
# ZirvOS Security Policy (/etc/security.conf)
cpu.smep = enforce
cpu.smap = enforce
cpu.umip = enforce
cpu.nxe  = enforce
rootfs.verify_merkle = true
rootfs.readonly = true
zirvfs.aead_cipher = chacha20-poly1305-rfc8439
zirvfs.kdf = pbkdf2-hmac-sha256
storage.boot_esp_guard = active
"@

$readmeTxt = @"
ZirvOS ($Tag) — Sealed Read-Only ZirvFS v2.0 Root Image
=======================================================
Mounts:
  /          Sealed Read-Only ZirvFS v2.0 root (verified at boot)
  /tmp       Volatile RAM tmpfs (writable scratch space, zero wear)
  /run       Runtime state RAM tmpfs
  /mnt/*     Persistent ZirvFS v2.0 (AEAD optional) & Microsoft exFAT drives

Try in ZirvShell:
  mount | df | lsblk | blkid
  ls / | cat /etc/os-release | cat /etc/fstab
  write /tmp/hello.txt "Hello from RAM tmpfs"
  mkfs.zirvfs sata0 corpdata parity hdd --encrypt mysecret
  mkfs.exfat sata1 EXFATDRV
  sec status | sec audit | sec verify
"@

$uiThemeConf = @"
# ZirvOS Centralized UI Design Language Governance (/etc/ui/theme.conf)
# Governed by ZirvFlux + ZirvSDK: upgrading this file updates every OS & SDK app automatically.
# Supported visual styles: metro (Modern Metro default) | glass (Crystal Glass theme)
ui.style = metro
ui.scale = 100
ui.theme = light
ui.accent = navy
ui.wallpaper = crystal
ui.font = sans
ui.cursor = crystal
ui.glass.strength = 205
ui.spacing.sm = 6
ui.spacing.md = 10
ui.spacing.lg = 14
ui.card.pad = 12
ui.control.button_h = 32
ui.control.tab_h = 30
ui.control.row_h = 28
ui.anim.popup_ms = 185
ui.anim.window_ms = 175
ui.color.positive.light = #059669
ui.color.positive.dark  = #34D399
ui.color.caution.light  = #B45309
ui.color.caution.dark   = #F59E0B
ui.color.danger.light   = #DC2626
ui.color.danger.dark    = #F87171
ui.color.info.light     = #0284C7
ui.color.info.dark      = #38BDF8
"@

$dirs = @("bin", "etc", "etc/ui", "lib", "lib/firmware", "lib/firmware/rtw88", "lib/firmware/rtl_bt", "usr", "usr/share")
$filePaths = [System.Collections.Generic.List[string]]@(
    "bin/init.elf",
    "bin/zirvui.elf",
    "bin/zirvshell.elf",
    "etc/os-release",
    "etc/fstab",
    "etc/security.conf",
    "etc/ui/theme.conf",
    "usr/share/README.txt"
)
$fileDatasList = [System.Collections.Generic.List[byte[]]]@(
    [System.IO.File]::ReadAllBytes($initPath),
    [System.IO.File]::ReadAllBytes($uiPath),
    [System.IO.File]::ReadAllBytes($shellPath),
    [System.Text.Encoding]::UTF8.GetBytes($osRelease),
    [System.Text.Encoding]::UTF8.GetBytes($fstab),
    [System.Text.Encoding]::UTF8.GetBytes($secConf),
    [System.Text.Encoding]::UTF8.GetBytes($uiThemeConf),
    [System.Text.Encoding]::UTF8.GetBytes($readmeTxt)
)

# Pack final wireless & Bluetooth firmware binaries directly into /lib/firmware/
$wifiFwPath = Join-Path $RepoRoot "assets\firmware\rtw8723d_fw.bin"
if (Test-Path $wifiFwPath) {
    $wifiFwBytes = [System.IO.File]::ReadAllBytes($wifiFwPath)
    $filePaths.Add("lib/firmware/rtw8723d_fw.bin")
    $fileDatasList.Add($wifiFwBytes)
    $filePaths.Add("lib/firmware/rtw88/rtw8723d_fw.bin")
    $fileDatasList.Add($wifiFwBytes)
}
$btFwPath = Join-Path $RepoRoot "assets\firmware\rtl8723d_fw.bin"
if (Test-Path $btFwPath) {
    $btFwBytes = [System.IO.File]::ReadAllBytes($btFwPath)
    $filePaths.Add("lib/firmware/rtl_bt/rtl8723d_fw.bin")
    $fileDatasList.Add($btFwBytes)
}
$btCfgPath = Join-Path $RepoRoot "assets\firmware\rtl8723d_config.bin"
if (Test-Path $btCfgPath) {
    $btCfgBytes = [System.IO.File]::ReadAllBytes($btCfgPath)
    $filePaths.Add("lib/firmware/rtl_bt/rtl8723d_config.bin")
    $fileDatasList.Add($btCfgBytes)
}
$filePathsArr = $filePaths.ToArray()
$fileDatas    = $fileDatasList.ToArray()

# Clean legacy loose EFI\ZIRVOS clutter so build\esp uses pure Linux/Windows boot layout
$legacyDir = Join-Path $EspDir "EFI\ZIRVOS"
if (Test-Path $legacyDir) { Remove-Item -Recurse -Force $legacyDir }

$rootfsOut = Join-Path $EspDir "boot\rootfs.zirvfs"
$merkleOut = Join-Path $EspDir "boot\rootfs.sha256"
$merkleHex = [ZirvImageBuilder]::BuildZirvFsRootImage($dirs, $filePathsArr, $fileDatas, $rootfsOut)
[System.IO.File]::WriteAllText($merkleOut, $merkleHex, [System.Text.Encoding]::ASCII)

Copy-Item $bootEfiPath (Join-Path $EspDir "EFI\BOOT\BOOTX64.EFI") -Force
Copy-Item $zirviumPath (Join-Path $EspDir "boot\zirvium.elf")     -Force

# Build bootable El Torito UEFI OS ISO (`build/dist/zirvos.iso`)
$espImgBytes = [ZirvImageBuilder]::BuildFat16EspImage(
    [System.IO.File]::ReadAllBytes($bootEfiPath),
    [System.IO.File]::ReadAllBytes($zirviumPath),
    [System.IO.File]::ReadAllBytes($rootfsOut),
    [System.Text.Encoding]::ASCII.GetBytes($merkleHex)
)
$isoOut = Join-Path $DistDir "zirvos.iso"
[ZirvImageBuilder]::BuildBootableUefiIso($espImgBytes, $isoOut)

$rfSize  = (Get-Item $rootfsOut).Length
$isoSize = (Get-Item $isoOut).Length

# Emit native ZUPD1 OTA System Update bundle (`build/dist/zirvos-update.zupd`) for GitHub Releases
$zupdOut = Join-Path $DistDir "zirvos-update.zupd"
$rfBytes = [System.IO.File]::ReadAllBytes($rootfsOut)
$zupdHdr = New-Object byte[] 200
[System.Text.Encoding]::ASCII.GetBytes("ZUPD1").CopyTo($zupdHdr, 0)
[System.BitConverter]::GetBytes([uint16]1).CopyTo($zupdHdr, 8)         # format_ver = 1
$zupdHdr[10] = 1                                                       # channel = Beta
$zupdHdr[11] = 0                                                       # requires_reboot = 0 (LiveRAM compat)
[System.BitConverter]::GetBytes([uint32]0x3F).CopyTo($zupdHdr, 12)     # component_flags (All + LiveRAM)
$tagBytes = [System.Text.Encoding]::ASCII.GetBytes($Tag)
[Array]::Copy($tagBytes, 0, $zupdHdr, 16, [Math]::Min($tagBytes.Length, 16))
$minBytes = [System.Text.Encoding]::ASCII.GetBytes("v0.7.0")
[Array]::Copy($minBytes, 0, $zupdHdr, 32, $minBytes.Length)
$cmtStr = "zirvos-ota"
$cmtBytes = [System.Text.Encoding]::ASCII.GetBytes($cmtStr)
[Array]::Copy($cmtBytes, 0, $zupdHdr, 48, [Math]::Min($cmtBytes.Length, 16))
[System.BitConverter]::GetBytes([uint32]200).CopyTo($zupdHdr, 64)      # payload_offset = 200
[System.BitConverter]::GetBytes([uint32]$rfBytes.Length).CopyTo($zupdHdr, 68)
$rfSha = [ZirvImageBuilder]::Sha256Bytes($rfBytes)
[Array]::Copy($rfSha, 0, $zupdHdr, 72, 32)                             # merkle_root
[Array]::Copy($rfSha, 0, $zupdHdr, 104, 32)                            # payload_sha256
$zupdFs = [System.IO.File]::Create($zupdOut)
try {
    $zupdFs.Write($zupdHdr, 0, 200)
    $zupdFs.Write($rfBytes, 0, $rfBytes.Length)
} finally {
    $zupdFs.Dispose()
}
$zupdSize = (Get-Item $zupdOut).Length

Write-Host "==> Packed Sealed Read-Only ZirvFS v2.0 RootFS: $rootfsOut ($rfSize bytes)" -ForegroundColor Green
Write-Host "    SHA-256 Merkle Seal: $merkleHex" -ForegroundColor Cyan
Write-Host "==> Built Bootable UEFI OS ISO: $isoOut ($isoSize bytes)" -ForegroundColor Green
Write-Host "==> Built Native OTA Update Bundle: $zupdOut ($zupdSize bytes)" -ForegroundColor Green
