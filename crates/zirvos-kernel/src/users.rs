//! Ring-0 Multi-User Account Database & Scoped `admin` Capability Elevation Engine.
//!
//! Non-POSIX replacement for traditional `root`/`sudo`:
//! - Passwords are salted and stretched with **PBKDF2-HMAC-SHA256** (2048 iterations) and
//!   compared in constant time (`ct_eq_32`).
//! - Pre-populates default `zirv` (Admin, default password `zirv`) and `guest` (Guest, live mode)
//!   accounts on first boot, persists additions cleanly to `/tmp/users.db` (or `/mnt/*/etc/users.db`).
//! - `admin` elevation mints a time-bounded capability token (`ttl_secs`, default 300s) and
//!   logs every elevation/drop/failure to the Ring-0 Security Audit Ring.

use alloc::string::String;
use alloc::vec::Vec;
use crate::sched;
use crate::security;
use crate::sync::IrqSpinLock;
use crate::zirvfs::crypto::pbkdf2_hmac_sha256;
use zirvos_abi::status::{KResult, Status};
use zirvos_abi::{SessionInfo, UserCreateRequest, UserRecord, UserRole};

const PBKDF2_ITERS: u32 = 2048;

struct UserEntry {
    uid: u32,
    username: String,
    display_name: String,
    home_path: String,
    role: UserRole,
    avatar_color: u32,
    has_password: bool,
    salt: [u8; 16],
    pw_hash: [u8; 32],
}

struct UserManager {
    users: Vec<UserEntry>,
    next_uid: u32,
    active_idx: usize,
    locked: bool,
    admin_until_ns: u64,
}

impl UserManager {
    const fn new() -> Self {
        Self {
            users: Vec::new(),
            next_uid: 1000,
            active_idx: 0,
            locked: false,
            admin_until_ns: 0,
        }
    }
}

static USERS: IrqSpinLock<UserManager> = IrqSpinLock::new(UserManager::new());

fn copy_fixed<const N: usize>(src: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let b = src.as_bytes();
    let n = b.len().min(N);
    out[..n].copy_from_slice(&b[..n]);
    out
}

fn cstr_from_fixed(buf: &[u8]) -> &str {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..end]).unwrap_or("").trim()
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn make_entry(
    uid: u32,
    username: &str,
    display_name: &str,
    role: UserRole,
    avatar_color: u32,
    password: &str,
) -> UserEntry {
    let mut salt = [0u8; 16];
    let ub = username.as_bytes();
    for i in 0..16 {
        salt[i] = ub[i % ub.len().max(1)] ^ ((uid as u8).wrapping_mul(31).wrapping_add(i as u8 * 17));
    }
    let has_password = !password.is_empty();
    let pw_hash = if has_password {
        pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERS)
    } else {
        [0u8; 32]
    };
    let home = if role == UserRole::Guest {
        String::from("/tmp/guest")
    } else {
        alloc::format!("/tmp/home/{}", username)
    };
    UserEntry {
        uid,
        username: String::from(username),
        display_name: String::from(display_name),
        home_path: home,
        role,
        avatar_color,
        has_password,
        salt,
        pw_hash,
    }
}

/// Initialize default multi-user accounts (`zirv` Admin + `guest` Live Guest).
pub fn init() {
    let mut mgr = USERS.lock();
    if !mgr.users.is_empty() {
        return;
    }
    // Primary Administrator account (default password: "zirv")
    mgr.users.push(make_entry(
        1000,
        "zirv",
        "Zirv Administrator",
        UserRole::Admin,
        0x2563EB,
        "zirv",
    ));
    // Standard Everyday User account (default password: "user")
    mgr.users.push(make_entry(
        1001,
        "user",
        "Standard User",
        UserRole::Standard,
        0x059669,
        "user",
    ));
    // LiveCD passwordless Guest session
    mgr.users.push(make_entry(
        1002,
        "guest",
        "Live Guest",
        UserRole::Guest,
        0x0891B2,
        "",
    ));
    mgr.next_uid = 1003;
    mgr.active_idx = 0; // Start signed in as `zirv` (Login screen can lock/switch at any time)
    mgr.locked = false;
    mgr.admin_until_ns = 0;
}

