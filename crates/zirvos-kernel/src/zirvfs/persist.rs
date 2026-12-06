//! On-Disk Binary Metadata Checkpoint Serializer & Deserializer (`ZIRVMET1`) for **ZirvFS v2.0**.
//!
//! Serializes all directories, files, per-file ACL/WORM flags, immutable version chains,
//! CoW extents (including AEAD tags & nonces), branches, and commits into a SHA-256-verified
//! CoW metadata blob anchored by the 4-way mirrored Uberblock ring.
//!
//! Because this format is compact, deterministic, and byte-exact, both the Zirvium kernel
//! (for real read-write persistence across reboots) and the offline ISO image builder
//! (`make-rootfs-iso.ps1` / `make_rootfs_iso.py` for sealed read-only `rootfs.zirvfs`)
//! speak the exact same on-disk binary format!

use alloc::string::String;
use alloc::vec::Vec;
use super::volume::{CowExtent, FileVersion, FsBranch, FsCommit, FsNode, SnapshotEntry};
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsRedundancy;

pub const META_MAGIC: [u8; 8] = *b"ZIRVMET1";
pub const META_VER: u32 = 2;

fn put_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let len = b.len().min(u16::MAX as usize) as u16;
    put_u16(out, len);
    out.extend_from_slice(&b[..len as usize]);
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> KResult<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(Status::IntegrityError)?;
        if end > self.buf.len() {
            return Err(Status::IntegrityError);
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> KResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> KResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> KResult<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> KResult<u64> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn fixed<const N: usize>(&mut self) -> KResult<[u8; N]> {
        let b = self.take(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn string(&mut self, max_len: usize) -> KResult<String> {
        let len = self.u16()? as usize;
        if len > max_len {
            return Err(Status::IntegrityError);
        }
        let b = self.take(len)?;
        let s = core::str::from_utf8(b).map_err(|_| Status::IntegrityError)?;
        Ok(String::from(s))
    }
}

fn encode_extent(out: &mut Vec<u8>, e: &CowExtent) {
    put_u64(out, e.data_block);
    put_u64(out, e.mirror_block.unwrap_or(0));
    put_u64(out, e.parity_block.unwrap_or(0));
    put_u64(out, e.stripe_peers[0]);
    put_u64(out, e.stripe_peers[1]);
    put_u16(out, e.byte_len);
    put_u32(out, e.crc32c);
    put_u8(out, e.redundancy as u8);
    put_u8(out, if e.encrypted { 1 } else { 0 });
    out.extend_from_slice(&e.aead_tag);
    put_u64(out, e.nonce_txg);
}

fn decode_extent(r: &mut Reader<'_>) -> KResult<CowExtent> {
    let data_block = r.u64()?;
    let m = r.u64()?;
    let p = r.u64()?;
    let peer0 = r.u64()?;
    let peer1 = r.u64()?;
    let byte_len = r.u16()?;
    let crc32c = r.u32()?;
    let red_raw = r.u8()?;
    let enc_raw = r.u8()?;
    let aead_tag = r.fixed::<16>()?;
    let nonce_txg = r.u64()?;
    Ok(CowExtent {
        data_block,
        mirror_block: if m == 0 { None } else { Some(m) },
        parity_block: if p == 0 { None } else { Some(p) },
        stripe_peers: [peer0, peer1],
        byte_len,
        crc32c,
        redundancy: FsRedundancy::from_u64(red_raw as u64).unwrap_or(FsRedundancy::Single),
        encrypted: enc_raw != 0,
        aead_tag,
        nonce_txg,
    })
}

fn encode_version(out: &mut Vec<u8>, v: &FileVersion) {
    put_u32(out, v.version);
    put_u64(out, v.txg);
    put_u64(out, v.timestamp_ms);
    put_u32(out, v.size_bytes);
    put_u8(out, v.redundancy as u8);
    put_u8(out, if v.encrypted { 1 } else { 0 });
    out.extend_from_slice(&v.sha256);
    put_u32(out, v.extents.len() as u32);
    for e in &v.extents {
        encode_extent(out, e);
    }
}

fn decode_version(r: &mut Reader<'_>) -> KResult<FileVersion> {
    let version = r.u32()?;
    let txg = r.u64()?;
    let timestamp_ms = r.u64()?;
    let size_bytes = r.u32()?;
    let red_raw = r.u8()?;
    let enc_raw = r.u8()?;
    let sha256 = r.fixed::<32>()?;
    let ext_cnt = (r.u32()? as usize).min(4096);
    let mut extents = Vec::with_capacity(ext_cnt);
    for _ in 0..ext_cnt {
        extents.push(decode_extent(r)?);
    }
    Ok(FileVersion {
        version,
        txg,
        timestamp_ms,
        size_bytes,
        redundancy: FsRedundancy::from_u64(red_raw as u64).unwrap_or(FsRedundancy::Single),
        encrypted: enc_raw != 0,
        sha256,
        extents,
    })
}

fn encode_node(out: &mut Vec<u8>, path: &str, is_dir: bool, acl_flags: u8, active_ver_idx: usize, versions: &[FileVersion]) {
    put_str(out, path);
    put_u8(out, if is_dir { 1 } else { 0 });
    put_u8(out, acl_flags);
    put_u32(out, active_ver_idx as u32);
    put_u32(out, versions.len() as u32);
    for v in versions {
        encode_version(out, v);
    }
}

fn decode_node(r: &mut Reader<'_>) -> KResult<FsNode> {
    let path = r.string(128)?;
    let is_dir = r.u8()? != 0;
    let acl_flags = r.u8()?;
    let active_ver_idx = r.u32()? as usize;
    let ver_cnt = (r.u32()? as usize).min(128);
    let mut versions = Vec::with_capacity(ver_cnt);
    for _ in 0..ver_cnt {
        versions.push(decode_version(r)?);
    }
    let clamped_idx = if versions.is_empty() {
        0
    } else {
        active_ver_idx.min(versions.len() - 1)
    };
    Ok(FsNode {
        path,
        is_dir,
        acl_flags,
        versions,
        active_ver_idx: clamped_idx,
    })
}

pub struct DecodedCheckpoint {
    pub next_commit_id: u32,
    pub nodes: Vec<FsNode>,
    pub branches: Vec<FsBranch>,
    pub commits: Vec<FsCommit>,
}

/// Serialize full ZirvFS v2.0 filesystem metadata into a deterministic `ZIRVMET1` byte stream.
pub fn serialize_checkpoint(
    next_commit_id: u32,
    nodes: &[FsNode],
    branches: &[FsBranch],
    commits: &[FsCommit],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(&META_MAGIC);
    put_u32(&mut out, META_VER);
    put_u32(&mut out, next_commit_id);
    put_u32(&mut out, nodes.len() as u32);
    put_u32(&mut out, branches.len() as u32);
    put_u32(&mut out, commits.len() as u32);

    for n in nodes {
        encode_node(&mut out, &n.path, n.is_dir, n.acl_flags, n.active_ver_idx, &n.versions);
    }
    for b in branches {
        put_str(&mut out, &b.name);
        put_u32(&mut out, b.head_commit_id);
    }
    for c in commits {
        put_u32(&mut out, c.commit_id);
        put_u32(&mut out, c.parent_id);
        put_u64(&mut out, c.txg);
        put_u64(&mut out, c.timestamp_ms);
        put_str(&mut out, &c.branch);
        put_str(&mut out, &c.message);
        out.extend_from_slice(&c.tree_hash);
        put_u32(&mut out, c.entries.len() as u32);
        for e in &c.entries {
            encode_node(&mut out, &e.path, e.is_dir, e.acl_flags, e.active_ver_idx, &e.versions);
        }
    }
    out
}

/// Parse a SHA-256-verified `ZIRVMET1` metadata checkpoint back into in-memory structures.
pub fn deserialize_checkpoint(bytes: &[u8]) -> KResult<DecodedCheckpoint> {
    let mut r = Reader::new(bytes);
    let magic = r.fixed::<8>()?;
    if magic != META_MAGIC {
        return Err(Status::IntegrityError);
    }
    let ver = r.u32()?;
    if ver != META_VER {
        return Err(Status::IntegrityError);
    }
    let next_commit_id = r.u32()?;
    let node_cnt = (r.u32()? as usize).min(2048);
    let branch_cnt = (r.u32()? as usize).min(64);
    let commit_cnt = (r.u32()? as usize).min(256);

    let mut nodes = Vec::with_capacity(node_cnt);
    for _ in 0..node_cnt {
        nodes.push(decode_node(&mut r)?);
    }

    let mut branches = Vec::with_capacity(branch_cnt);
    for _ in 0..branch_cnt {
        let name = r.string(32)?;
        let head_commit_id = r.u32()?;
        branches.push(FsBranch {
            name,
            head_commit_id,
        });
    }

    let mut commits = Vec::with_capacity(commit_cnt);
    for _ in 0..commit_cnt {
        let commit_id = r.u32()?;
        let parent_id = r.u32()?;
        let txg = r.u64()?;
        let timestamp_ms = r.u64()?;
        let branch = r.string(32)?;
        let message = r.string(128)?;
        let tree_hash = r.fixed::<32>()?;
        let ent_cnt = (r.u32()? as usize).min(2048);
        let mut entries = Vec::with_capacity(ent_cnt);
        for _ in 0..ent_cnt {
            let n = decode_node(&mut r)?;
            entries.push(SnapshotEntry {
                path: n.path,
                is_dir: n.is_dir,
                acl_flags: n.acl_flags,
                versions: n.versions,
                active_ver_idx: n.active_ver_idx,
            });
        }
        commits.push(FsCommit {
            commit_id,
            parent_id,
            txg,
            timestamp_ms,
            branch,
            message,
            tree_hash,
            entries,
        });
    }

    Ok(DecodedCheckpoint {
        next_commit_id: next_commit_id.max(1),
        nodes,
        branches,
        commits,
    })
}
