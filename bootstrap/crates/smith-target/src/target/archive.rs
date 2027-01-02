//! Zero-dependency POSIX `ar` static archive (`!<arch>\n`) writer for ELF
//! (`/` GNU/SVR4 symbol table) and Mach-O (`__.SYMDEF SORTED` BSD/Darwin
//! symbol table) relocatable object files.

use std::collections::{HashMap, HashSet};

use crate::scalar::Datum;
use crate::sha256::Sha256;

/// A defined global function symbol in a relocatable object file's primary
/// `.text` / `__text` section (used for module-specific C-ABI export thunks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectSymbol {
    /// Unprefixed C symbol name (Mach-O writers prepend `_` automatically).
    pub name: String,
    /// Byte offset of the symbol's entry point inside `exports_code`.
    pub offset: usize,
    /// Byte size of the function or thunk.
    pub size: usize,
}

/// A relocation inside a code unit of a relocatable object file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectReloc {
    /// PC-relative call or branch to a shared or external symbol.
    ///
    /// - ELF x86-64: `R_X86_64_PLT32` (addend -4)
    /// - ELF AArch64: `R_AARCH64_CALL26` (`!is_jump`) / `R_AARCH64_JUMP26` (`is_jump`)
    /// - Mach-O x86-64: `X86_64_RELOC_BRANCH`
    /// - Mach-O AArch64: `ARM64_RELOC_BRANCH26`
    ///
    /// When `is_extern_raw` is true, `symbol` is an already-mangled OS symbol
    /// (such as `_mmap` on Mach-O); otherwise it is an unprefixed C/shared
    /// symbol name and Mach-O writers prepend `_`.
    Call {
        at: usize,
        symbol: String,
        is_jump: bool,
        is_extern_raw: bool,
    },
    /// x86-64 RIP-relative 32-bit displacement (`lea reg, [rip + sym]`) to a
    /// defined shared function or rodata symbol.
    ///
    /// - ELF x86-64: `R_X86_64_PC32` (addend -4)
    /// - Mach-O x86-64: `X86_64_RELOC_SIGNED`
    X64PcRel32 { at: usize, symbol: String },
    /// AArch64 `adrp` + `add` instruction pair at `at` and `at + 4` referencing
    /// a defined shared function or rodata symbol.
    ///
    /// - ELF AArch64: `R_AARCH64_ADR_PREL_PG_HI21` + `R_AARCH64_ADD_ABS_LO12_NC`
    /// - Mach-O AArch64: `ARM64_RELOC_PAGE21` + `ARM64_RELOC_PAGEOFF12`
    Aarch64SymPageAndOff { at: usize, symbol: String },
    /// AArch64 `adrp` + `add` instruction pair at `at` and `at + 4` referencing
    /// `target_offset` inside the same code unit (e.g. a local jump table).
    Aarch64LocalPageAndOff { at: usize, target_offset: usize },
}

/// A content-addressed COMDAT / weak-def code unit (`smith_shared_<hash>`).
#[derive(Clone, Debug)]
pub struct SharedFuncUnit {
    /// Canonical unprefixed symbol name (`smith_shared_<hex>`).
    pub symbol: String,
    /// Position-independent machine code bytes with cross-unit reloc sites zeroed.
    pub code: Vec<u8>,
    /// Relocations inside `code`.
    pub relocs: Vec<ObjectReloc>,
}

/// A content-addressed COMDAT / weak-def read-only data unit (`smith_rodata_<hash>`).
#[derive(Clone, Debug)]
pub struct SharedDataUnit {
    /// Canonical unprefixed symbol name (`smith_rodata_<hex>`).
    pub symbol: String,
    /// Immutable datum bytes.
    pub bytes: Vec<u8>,
}

/// A complete relocatable object module ready for ELF64 or Mach-O 64-bit emission.
#[derive(Clone, Debug)]
pub struct ObjectModule {
    /// Module-specific exported C-ABI thunk code (strong global symbols).
    pub exports_code: Vec<u8>,
    /// Strong global C-ABI symbols defined inside `exports_code`.
    pub exports_symbols: Vec<ObjectSymbol>,
    /// Relocations inside `exports_code`.
    pub exports_relocs: Vec<ObjectReloc>,
    /// Deduplicated COMDAT / weak-def code units (unique by `symbol`).
    pub shared_funcs: Vec<SharedFuncUnit>,
    /// Deduplicated COMDAT / weak-def read-only data units (unique by `symbol`).
    pub shared_data: Vec<SharedDataUnit>,
}

