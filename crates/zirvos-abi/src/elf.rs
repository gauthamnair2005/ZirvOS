//! Minimal, zero-copy ELF64 parser shared between `zirvos-boot` and `zirvos-kernel`.

/// ELF magic bytes: `\x7FELF`.
pub const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];

/// 64-bit ELF class.
pub const ELFCLASS64: u8 = 2;

/// Little-endian encoding.
pub const ELFDATA2LSB: u8 = 1;

/// x86_64 machine type.
pub const EM_X86_64: u16 = 62;

/// Loadable program header segment.
pub const PT_LOAD: u32 = 1;

/// Program header segment permission flags.
pub const PF_X: u32 = 1 << 0;
pub const PF_W: u32 = 1 << 1;
pub const PF_R: u32 = 1 << 2;

/// ELF64 file header.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Elf64Header {
    pub e_ident: [u8; 16],
    pub e_type: u16,
    pub e_machine: u16,
    pub e_version: u32,
    pub e_entry: u64,
    pub e_phoff: u64,
    pub e_shoff: u64,
    pub e_flags: u32,
    pub e_ehsize: u16,
    pub e_phentsize: u16,
    pub e_phnum: u16,
    pub e_shentsize: u16,
    pub e_shnum: u16,
    pub e_shstrndx: u16,
}

/// ELF64 program header.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Elf64ProgramHeader {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

/// Errors encountered while validating an ELF64 image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    TooSmall,
    BadMagic,
    UnsupportedClass,
    UnsupportedEndian,
    UnsupportedMachine,
    InvalidProgramHeaders,
}

/// Validated view over an in-memory ELF64 binary.
pub struct Elf64<'a> {
    data: &'a [u8],
    header: Elf64Header,
}

impl<'a> Elf64<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ElfError> {
        if data.len() < core::mem::size_of::<Elf64Header>() {
            return Err(ElfError::TooSmall);
        }
        // Safety: length verified above; unaligned read handles arbitrary byte slices safely.
        let header = unsafe { core::ptr::read_unaligned(data.as_ptr() as *const Elf64Header) };

        if header.e_ident[0..4] != ELF_MAGIC {
            return Err(ElfError::BadMagic);
        }
        if header.e_ident[4] != ELFCLASS64 {
            return Err(ElfError::UnsupportedClass);
        }
        if header.e_ident[5] != ELFDATA2LSB {
            return Err(ElfError::UnsupportedEndian);
        }
        if header.e_machine != EM_X86_64 {
            return Err(ElfError::UnsupportedMachine);
        }

        let ph_size = core::mem::size_of::<Elf64ProgramHeader>();
        if (header.e_phentsize as usize) < ph_size {
            return Err(ElfError::InvalidProgramHeaders);
        }
        let ph_end = (header.e_phoff as usize)
            .checked_add((header.e_phnum as usize) * (header.e_phentsize as usize))
            .ok_or(ElfError::InvalidProgramHeaders)?;
        if ph_end > data.len() {
            return Err(ElfError::InvalidProgramHeaders);
        }

        Ok(Self { data, header })
    }

    #[inline]
    pub fn entry_point(&self) -> u64 {
        self.header.e_entry
    }

    #[inline]
    pub fn program_header_count(&self) -> usize {
        self.header.e_phnum as usize
    }

    pub fn program_header(&self, index: usize) -> Option<Elf64ProgramHeader> {
        if index >= self.header.e_phnum as usize {
            return None;
        }
        let off = (self.header.e_phoff as usize) + index * (self.header.e_phentsize as usize);
        let ph = unsafe {
            core::ptr::read_unaligned(self.data.as_ptr().add(off) as *const Elf64ProgramHeader)
        };
        Some(ph)
    }

    pub fn segment_data(&self, ph: &Elf64ProgramHeader) -> Option<&'a [u8]> {
        let start = ph.p_offset as usize;
        let end = start.checked_add(ph.p_filesz as usize)?;
        self.data.get(start..end)
    }
}
