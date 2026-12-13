//! Build script for Zirvium kernel:
//! 1. Assembles all 6 low-level x86_64 NASM modules (`asm/*.asm`) into ELF64 objects.
//! 2. Compresses embedded Realtek RTL8723DE Wi-Fi & Bluetooth firmware binaries + the
//!    Generic Hardware Driver Database into CRC32C-verified `ZPK1` LZ77 archives so
//!    drivers & firmware ship compressed inside the kernel by default (zero external crates).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const ASM_MODULES: &[&str] = &[
    "asm/isr_trap.asm",
    "asm/syscall_context.asm",
    "asm/ap_trampoline.asm",
    "asm/hw_io.asm",
    "asm/fb_blit.asm",
    "asm/cpu_probe.asm",
];

fn find_nasm() -> PathBuf {
    if let Some(custom) = env::var_os("NASM") {
        let p = PathBuf::from(custom);
        if p.exists() {
            return p;
        }
    }
    let d_nasm = Path::new(r"D:\nasm\nasm.exe");
    if d_nasm.exists() {
        return d_nasm.to_path_buf();
    }
    PathBuf::from("nasm")
}

/// Castagnoli CRC32C (0x82F63B78) matching ZirvFS / kernel runtime verification.
fn crc32c(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

/// Fast pure-Rust LZ77 compressor producing a self-verifying `ZPK1` archive:
/// - 16-byte header: `b"ZPK1"` + `orig_len: u32 LE` + `comp_len: u32 LE` + `crc32c: u32 LE`
/// - Token stream:
///   - `0x00..=0x7F`: literal run of `(tok + 1)` raw bytes (`1..=128`)
///   - `0x80..=0xFF`: back-reference match of length `((tok & 0x7F) + 3)` (`3..=130`)
///     followed by 2-byte LE distance `dist` (`1..=32768`)
fn compress_zpk1(input: &[u8]) -> Vec<u8> {
    const HASH_BITS: usize = 14;
    const HASH_SIZE: usize = 1 << HASH_BITS;
    const MAX_DIST: usize = 32_768;
    const MAX_MATCH: usize = 130;
    const MIN_MATCH: usize = 4;

    let mut head = vec![u32::MAX; HASH_SIZE];
    let mut prev = vec![u32::MAX; input.len()];
    let mut payload = Vec::with_capacity(input.len());
    let mut lit_buf = Vec::with_capacity(128);

    let hash3 = |buf: &[u8], pos: usize| -> usize {
        let v = (buf[pos] as u32)
            | ((buf[pos + 1] as u32) << 8)
            | ((buf[pos + 2] as u32) << 16);
        ((v.wrapping_mul(2654435761)) >> (32 - HASH_BITS)) as usize
    };

    let flush_lits = |lits: &mut Vec<u8>, out: &mut Vec<u8>| {
        if !lits.is_empty() {
            out.push((lits.len() - 1) as u8);
            out.extend_from_slice(lits);
            lits.clear();
        }
    };

    let mut i = 0usize;
    let n = input.len();
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if i + MIN_MATCH <= n {
            let h = hash3(input, i);
            let mut cand = head[h];
            let mut chain = 0usize;
            while cand != u32::MAX && chain < 32 {
                let c = cand as usize;
                let dist = i - c;
                if dist > MAX_DIST {
                    break;
                }
                let max_l = (n - i).min(MAX_MATCH);
                if max_l > best_len && input[c + best_len] == input[i + best_len] {
                    let mut l = 0usize;
                    while l < max_l && input[c + l] == input[i + l] {
                        l += 1;
                    }
                    if l >= MIN_MATCH && l > best_len {
                        best_len = l;
                        best_dist = dist;
                        if best_len == max_l {
                            break;
                        }
                    }
                }
                cand = prev[c];
                chain += 1;
            }
            prev[i] = head[h];
            head[h] = i as u32;
        }

        if best_len >= MIN_MATCH {
            flush_lits(&mut lit_buf, &mut payload);
            payload.push(0x80 | ((best_len - 3) as u8));
            let d16 = best_dist as u16;
            payload.push((d16 & 0xFF) as u8);
            payload.push((d16 >> 8) as u8);

            // Index intermediate positions for stronger compression
            for k in 1..best_len {
                if i + k + MIN_MATCH <= n {
                    let h = hash3(input, i + k);
                    prev[i + k] = head[h];
                    head[h] = (i + k) as u32;
                }
            }
            i += best_len;
        } else {
            lit_buf.push(input[i]);
            if lit_buf.len() == 128 {
                flush_lits(&mut lit_buf, &mut payload);
            }
            i += 1;
        }
    }
    flush_lits(&mut lit_buf, &mut payload);

    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(b"ZPK1");
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32c(input).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

/// Compile-time round-trip verifier to guarantee every compressed firmware blob is bit-exact.
fn verify_zpk1(blob: &[u8], expected: &[u8]) {
    assert!(blob.len() >= 16 && &blob[0..4] == b"ZPK1");
    let orig_len = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]) as usize;
    let comp_len = u32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]) as usize;
    let want_crc = u32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
    assert_eq!(orig_len, expected.len());
    assert_eq!(16 + comp_len, blob.len());

    let mut out = Vec::with_capacity(orig_len);
    let mut p = 16usize;
    while p < blob.len() {
        let tok = blob[p];
        p += 1;
        if (tok & 0x80) == 0 {
            let cnt = (tok as usize) + 1;
            out.extend_from_slice(&blob[p..p + cnt]);
            p += cnt;
        } else {
            let len = ((tok & 0x7F) as usize) + 3;
            let dist = u16::from_le_bytes([blob[p], blob[p + 1]]) as usize;
            p += 2;
            let start = out.len() - dist;
            for k in 0..len {
                let b = out[start + k];
                out.push(b);
            }
        }
    }
    assert_eq!(out.as_slice(), expected, "ZPK1 round-trip mismatch");
    assert_eq!(crc32c(&out), want_crc, "ZPK1 CRC32C mismatch");
}