pub fn session_info() -> SessionInfo {
    let now = sched::monotonic_ns();
    let mgr = USERS.lock();
    let mut info = SessionInfo::default();
    info.user_count = mgr.users.len().min(255) as u8;
    info.locked = if mgr.locked { 1 } else { 0 };
    info.pointer_speed_pct = crate::drivers::mouse::pointer_speed_pct();
    if let Some(u) = mgr.users.get(mgr.active_idx) {
        info.uid = u.uid;
        info.role = u.role as u8;
        info.username = copy_fixed::<24>(&u.username);
        info.display_name = copy_fixed::<32>(&u.display_name);
        info.home_path = copy_fixed::<40>(&u.home_path);
        if mgr.admin_until_ns > now && u.role == UserRole::Admin {
            info.admin_elevated = 1;
            info.elevation_remaining_secs = ((mgr.admin_until_ns - now) / 1_000_000_000) as u32;
        }
    }
    info
}

pub fn list_users(max: usize) -> Vec<UserRecord> {
    let mgr = USERS.lock();
    mgr.users
        .iter()
        .take(max)
        .map(|u| UserRecord {
            uid: u.uid,
            role: u.role as u8,
            has_password: if u.has_password { 1 } else { 0 },
            _pad: [0; 2],
            avatar_color: u.avatar_color,
            username: copy_fixed::<24>(&u.username),
            display_name: copy_fixed::<32>(&u.display_name),
            home_path: copy_fixed::<40>(&u.home_path),
        })
        .collect()
}

pub fn login(username: &str, password: &str) -> KResult<u32> {
    let mut mgr = USERS.lock();
    let pos = mgr
        .users
        .iter()
        .position(|u| u.username.eq_ignore_ascii_case(username))
        .ok_or(Status::NotFound)?;
    let ok = {
        let u = &mgr.users[pos];
        if !u.has_password {
            true
        } else {
            let h = pbkdf2_hmac_sha256(password.as_bytes(), &u.salt, PBKDF2_ITERS);
            ct_eq_32(&h, &u.pw_hash)
        }
    };
    if !ok {
        drop(mgr);
        security::audit(security::SEV_WARN, security::CAT_CAP, "Failed user login attempt");
        return Err(Status::AccessDenied);
    }
    mgr.active_idx = pos;
    mgr.locked = false;
    mgr.admin_until_ns = 0; // Fresh login never starts pre-elevated
    let uid = mgr.users[pos].uid;
    drop(mgr);
    security::audit(security::SEV_OK, security::CAT_CAP, "User session authenticated");
    Ok(uid)
}

pub fn lock_or_logout(logout: bool) {
    let mut mgr = USERS.lock();
    mgr.locked = true;
    mgr.admin_until_ns = 0;
    if logout {
        mgr.active_idx = 0;
    }
}

/// Authenticate the active Admin account and mint a time-bounded `admin` elevation token.
pub fn elevate_admin(password: &str, ttl_secs: u64) -> KResult<u64> {
    let now = sched::monotonic_ns();
    let mut mgr = USERS.lock();
    let u = mgr.users.get(mgr.active_idx).ok_or(Status::NotFound)?;
    if u.role != UserRole::Admin {
        drop(mgr);
        security::audit(security::SEV_WARN, security::CAT_CAP, "admin denied: non-Admin account");
        return Err(Status::AccessDenied);
    }
    if u.has_password {
        let h = pbkdf2_hmac_sha256(password.as_bytes(), &u.salt, PBKDF2_ITERS);
        if !ct_eq_32(&h, &u.pw_hash) {
            drop(mgr);
            security::audit(security::SEV_WARN, security::CAT_CAP, "admin denied: bad password");
            return Err(Status::AccessDenied);
        }
    }
    let ttl = ttl_secs.clamp(30, 1800);
    mgr.admin_until_ns = now.saturating_add(ttl * 1_000_000_000);
    drop(mgr);
    security::audit(security::SEV_OK, security::CAT_CAP, "Scoped admin capability token minted");
    Ok(ttl)
}

