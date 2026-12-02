//! x86_64 Global Descriptor Table (GDT) and Task State Segment (TSS).
//!
//! Segment layout is engineered to satisfy the exact `SYSCALL`/`SYSRET` `IA32_STAR` invariant:
//! - `0x00`: Null
//! - `0x08`: Kernel Code 64-bit (`CS` on `SYSCALL`)
//! - `0x10`: Kernel Data 64-bit (`SS` on `SYSCALL`)
//! - `0x18`: User Data 64-bit (`SS = 0x1B` on `SYSRET`)
//! - `0x20`: User Code 64-bit (`CS = 0x23` on `SYSRET`)
//! - `0x28`: 64-bit TSS descriptor (16 bytes: slots 5 & 6)

use core::arch::asm;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_DS: u16 = 0x18 | 3; // 0x1B
pub const USER_CS: u16 = 0x20 | 3; // 0x23
pub const TSS_SEL: u16 = 0x28;

/// Dedicated IST stack size (16 KiB each) for Double Fault & NMI isolation.
const IST_STACK_SIZE: usize = 16 * 1024;

#[repr(C, align(16))]
struct IstStack([u8; IST_STACK_SIZE]);

static mut DOUBLE_FAULT_STACK: IstStack = IstStack([0; IST_STACK_SIZE]);
static mut NMI_STACK: IstStack = IstStack([0; IST_STACK_SIZE]);

#[repr(C, packed)]
pub struct TaskStateSegment {
    _reserved0: u32,
    pub rsp: [u64; 3],
    _reserved1: u64,
    pub ist: [u64; 7],
    _reserved2: u64,
    _reserved3: u16,
    pub iomap_base: u16,
}

impl TaskStateSegment {
    const fn new() -> Self {
        Self {
            _reserved0: 0,
            rsp: [0; 3],
            _reserved1: 0,
            ist: [0; 7],
            _reserved2: 0,
            _reserved3: 0,
            iomap_base: core::mem::size_of::<TaskStateSegment>() as u16,
        }
    }
}

#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

#[repr(C, align(16))]
struct GdtTable {
    entries: [u64; 7],
}

static mut TSS: TaskStateSegment = TaskStateSegment::new();
static mut GDT: GdtTable = GdtTable { entries: [0; 7] };

/// Build and load the 64-bit GDT and TSS with dedicated IST stacks.
pub fn init(initial_rsp0: u64) {
    unsafe {
        let df_top = core::ptr::addr_of!(DOUBLE_FAULT_STACK.0) as u64 + IST_STACK_SIZE as u64;
        let nmi_top = core::ptr::addr_of!(NMI_STACK.0) as u64 + IST_STACK_SIZE as u64;

        let tss = core::ptr::addr_of_mut!(TSS);
        (*tss).rsp[0] = initial_rsp0;
        (*tss).ist[0] = df_top;  // IST1: Double Fault
        (*tss).ist[1] = nmi_top; // IST2: NMI

        let tss_addr = tss as u64;
        let tss_limit = (core::mem::size_of::<TaskStateSegment>() - 1) as u64;

        // 64-bit TSS descriptor spans two 8-byte GDT slots.
        let tss_low: u64 = (tss_limit & 0xFFFF)
            | ((tss_addr & 0xFF_FFFF) << 16)
            | (0x9u64 << 40) // Available 64-bit TSS
            | (1u64 << 47)   // Present
            | (((tss_limit >> 16) & 0xF) << 48)
            | (((tss_addr >> 24) & 0xFF) << 56);
        let tss_high: u64 = tss_addr >> 32;

        let gdt = core::ptr::addr_of_mut!(GDT);
        (*gdt).entries[0] = 0x0000_0000_0000_0000; // Null
        (*gdt).entries[1] = 0x00AF_9A00_0000_FFFF; // 0x08: Kernel Code 64-bit (DPL=0, L=1)
        (*gdt).entries[2] = 0x00CF_9200_0000_FFFF; // 0x10: Kernel Data 64-bit (DPL=0)
        (*gdt).entries[3] = 0x00CF_F200_0000_FFFF; // 0x18: User Data 64-bit (DPL=3)
        (*gdt).entries[4] = 0x00AF_FA00_0000_FFFF; // 0x20: User Code 64-bit (DPL=3, L=1)
        (*gdt).entries[5] = tss_low;               // 0x28: TSS low
        (*gdt).entries[6] = tss_high;              // 0x30: TSS high

        let gdtr = DescriptorTablePointer {
            limit: (core::mem::size_of::<GdtTable>() - 1) as u16,
            base: gdt as u64,
        };

        // Load GDT, reload CS via far return (`retfq`), reload data segments, and load TR.
        asm!(
            "lgdt [{gdtr}]",
            "push {kcs}",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "mov ds, {kds:x}",
            "mov es, {kds:x}",
            "mov ss, {kds:x}",
            "xor eax, eax",
            "mov fs, ax",
            "ltr {tss:x}",
            gdtr = in(reg) &gdtr,
            kcs = in(reg) KERNEL_CS as u64,
            kds = in(reg) KERNEL_DS as u32,
            tss = in(reg) TSS_SEL as u32,
            out("rax") _,
            options(preserves_flags)
        );
    }
}

/// Update TSS `RSP0` for Ring-3 -> Ring-0 trap stack switching.
#[inline]
pub fn set_rsp0(rsp0: u64) {
    unsafe {
        let tss = core::ptr::addr_of_mut!(TSS);
        (*tss).rsp[0] = rsp0;
    }
}

/// Load the shared kernel 64-bit GDT segments on an Application Processor (AP).
pub fn load_kernel_segments_on_ap() {
    unsafe {
        let gdtr = DescriptorTablePointer {
            limit: (core::mem::size_of::<GdtTable>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };
        asm!(
            "lgdt [{gdtr}]",
            "push {kcs}",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "mov ds, {kds:x}",
            "mov es, {kds:x}",
            "mov ss, {kds:x}",
            "xor eax, eax",
            "mov fs, ax",
            "mov gs, ax",
            gdtr = in(reg) &gdtr,
            kcs = in(reg) KERNEL_CS as u64,
            kds = in(reg) KERNEL_DS as u32,
            out("rax") _,
            options(preserves_flags)
        );
    }
}