/// Relocation kind emitted by an architecture backend before symbol hashing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RawRelocKind {
    Call,
    Jump,
    X64PcRel32,
    Aarch64PageAndOff,
}

impl RawRelocKind {
    fn tag(self) -> u8 {
        match self {
            RawRelocKind::Call => 1,
            RawRelocKind::Jump => 2,
            RawRelocKind::X64PcRel32 => 3,
            RawRelocKind::Aarch64PageAndOff => 4,
        }
    }

    fn into_object_reloc(self, at: usize, symbol: String) -> ObjectReloc {
        match self {
            RawRelocKind::Call => ObjectReloc::Call {
                at,
                symbol,
                is_jump: false,
                is_extern_raw: false,
            },
            RawRelocKind::Jump => ObjectReloc::Call {
                at,
                symbol,
                is_jump: true,
                is_extern_raw: false,
            },
            RawRelocKind::X64PcRel32 => ObjectReloc::X64PcRel32 { at, symbol },
            RawRelocKind::Aarch64PageAndOff => ObjectReloc::Aarch64SymPageAndOff { at, symbol },
        }
    }
}

/// Unresolved cross-unit relocation recorded while assembling a single function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawReloc {
    Func {
        at: usize,
        kind: RawRelocKind,
        callee: usize,
    },
    Data {
        at: usize,
        kind: RawRelocKind,
        data_idx: usize,
    },
    Extern {
        at: usize,
        symbol: &'static str,
    },
    Aarch64LocalPageAndOff {
        at: usize,
        target_offset: usize,
    },
}

impl RawReloc {
    fn sort_key(&self) -> (usize, u8) {
        match *self {
            RawReloc::Func { at, kind, .. } => (at, kind.tag()),
            RawReloc::Data { at, kind, .. } => (at, 10 + kind.tag()),
            RawReloc::Extern { at, .. } => (at, 20),
            RawReloc::Aarch64LocalPageAndOff { at, .. } => (at, 30),
        }
    }
}

/// A single independently assembled function before content-hash naming.
#[derive(Clone, Debug)]
pub struct RawFuncUnit {
    pub code: Vec<u8>,
    pub relocs: Vec<RawReloc>,
}

/// A single C-ABI export thunk before target function symbol resolution.
#[derive(Clone, Debug)]
pub struct RawThunk {
    pub name: String,
    pub code: Vec<u8>,
    pub relocs: Vec<RawReloc>,
}