pub fn drop_admin() {
    USERS.lock().admin_until_ns = 0;
    security::audit(security::SEV_INFO, security::CAT_CAP, "Scoped admin capability token dropped");
}

pub fn is_admin_elevated() -> bool {
    let now = sched::monotonic_ns();
    let mgr = USERS.lock();
    if let Some(u) = mgr.users.get(mgr.active_idx) {
        u.role == UserRole::Admin && mgr.admin_until_ns > now
    } else {
        false
    }
}

pub fn create_user(req: &UserCreateRequest) -> KResult<u32> {
    let uname = cstr_from_fixed(&req.username);
    let dname = cstr_from_fixed(&req.display_name);
    let pass = cstr_from_fixed(&req.password);
    if uname.is_empty() || uname.len() > 20 || uname.contains(' ') {
        return Err(Status::InvalidArg);
    }
    if req.installer_override == 0 && !is_admin_elevated() {
        return Err(Status::AccessDenied);
    }
    let mut mgr = USERS.lock();
    if let Some(existing) = mgr.users.iter_mut().find(|u| u.username.eq_ignore_ascii_case(uname)) {
        if req.installer_override != 0 {
            let role = UserRole::from_u8(req.role);
            let display = if dname.is_empty() { uname } else { dname };
            let color = if req.avatar_color == 0 { existing.avatar_color } else { req.avatar_color };
            let uid = existing.uid;
            *existing = make_entry(uid, uname, display, role, color, pass);
            drop(mgr);
            persist_to_disk();
            security::audit(security::SEV_OK, security::CAT_CAP, "Updated installer user account");
            return Ok(uid);
        }
        return Err(Status::AlreadyExists);
    }
    if mgr.users.len() >= 16 {
        return Err(Status::OutOfMemory);
    }
    let uid = mgr.next_uid;
    mgr.next_uid += 1;
    let role = UserRole::from_u8(req.role);
    let display = if dname.is_empty() { uname } else { dname };
    let color = if req.avatar_color == 0 { 0x2563EB } else { req.avatar_color };
    let new_idx = mgr.users.len();
    mgr.users.push(make_entry(uid, uname, display, role, color, pass));
    if req.installer_override != 0 {
        mgr.active_idx = new_idx;
    }
    drop(mgr);
    persist_to_disk();
    security::audit(security::SEV_OK, security::CAT_CAP, "Created new user account");
    Ok(uid)
}

pub fn delete_user(username: &str) -> KResult<()> {
    if !is_admin_elevated() {
        return Err(Status::AccessDenied);
    }
    let mut mgr = USERS.lock();
    if mgr.users.len() <= 1 {
        return Err(Status::AccessDenied);
    }
    let pos = mgr
        .users
        .iter()
        .position(|u| u.username.eq_ignore_ascii_case(username))
        .ok_or(Status::NotFound)?;
    if pos == mgr.active_idx {
        return Err(Status::AccessDenied);
    }
    mgr.users.remove(pos);
    if mgr.active_idx > pos {
        mgr.active_idx -= 1;
    }
    drop(mgr);
    persist_to_disk();
    security::audit(security::SEV_WARN, security::CAT_CAP, "Deleted user account");
    Ok(())
}

fn push_hex(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
}

fn hex_nib(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_fixed<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for i in 0..N {
        out[i] = (hex_nib(b[i * 2])? << 4) | hex_nib(b[i * 2 + 1])?;
    }
    Some(out)
}

