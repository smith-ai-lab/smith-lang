//! The ELF writer the Linux targets share: a static executable of one
//! segment that maps the whole file, with the code right after the headers.

/// Where the executable is loaded.
const BASE: u64 = 0x40_0000;
const ELF_HEADER_SIZE: usize = 64;
const PROGRAM_HEADER_SIZE: usize = 56;
pub const HEADERS_SIZE: usize = ELF_HEADER_SIZE + PROGRAM_HEADER_SIZE;

/// The machine an executable is for, as the ELF header names it.
#[derive(Clone, Copy)]
pub enum Machine {
    X86_64,
    Aarch64,
}

impl Machine {
    fn number(self) -> u16 {
        match self {
            Machine::X86_64 => 0x3e,
            Machine::Aarch64 => 0xb7,
        }
    }

    /// The alignment of the segment: the largest page the machine's kernel
    /// may use, so that the file maps on each of them.
    fn alignment(self) -> u64 {
        match self {
            Machine::X86_64 => 0x1000,
            Machine::Aarch64 => 0x1_0000,
        }
    }
}

/// The address the code is loaded at, which is also the entry.
pub const CODE_ADDRESS: u64 = BASE + HEADERS_SIZE as u64;

/// The executable that runs `code`, loaded at `CODE_ADDRESS`.
pub fn executable(machine: Machine, code: &[u8]) -> Vec<u8> {
    executable_at(machine, BASE, code)
}

/// The executable that runs `code`, loaded at `base + HEADERS_SIZE`.
pub fn executable_at(machine: Machine, base: u64, code: &[u8]) -> Vec<u8> {
    let entry = base + HEADERS_SIZE as u64;
    let mut out = Vec::with_capacity(HEADERS_SIZE + code.len());
    elf_header(&mut out, machine, entry);
    program_header(&mut out, machine, base, (HEADERS_SIZE + code.len()) as u64);
    out.extend_from_slice(code);
    out
}

