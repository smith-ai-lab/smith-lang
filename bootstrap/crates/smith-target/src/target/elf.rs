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

/// Writes an ELF64 relocatable object file (`ET_REL`, `.o`) from an
/// [`ObjectModule`](super::archive::ObjectModule), placing strong exported
/// C-ABI thunks in `.text` and each content-addressed shared function and
/// read-only datum in its own `GRP_COMDAT` section group (`SHT_GROUP`,
/// `STB_WEAK`, `STV_HIDDEN`) so linkers (`ld`, `lld`, `mold`) deduplicate
/// identical functions and constants across separately built static archives.
pub fn relocatable_object(machine: Machine, module: &super::archive::ObjectModule) -> Vec<u8> {
    use std::collections::HashMap;

    use super::archive::ObjectReloc;

    const SHT_PROGBITS: u32 = 1;
    const SHT_SYMTAB: u32 = 2;
    const SHT_STRTAB: u32 = 3;
    const SHT_RELA: u32 = 4;
    const SHT_GROUP: u32 = 17;
    const SHT_SYMTAB_SHNDX: u32 = 18;

    const SHF_ALLOC: u64 = 0x2;
    const SHF_EXECINSTR: u64 = 0x4;
    const SHF_INFO_LINK: u64 = 0x40;
    const SHF_GROUP: u64 = 0x200;

    const GRP_COMDAT: u32 = 1;
    const SHN_LORESERVE: u32 = 0xff00;
    const SHN_XINDEX: u16 = 0xffff;

    let num_funcs = module.shared_funcs.len();
    let num_data = module.shared_data.len();

    // Assign section indices in ELF-compliant order:
    //   [0]                          SHT_NULL
    //   [1..1+F]                     SHT_GROUP for shared_funcs
    //   [1+F..1+F+D]                 SHT_GROUP for shared_data
    //   [text_shndx]                 .text (strong exported C-ABI thunks)
    //   [func_shndx_base..+F]        .text.<symbol> (SHF_GROUP)
    //   [data_shndx_base..+D]        .rodata.<symbol> (SHF_GROUP)
    //   [note_shndx]                 .note.GNU-stack
    //   [symtab_shndx]               .symtab
    //   [strtab_shndx]               .strtab
    //   [shstrtab_shndx]             .shstrtab
    //   [rela_exports_shndx?]        .rela.text
    //   [rela_func_shndx[k]?]        .rela.text.<symbol> (SHF_GROUP)
    //   [symtab_shndx_sec?]          .symtab_shndx (only if total sections >= 0xff00)
    let func_group_base: u32 = 1;
    let data_group_base: u32 = func_group_base + num_funcs as u32;
    let text_shndx: u32 = data_group_base + num_data as u32;
    let func_shndx_base: u32 = text_shndx + 1;
    let data_shndx_base: u32 = func_shndx_base + num_funcs as u32;
    let note_shndx: u32 = data_shndx_base + num_data as u32;
    let symtab_shndx: u32 = note_shndx + 1;
    let strtab_shndx: u32 = symtab_shndx + 1;
    let shstrtab_shndx: u32 = strtab_shndx + 1;

    let mut next_shndx: u32 = shstrtab_shndx + 1;
    let rela_exports_shndx = if module.exports_relocs.is_empty() {
        None
    } else {
        let idx = next_shndx;
        next_shndx += 1;
        Some(idx)
    };
    let mut rela_func_shndxs: Vec<Option<u32>> = Vec::with_capacity(num_funcs);
    for u in &module.shared_funcs {
        if u.relocs.is_empty() {
            rela_func_shndxs.push(None);
        } else {
            let idx = next_shndx;
            next_shndx += 1;
            rela_func_shndxs.push(Some(idx));
        }
    }
    let needs_xindex = next_shndx >= SHN_LORESERVE;
    let symtab_xindex_shndx = if needs_xindex {
        let idx = next_shndx;
        next_shndx += 1;
        Some(idx)
    } else {
        None
    };
    let total_shnum = next_shndx;

    // Collect defined symbol names so we can identify undefined external symbols.
    let mut defined_names: HashMap<&str, ()> =
        HashMap::with_capacity(module.exports_symbols.len() + num_funcs + num_data);
    for s in &module.exports_symbols {
        defined_names.insert(s.name.as_str(), ());
    }
    for u in &module.shared_funcs {
        defined_names.insert(u.symbol.as_str(), ());
    }
    for d in &module.shared_data {
        defined_names.insert(d.symbol.as_str(), ());
    }

    let mut externs: Vec<String> = Vec::new();
    let mut collect_extern = |r: &ObjectReloc| {
        if let ObjectReloc::Call { symbol, .. } = r
            && !defined_names.contains_key(symbol.as_str())
            && !externs.contains(symbol)
        {
            externs.push(symbol.clone());
        }
    };
    for r in &module.exports_relocs {
        collect_extern(r);
    }
    for u in &module.shared_funcs {
        for r in &u.relocs {
            collect_extern(r);
        }
    }

    // Build .strtab and .symtab (+ optional .symtab_shndx table).
    let mut strtab = vec![0u8];
    let mut push_str = |s: &str| -> u32 {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        off
    };

    let mut symtab = Vec::new();
    let mut symtab_xindex: Vec<u32> = Vec::new();
    let mut push_sym = |name_off: u32, info: u8, other: u8, shndx: u32, value: u64, size: u64| {
        symtab.extend_from_slice(&name_off.to_le_bytes());
        symtab.push(info);
        symtab.push(other);
        let shndx16 = if shndx >= SHN_LORESERVE {
            SHN_XINDEX
        } else {
            shndx as u16
        };
        symtab.extend_from_slice(&shndx16.to_le_bytes());
        symtab.extend_from_slice(&value.to_le_bytes());
        symtab.extend_from_slice(&size.to_le_bytes());
        if needs_xindex {
            symtab_xindex.push(if shndx >= SHN_LORESERVE { shndx } else { 0 });
        }
    };

    // [0] NULL symbol
    push_sym(0, 0, 0, 0, 0, 0);

    // Local section symbols for shared_funcs that have Aarch64LocalPageAndOff relocs.
    let mut local_sec_sym: Vec<Option<u32>> = vec![None; num_funcs];
    let mut cur_sym_idx: u32 = 1;
    for (k, u) in module.shared_funcs.iter().enumerate() {
        if u.relocs
            .iter()
            .any(|r| matches!(r, ObjectReloc::Aarch64LocalPageAndOff { .. }))
        {
            push_sym(0, 0x03, 0, func_shndx_base + k as u32, 0, 0);
            local_sec_sym[k] = Some(cur_sym_idx);
            cur_sym_idx += 1;
        }
    }
    let first_global = cur_sym_idx;

    let mut sym_by_name: HashMap<&str, u32> =
        HashMap::with_capacity(module.exports_symbols.len() + num_funcs + num_data + externs.len());

    // Strong exported C-ABI thunks (STB_GLOBAL | STT_FUNC, STV_DEFAULT).
    for s in &module.exports_symbols {
        let off = push_str(&s.name);
        push_sym(off, 0x12, 0, text_shndx, s.offset as u64, s.size as u64);
        sym_by_name.insert(s.name.as_str(), cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Shared COMDAT functions (STB_WEAK | STT_FUNC = 0x22, STV_HIDDEN = 2).
    let mut func_sym_idxs: Vec<u32> = Vec::with_capacity(num_funcs);
    for (k, u) in module.shared_funcs.iter().enumerate() {
        let off = push_str(&u.symbol);
        push_sym(
            off,
            0x22,
            2,
            func_shndx_base + k as u32,
            0,
            u.code.len() as u64,
        );
        sym_by_name.insert(u.symbol.as_str(), cur_sym_idx);
        func_sym_idxs.push(cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Shared COMDAT rodata (STB_WEAK | STT_OBJECT = 0x21, STV_HIDDEN = 2).
    let mut data_sym_idxs: Vec<u32> = Vec::with_capacity(num_data);
    for (k, d) in module.shared_data.iter().enumerate() {
        let off = push_str(&d.symbol);
        push_sym(
            off,
            0x21,
            2,
            data_shndx_base + k as u32,
            0,
            d.bytes.len() as u64,
        );
        sym_by_name.insert(d.symbol.as_str(), cur_sym_idx);
        data_sym_idxs.push(cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Undefined external symbols (STB_GLOBAL | STT_NOTYPE = 0x10).
    for name in &externs {
        let off = push_str(name);
        push_sym(off, 0x10, 0, 0, 0, 0);
        sym_by_name.insert(name.as_str(), cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Helper to encode a list of ObjectReloc into Elf64_Rela bytes.
    let encode_rela = |relocs: &[ObjectReloc], local_sym: Option<u32>| -> Vec<u8> {
        let mut buf = Vec::with_capacity(relocs.len() * 24);
        for r in relocs {
            match r {
                ObjectReloc::Call {
                    at,
                    symbol,
                    is_jump,
                    ..
                } => {
                    let sym_idx = u64::from(sym_by_name[symbol.as_str()]);
                    let (rtype, addend): (u64, i64) = match machine {
                        Machine::X86_64 => (4, -4), // R_X86_64_PLT32
                        Machine::Aarch64 => (if *is_jump { 282 } else { 283 }, 0),
                    };
                    buf.extend_from_slice(&(*at as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | rtype).to_le_bytes());
                    buf.extend_from_slice(&addend.to_le_bytes());
                }
                ObjectReloc::X64PcRel32 { at, symbol } => {
                    let sym_idx = u64::from(sym_by_name[symbol.as_str()]);
                    // R_X86_64_PC32 (2), addend -4
                    buf.extend_from_slice(&(*at as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | 2).to_le_bytes());
                    buf.extend_from_slice(&(-4i64).to_le_bytes());
                }
                ObjectReloc::Aarch64SymPageAndOff { at, symbol } => {
                    let sym_idx = u64::from(sym_by_name[symbol.as_str()]);
                    // R_AARCH64_ADR_PREL_PG_HI21 (275) + R_AARCH64_ADD_ABS_LO12_NC (277)
                    buf.extend_from_slice(&(*at as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | 275).to_le_bytes());
                    buf.extend_from_slice(&0i64.to_le_bytes());
                    buf.extend_from_slice(&((*at + 4) as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | 277).to_le_bytes());
                    buf.extend_from_slice(&0i64.to_le_bytes());
                }
                ObjectReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                    let sym_idx = u64::from(local_sym.expect("local section symbol"));
                    let addend = *target_offset as i64;
                    buf.extend_from_slice(&(*at as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | 275).to_le_bytes());
                    buf.extend_from_slice(&addend.to_le_bytes());
                    buf.extend_from_slice(&((*at + 4) as u64).to_le_bytes());
                    buf.extend_from_slice(&((sym_idx << 32) | 277).to_le_bytes());
                    buf.extend_from_slice(&addend.to_le_bytes());
                }
            }
        }
        buf
    };

    let rela_exports = if rela_exports_shndx.is_some() {
        encode_rela(&module.exports_relocs, None)
    } else {
        Vec::new()
    };
    let rela_funcs: Vec<Vec<u8>> = module
        .shared_funcs
        .iter()
        .enumerate()
        .map(|(k, u)| {
            if rela_func_shndxs[k].is_some() {
                encode_rela(&u.relocs, local_sec_sym[k])
            } else {
                Vec::new()
            }
        })
        .collect();

    // Build SHT_GROUP payloads.
    let mut func_groups: Vec<Vec<u8>> = Vec::with_capacity(num_funcs);
    for (k, rela_sh) in rela_func_shndxs.iter().enumerate() {
        let mut g = Vec::with_capacity(12);
        g.extend_from_slice(&GRP_COMDAT.to_le_bytes());
        g.extend_from_slice(&(func_shndx_base + k as u32).to_le_bytes());
        if let Some(rsh) = *rela_sh {
            g.extend_from_slice(&rsh.to_le_bytes());
        }
        func_groups.push(g);
    }
    let mut data_groups: Vec<Vec<u8>> = Vec::with_capacity(num_data);
    for k in 0..num_data {
        let mut g = Vec::with_capacity(8);
        g.extend_from_slice(&GRP_COMDAT.to_le_bytes());
        g.extend_from_slice(&(data_shndx_base + k as u32).to_le_bytes());
        data_groups.push(g);
    }

    // Build .shstrtab.
    let mut shstrtab = vec![0u8];
    let mut push_shstr = |s: &[u8]| -> u32 {
        let off = shstrtab.len() as u32;
        shstrtab.extend_from_slice(s);
        shstrtab.push(0);
        off
    };
    let sh_group_name = push_shstr(b".group");
    let sh_text_name = push_shstr(b".text");
    let sh_note_name = push_shstr(b".note.GNU-stack");
    let sh_symtab_name = push_shstr(b".symtab");
    let sh_strtab_name = push_shstr(b".strtab");
    let sh_shstrtab_name = push_shstr(b".shstrtab");
    let sh_rela_text_name = if rela_exports_shndx.is_some() {
        push_shstr(b".rela.text")
    } else {
        0
    };
    let sh_xindex_name = if needs_xindex {
        push_shstr(b".symtab_shndx")
    } else {
        0
    };
    let mut sh_func_names: Vec<u32> = Vec::with_capacity(num_funcs);
    let mut sh_rela_func_names: Vec<u32> = Vec::with_capacity(num_funcs);
    for (k, u) in module.shared_funcs.iter().enumerate() {
        let sec_name = format!(".text.{}", u.symbol);
        sh_func_names.push(push_shstr(sec_name.as_bytes()));
        if rela_func_shndxs[k].is_some() {
            let rela_name = format!(".rela.text.{}", u.symbol);
            sh_rela_func_names.push(push_shstr(rela_name.as_bytes()));
        } else {
            sh_rela_func_names.push(0);
        }
    }
    let mut sh_data_names: Vec<u32> = Vec::with_capacity(num_data);
    for d in &module.shared_data {
        let sec_name = format!(".rodata.{}", d.symbol);
        sh_data_names.push(push_shstr(sec_name.as_bytes()));
    }

    // Write file payloads sequentially, tracking offsets for section headers.
    let mut out = vec![0u8; ELF_HEADER_SIZE];

    let append_aligned = |buf: &mut Vec<u8>, bytes: &[u8], align: usize| -> u64 {
        let off = buf.len().next_multiple_of(align);
        buf.resize(off, 0);
        buf.extend_from_slice(bytes);
        off as u64
    };

    let func_group_offs: Vec<u64> = func_groups
        .iter()
        .map(|g| append_aligned(&mut out, g, 4))
        .collect();
    let data_group_offs: Vec<u64> = data_groups
        .iter()
        .map(|g| append_aligned(&mut out, g, 4))
        .collect();
    let text_off = append_aligned(&mut out, &module.exports_code, 16);
    let func_offs: Vec<u64> = module
        .shared_funcs
        .iter()
        .map(|u| append_aligned(&mut out, &u.code, 16))
        .collect();
    let data_offs: Vec<u64> = module
        .shared_data
        .iter()
        .map(|d| append_aligned(&mut out, &d.bytes, 16))
        .collect();
    let note_off = out.len() as u64;
    let symtab_off = append_aligned(&mut out, &symtab, 8);
    let strtab_off = append_aligned(&mut out, &strtab, 1);
    let shstrtab_off = append_aligned(&mut out, &shstrtab, 1);
    let rela_exports_off = if rela_exports_shndx.is_some() {
        append_aligned(&mut out, &rela_exports, 8)
    } else {
        0
    };
    let rela_func_offs: Vec<u64> = rela_funcs
        .iter()
        .enumerate()
        .map(|(k, r)| {
            if rela_func_shndxs[k].is_some() {
                append_aligned(&mut out, r, 8)
            } else {
                0
            }
        })
        .collect();
    let xindex_bytes: Vec<u8> = if needs_xindex {
        let mut b = Vec::with_capacity(symtab_xindex.len() * 4);
        for &idx in &symtab_xindex {
            b.extend_from_slice(&idx.to_le_bytes());
        }
        b
    } else {
        Vec::new()
    };
    let xindex_off = if needs_xindex {
        append_aligned(&mut out, &xindex_bytes, 4)
    } else {
        0
    };

    let shdr_off = out.len().next_multiple_of(8);
    out.resize(shdr_off, 0);

    // Patch ELF64 Header (ET_REL = 1).
    let e_shnum: u16 = if total_shnum >= SHN_LORESERVE {
        0
    } else {
        total_shnum as u16
    };
    let e_shstrndx: u16 = if shstrtab_shndx >= SHN_LORESERVE {
        SHN_XINDEX
    } else {
        shstrtab_shndx as u16
    };
    let mut hdr = Vec::with_capacity(ELF_HEADER_SIZE);
    hdr.extend_from_slice(&[0x7f, b'E', b'L', b'F']);
    hdr.extend_from_slice(&[2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    hdr.extend_from_slice(&1u16.to_le_bytes()); // ET_REL
    hdr.extend_from_slice(&machine.number().to_le_bytes());
    hdr.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    hdr.extend_from_slice(&0u64.to_le_bytes()); // e_entry
    hdr.extend_from_slice(&0u64.to_le_bytes()); // e_phoff
    hdr.extend_from_slice(&(shdr_off as u64).to_le_bytes()); // e_shoff
    hdr.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    hdr.extend_from_slice(&(ELF_HEADER_SIZE as u16).to_le_bytes());
    hdr.extend_from_slice(&0u16.to_le_bytes()); // e_phentsize
    hdr.extend_from_slice(&0u16.to_le_bytes()); // e_phnum
    hdr.extend_from_slice(&64u16.to_le_bytes()); // e_shentsize
    hdr.extend_from_slice(&e_shnum.to_le_bytes());
    hdr.extend_from_slice(&e_shstrndx.to_le_bytes());
    out[..ELF_HEADER_SIZE].copy_from_slice(&hdr);

    #[allow(clippy::too_many_arguments)]
    let push_shdr = |buf: &mut Vec<u8>,
                     name: u32,
                     sh_type: u32,
                     flags: u64,
                     offset: u64,
                     size: u64,
                     link: u32,
                     info: u32,
                     align: u64,
                     entsize: u64| {
        buf.extend_from_slice(&name.to_le_bytes());
        buf.extend_from_slice(&sh_type.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // sh_addr
        buf.extend_from_slice(&offset.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&link.to_le_bytes());
        buf.extend_from_slice(&info.to_le_bytes());
        buf.extend_from_slice(&align.to_le_bytes());
        buf.extend_from_slice(&entsize.to_le_bytes());
    };

    // [0] SHT_NULL (carries extended shnum/shstrndx when >= 0xff00)
    let sh0_size = if e_shnum == 0 { total_shnum as u64 } else { 0 };
    let sh0_link = if e_shstrndx == SHN_XINDEX {
        shstrtab_shndx
    } else {
        0
    };
    push_shdr(&mut out, 0, 0, 0, 0, sh0_size, sh0_link, 0, 0, 0);

    // [1..1+F] SHT_GROUP for shared_funcs
    for k in 0..num_funcs {
        push_shdr(
            &mut out,
            sh_group_name,
            SHT_GROUP,
            0,
            func_group_offs[k],
            func_groups[k].len() as u64,
            symtab_shndx,
            func_sym_idxs[k],
            4,
            4,
        );
    }
    // [1+F..1+F+D] SHT_GROUP for shared_data
    for k in 0..num_data {
        push_shdr(
            &mut out,
            sh_group_name,
            SHT_GROUP,
            0,
            data_group_offs[k],
            data_groups[k].len() as u64,
            symtab_shndx,
            data_sym_idxs[k],
            4,
            4,
        );
    }
    // [text_shndx] .text
    push_shdr(
        &mut out,
        sh_text_name,
        SHT_PROGBITS,
        SHF_ALLOC | SHF_EXECINSTR,
        text_off,
        module.exports_code.len() as u64,
        0,
        0,
        16,
        0,
    );
    // [func_shndx_base..+F] .text.<symbol>
    for (k, u) in module.shared_funcs.iter().enumerate() {
        push_shdr(
            &mut out,
            sh_func_names[k],
            SHT_PROGBITS,
            SHF_ALLOC | SHF_EXECINSTR | SHF_GROUP,
            func_offs[k],
            u.code.len() as u64,
            0,
            0,
            16,
            0,
        );
    }
    // [data_shndx_base..+D] .rodata.<symbol>
    for (k, d) in module.shared_data.iter().enumerate() {
        push_shdr(
            &mut out,
            sh_data_names[k],
            SHT_PROGBITS,
            SHF_ALLOC | SHF_GROUP,
            data_offs[k],
            d.bytes.len() as u64,
            0,
            0,
            16,
            0,
        );
    }
    // [note_shndx] .note.GNU-stack
    push_shdr(
        &mut out,
        sh_note_name,
        SHT_PROGBITS,
        0,
        note_off,
        0,
        0,
        0,
        1,
        0,
    );
    // [symtab_shndx] .symtab
    push_shdr(
        &mut out,
        sh_symtab_name,
        SHT_SYMTAB,
        0,
        symtab_off,
        symtab.len() as u64,
        strtab_shndx,
        first_global,
        8,
        24,
    );
    // [strtab_shndx] .strtab
    push_shdr(
        &mut out,
        sh_strtab_name,
        SHT_STRTAB,
        0,
        strtab_off,
        strtab.len() as u64,
        0,
        0,
        1,
        0,
    );
    // [shstrtab_shndx] .shstrtab
    push_shdr(
        &mut out,
        sh_shstrtab_name,
        SHT_STRTAB,
        0,
        shstrtab_off,
        shstrtab.len() as u64,
        0,
        0,
        1,
        0,
    );
    // [.rela.text]
    if rela_exports_shndx.is_some() {
        push_shdr(
            &mut out,
            sh_rela_text_name,
            SHT_RELA,
            SHF_INFO_LINK,
            rela_exports_off,
            rela_exports.len() as u64,
            symtab_shndx,
            text_shndx,
            8,
            24,
        );
    }
    // [.rela.text.<symbol>]
    for k in 0..num_funcs {
        if rela_func_shndxs[k].is_some() {
            push_shdr(
                &mut out,
                sh_rela_func_names[k],
                SHT_RELA,
                SHF_INFO_LINK | SHF_GROUP,
                rela_func_offs[k],
                rela_funcs[k].len() as u64,
                symtab_shndx,
                func_shndx_base + k as u32,
                8,
                24,
            );
        }
    }
    // [.symtab_shndx]
    if symtab_xindex_shndx.is_some() {
        push_shdr(
            &mut out,
            sh_xindex_name,
            SHT_SYMTAB_SHNDX,
            0,
            xindex_off,
            xindex_bytes.len() as u64,
            symtab_shndx,
            0,
            4,
            4,
        );
    }

    out
}
