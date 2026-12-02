//! Zirvium Non-POSIX Typed Object Store (`store://`).
//!
//! Replaces legacy POSIX path/inode/mode filesystems with a flat/namespaced typed
//! object repository backed by the generic storage volume (`drivers::storage`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use crate::sync::IrqSpinLock;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::StoreEntryInfo;

struct StoredObject {
    kind: &'static str,
    data: Vec<u8>,
}

static STORE: IrqSpinLock<BTreeMap<String, StoredObject>> = IrqSpinLock::new(BTreeMap::new());

/// Populate initial system objects on boot.
pub fn init() {
    let mut s = STORE.lock();
    s.insert(
        String::from("sys/kernel"),
        StoredObject {
            kind: "config",
            data: b"name=Zirvium\nversion=0.2.0\narch=x86_64\nmodel=non-posix-hybrid-capability\n"
                .to_vec(),
        },
    );
    s.insert(
        String::from("sys/hostname"),
        StoredObject {
            kind: "config",
            data: b"zirvos-node0\n".to_vec(),
        },
    );
    s.insert(
        String::from("sys/motd"),
        StoredObject {
            kind: "text",
            data: b"Welcome to ZirvOS (powered by the Zirvium non-POSIX hybrid kernel)!\nType 'help' in ZirvShell to explore capabilities, devices, and native pipes.\n"
                .to_vec(),
        },
    );
    s.insert(
        String::from("docs/pipes"),
        StoredObject {
            kind: "text",
            data: b"ZirvShell pipelines run over capability-secured Zirvium Pipe kernel objects:\n  dev list | filter Bridge\n  sys drivers | filter InKernel | upper\n  store read sys/motd | count\n"
                .to_vec(),
        },
    );
}

fn copy_str_to_fixed<const N: usize>(src: &str) -> [u8; N] {
    let mut buf = [0u8; N];
    let bytes = src.as_bytes();
    let len = bytes.len().min(N);
    buf[..len].copy_from_slice(&bytes[..len]);
    buf
}

pub fn list(max_entries: usize) -> Vec<StoreEntryInfo> {
    let s = STORE.lock();
    let mut out = Vec::new();
    for (name, obj) in s.iter().take(max_entries) {
        out.push(StoreEntryInfo {
            name: copy_str_to_fixed::<32>(name),
            kind: copy_str_to_fixed::<12>(obj.kind),
            size_bytes: obj.data.len() as u32,
        });
    }
    out
}

pub fn read(name: &str) -> KResult<Vec<u8>> {
    let s = STORE.lock();
    let obj = s.get(name).ok_or(Status::NotFound)?;
    Ok(obj.data.clone())
}

pub fn write(name: &str, data: &[u8]) -> KResult<usize> {
    if name.is_empty() || name.len() > 32 || data.len() > 64 * 1024 {
        return Err(Status::InvalidArg);
    }
    let mut s = STORE.lock();
    s.insert(
        String::from(name),
        StoredObject {
            kind: "text",
            data: data.to_vec(),
        },
    );
    Ok(data.len())
}

pub fn delete(name: &str) -> KResult<()> {
    let mut s = STORE.lock();
    if s.remove(name).is_some() {
        Ok(())
    } else {
        Err(Status::NotFound)
    }
}
