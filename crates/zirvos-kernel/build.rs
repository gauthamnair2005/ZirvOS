//! Build script for Zirvium kernel: assembles low-level x86_64 NASM modules (`asm/*.asm`)
//! into ELF64 object files and links them directly into the kernel image (zero external crates).

use std::env;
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

    // Prefer D:\nasm\nasm.exe on Windows workspaces (keeping C: clean)
    let d_nasm = Path::new(r"D:\nasm\nasm.exe");
    if d_nasm.exists() {
        return d_nasm.to_path_buf();
    }

    // Fallback to `nasm` on PATH (Linux/macOS/CI or user PATH)
    PathBuf::from("nasm")
}

fn main() {
    println!("cargo:rerun-if-env-changed=NASM");
    let nasm = find_nasm();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));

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

        // Link ELF64 object directly into the zirvium kernel binary via rust-lld
        println!("cargo:rustc-link-arg={}", obj.display());
    }
}