fn hex16(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for &b in &digest[..16] {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

/// Computes strongly connected components of a directed graph in reverse
/// topological order (callees before callers) using iterative Tarjan's algorithm.
fn tarjan_sccs(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = adj.len();
    let mut index = vec![u32::MAX; n];
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut next_index = 0u32;
    let mut sccs = Vec::new();

    // Explicit DFS call stack: (node, next_edge_index).
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    for start in 0..n {
        if index[start] != u32::MAX {
            continue;
        }
        index[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((v, edge_i)) = call_stack.last_mut() {
            let v = *v;
            if *edge_i < adj[v].len() {
                let w = adj[v][*edge_i];
                *edge_i += 1;
                if index[w] == u32::MAX {
                    index[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index[w]);
                }
            } else {
                call_stack.pop();
                if lowlink[v] == index[v] {
                    let mut scc = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        scc.push(w);
                        if w == v {
                            break;
                        }
                    }
                    sccs.push(scc);
                }
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
            }
        }
    }
    sccs
}

/// Builds a content-addressed [`ObjectModule`] from independently assembled
/// functions, read-only datums, and C-ABI export thunks.
///
/// Every read-only datum receives a deterministic 128-bit SHA-256 symbol
/// `smith_rodata_<hex>`, and every function receives a deterministic 128-bit
/// SHA-256 symbol `smith_shared_<hex>` computed bottom-up over the call/ref
/// graph (including canonical ordering for mutually recursive SCCs). Identical
/// units are deduplicated both within the module and across separately built
/// static archives via COMDAT / weak-def coalescing.
pub fn build_object_module(
    arch_tag: &[u8],
    data: &[Datum],
    mut funcs: Vec<RawFuncUnit>,
    thunks: Vec<RawThunk>,
) -> ObjectModule {
    // 1. Content-hash all read-only data blobs and deduplicate intra-module.
    let mut data_syms: Vec<String> = Vec::with_capacity(data.len());
    let mut shared_data: Vec<SharedDataUnit> = Vec::new();
    let mut seen_data: HashSet<String> = HashSet::new();
    for d in data {
        assert!(
            d.addresses.is_empty(),
            "relocatable object data must not hold datum address patches"
        );
        let mut h = Sha256::new();
        h.update(b"smith_rodata_v1\0");
        h.update_len_prefixed(&d.bytes);
        let sym = format!("smith_rodata_{}", hex16(&h.finalize()));
        if seen_data.insert(sym.clone()) {
            shared_data.push(SharedDataUnit {
                symbol: sym.clone(),
                bytes: d.bytes.clone(),
            });
        }
        data_syms.push(sym);
    }

    // 2. Sort each function's relocations deterministically and build the
    //    cross-function dependency graph.
    let num_funcs = funcs.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); num_funcs];
    for (i, f) in funcs.iter_mut().enumerate() {
        f.relocs.sort_by_key(RawReloc::sort_key);
        for r in &f.relocs {
            if let RawReloc::Func { callee, .. } = *r
                && callee != i
                && !adj[i].contains(&callee)
            {
                adj[i].push(callee);
            }
        }
    }

    // 3. Process SCCs in reverse topological order (callees before callers)
    //    to assign canonical content-addressed symbol names.
    let sccs = tarjan_sccs(&adj);
    let mut func_syms: Vec<String> = vec![String::new(); num_funcs];

    for mut scc in sccs {
        if scc.len() == 1 {
            let i = scc[0];
            let f = &funcs[i];
            let mut h = Sha256::new();
            h.update(b"smith_func_v1\0");
            h.update_len_prefixed(arch_tag);
            h.update_len_prefixed(&f.code);
            h.update(&(f.relocs.len() as u64).to_le_bytes());
            for r in &f.relocs {
                match *r {
                    RawReloc::Func { at, kind, callee } => {
                        h.update(&[1, kind.tag()]);
                        h.update(&(at as u64).to_le_bytes());
                        debug_assert!(!func_syms[callee].is_empty());
                        h.update_len_prefixed(func_syms[callee].as_bytes());
                    }
                    RawReloc::Data { at, kind, data_idx } => {
                        h.update(&[2, kind.tag()]);
                        h.update(&(at as u64).to_le_bytes());
                        h.update_len_prefixed(data_syms[data_idx].as_bytes());
                    }
                    RawReloc::Extern { at, symbol } => {
                        h.update(&[3, 0]);
                        h.update(&(at as u64).to_le_bytes());
                        h.update_len_prefixed(symbol.as_bytes());
                    }
                    RawReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                        h.update(&[4, 0]);
                        h.update(&(at as u64).to_le_bytes());
                        h.update(&(target_offset as u64).to_le_bytes());
                    }
                }
            }
            func_syms[i] = format!("smith_shared_{}", hex16(&h.finalize()));
        } else {
            // Mutually recursive SCC: canonically order members by local
            // content + external relocations, with 2 rounds of partition
            // refinement on intra-SCC edges.
            let scc_set: HashSet<usize> = scc.iter().copied().collect();
            let mut sigs: HashMap<usize, [u8; 32]> = HashMap::with_capacity(scc.len());
            for &i in &scc {
                let f = &funcs[i];
                let mut h = Sha256::new();
                h.update(b"smith_scc_node_v1\0");
                h.update_len_prefixed(arch_tag);
                h.update_len_prefixed(&f.code);
                h.update(&(f.relocs.len() as u64).to_le_bytes());
                for r in &f.relocs {
                    match *r {
                        RawReloc::Func { at, kind, callee } => {
                            if scc_set.contains(&callee) {
                                h.update(&[0, kind.tag()]);
                                h.update(&(at as u64).to_le_bytes());
                            } else {
                                h.update(&[1, kind.tag()]);
                                h.update(&(at as u64).to_le_bytes());
                                debug_assert!(!func_syms[callee].is_empty());
                                h.update_len_prefixed(func_syms[callee].as_bytes());
                            }
                        }
                        RawReloc::Data { at, kind, data_idx } => {
                            h.update(&[2, kind.tag()]);
                            h.update(&(at as u64).to_le_bytes());
                            h.update_len_prefixed(data_syms[data_idx].as_bytes());
                        }
                        RawReloc::Extern { at, symbol } => {
                            h.update(&[3, 0]);
                            h.update(&(at as u64).to_le_bytes());
                            h.update_len_prefixed(symbol.as_bytes());
                        }
                        RawReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                            h.update(&[4, 0]);
                            h.update(&(at as u64).to_le_bytes());
                            h.update(&(target_offset as u64).to_le_bytes());
                        }
                    }
                }
                sigs.insert(i, h.finalize());
            }
            for _ in 0..2 {
                let mut next_sigs: HashMap<usize, [u8; 32]> = HashMap::with_capacity(scc.len());
                for &i in &scc {
                    let mut h = Sha256::new();
                    h.update(&sigs[&i]);
                    for r in &funcs[i].relocs {
                        if let RawReloc::Func { at, kind, callee } = *r
                            && scc_set.contains(&callee)
                        {
                            h.update(&[kind.tag()]);
                            h.update(&(at as u64).to_le_bytes());
                            h.update(&sigs[&callee]);
                        }
                    }
                    next_sigs.insert(i, h.finalize());
                }
                sigs = next_sigs;
            }
            scc.sort_by(|a, b| sigs[a].cmp(&sigs[b]));

            let pos: HashMap<usize, usize> = scc
                .iter()
                .enumerate()
                .map(|(m, &fn_idx)| (fn_idx, m))
                .collect();

            let mut group_hash = Sha256::new();
            group_hash.update(b"smith_scc_group_v1\0");
            group_hash.update_len_prefixed(arch_tag);
            group_hash.update(&(scc.len() as u64).to_le_bytes());
            for &i in &scc {
                let f = &funcs[i];
                group_hash.update_len_prefixed(&f.code);
                group_hash.update(&(f.relocs.len() as u64).to_le_bytes());
                for r in &f.relocs {
                    match *r {
                        RawReloc::Func { at, kind, callee } => {
                            if let Some(&member_idx) = pos.get(&callee) {
                                group_hash.update(&[0, kind.tag()]);
                                group_hash.update(&(at as u64).to_le_bytes());
                                group_hash.update(&(member_idx as u64).to_le_bytes());
                            } else {
                                group_hash.update(&[1, kind.tag()]);
                                group_hash.update(&(at as u64).to_le_bytes());
                                group_hash.update_len_prefixed(func_syms[callee].as_bytes());
                            }
                        }
                        RawReloc::Data { at, kind, data_idx } => {
                            group_hash.update(&[2, kind.tag()]);
                            group_hash.update(&(at as u64).to_le_bytes());
                            group_hash.update_len_prefixed(data_syms[data_idx].as_bytes());
                        }
                        RawReloc::Extern { at, symbol } => {
                            group_hash.update(&[3, 0]);
                            group_hash.update(&(at as u64).to_le_bytes());
                            group_hash.update_len_prefixed(symbol.as_bytes());
                        }
                        RawReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                            group_hash.update(&[4, 0]);
                            group_hash.update(&(at as u64).to_le_bytes());
                            group_hash.update(&(target_offset as u64).to_le_bytes());
                        }
                    }
                }
            }
            let group_hex = hex16(&group_hash.finalize());
            for (m, &i) in scc.iter().enumerate() {
                func_syms[i] = format!("smith_shared_{group_hex}_{m}");
            }
        }
    }

    // 4. Resolve relocations and deduplicate identical functions intra-module.
    let resolve_relocs = |raw: &[RawReloc], base_offset: usize| -> Vec<ObjectReloc> {
        raw.iter()
            .map(|r| match *r {
                RawReloc::Func { at, kind, callee } => {
                    kind.into_object_reloc(base_offset + at, func_syms[callee].clone())
                }
                RawReloc::Data { at, kind, data_idx } => {
                    kind.into_object_reloc(base_offset + at, data_syms[data_idx].clone())
                }
                RawReloc::Extern { at, symbol } => ObjectReloc::Call {
                    at: base_offset + at,
                    symbol: symbol.to_string(),
                    is_jump: false,
                    is_extern_raw: true,
                },
                RawReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                    ObjectReloc::Aarch64LocalPageAndOff {
                        at: base_offset + at,
                        target_offset: base_offset + target_offset,
                    }
                }
            })
            .collect()
    };

    let mut shared_funcs: Vec<SharedFuncUnit> = Vec::with_capacity(num_funcs);
    let mut seen_funcs: HashSet<String> = HashSet::with_capacity(num_funcs);
    for (i, f) in funcs.into_iter().enumerate() {
        let sym = func_syms[i].clone();
        if seen_funcs.insert(sym.clone()) {
            let relocs = resolve_relocs(&f.relocs, 0);
            shared_funcs.push(SharedFuncUnit {
                symbol: sym,
                code: f.code,
                relocs,
            });
        }
    }

    // 5. Pack module-specific exported C-ABI thunks into `exports_code`.
    let mut exports_code = Vec::new();
    let mut exports_symbols = Vec::with_capacity(thunks.len());
    let mut exports_relocs = Vec::new();
    for t in thunks {
        let aligned = exports_code.len().next_multiple_of(16);
        exports_code.resize(aligned, 0);
        let offset = exports_code.len();
        let size = t.code.len();
        exports_code.extend_from_slice(&t.code);
        exports_relocs.extend(resolve_relocs(&t.relocs, offset));
        exports_symbols.push(ObjectSymbol {
            name: t.name,
            offset,
            size,
        });
    }

    ObjectModule {
        exports_code,
        exports_symbols,
        exports_relocs,
        shared_funcs,
        shared_data,
    }
}

