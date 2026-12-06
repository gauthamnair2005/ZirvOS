//! x86_64 Interrupt Descriptor Table (IDT) & full-state TrapFrame dispatch.
//!
//! Uses assembly trampolines to capture all 15 general-purpose registers, vector,
//! error code, and hardware `iretq` frame, handling `SWAPGS` cleanly whenever a trap
//! crosses from Ring 3 into Ring 0.

use crate::arch::gdt::KERNEL_CS;
use core::arch::{asm, global_asm};

pub const IRQ_BASE: u8 = 32;
pub const IRQ_TIMER_VECTOR: u8 = 32;
pub const IRQ_KEYBOARD_VECTOR: u8 = 33;
pub const IRQ_SERIAL_VECTOR: u8 = 36;
pub const IRQ_MOUSE_VECTOR: u8 = 44;
pub const IRQ_SPURIOUS_VECTOR: u8 = 0xFF;

/// Complete CPU register state saved on the kernel stack upon interrupt/exception.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            zero: 0,
        }
    }

    fn new(handler: u64, ist: u8, dpl: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector: KERNEL_CS,
            ist: ist & 0x7,
            type_attr: 0x8E | ((dpl & 3) << 5), // Present | 64-bit Interrupt Gate
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            zero: 0,
        }
    }
}

#[repr(C, packed)]
struct Idtr {
    limit: u16,
    base: u64,
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::missing(); 256];

// Generate assembly stubs for all 32 CPU exceptions, IRQs 32..48, and spurious 0xFF.
global_asm!(
    r#"
.macro ISR_NOERR vec
.global isr_stub_\vec
isr_stub_\vec:
    push 0
    push \vec
    jmp isr_common_trampoline
.endm

.macro ISR_ERR vec
.global isr_stub_\vec
isr_stub_\vec:
    push \vec
    jmp isr_common_trampoline
.endm

ISR_NOERR 0
ISR_NOERR 1
ISR_NOERR 2
ISR_NOERR 3
ISR_NOERR 4
ISR_NOERR 5
ISR_NOERR 6
ISR_NOERR 7
ISR_ERR   8
ISR_NOERR 9
ISR_ERR   10
ISR_ERR   11
ISR_ERR   12
ISR_ERR   13
ISR_ERR   14
ISR_NOERR 15
ISR_NOERR 16
ISR_ERR   17
ISR_NOERR 18
ISR_NOERR 19
ISR_NOERR 20
ISR_ERR   21
ISR_NOERR 22
ISR_NOERR 23
ISR_NOERR 24
ISR_NOERR 25
ISR_NOERR 26
ISR_NOERR 27
ISR_NOERR 28
ISR_ERR   29
ISR_ERR   30
ISR_NOERR 31

ISR_NOERR 32
ISR_NOERR 33
ISR_NOERR 34
ISR_NOERR 35
ISR_NOERR 36
ISR_NOERR 37
ISR_NOERR 38
ISR_NOERR 39
ISR_NOERR 40
ISR_NOERR 41
ISR_NOERR 42
ISR_NOERR 43
ISR_NOERR 44
ISR_NOERR 45
ISR_NOERR 46
ISR_NOERR 47
ISR_NOERR 255

isr_common_trampoline:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15

    // Swap GS if trapping from Ring 3 (CS at offset 18 * 8 = 144)
    test qword ptr [rsp + 144], 3
    jz 1f
    swapgs
1:
    cld
    mov rdi, rsp
    call zirvos_trap_dispatch

    // Swap GS back if returning to Ring 3
    test qword ptr [rsp + 144], 3
    jz 2f
    swapgs
2:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16 // pop vector and error_code
    iretq
"#
);

extern "C" {
    fn isr_stub_0();
    fn isr_stub_1();
    fn isr_stub_2();
    fn isr_stub_3();
    fn isr_stub_4();
    fn isr_stub_5();
    fn isr_stub_6();
    fn isr_stub_7();
    fn isr_stub_8();
    fn isr_stub_9();
    fn isr_stub_10();
    fn isr_stub_11();
    fn isr_stub_12();
    fn isr_stub_13();
    fn isr_stub_14();
    fn isr_stub_15();
    fn isr_stub_16();
    fn isr_stub_17();
    fn isr_stub_18();
    fn isr_stub_19();
    fn isr_stub_20();
    fn isr_stub_21();
    fn isr_stub_22();
    fn isr_stub_23();
    fn isr_stub_24();
    fn isr_stub_25();
    fn isr_stub_26();
    fn isr_stub_27();
    fn isr_stub_28();
    fn isr_stub_29();
    fn isr_stub_30();
    fn isr_stub_31();
    fn isr_stub_32();
    fn isr_stub_33();
    fn isr_stub_34();
    fn isr_stub_35();
    fn isr_stub_36();
    fn isr_stub_37();
    fn isr_stub_38();
    fn isr_stub_39();
    fn isr_stub_40();
    fn isr_stub_41();
    fn isr_stub_42();
    fn isr_stub_43();
    fn isr_stub_44();
    fn isr_stub_45();
    fn isr_stub_46();
    fn isr_stub_47();
    fn isr_stub_255();
}

