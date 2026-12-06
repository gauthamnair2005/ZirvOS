//! Volatile In-RAM Temporary Filesystem (**tmpfs**) for **ZirvOS** (`/tmp` and `/run`).
//!
//! Stores runtime state, scratch files, and temporary buffers purely in kernel RAM
//! with zero disk I/O and zero SSD flash wear, bounded by a strict capacity quota.

use alloc::string::String;
use alloc::vec::Vec;
use super::checksum::sha256;
use super::volume::copy_fixed;
use crate::sched;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::FsEntryRecord;

const MAX_TMPFS_FILE_BYTES: usize = 256 * 1024;
const MAX_TMPFS_NODES: usize = 256;

struct TmpNode {
    path: String,
    is_dir: bool,
    data: Vec<u8>,
    sha256: [u8; 32],
    version: u32,
    txg: u64,
}

pub struct TmpFsVolume {
    pub label: String,
    pub max_bytes: u64,
    used_bytes: u64,
    txg: u64,
    nodes: Vec<TmpNode>,
}

impl TmpFsVolume {
    pub fn new(label: &str, max_bytes: u64) -> Self {
        Self {
            label: String::from(label),
            max_bytes,
            used_bytes: 0,
            txg: 1,
            nodes: Vec::new(),
        }
    }

    fn normalize(raw: &str) -> KResult<String> {
        let s = raw.trim().trim_matches('/');
        if s.is_empty() || s.len() > 96 || s.contains("..") || s.contains('\\') {
            return Err(Status::InvalidArg);
        }
        Ok(String::from(s))
    }

    pub fn used_bytes(&self) -> u64 {
        self.used_bytes
    }

    pub fn free_bytes(&self) -> u64 {
        self.max_bytes.saturating_sub(self.used_bytes)
    }

    pub fn file_count(&self) -> u32 {
        self.nodes.iter().filter(|n| !n.is_dir).count() as u32
    }

    pub fn mkdir(&mut self, raw_path: &str) -> KResult<()> {
        let path = Self::normalize(raw_path)?;
        if self.nodes.iter().any(|n| n.path == path) {
            return Err(Status::AlreadyExists);
        }
        if self.nodes.len() >= MAX_TMPFS_NODES {
            return Err(Status::OutOfRange);
        }
        self.txg = self.txg.saturating_add(1);
        self.nodes.push(TmpNode {
            path,
            is_dir: true,
            data: Vec::new(),
            sha256: [0; 32],
            version: 1,
            txg: self.txg,
        });
        Ok(())
    }

    pub fn write_file(&mut self, raw_path: &str, data: &[u8]) -> KResult<u32> {
        if data.len() > MAX_TMPFS_FILE_BYTES {
            return Err(Status::OutOfRange);
        }
        let path = Self::normalize(raw_path)?;
        let new_len = data.len() as u64;
        let digest = sha256(data);

        if let Some(node) = self.nodes.iter_mut().find(|n| n.path == path) {
            if node.is_dir {
                return Err(Status::WrongType);
            }
            let old_len = node.data.len() as u64;
            let projected = self.used_bytes.saturating_sub(old_len).saturating_add(new_len);
            if projected > self.max_bytes {
                return Err(Status::OutOfMemory);
            }
            self.used_bytes = projected;
            self.txg = self.txg.saturating_add(1);
            node.data = data.to_vec();
            node.sha256 = digest;
            node.version = node.version.saturating_add(1);
            node.txg = self.txg;
            return Ok(node.version);
        }

        if self.nodes.len() >= MAX_TMPFS_NODES {
            return Err(Status::OutOfRange);
        }
        if self.used_bytes.saturating_add(new_len) > self.max_bytes {
            return Err(Status::OutOfMemory);
        }
        self.used_bytes = self.used_bytes.saturating_add(new_len);
        self.txg = self.txg.saturating_add(1);
        let _ = sched::monotonic_ns();
        self.nodes.push(TmpNode {
            path,
            is_dir: false,
            data: data.to_vec(),
            sha256: digest,
            version: 1,
            txg: self.txg,
        });
        Ok(1)
    }

    pub fn read_file(&self, raw_path: &str) -> KResult<Vec<u8>> {
        let path = Self::normalize(raw_path)?;
        let node = self
            .nodes
            .iter()
            .find(|n| n.path == path && !n.is_dir)
            .ok_or(Status::NotFound)?;
        Ok(node.data.clone())
    }

    pub fn delete(&mut self, raw_path: &str) -> KResult<()> {
        let path = Self::normalize(raw_path)?;
        let idx = self
            .nodes
            .iter()
            .position(|n| n.path == path)
            .ok_or(Status::NotFound)?;
        let removed = self.nodes.remove(idx);
        self.used_bytes = self.used_bytes.saturating_sub(removed.data.len() as u64);
        self.txg = self.txg.saturating_add(1);
        Ok(())
    }

    pub fn list(&self, prefix: &str, max: usize) -> Vec<FsEntryRecord> {
        let norm_pref = prefix.trim().trim_matches('/');
        let mut out = Vec::new();
        for n in &self.nodes {
            if out.len() >= max {
                break;
            }
            if !norm_pref.is_empty() {
                if n.path == norm_pref {
                    continue;
                }
                if !n.path.starts_with(norm_pref) {
                    continue;
                }
                if !n.path[norm_pref.len()..].starts_with('/') {
                    continue;
                }
            }
            let mut sha = [0u8; 8];
            sha.copy_from_slice(&n.sha256[..8]);
            out.push(FsEntryRecord {
                name: copy_fixed::<48>(&n.path),
                is_dir: if n.is_dir { 1 } else { 0 },
                redundancy: 0,
                acl_flags: 0,
                _pad: 0,
                version_count: n.version,
                latest_ver: n.version,
                size_bytes: n.data.len() as u32,
                extent_count: ((n.data.len() + 4095) / 4096) as u32,
                txg: n.txg,
                sha256_prefix: sha,
            });
        }
        out
    }
}