const ARCHIVE_MAGIC: &[u8; 8] = b"!<arch>\n";
const HEADER_SIZE: usize = 60;

/// Writes a 60-byte POSIX `ar` member header.
fn push_member_header(out: &mut Vec<u8>, name: &str, mode: &str, size: usize) {
    let mut hdr = [b' '; HEADER_SIZE];
    let name_bytes = name.as_bytes();
    assert!(name_bytes.len() <= 16, "ar member name `{name}` too long");
    hdr[0..name_bytes.len()].copy_from_slice(name_bytes);
    hdr[16..17].copy_from_slice(b"0"); // mtime
    hdr[28..29].copy_from_slice(b"0"); // uid
    hdr[34..35].copy_from_slice(b"0"); // gid
    let mode_bytes = mode.as_bytes();
    hdr[40..40 + mode_bytes.len()].copy_from_slice(mode_bytes);
    let size_str = size.to_string();
    let size_bytes = size_str.as_bytes();
    assert!(size_bytes.len() <= 10, "ar member size overflow");
    hdr[48..48 + size_bytes.len()].copy_from_slice(size_bytes);
    hdr[58..60].copy_from_slice(b"`\n");
    out.extend_from_slice(&hdr);
}

/// Wraps a single ELF64 `ET_REL` object file into a standard GNU/SVR4 static
/// archive (`lib<name>.a`) with a `/` big-endian symbol table.
pub fn elf_static_archive(member_name: &str, object: &[u8], symbols: &[&str]) -> Vec<u8> {
    // Build `/` symbol table payload:
    //   u32_be count
    //   count * u32_be member_offset
    //   count NUL-terminated symbol names
    let names_len: usize = symbols.iter().map(|s| s.len() + 1).sum();
    let symtab_size = 4 + 4 * symbols.len() + names_len;
    let symtab_padded = symtab_size + (symtab_size & 1);
    let member_offset = (ARCHIVE_MAGIC.len() + HEADER_SIZE + symtab_padded) as u32;

    let mut out = Vec::with_capacity(
        ARCHIVE_MAGIC.len() + HEADER_SIZE + symtab_padded + HEADER_SIZE + object.len() + 1,
    );
    out.extend_from_slice(ARCHIVE_MAGIC);

    push_member_header(&mut out, "/", "0", symtab_size);
    out.extend_from_slice(&(symbols.len() as u32).to_be_bytes());
    for _ in symbols {
        out.extend_from_slice(&member_offset.to_be_bytes());
    }
    for sym in symbols {
        out.extend_from_slice(sym.as_bytes());
        out.push(0);
    }
    if symtab_size & 1 == 1 {
        out.push(b'\n');
    }
    assert_eq!(out.len(), member_offset as usize);

    // GNU ar uses trailing `/` on short member names (<= 15 chars).
    let ar_member = if member_name.len() <= 15 {
        format!("{member_name}/")
    } else {
        "module.o/".to_string()
    };
    push_member_header(&mut out, &ar_member, "100644", object.len());
    out.extend_from_slice(object);
    if object.len() & 1 == 1 {
        out.push(b'\n');
    }
    out
}