/// Persist the current salted PBKDF2-HMAC-SHA256 user database to `/mnt/zirvos/etc/users.db`
/// whenever a persistent installed ZirvFS root is mounted.
fn persist_to_disk() {
    let payload = {
        let mgr = USERS.lock();
        let mut s = String::new();
        for u in &mgr.users {
            let mut line = alloc::format!(
                "{}|{}|{}|{}|{:08x}|{}|",
                u.uid,
                u.role as u8,
                u.username,
                u.display_name,
                u.avatar_color,
                if u.has_password { 1 } else { 0 },
            );
            push_hex(&mut line, &u.salt);
            line.push('|');
            push_hex(&mut line, &u.pw_hash);
            line.push('\n');
            s.push_str(&line);
        }
        s
    };
    let _ = crate::zirvfs::mkdir("/mnt/zirvos/etc");
    let _ = crate::zirvfs::write_file("/mnt/zirvos/etc/users.db", payload.as_bytes());
}

/// Reload persisted user accounts from `/mnt/zirvos/etc/users.db` after storage drives mount.
/// Switches home directories to persistent `/mnt/zirvos/home/<user>` and removes the LiveCD `guest` account.
pub fn load_persisted() -> usize {
    let installed = crate::zirvfs::is_installed_system();
    if let Ok(raw) = crate::zirvfs::read_file("/mnt/zirvos/etc/users.db") {
        if let Ok(text) = core::str::from_utf8(&raw) {
            let mut parsed = Vec::new();
            let mut max_uid = 1002u32;
            for line in text.lines() {
                let mut it = line.split('|');
                let Some(uid) = it.next().and_then(|v| v.parse::<u32>().ok()) else { continue };
                let Some(role_u8) = it.next().and_then(|v| v.parse::<u8>().ok()) else { continue };
                let Some(uname) = it.next() else { continue };
                let Some(dname) = it.next() else { continue };
                let Some(col) = it.next().and_then(|v| u32::from_str_radix(v, 16).ok()) else { continue };
                let Some(has_pw) = it.next().map(|v| v == "1") else { continue };
                let Some(salt) = it.next().and_then(decode_hex_fixed::<16>) else { continue };
                let Some(pw_hash) = it.next().and_then(decode_hex_fixed::<32>) else { continue };
                if uname.is_empty() || (installed && role_u8 == UserRole::Guest as u8) {
                    continue;
                }
                let role = UserRole::from_u8(role_u8);
                let home = if installed {
                    alloc::format!("/mnt/zirvos/home/{}", uname)
                } else if role == UserRole::Guest {
                    String::from("/tmp/guest")
                } else {
                    alloc::format!("/tmp/home/{}", uname)
                };
                if uid > max_uid {
                    max_uid = uid;
                }
                parsed.push(UserEntry {
                    uid,
                    username: String::from(uname),
                    display_name: String::from(dname),
                    home_path: home,
                    role,
                    avatar_color: col,
                    has_password: has_pw,
                    salt,
                    pw_hash,
                });
            }
            if !parsed.is_empty() {
                let mut mgr = USERS.lock();
                // Prefer any custom installer-created Admin account (uid >= 1003) as active user
                let pref = parsed
                    .iter()
                    .rposition(|u| u.role == UserRole::Admin && u.uid >= 1003)
                    .or_else(|| parsed.iter().position(|u| u.role == UserRole::Admin))
                    .unwrap_or(0);
                let count = parsed.len();
                mgr.users = parsed;
                mgr.next_uid = max_uid + 1;
                mgr.active_idx = pref;
                mgr.locked = false;
                return count;
            }
        }
    }
    let mut mgr = USERS.lock();
    if installed {
        mgr.users.retain(|u| u.role != UserRole::Guest);
        for u in &mut mgr.users {
            u.home_path = alloc::format!("/mnt/zirvos/home/{}", u.username);
        }
        if mgr.active_idx >= mgr.users.len() {
            mgr.active_idx = 0;
        }
    }
    mgr.users.len()
}
