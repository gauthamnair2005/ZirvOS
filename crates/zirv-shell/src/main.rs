//! Standalone fallback Ring-3 `ZirvShell` binary (used only if `ZIRVUI.ELF` is absent).
//!
//! Normally ZirvOS boots into **ZirvUI** where ZirvShell runs as a windowed Terminal app.

#![no_std]
#![no_main]

use core::panic::PanicInfo;
use zirv_shell::{execute_pipeline, sys, ExecOutcome, History, MAX_LINE};
use zirvos_abi::{KeyCode, KeyEvent};

static mut HISTORY: History = History::new();

fn read_line(buf: &mut [u8; MAX_LINE]) -> usize {
    let mut len = 0usize;
    let mut hist_pos: Option<usize> = None;

    loop {
        let ev = match sys::console_read_key(true) {
            Ok(e) => e,
            Err(_) => continue,
        };

        if (ev.modifiers & KeyEvent::MOD_CTRL) != 0 && ev.code == KeyCode::Char {
            if ev.ascii == b'c' || ev.ascii == b'C' {
                sys::write_str("^C\n");
                return 0;
            }
            if ev.ascii == b'l' || ev.ascii == b'L' {
                sys::console_clear();
                sys::write_str("zirv> ");
                if let Ok(s) = core::str::from_utf8(&buf[..len]) {
                    sys::write_str(s);
                }
                continue;
            }
        }

        match ev.code {
            KeyCode::Enter => {
                sys::write_str("\n");
                return len;
            }
            KeyCode::Backspace => {
                if len > 0 {
                    len -= 1;
                    sys::write_str("\x08 \x08");
                }
            }
            KeyCode::Up => unsafe {
                let hist = &*core::ptr::addr_of!(HISTORY);
                let total = hist.len();
                if total > 0 {
                    let next = match hist_pos {
                        None => total - 1,
                        Some(p) => p.saturating_sub(1),
                    };
                    hist_pos = Some(next);
                    for _ in 0..len {
                        sys::write_str("\x08 \x08");
                    }
                    let entry = hist.get(next);
                    let eb = entry.as_bytes();
                    len = eb.len().min(MAX_LINE);
                    buf[..len].copy_from_slice(&eb[..len]);
                    sys::write_str(entry);
                }
            },
            KeyCode::Down => unsafe {
                let hist = &*core::ptr::addr_of!(HISTORY);
                let total = hist.len();
                if let Some(p) = hist_pos {
                    for _ in 0..len {
                        sys::write_str("\x08 \x08");
                    }
                    if p + 1 < total {
                        let next = p + 1;
                        hist_pos = Some(next);
                        let entry = hist.get(next);
                        let eb = entry.as_bytes();
                        len = eb.len().min(MAX_LINE);
                        buf[..len].copy_from_slice(&eb[..len]);
                        sys::write_str(entry);
                    } else {
                        hist_pos = None;
                        len = 0;
                    }
                }
            },
            KeyCode::Char => {
                if len + 1 < MAX_LINE && (0x20..=0x7E).contains(&ev.ascii) {
                    buf[len] = ev.ascii;
                    len += 1;
                    let ch = [ev.ascii];
                    if let Ok(s) = core::str::from_utf8(&ch) {
                        sys::write_str(s);
                    }
                }
            }
            _ => {}
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys::write_str("\n[zirvshell] PANIC!\n");
    sys::thread_exit(-1);
}

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "sysv64" fn _start(_arg: u64) -> ! {
    sys::thread_sleep(150_000_000);
    sys::write_str("\nZirvShell ");
    sys::write_str(zirvos_abi::ZIRVOS_VERSION_FULL);
    sys::write_str(" (Recovery Fallback Console) — type 'help'\n");

    let mut line_buf = [0u8; MAX_LINE];
    loop {
        sys::write_str("zirv> ");
        let len = read_line(&mut line_buf);
        let line = core::str::from_utf8(&line_buf[..len]).unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        unsafe {
            let hist = &mut *core::ptr::addr_of_mut!(HISTORY);
            hist.push(line);
            if execute_pipeline(line, hist, |s| sys::write_str(s)) == ExecOutcome::ClearScreen {
                sys::console_clear();
            }
        }
    }
}