/// Wraps a single Mach-O 64-bit `MH_OBJECT` object file into a standard
/// BSD/macOS static archive (`lib<name>.a`) with a `__.SYMDEF SORTED` table.
///
/// `symbols` are unprefixed C symbol names; this function prepends `_` to match
/// Mach-O C symbol naming and sorts entries lexicographically as Apple `ld`
/// expects.
pub fn macho_static_archive(member_name: &str, object: &[u8], symbols: &[&str]) -> Vec<u8> {
    let mut macho_syms: Vec<String> = symbols.iter().map(|s| format!("_{s}")).collect();
    macho_syms.sort();

    let mut strtab = Vec::new();
    let mut str_offsets = Vec::with_capacity(macho_syms.len());
    for sym in &macho_syms {
        str_offsets.push(strtab.len() as u32);
        strtab.extend_from_slice(sym.as_bytes());
        strtab.push(0);
    }
    // Apple ld requires 64-bit Mach-O archive member payloads (at
    // member_offset + HEADER_SIZE) to be 8-byte aligned. Since
    // 8 + 60 + 16 + 4 + 8*N + 4 + 60 = 152 + 8*N is 0 mod 8,
    // padding strtab to 8 bytes guarantees 8-byte member alignment.
    while strtab.len() % 8 != 0 {
        strtab.push(0);
    }

    const SYMDEF_NAME: &[u8; 16] = b"__.SYMDEF SORTED";
    let ranlib_bytes = (macho_syms.len() * 8) as u32;
    let symdef_size = SYMDEF_NAME.len() + 4 + ranlib_bytes as usize + 4 + strtab.len();
    let symdef_padded = symdef_size + (symdef_size & 1);
    let member_offset = (ARCHIVE_MAGIC.len() + HEADER_SIZE + symdef_padded) as u32;
    debug_assert_eq!((member_offset as usize + HEADER_SIZE) % 8, 0);

    let mut out = Vec::with_capacity(
        ARCHIVE_MAGIC.len() + HEADER_SIZE + symdef_padded + HEADER_SIZE + object.len() + 1,
    );
    out.extend_from_slice(ARCHIVE_MAGIC);

    // BSD extended name `#1/16` stores the 16-byte name at the start of the payload.
    push_member_header(&mut out, "#1/16", "100644", symdef_size);
    out.extend_from_slice(SYMDEF_NAME);
    out.extend_from_slice(&ranlib_bytes.to_le_bytes());
    for strx in str_offsets {
        out.extend_from_slice(&strx.to_le_bytes());
        out.extend_from_slice(&member_offset.to_le_bytes());
    }
    out.extend_from_slice(&(strtab.len() as u32).to_le_bytes());
    out.extend_from_slice(&strtab);
    if symdef_size & 1 == 1 {
        out.push(b'\n');
    }
    assert_eq!(out.len(), member_offset as usize);

    let ar_member = if member_name.len() <= 16 {
        member_name
    } else {
        "module.o"
    };
    push_member_header(&mut out, ar_member, "100644", object.len());
    out.extend_from_slice(object);
    if object.len() & 1 == 1 {
        out.push(b'\n');
    }
    out
}