/// Built-in Generic Hardware Driver Database (compressed at build time into `hw_db.zpk`).
/// Format: newline-separated records `KIND|HEX_KEY|NAME` parsed on demand in Ring-0.
const GENERIC_HW_DB: &str = "\
HDA|10EC0236|Realtek ALC236 HD Audio\n\
HDA|10EC0235|Realtek ALC235 HD Audio\n\
HDA|10EC0255|Realtek ALC255 HD Audio\n\
HDA|10EC0256|Realtek ALC256 HD Audio\n\
HDA|10EC0257|Realtek ALC257 HD Audio\n\
HDA|10EC0269|Realtek ALC269 HD Audio\n\
HDA|10EC0282|Realtek ALC282 HD Audio\n\
HDA|10EC0283|Realtek ALC283 HD Audio\n\
HDA|10EC0285|Realtek ALC285 HD Audio\n\
HDA|10EC0295|Realtek ALC295 HD Audio\n\
HDA|10EC0298|Realtek ALC298 HD Audio\n\
HDA|10EC0662|Realtek ALC662 HD Audio\n\
HDA|10EC0887|Realtek ALC887 HD Audio\n\
HDA|10EC0892|Realtek ALC892 HD Audio\n\
HDA|10EC0897|Realtek ALC897 HD Audio\n\
HDA|10EC1220|Realtek ALC1220 HD Audio\n\
HDA|14F1506E|Conexant CX20590 HD Audio\n\
HDA|14F1510F|Conexant CX20751/2 HD Audio\n\
HDA|10134206|Cirrus Logic CS4206 Audio\n\
HDA|10138409|Cirrus Logic CS8409 Audio\n\
HDA|111D7605|IDT 92HD81B1X5 HD Audio\n\
HDA|1AF40012|QEMU Generic HDA Duplex\n\
HDA|1AF40022|QEMU Generic HDA Output\n\
HDA|8086280B|Intel Kabylake/CometLake HDMI Audio\n\
HDA|8086280F|Intel IceLake/TigerLake HDMI Audio\n\
HDA|80862812|Intel AlderLake/RaptorLake HDMI\n\
HDA|1002AA01|AMD Radeon HDMI/DP Audio\n\
HDA|10DE0099|NVIDIA HDMI/DP Audio\n\
AND|18D1|Google Pixel / Android\n\
AND|04E8|Samsung Galaxy Android\n\
AND|2717|Xiaomi / Redmi / POCO\n\
AND|2A70|OnePlus Android\n\
AND|22B8|Motorola Android\n\
AND|12D1|Huawei / Honor Android\n\
AND|22D9|OPPO / Realme Android\n\
AND|2D95|Vivo / iQOO Android\n\
AND|2B0E|Nothing Phone Android\n\
AND|0FCE|Sony Xperia Android\n\
AND|0B05|ASUS Zenfone / ROG Phone\n\
AND|1004|LG Android\n\
AND|0BB4|HTC Android\n\
AND|2916|Android Generic USB\n\
OUI|001B66|Sennheiser Audio\n\
OUI|001809|Sony Audio\n\
OUI|38184C|Sony Wireless Audio\n\
OUI|CC988B|Sony Wireless Audio\n\
OUI|94DB56|Sony Headphones\n\
OUI|0452C7|Bose Audio\n\
OUI|2C41A1|Bose Wireless\n\
OUI|4C875D|Bose Earbuds\n\
OUI|F05C77|Google Pixel Buds\n\
OUI|3C286D|Google Device\n\
OUI|2811A5|Bose Headphones\n\
OUI|B8F653|JBL / Harman Audio\n\
OUI|70991C|JBL Wireless\n\
OUI|001E7C|JBL / Harman\n\
OUI|A4C138|Anker Soundcore\n\
OUI|E807BF|Anker Soundcore\n\
OUI|AC122F|OnePlus Buds\n\
OUI|C87B23|Samsung Galaxy\n\
OUI|503237|Apple AirPods/Device\n\
OUI|F0DBE2|Apple Device\n\
OUI|00E04C|Realtek Wireless\n\
OUI|2074CF|boAt / Audio Device\n\
OUI|414200|Generic BT Earbuds\n\
OUI|FC58FA|Generic BT Audio\n\
TP|04F3|ELAN Precision Touchpad\n\
TP|06CB|Synaptics Precision Touchpad\n\
TP|044E|ALPS GlidePoint Touchpad\n\
TP|27C6|Goodix Precision Touchpad\n\
TP|2808|FocalTech Precision Touchpad\n\
TP|093A|PixArt Precision Touchpad\n\
TP|0488|Cirque Precision Touchpad\n\
";