fn elf_header(out: &mut Vec<u8>, machine: Machine, entry: u64) {
    out.extend_from_slice(&[0x7f, b'E', b'L', b'F']);
    // 64-bit, little-endian, ELF version 1, System V ABI, and padding.
    out.extend_from_slice(&[2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&2u16.to_le_bytes()); // an executable
    out.extend_from_slice(&machine.number().to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // version
    out.extend_from_slice(&entry.to_le_bytes()); // entry
    out.extend_from_slice(&(ELF_HEADER_SIZE as u64).to_le_bytes()); // program headers
    out.extend_from_slice(&0u64.to_le_bytes()); // no section headers
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&(ELF_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(PROGRAM_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // one program header
    out.extend_from_slice(&64u16.to_le_bytes()); // section header size
    out.extend_from_slice(&0u16.to_le_bytes()); // no sections
    out.extend_from_slice(&0u16.to_le_bytes()); // no section names
}

/// One segment, readable and executable, that maps the whole file.
fn program_header(out: &mut Vec<u8>, machine: Machine, base: u64, size: u64) {
    out.extend_from_slice(&1u32.to_le_bytes()); // a loadable segment
    out.extend_from_slice(&5u32.to_le_bytes()); // read and execute
    out.extend_from_slice(&0u64.to_le_bytes()); // file offset
    out.extend_from_slice(&base.to_le_bytes()); // virtual address
    out.extend_from_slice(&base.to_le_bytes()); // physical address
    out.extend_from_slice(&size.to_le_bytes()); // size in the file
    out.extend_from_slice(&size.to_le_bytes()); // size in memory
    out.extend_from_slice(&machine.alignment().to_le_bytes());
}

/// Writes a static ELF executable with a read-execute code segment and a
/// zero-initialized read-write BSS segment (`p_filesz = 0`, `p_memsz = bss_bytes`)
/// for process-wide writable slots (such as cached CPU feature flags).
///
/// `build_code` receives `(code_vaddr, bss_vaddr)` and returns the finalized
/// machine code + read-only data bytes (whose length must equal `code_len`).
pub fn executable_with_bss<F>(
    machine: Machine,
    code_len: usize,
    bss_bytes: u64,
    build_code: F,
) -> (Vec<u8>, u64)
where
    F: FnOnce(u64, u64) -> Vec<u8>,
{
    const PHDR_COUNT: u16 = 2;
    let headers_size = ELF_HEADER_SIZE + usize::from(PHDR_COUNT) * PROGRAM_HEADER_SIZE;
    let code_vaddr = BASE + headers_size as u64;
    let rx_size = (headers_size + code_len) as u64;
    let align = machine.alignment();
    let bss_vaddr = (BASE + rx_size).next_multiple_of(align);
    let code = build_code(code_vaddr, bss_vaddr);
    assert_eq!(code.len(), code_len);

    let mut out = Vec::with_capacity(headers_size + code.len());
    // ELF header
    out.extend_from_slice(&[0x7f, b'E', b'L', b'F']);
    out.extend_from_slice(&[2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out.extend_from_slice(&machine.number().to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    out.extend_from_slice(&code_vaddr.to_le_bytes()); // e_entry
    out.extend_from_slice(&(ELF_HEADER_SIZE as u64).to_le_bytes()); // e_phoff
    out.extend_from_slice(&0u64.to_le_bytes()); // e_shoff
    out.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    out.extend_from_slice(&(ELF_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(PROGRAM_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&PHDR_COUNT.to_le_bytes());
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    // 1. PT_LOAD RX
    program_header(&mut out, machine, BASE, rx_size);
    // 2. PT_LOAD RW (pure BSS: p_offset = 0, p_filesz = 0, p_memsz = bss_bytes)
    out.extend_from_slice(&1u32.to_le_bytes()); // PT_LOAD
    out.extend_from_slice(&6u32.to_le_bytes()); // PF_R | PF_W
    out.extend_from_slice(&0u64.to_le_bytes()); // p_offset (0 % align == bss_vaddr % align)
    out.extend_from_slice(&bss_vaddr.to_le_bytes()); // p_vaddr
    out.extend_from_slice(&bss_vaddr.to_le_bytes()); // p_paddr
    out.extend_from_slice(&0u64.to_le_bytes()); // p_filesz
    out.extend_from_slice(&bss_bytes.to_le_bytes()); // p_memsz
    out.extend_from_slice(&align.to_le_bytes()); // p_align

    out.extend_from_slice(&code);
    (out, code_vaddr)
}

/// GOT slot index for `dlopen` in a dynamic ELF executable.
pub const DLOPEN_SLOT: usize = 0;
/// GOT slot index for `dlsym` in a dynamic ELF executable.
pub const DLSYM_SLOT: usize = 1;
/// GOT slot index for the 16-byte writable `gpu_state` cell (slots 2 and 3).
pub const GPU_STATE_SLOT: usize = 2;
/// Writable slot index for cached ARMv9 SME capability flags (slot 4).
pub const SME_CAPS_SLOT: usize = 4;
/// Writable slot index for the persistent `<parallel_for>` thread-pool pointer (slot 5).
pub const POOL_STATE_SLOT: usize = 5;

/// Writes a dynamic ELF executable that loads `libdl.so.2` and `libc.so.6`
/// through the platform dynamic linker so standalone GPU programs can call
/// `dlopen("libvulkan.so.1")` and `dlsym` directly without a C compiler.
///
/// `build_code` receives `(code_vaddr, got_vaddr)` and returns the finalized
/// machine code + read-only data bytes (whose length must equal `code_len`).
pub fn dynamic_executable<F>(machine: Machine, code_len: usize, build_code: F) -> (Vec<u8>, u64)
where
    F: FnOnce(u64, u64) -> Vec<u8>,
{
    const PHDR_COUNT: usize = 5;
    const PF_X: u32 = 1;
    const PF_W: u32 = 2;
    const PF_R: u32 = 4;

    let interp: &[u8] = match machine {
        Machine::X86_64 => b"/lib64/ld-linux-x86-64.so.2\0",
        Machine::Aarch64 => b"/lib/ld-linux-aarch64.so.1\0",
    };
    let r_glob_dat: u64 = match machine {
        Machine::X86_64 => 6,     // R_X86_64_GLOB_DAT
        Machine::Aarch64 => 1025, // R_AARCH64_GLOB_DAT
    };
    let align = machine.alignment();

    // Layout inside RX PT_LOAD (base = BASE):
    // [ELF header: 64][5 PHDRs: 280][PT_INTERP][.dynstr][.dynsym][.hash][.rela.dyn][code]
    let phdr_off = ELF_HEADER_SIZE;
    let phdr_size = PHDR_COUNT * PROGRAM_HEADER_SIZE;
    let interp_off = phdr_off + phdr_size;
    let interp_len = interp.len();

    let dynstr: &[u8] = b"\0libdl.so.2\0libc.so.6\0dlopen\0dlsym\0";
    // Offsets inside dynstr:
    // 1  = "libdl.so.2"
    // 12 = "libc.so.6"
    // 22 = "dlopen"
    // 29 = "dlsym"
    let dynstr_off = (interp_off + interp_len).next_multiple_of(8);
    let dynsym_off = (dynstr_off + dynstr.len()).next_multiple_of(8);
    let dynsym_size = 3 * 24; // NULL, dlopen, dlsym
    let hash_off = dynsym_off + dynsym_size;
    let hash_size = 6 * 4; // nbucket=1, nchain=3, bucket[0], chain[0..3]
    let rela_off = (hash_off + hash_size).next_multiple_of(8);
    let rela_size = 2 * 24; // dlopen, dlsym
    let code_off = (rela_off + rela_size).next_multiple_of(16);
    let rx_size = code_off + code_len;

    // Layout inside RW PT_LOAD:
    // [.dynamic: 11 entries * 16 = 176 bytes][.got: 4 slots * 8 = 32 bytes]
    let rw_file_off = (rx_size as u64).next_multiple_of(align);
    let rw_vaddr = BASE + rw_file_off;
    let dynamic_entries: usize = 11;
    let dynamic_size = (dynamic_entries * 16) as u64;
    let got_off_in_rw = dynamic_size;
    let got_vaddr = rw_vaddr + got_off_in_rw;
    let got_size: u64 = 6 * 8; // dlopen, dlsym, gpu_state[0..16], sme_caps, pool_state
    let rw_size = dynamic_size + got_size;

    let code_vaddr = BASE + code_off as u64;
    let code = build_code(code_vaddr, got_vaddr);
    assert_eq!(code.len(), code_len);

    let mut out = Vec::with_capacity((rw_file_off + rw_size) as usize);

    // ELF header
    out.extend_from_slice(&[0x7f, b'E', b'L', b'F']);
    out.extend_from_slice(&[2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out.extend_from_slice(&machine.number().to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    out.extend_from_slice(&code_vaddr.to_le_bytes()); // e_entry
    out.extend_from_slice(&(phdr_off as u64).to_le_bytes()); // e_phoff
    out.extend_from_slice(&0u64.to_le_bytes()); // e_shoff
    out.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    out.extend_from_slice(&(ELF_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(PROGRAM_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(PHDR_COUNT as u16).to_le_bytes());
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    let push_phdr = |buf: &mut Vec<u8>,
                     p_type: u32,
                     flags: u32,
                     off: u64,
                     vaddr: u64,
                     size: u64,
                     p_align: u64| {
        buf.extend_from_slice(&p_type.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&off.to_le_bytes());
        buf.extend_from_slice(&vaddr.to_le_bytes());
        buf.extend_from_slice(&vaddr.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&p_align.to_le_bytes());
    };

    // 1. PT_PHDR (6)
    push_phdr(
        &mut out,
        6,
        PF_R,
        phdr_off as u64,
        BASE + phdr_off as u64,
        phdr_size as u64,
        8,
    );
    // 2. PT_INTERP (3)
    push_phdr(
        &mut out,
        3,
        PF_R,
        interp_off as u64,
        BASE + interp_off as u64,
        interp_len as u64,
        1,
    );
    // 3. PT_LOAD RX (1)
    push_phdr(&mut out, 1, PF_R | PF_X, 0, BASE, rx_size as u64, align);
    // 4. PT_LOAD RW (1)
    push_phdr(
        &mut out,
        1,
        PF_R | PF_W,
        rw_file_off,
        rw_vaddr,
        rw_size,
        align,
    );
    // 5. PT_DYNAMIC (2)
    push_phdr(
        &mut out,
        2,
        PF_R | PF_W,
        rw_file_off,
        rw_vaddr,
        dynamic_size,
        8,
    );

    // PT_INTERP string
    assert_eq!(out.len(), interp_off);
    out.extend_from_slice(interp);

    // .dynstr
    out.resize(dynstr_off, 0);
    out.extend_from_slice(dynstr);

    // .dynsym (Elf64_Sym = 24 bytes)
    out.resize(dynsym_off, 0);
    // [0] NULL symbol
    out.extend_from_slice(&[0u8; 24]);
    // [1] dlopen (st_name = 22, STB_GLOBAL | STT_FUNC = 0x12)
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(&[0x12, 0, 0, 0]); // info, other, shndx(0)
    out.extend_from_slice(&0u64.to_le_bytes()); // st_value
    out.extend_from_slice(&0u64.to_le_bytes()); // st_size
    // [2] dlsym (st_name = 29, STB_GLOBAL | STT_FUNC = 0x12)
    out.extend_from_slice(&29u32.to_le_bytes());
    out.extend_from_slice(&[0x12, 0, 0, 0]);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());

    // .hash
    assert_eq!(out.len(), hash_off);
    out.extend_from_slice(&1u32.to_le_bytes()); // nbucket
    out.extend_from_slice(&3u32.to_le_bytes()); // nchain
    out.extend_from_slice(&0u32.to_le_bytes()); // bucket[0]
    out.extend_from_slice(&0u32.to_le_bytes()); // chain[0]
    out.extend_from_slice(&0u32.to_le_bytes()); // chain[1]
    out.extend_from_slice(&0u32.to_le_bytes()); // chain[2]

    // .rela.dyn (Elf64_Rela = 24 bytes)
    out.resize(rela_off, 0);
    // [0] dlopen -> got_vaddr + 0
    out.extend_from_slice(&got_vaddr.to_le_bytes());
    out.extend_from_slice(&((1u64 << 32) | r_glob_dat).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    // [1] dlsym -> got_vaddr + 8
    out.extend_from_slice(&(got_vaddr + 8).to_le_bytes());
    out.extend_from_slice(&((2u64 << 32) | r_glob_dat).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());

    // Code + rodata
    out.resize(code_off, 0);
    out.extend_from_slice(&code);
    assert_eq!(out.len(), rx_size);

    // RW segment: .dynamic + .got
    out.resize(rw_file_off as usize, 0);
    let push_dyn = |buf: &mut Vec<u8>, tag: u64, val: u64| {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&val.to_le_bytes());
    };
    push_dyn(&mut out, 1, 1); // DT_NEEDED "libdl.so.2"
    push_dyn(&mut out, 1, 12); // DT_NEEDED "libc.so.6"
    push_dyn(&mut out, 5, BASE + dynstr_off as u64); // DT_STRTAB
    push_dyn(&mut out, 6, BASE + dynsym_off as u64); // DT_SYMTAB
    push_dyn(&mut out, 10, dynstr.len() as u64); // DT_STRSZ
    push_dyn(&mut out, 11, 24); // DT_SYMENT
    push_dyn(&mut out, 4, BASE + hash_off as u64); // DT_HASH
    push_dyn(&mut out, 7, BASE + rela_off as u64); // DT_RELA
    push_dyn(&mut out, 8, rela_size as u64); // DT_RELASZ
    push_dyn(&mut out, 9, 24); // DT_RELAENT
    push_dyn(&mut out, 0, 0); // DT_NULL

    // .got (6 zero-initialized 8-byte slots: dlopen, dlsym, gpu_state[0..16], sme_caps, pool_state)
    out.extend_from_slice(&[0u8; 48]);
    assert_eq!(out.len() as u64, rw_file_off + rw_size);

    (out, code_vaddr)
}
