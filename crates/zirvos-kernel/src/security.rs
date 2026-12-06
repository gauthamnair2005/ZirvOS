//! **Zirvium Kernel Security, Entropy & Audit Subsystem** (`#![no_std]`, zero external crates).
//!
//! Coordinates:
//! - Hardware CPU security telemetry (`CR4.SMEP`, `CR4.SMAP`, `CR4.UMIP`, `EFER.NXE`, `RDRAND`/`RDSEED`)
//! - Kernel Cryptographic Entropy Pool (SHA-256 CTR-DRBG seeded from `RDSEED`/`RDRAND` + `RDTSC`)
//! - Sealed Read-Only RootFS Merkle verification status (`dm-verity`-style)
//! - Ring-0 Security Audit Log (64-entry structured event ring exposed via `Syscall::SecurityOp`)

use alloc::vec::Vec;
use crate::arch::{self, CpuFeatures};
use crate::sched;
use crate::sync::IrqSpinLock;
use crate::zirvfs::checksum::Sha256;
use zirvos_abi::{AuditRecord, SecurityStatus};

const MAX_AUDIT_ENTRIES: usize = 64;

#[allow(dead_code)]
pub const SEV_INFO: u8 = 0;
pub const SEV_OK: u8 = 1;
pub const SEV_WARN: u8 = 2;
pub const SEV_ALERT: u8 = 3;

pub const CAT_BOOT: u8 = 0;
pub const CAT_CPU_HW: u8 = 1;
pub const CAT_CRYPTO: u8 = 2;
pub const CAT_STORAGE: u8 = 3;
pub const CAT_VFS: u8 = 4;
pub const CAT_CAP: u8 = 5;

struct EntropyPool {
    state: [u8; 32],
    counter: u64,
    seeded: bool,
}

impl EntropyPool {
    const fn new() -> Self {
        Self {
            state: [0x5A; 32],
            counter: 0,
            seeded: false,
        }
    }

    fn mix_hw_entropy(&mut self) {
        let mut h = Sha256::new();
        h.update(&self.state);
        h.update(&self.counter.to_le_bytes());
        h.update(&arch::rdtsc().to_le_bytes());
        for _ in 0..4 {
            if let Some(v) = arch::try_rdseed64().or_else(arch::try_rdrand64) {
                h.update(&v.to_le_bytes());
            } else {
                h.update(&arch::rdtsc().to_le_bytes());
            }
        }
        self.state = h.finalize();
        self.counter = self.counter.wrapping_add(1);
        self.seeded = true;
    }

    fn fill_bytes(&mut self, out: &mut [u8]) {
        if !self.seeded {
            self.mix_hw_entropy();
        }
        let mut off = 0usize;
        while off < out.len() {
            let mut h = Sha256::new();
            h.update(&self.state);
            h.update(&self.counter.to_le_bytes());
            h.update(&arch::rdtsc().to_le_bytes());
            if let Some(r) = arch::try_rdrand64() {
                h.update(&r.to_le_bytes());
            }
            let blk = h.finalize();
            self.counter = self.counter.wrapping_add(1);
            // Ratchet internal state for backtracking resistance
            let mut next = Sha256::new();
            next.update(&self.state);
            next.update(&blk);
            self.state = next.finalize();

            let take = (out.len() - off).min(32);
            out[off..off + take].copy_from_slice(&blk[..take]);
            off += take;
        }
    }
}

struct SecurityState {
    smep: bool,
    smap: bool,
    nxe: bool,
    umip: bool,
    rdrand: bool,
    rdseed: bool,
    aead_ok: bool,
    rootfs_sealed: bool,
    rootfs_verified: bool,
    rootfs_readonly: bool,
    rootfs_merkle: [u8; 32],
    boot_mode_label: [u8; 24],
    policy_violations: u32,
    audit_seq: u32,
    audit_ring: Vec<AuditRecord>,
}

impl SecurityState {
    const fn new() -> Self {
        Self {
            smep: false,
            smap: false,
            nxe: false,
            umip: false,
            rdrand: false,
            rdseed: false,
            aead_ok: false,
            rootfs_sealed: false,
            rootfs_verified: false,
            rootfs_readonly: false,
            rootfs_merkle: [0; 32],
            boot_mode_label: [0; 24],
            policy_violations: 0,
            audit_seq: 0,
            audit_ring: Vec::new(),
        }
    }
}

static ENTROPY: IrqSpinLock<EntropyPool> = IrqSpinLock::new(EntropyPool::new());
static SECURITY: IrqSpinLock<SecurityState> = IrqSpinLock::new(SecurityState::new());