fn pack_asset(src_path: Option<&Path>, fallback: &[u8], out_path: &Path) {
    let raw = match src_path {
        Some(p) if p.exists() => {
            println!("cargo:rerun-if-changed={}", p.display());
            fs::read(p).expect("failed reading firmware asset")
        }
        _ => fallback.to_vec(),
    };
    let zpk = compress_zpk1(&raw);
    verify_zpk1(&zpk, &raw);
    fs::write(out_path, &zpk).expect("failed writing ZPK1 compressed asset");
}

fn main() {
    println!("cargo:rerun-if-env-changed=NASM");
    let nasm = find_nasm();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let repo_root = manifest_dir.parent().and_then(|p| p.parent()).unwrap_or(&manifest_dir);
    let fw_dir = repo_root.join("assets").join("firmware");

    // 1. Assemble all 6 NASM ELF64 kernel modules
    for rel in ASM_MODULES {
        println!("cargo:rerun-if-changed={}", rel);
        let src = manifest_dir.join(rel);
        let stem = Path::new(rel)
            .file_stem()
            .expect("missing asm file stem")
            .to_string_lossy();
        let obj = out_dir.join(format!("{}.o", stem));

        let status = Command::new(&nasm)
            .args(["-f", "elf64", "-Werror", "-o"])
            .arg(&obj)
            .arg(&src)
            .status()
            .unwrap_or_else(|e| {
                panic!(
                    "Failed to invoke NASM ({}) for {}: {}. Install NASM to D:\\nasm or PATH.",
                    nasm.display(),
                    rel,
                    e
                )
            });

        if !status.success() {
            panic!("NASM failed assembling {} (exit {:?})", rel, status.code());
        }
        println!("cargo:rustc-link-arg={}", obj.display());
    }

    // 2. Compress Realtek RTL8723DE Wi-Fi & BT firmware binaries + Generic HW Driver DB -> ZPK1
    pack_asset(
        Some(&fw_dir.join("rtw8723d_fw.bin")),
        &[],
        &out_dir.join("rtw8723d_fw.zpk"),
    );
    pack_asset(
        Some(&fw_dir.join("rtl8723d_fw.bin")),
        &[],
        &out_dir.join("rtl8723d_fw.zpk"),
    );
    pack_asset(
        Some(&fw_dir.join("rtl8723d_config.bin")),
        &[],
        &out_dir.join("rtl8723d_config.zpk"),
    );
    pack_asset(
        None,
        GENERIC_HW_DB.as_bytes(),
        &out_dir.join("hw_db.zpk"),
    );
}