/// Populate and load the 256-entry IDT.
pub fn init() {
    let stubs: [unsafe extern "C" fn(); 48] = [
        isr_stub_0, isr_stub_1, isr_stub_2, isr_stub_3, isr_stub_4, isr_stub_5, isr_stub_6,
        isr_stub_7, isr_stub_8, isr_stub_9, isr_stub_10, isr_stub_11, isr_stub_12, isr_stub_13,
        isr_stub_14, isr_stub_15, isr_stub_16, isr_stub_17, isr_stub_18, isr_stub_19, isr_stub_20,
        isr_stub_21, isr_stub_22, isr_stub_23, isr_stub_24, isr_stub_25, isr_stub_26, isr_stub_27,
        isr_stub_28, isr_stub_29, isr_stub_30, isr_stub_31, isr_stub_32, isr_stub_33, isr_stub_34,
        isr_stub_35, isr_stub_36, isr_stub_37, isr_stub_38, isr_stub_39, isr_stub_40, isr_stub_41,
        isr_stub_42, isr_stub_43, isr_stub_44, isr_stub_45, isr_stub_46, isr_stub_47,
    ];

    unsafe {
        let idt = core::ptr::addr_of_mut!(IDT);
        for (vec, stub) in stubs.iter().enumerate() {
            let ist = match vec {
                8 => 1, // Double Fault -> IST1
                2 => 2, // NMI -> IST2
                _ => 0,
            };
            let dpl = if vec == 3 { 3 } else { 0 }; // Allow Ring-3 `int3` breakpoint
            (*idt)[vec] = IdtEntry::new(*stub as usize as u64, ist, dpl);
        }
        (*idt)[255] = IdtEntry::new(isr_stub_255 as *const () as usize as u64, 0, 0);

        let idtr = Idtr {
            limit: (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: idt as u64,
        };
        asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
    }
}

/// Load the already-initialized shared IDT onto an Application Processor (AP).
pub fn load_on_ap() {
    unsafe {
        let idtr = Idtr {
            limit: (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: core::ptr::addr_of!(IDT) as u64,
        };
        asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags));
    }
}

fn exception_name(vector: u64) -> &'static str {
    match vector {
        0 => "Divide-by-Zero (#DE)",
        1 => "Debug (#DB)",
        2 => "Non-Maskable Interrupt (NMI)",
        3 => "Breakpoint (#BP)",
        4 => "Overflow (#OF)",
        5 => "Bound Range Exceeded (#BR)",
        6 => "Invalid Opcode (#UD)",
        7 => "Device Not Available (#NM)",
        8 => "Double Fault (#DF)",
        10 => "Invalid TSS (#TS)",
        11 => "Segment Not Present (#NP)",
        12 => "Stack-Segment Fault (#SS)",
        13 => "General Protection Fault (#GP)",
        14 => "Page Fault (#PF)",
        16 => "x87 Floating-Point (#MF)",
        17 => "Alignment Check (#AC)",
        18 => "Machine Check (#MC)",
        19 => "SIMD Floating-Point (#XM)",
        20 => "Virtualization (#VE)",
        21 => "Control Protection (#CP)",
        _ => "Unknown Exception",
    }
}

/// Central C-ABI trap handler invoked by `isr_common_trampoline`.
#[no_mangle]
extern "C" fn zirvos_trap_dispatch(frame: &mut TrapFrame) {
    match frame.vector as u8 {
        IRQ_TIMER_VECTOR => {
            crate::arch::apic::eoi(IRQ_TIMER_VECTOR);
            crate::sched::on_timer_tick();
        }
        IRQ_KEYBOARD_VECTOR => {
            crate::drivers::keyboard::handle_irq();
            crate::arch::apic::eoi(IRQ_KEYBOARD_VECTOR);
        }
        IRQ_SERIAL_VECTOR => {
            crate::drivers::keyboard::handle_serial_irq();
            crate::arch::apic::eoi(IRQ_SERIAL_VECTOR);
        }
        IRQ_MOUSE_VECTOR => {
            crate::drivers::mouse::handle_irq();
            crate::arch::apic::eoi(IRQ_MOUSE_VECTOR);
        }
        IRQ_SPURIOUS_VECTOR => {
            // Spurious APIC interrupts must not issue EOI.
        }
        32..=47 => {
            crate::arch::apic::eoi(frame.vector as u8);
        }
        3 => {
            crate::kprintln!("[trap] Breakpoint (#BP) at RIP={:#018x}", frame.rip);
        }
        _ => {
            let from_user = (frame.cs & 3) == 3;
            let cr2 = if frame.vector == 14 {
                crate::arch::read_cr2()
            } else {
                0
            };

            if from_user {
                crate::drivers::console::set_ui_takeover(false);
                crate::drivers::console::set_splash_mode(false);
                crate::kprintln!(
                    "\n[fault] User task fault: {} (vec={}, err={:#x}, rip={:#018x}, cr2={:#018x})",
                    exception_name(frame.vector),
                    frame.vector,
                    frame.error_code,
                    frame.rip,
                    cr2
                );
                crate::sched::exit_current_thread(-128 - (frame.vector as i64));
            } else {
                crate::drivers::console::set_ui_takeover(false);
                crate::drivers::console::set_splash_mode(false);
                crate::kprintln!(
                    "\n================ KERNEL EXCEPTION ================\n\
                     Exception : {} (vector {}, err={:#x})\n\
                     RIP       : {:#018x}   CS={:#x}  RFLAGS={:#018x}\n\
                     RSP       : {:#018x}   SS={:#x}  CR2={:#018x}\n\
                     RAX={:#018x} RBX={:#018x} RCX={:#018x} RDX={:#018x}\n\
                     RSI={:#018x} RDI={:#018x} RBP={:#018x} R8 ={:#018x}\n\
                     ==================================================",
                    exception_name(frame.vector),
                    frame.vector,
                    frame.error_code,
                    frame.rip,
                    frame.cs,
                    frame.rflags,
                    frame.rsp,
                    frame.ss,
                    cr2,
                    frame.rax,
                    frame.rbx,
                    frame.rcx,
                    frame.rdx,
                    frame.rsi,
                    frame.rdi,
                    frame.rbp,
                    frame.r8
                );
                loop {
                    crate::arch::disable_interrupts();
                    crate::arch::hlt();
                }
            }
        }
    }
}
