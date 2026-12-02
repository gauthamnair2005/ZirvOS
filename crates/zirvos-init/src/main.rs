//! ZirvOS Ring-3 Userland Bootstrap Service (`zirvos-init`).
//!
//! Runs in full hardware Ring-3 isolation and verifies the non-POSIX kernel ABI
//! end-to-end via real `SYSCALL` instructions:
//! - Bootstrap `Channel` receive
//! - `Vmo` creation, write, and `Vmar` zero-copy Ring-3 memory mapping
//! - Rights attenuation (`Rights::READ | Rights::TRANSFER`) and enforcement (`RightsViolation`)
//! - Capability delegation over `Channel` + async `Port` event delivery
//! - Kernel `Timer` expiration delivered via `Port`

#![no_std]
#![no_main]

mod sys;

use core::panic::PanicInfo;
use zirvos_abi::status::Status;
use zirvos_abi::{Handle, Rights, Signals, VmoMapFlags};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let _ = sys::debug_write("[user:init] PANIC!\n");
    sys::thread_exit(-1);
}

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "sysv64" fn _start(bootstrap_raw: u64) -> ! {
    let _ = sys::debug_write("\n[user:init] Ring-3 'zirvos.init' online!\n");

    let bootstrap_ch = Handle::from_raw(bootstrap_raw as u32);
    if bootstrap_ch.is_valid() {
        let mut msg_buf = [0u8; 64];
        let mut h_buf = [Handle::INVALID; 4];
        if let Ok(info) = sys::channel_recv(bootstrap_ch, &mut msg_buf, &mut h_buf) {
            let _ = sys::debug_write("[user:init] Received kernel bootstrap message: '");
            if let Ok(text) = core::str::from_utf8(&msg_buf[..info.actual_bytes as usize]) {
                let _ = sys::debug_write(text);
            }
            let _ = sys::debug_write("'\n");
        }
    }

    // 1. Create a VMO, write to it, and map it directly into Ring-3 virtual memory
    let vmo = sys::vmo_create(4096).expect("vmo_create");
    let payload = b"Zero-Copy Ring-3 VMO!";
    sys::vmo_write(vmo, 0, payload).expect("vmo_write");
    let mapped_addr =
        sys::vmo_map(vmo, 0, 4096, VmoMapFlags(VmoMapFlags::READ.0 | VmoMapFlags::WRITE.0))
            .expect("vmo_map");
    let mapped_slice = unsafe { core::slice::from_raw_parts(mapped_addr as *const u8, payload.len()) };
    assert_eq!(mapped_slice, payload);
    let _ = sys::debug_write("[user:init] [PASS] VMO mapped & verified directly in Ring-3 memory\n");

    // 2. Attenuate VMO handle to READ+TRANSFER only, transfer over Channel, wake via Port
    let ro_vmo = sys::handle_duplicate(vmo, Rights::READ | Rights::TRANSFER).expect("duplicate");
    let (ep_tx, ep_rx) = sys::channel_create().expect("channel_create");
    let port = sys::port_create().expect("port_create");
    sys::port_bind(port, ep_rx, 0x1111, Signals::READABLE).expect("port_bind");
    sys::channel_send(ep_tx, b"cap-transfer", &[ro_vmo]).expect("channel_send");

    let pkt = sys::port_wait(port, 0).expect("port_wait channel");
    assert_eq!(pkt.key, 0x1111);

    let mut rx_bytes = [0u8; 32];
    let mut rx_handles = [Handle::INVALID; 4];
    let rx_info = sys::channel_recv(ep_rx, &mut rx_bytes, &mut rx_handles).expect("channel_recv");
    assert_eq!(rx_info.actual_handles, 1);
    let delegated_vmo = rx_handles[0];

    // Confirm attenuated capability rejects write with Status::RightsViolation!
    assert_eq!(
        sys::vmo_write(delegated_vmo, 0, b"nope").err(),
        Some(Status::RightsViolation)
    );
    let _ = sys::debug_write(
        "[user:init] [PASS] Capability delegation & RightsViolation enforcement verified\n",
    );

    // 3. Arm a 50 ms kernel Timer bound to our Port and await completion
    let timer = sys::timer_create().expect("timer_create");
    sys::port_bind(port, timer, 0x2222, Signals::TIMER_SIGNALED).expect("port_bind timer");
    sys::timer_set(timer, 50_000_000).expect("timer_set 50ms");
    let timer_pkt = sys::port_wait(port, 1_000_000_000).expect("port_wait timer");
    assert_eq!(timer_pkt.key, 0x2222);

    let _ = sys::task_info().expect("task_info");
    let _ = sys::clock_monotonic();
    let _ = sys::debug_write(
        "[user:init] [PASS] Async Timer -> Port completion received!\n\
         [user:init] All Ring-3 Zirvium ABI checks PASSED. Handing console to ZirvShell.\n",
    );

    // Cleanly close temporary handles and exit so ZirvShell owns the console
    let _ = sys::handle_close(delegated_vmo);
    let _ = sys::handle_close(ep_tx);
    let _ = sys::handle_close(ep_rx);
    let _ = sys::handle_close(vmo);
    let _ = sys::handle_close(timer);
    let _ = sys::handle_close(port);

    sys::thread_exit(0);
}
