//! Built-in Kernel Self-Test Suite.
//!
//! Runs immediately after subsystem bring-up to prove correctness of:
//! 1. Segregated slab + heap allocator (`Vec`, `Box`, `BTreeMap`)
//! 2. Physical frame allocation & `Vmo` read/write integrity
//! 3. Generational `HandleTable` ABA protection & capability rights attenuation
//! 4. `Channel` bidirectional message + capability delegation & peer-closed signaling
//! 5. Async `Port` event notification bound to `Channel` & `Timer`

use alloc::vec;
use alloc::vec::Vec;
use crate::cap::HandleTable;
use crate::object::channel::ChannelEndpoint;
use crate::object::pipe::PipeEndpoint;
use crate::object::port::Port;
use crate::object::timer::Timer;
use crate::object::vmo::Vmo;
use crate::object::KObject;
use crate::store;
use zirvos_abi::status::Status;
use zirvos_abi::{Rights, Signals};

pub fn run_all() {
    crate::kprintln!("[selftest] Running Zirvium non-POSIX hybrid kernel self-tests...");

    // 1. Heap / Slab allocator stress test
    {
        let mut items = Vec::new();
        for i in 0u64..128 {
            items.push(i.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        }
        assert_eq!(items.len(), 128);
        assert_eq!(items[42], 42u64.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        // Large allocation (> 2048 bytes) exercising fallback free-list
        let big = vec![0xA5u8; 8192];
        assert_eq!(big[8191], 0xA5);
    }
    crate::kprintln!("  [PASS] mm::heap (segregated slab + large free-list)");

    // 2. VMO allocation, cross-page read/write, and cleanup
    {
        let vmo = Vmo::create(8192).expect("vmo create");
        assert_eq!(vmo.size(), 8192);
        let msg = b"ZirvOS Zero-Copy Virtual Memory Object payload spanning page boundary!";
        let written = vmo.write(4070, msg).expect("vmo write across page boundary");
        assert_eq!(written, msg.len());
        let mut readback = [0u8; 128];
        let read_n = vmo.read(4070, &mut readback[..msg.len()]).expect("vmo read");
        assert_eq!(read_n, msg.len());
        assert_eq!(&readback[..msg.len()], msg);
    }
    crate::kprintln!("  [PASS] object::Vmo (multi-page physical frames & boundary I/O)");

    // 3. Generational HandleTable ABA detection & strict rights attenuation
    {
        let mut table = HandleTable::new();
        let vmo = Vmo::create(4096).expect("vmo");
        let h1 = table
            .insert(KObject::Vmo(vmo), Rights::DEFAULT_VMO)
            .expect("insert");
        // Attenuate to READ-only
        let h_ro = table.duplicate(h1, Rights::READ).expect("duplicate RO");
        assert!(table.get_with_rights(h_ro, Rights::READ).is_ok());
        assert_eq!(
            table.get_with_rights(h_ro, Rights::WRITE).err(),
            Some(Status::RightsViolation)
        );
        // Close h1 and re-insert into same slot -> generation must differ (ABA protection!)
        table.close(h1).expect("close");
        let vmo2 = Vmo::create(4096).expect("vmo2");
        let h2 = table
            .insert(KObject::Vmo(vmo2), Rights::DEFAULT_VMO)
            .expect("reinsert");
        assert_eq!(h1.index(), h2.index());
        assert_ne!(h1.generation(), h2.generation());
        assert_eq!(
            table.get_with_rights(h1, Rights::READ).err(),
            Some(Status::InvalidHandle)
        );
    }
    crate::kprintln!("  [PASS] cap::HandleTable (generational ABA defense & rights attenuation)");

    // 4. Channel IPC + Capability Transfer + Async Port Binding
    {
        let (ep_a, ep_b) = ChannelEndpoint::create_pair();
        let port = Port::create();
        ep_b.bind_port(&port, 0xCAFE_BABE, Signals::READABLE | Signals::PEER_CLOSED);

        // Prepare a VMO capability to delegate over the channel
        let mut sender_table = HandleTable::new();
        let vmo = Vmo::create(4096).expect("vmo");
        vmo.write(0, b"delegated-secret").expect("write");
        let h_vmo = sender_table
            .insert(KObject::Vmo(vmo), Rights::READ | Rights::TRANSFER)
            .expect("insert");
        let cap = sender_table
            .take_with_rights(h_vmo, Rights::TRANSFER)
            .expect("take");

        ep_a.send(b"hello-zirvos".to_vec(), vec![cap])
            .expect("channel send");

        // Port must have immediately received the READABLE event packet
        let pkt = port.try_pop().expect("port packet");
        assert_eq!(pkt.key, 0xCAFE_BABE);
        assert!(Signals(pkt.observed_signals).intersects(Signals::READABLE));

        // Receive message + transferred VMO capability on peer endpoint
        let msg = ep_b.recv(64, 4).expect("channel recv");
        assert_eq!(&msg.bytes, b"hello-zirvos");
        assert_eq!(msg.handles.len(), 1);
        let recv_vmo = msg.handles[0].object.as_vmo().expect("vmo cap");
        let mut out = [0u8; 16];
        recv_vmo.read(0, &mut out).expect("read delegated vmo");
        assert_eq!(&out, b"delegated-secret");

        // Drop ep_a -> ep_b must observe PEER_CLOSED
        drop(ep_a);
        assert_eq!(ep_b.recv(64, 4).err(), Some(Status::PeerClosed));
    }
    crate::kprintln!("  [PASS] object::Channel + object::Port (IPC, cap delegation, async notify)");

    // 5. Immediate Timer -> Port delivery
    {
        let port = Port::create();
        let timer = Timer::create();
        timer.bind_port(&port, 0x71AE_0001, Signals::TIMER_SIGNALED);
        timer.set_after(0);
        let pkt = port.try_pop().expect("timer packet");
        assert_eq!(pkt.key, 0x71AE_0001);
        assert!(Signals(pkt.observed_signals).intersects(Signals::TIMER_SIGNALED));
    }
    crate::kprintln!("  [PASS] object::Timer (async deadline -> Port delivery)");

    // 6. First-class Pipe streaming + PEER_CLOSED EOF
    {
        let (rx, tx) = PipeEndpoint::create_pair(1024);
        assert_eq!(tx.write(b"zirvium-pipe-data").expect("pipe write"), 17);
        let mut buf = [0u8; 32];
        let n = rx.read(&mut buf).expect("pipe read");
        assert_eq!(&buf[..n], b"zirvium-pipe-data");
        drop(tx);
        assert_eq!(rx.read(&mut buf).err(), Some(Status::PeerClosed));
    }
    crate::kprintln!("  [PASS] object::Pipe (capability stream & EOF signaling)");

    // 7. Non-POSIX Typed Object Store read/write/delete
    {
        store::write("selftest/probe", b"zirvium-ok").expect("store write");
        assert_eq!(store::read("selftest/probe").expect("store read"), b"zirvium-ok");
        store::delete("selftest/probe").expect("store delete");
    }
    crate::kprintln!("  [PASS] store::ObjStore (non-POSIX typed object repository)");

    // 8. Pure-Rust RFC 8439 ChaCha20-Poly1305 AEAD & RFC 4231 HMAC-SHA256 self-test
    assert!(
        crate::zirvfs::crypto::selftest_crypto(),
        "RFC 8439 ChaCha20-Poly1305 / HMAC-SHA256 self-test failed"
    );
    crate::kprintln!("  [PASS] crypto::AEAD (RFC 8439 ChaCha20-Poly1305 + HMAC-SHA256 vectors)");

    // 9. Unified VFS RAM tmpfs (/tmp) & Read-Only RootFS enforcement
    {
        crate::zirvfs::write_file("/tmp/_selftest.tmp", b"tmpfs-ram-ok").expect("tmpfs write");
        assert_eq!(
            crate::zirvfs::read_file("/tmp/_selftest.tmp").expect("tmpfs read"),
            b"tmpfs-ram-ok"
        );
        crate::zirvfs::delete_file("/tmp/_selftest.tmp").expect("tmpfs delete");
        // Sealed `/` rootfs must reject writes with Status::ReadOnly
        assert_eq!(
            crate::zirvfs::write_file("/etc/_forbidden", b"no").err(),
            Some(Status::ReadOnly)
        );
    }
    crate::kprintln!("  [PASS] zirvfs::VFS (RAM /tmp tmpfs R/W + sealed / Read-Only guard)");
    crate::kprintln!("[selftest] All 9 Zirvium kernel & security self-tests PASSED!");
}
