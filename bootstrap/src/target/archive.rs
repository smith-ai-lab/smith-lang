//! Zero-dependency POSIX `ar` static archive (`!<arch>\n`) writer for ELF
//! (`/` GNU/SVR4 symbol table) and Mach-O (`__.SYMDEF SORTED` BSD/Darwin
//! symbol table) relocatable object files.

/// A defined global function symbol in a relocatable object file's code section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectSymbol {
    /// Unprefixed C symbol name (Mach-O writers prepend `_` automatically).
    pub name: String,
    /// Byte offset of the symbol's entry point inside `.text` / `__text`.
    pub offset: usize,
    /// Byte size of the function or thunk.
    pub size: usize,
}

/// A relocation inside `.text` / `__text` of a relocatable object file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectReloc {
    /// PC-relative branch/call to an external undefined symbol (e.g. `_mmap`).
    ExternCall { at: usize, symbol: String },
    /// AArch64 `adrp` + `add` instruction pair at `at` and `at + 4` referencing
    /// `target_offset` inside the same `.text` / `__text` section.
    Aarch64PageAndOff { at: usize, target_offset: usize },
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