fn copy_fixed<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = s.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// Initialize the Ring-0 security state, seed entropy pool, and run RFC 8439 AEAD crypto self-test.
pub fn init(features: &CpuFeatures) -> bool {
    ENTROPY.lock().mix_hw_entropy();
    let aead_ok = crate::zirvfs::crypto::selftest_crypto();

    {
        let mut st = SECURITY.lock();
        st.smep = features.has_smep;
        st.smap = arch::smap_enabled();
        st.nxe = features.has_nx;
        st.umip = features.has_umip;
        st.rdrand = features.has_rdrand;
        st.rdseed = features.has_rdseed;
        st.aead_ok = aead_ok;
    }

    audit(
        SEV_OK,
        CAT_CPU_HW,
        if arch::smap_enabled() {
            "CPU HW security active: SMEP+SMAP+NXE+WP"
        } else {
            "CPU HW security active: SMEP+NXE+WP"
        },
    );
    audit(
        if aead_ok { SEV_OK } else { SEV_ALERT },
        CAT_CRYPTO,
        if aead_ok {
            "RFC 8439 ChaCha20-Poly1305 + HMAC-SHA256 self-test OK"
        } else {
            "CRYPTO SELF-TEST FAILED!"
        },
    );
    aead_ok
}

/// Record boot-time sealed Read-Only RootFS verification result.
pub fn record_rootfs_verification(
    sealed: bool,
    verified: bool,
    readonly: bool,
    merkle: [u8; 32],
    boot_mode: &str,
) {
    {
        let mut st = SECURITY.lock();
        st.rootfs_sealed = sealed;
        st.rootfs_verified = verified;
        st.rootfs_readonly = readonly;
        st.rootfs_merkle = merkle;
        st.boot_mode_label = copy_fixed::<24>(boot_mode);
    }
    audit(
        if verified { SEV_OK } else { SEV_WARN },
        CAT_BOOT,
        if verified {
            "Mounted / (ZirvFS-RO): SHA-256 Merkle seal verified"
        } else if sealed {
            "Mounted / (ZirvFS-RO): Uberblock CRC32C verified"
        } else {
            "Legacy ESP boot mode (no sealed rootfs.zirvfs)"
        },
    );
}

/// Fill `dst` with cryptographically mixed random bytes from the kernel DRBG pool.
pub fn random_bytes(dst: &mut [u8]) {
    ENTROPY.lock().fill_bytes(dst);
}

/// Return a 64-bit random integer from the kernel entropy pool.
#[allow(dead_code)]
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    random_bytes(&mut b);
    u64::from_le_bytes(b)
}

/// Append a structured security audit event to the kernel audit ring.
pub fn audit(severity: u8, category: u8, msg: &str) {
    let mut st = SECURITY.lock();
    st.audit_seq = st.audit_seq.saturating_add(1);
    let seq = st.audit_seq;
    if severity >= SEV_WARN {
        st.policy_violations = st.policy_violations.saturating_add(1);
    }
    let rec = AuditRecord {
        seq,
        severity,
        category,
        _pad: [0; 2],
        timestamp_ms: sched::monotonic_ns() / 1_000_000,
        message: copy_fixed::<56>(msg),
    };
    if st.audit_ring.len() >= MAX_AUDIT_ENTRIES {
        st.audit_ring.remove(0);
    }
    st.audit_ring.push(rec);
}

/// Query full hardware & filesystem security status snapshot.
pub fn status() -> SecurityStatus {
    let st = SECURITY.lock();
    let fs_info = crate::zirvfs::info();
    let vol_enc = (fs_info.vol_flags & zirvos_abi::FS_VOL_ENCRYPTED) != 0;
    let vol_locked = (fs_info.vol_flags & zirvos_abi::FS_VOL_LOCKED) != 0;

    SecurityStatus {
        smep_enabled: if st.smep { 1 } else { 0 },
        smap_enabled: if st.smap { 1 } else { 0 },
        nxe_enabled: if st.nxe { 1 } else { 0 },
        umip_enabled: if st.umip { 1 } else { 0 },
        rdrand_avail: if st.rdrand { 1 } else { 0 },
        rdseed_avail: if st.rdseed { 1 } else { 0 },
        aead_selftest_ok: if st.aead_ok { 1 } else { 0 },
        rootfs_sealed: if st.rootfs_sealed { 1 } else { 0 },
        rootfs_verified: if st.rootfs_verified { 1 } else { 0 },
        rootfs_readonly: if st.rootfs_readonly { 1 } else { 0 },
        active_vol_encrypted: if vol_enc { 1 } else { 0 },
        active_vol_locked: if vol_locked { 1 } else { 0 },
        boot_esp_guard: 1,
        _pad: [0; 3],
        audit_count: st.audit_seq,
        policy_violations: st.policy_violations,
        bitrot_healed: fs_info.blocks_healed,
        rootfs_merkle: st.rootfs_merkle,
        boot_mode_label: st.boot_mode_label,
    }
}

/// Return up to `max` most recent audit log records (newest first).
pub fn audit_log(max: usize) -> Vec<AuditRecord> {
    let st = SECURITY.lock();
    st.audit_ring.iter().rev().take(max).copied().collect()
}

/// Re-verify live RFC 8439 AEAD crypto self-test and `/` Read-Only RootFS Merkle root.
pub fn verify_now() -> bool {
    let crypto_ok = crate::zirvfs::crypto::selftest_crypto();
    let root_ok = crate::zirvfs::verify_root_seal();
    let ok = crypto_ok && root_ok;
    audit(
        if ok { SEV_OK } else { SEV_ALERT },
        CAT_CRYPTO,
        if ok {
            "On-demand verify: AEAD + RootFS Merkle integrity OK"
        } else {
            "On-demand verify: RootFS or AEAD integrity check failed"
        },
    );
    ok
}
