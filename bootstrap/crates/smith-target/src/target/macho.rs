//! The Mach-O executable of macOS, shared by every macOS target. It
//! reaches the kernel through `libSystem`, which the system's dynamic loader
//! links, and carries an ad hoc code signature, which Apple silicon
//! requires.
//!
//! From `libSystem` the program uses only thin wrappers over the kernel:
//! `write`, `_exit`, `__error`, which gives the thread's error number, and,
//! in a program that asks for memory, `mmap`, in one that asks for random
//! bytes, `getentropy`, and in one that uses the network or the clock,
//! `socket`, `bind`, `listen`, `accept`, `connect`, `getsockname`,
//! `setsockopt`, `sendto`, `recvfrom`, `close`, `clock_gettime`, and
//! `nanosleep`, and in one that waits for the system with a scheduler, `kqueue`
//! and `kevent`, and in one that reads or writes files, `read`, `openat`, `pread`,
//! `pwrite`, `lseek`, and `fchmod`.
//! Nothing from the system is needed to build: the load commands that ask
//! the loader for the library and its symbols, and the signature, are
//! written here.

use crate::scalar::Raw;

/// Where `__TEXT` is loaded, above the 4 GiB `__PAGEZERO`.
const BASE: u64 = 0x1_0000_0000;
/// The page size the code signature hashes in.
const SIGNATURE_PAGE: usize = 0x1000;

/// The symbols a program may import from `libSystem`, in the order of their
/// slots in `__got`. A program that never asks for memory imports only the
/// first three.
const IMPORTS: [&str; 40] = [
    "_write",
    "___error",
    "__exit",
    "_mmap",
    "_munmap",
    "_getentropy",
    "_read",
    "_socket",
    "_bind",
    "_listen",
    "_accept",
    "_connect",
    "_getsockname",
    "_setsockopt",
    "_sendto",
    "_recvfrom",
    "_close",
    "_clock_gettime",
    "_nanosleep",
    "_kqueue",
    "_kevent",
    "_openat",
    "_pread",
    "_pwrite",
    "_lseek",
    "_fchmod",
    "_recvmsg",
    "_posix_spawnp",
    "_waitpid",
    "__NSGetEnviron",
    "_getenv",
    "_task_self_trap",
    "_task_info",
    "_dlopen",
    "_dlsym",
    "_sysctlbyname",
    "_pthread_create",
    "_pthread_detach",
    "___ulock_wait",
    "___ulock_wake",
];
/// `write`, which writes bytes to a file.
pub const WRITE: usize = 0;
/// `__error`, which gives the address of the thread's error number.
pub const ERROR: usize = 1;
/// `_exit`, which ends the process.
pub const EXIT: usize = 2;
/// `mmap`, which maps memory.
pub const MMAP: usize = 3;
/// `munmap`, which returns mapped memory to the kernel.
pub const MUNMAP: usize = 4;
/// `getentropy`, which fills at most 256 bytes with bytes nobody can predict.
pub const GETENTROPY: usize = 5;
/// `read`, which reads bytes from a file.
pub const READ: usize = 6;
/// `posix_spawnp`, which spawns a process searching `PATH`.
pub const POSIX_SPAWNP: usize = 27;
/// `waitpid`, which waits for a child process to terminate.
pub const WAITPID: usize = 28;
/// `_NSGetEnviron`, which returns a pointer to the process's `environ`.
pub const NS_GET_ENVIRON: usize = 29;
/// `getenv`, which reads an environment variable by C string name.
pub const GETENV: usize = 30;
/// `task_self_trap`, which returns the Mach task port of the current process.
pub const TASK_SELF_TRAP: usize = 31;
/// `task_info`, which queries Mach task info (including `MACH_TASK_BASIC_INFO` resident size).
pub const TASK_INFO: usize = 32;
/// `dlopen`, which loads a dynamic library at runtime.
pub const DLOPEN: usize = 33;
/// `dlsym`, which resolves a symbol from a dynamically loaded library.
pub const DLSYM: usize = 34;
/// `sysctlbyname`, which queries kernel/CPU capability flags and CPU count.
pub const SYSCTLBYNAME: usize = 35;
/// `pthread_create`, which spawns a worker thread via `libSystem`.
pub const PTHREAD_CREATE: usize = 36;
/// `pthread_detach`, which detaches a persistent worker thread via `libSystem`.
pub const PTHREAD_DETACH: usize = 37;
/// `__ulock_wait`, which parks a thread on a 32-bit word via `libSystem`.
pub const ULOCK_WAIT: usize = 38;
/// `__ulock_wake`, which wakes parked threads on a 32-bit word via `libSystem`.
pub const ULOCK_WAKE: usize = 39;
/// Slot index of the 16-byte writable `gpu_state` cell (slots 40 and 41).
pub const GPU_STATE_SLOT: usize = 40;
/// Slot index of the 8-byte writable `sme_caps` cache cell (slot 42).
pub const SME_CAPS_SLOT: usize = 42;
/// Slot index of the 8-byte writable persistent thread-pool pointer (slot 43).
pub const POOL_STATE_SLOT: usize = 43;
/// The slot of the wrapper of the call `Raw` names, which a program that uses
/// the network or the clock imports with all the others.
pub fn slot(call: Raw) -> usize {
    match call {
        Raw::Socket => 7,
        Raw::Bind => 8,
        Raw::Listen => 9,
        Raw::Accept => 10,
        Raw::Connect => 11,
        Raw::GetSockName => 12,
        Raw::SetSockOpt => 13,
        Raw::SendTo => 14,
        Raw::RecvFrom => 15,
        Raw::Close | Raw::CloseQueue | Raw::CloseFile => 16,
        Raw::ClockGetTime | Raw::Now => 17,
        Raw::NanoSleep => 18,
        Raw::Kqueue => 19,
        Raw::Kevent => 20,
        Raw::OpenAt => 21,
        Raw::PRead => 22,
        Raw::PWrite => 23,
        Raw::LSeek => 24,
        Raw::FChmod => 25,
        Raw::RecvMsg => 26,
        Raw::Read | Raw::GpuRead => READ,
        Raw::Write | Raw::GpuWrite => WRITE,
        Raw::Kind
        | Raw::EpollCreate1
        | Raw::EpollCtl
        | Raw::EpollWait
        | Raw::GetRandom
        | Raw::FetchSend
        | Raw::FetchTake
        | Raw::SqlSend
        | Raw::SqlTake
        | Raw::TelemetryEmit
        | Raw::TelemetrySpanEnter
        | Raw::TelemetrySpanExit
        | Raw::ProcessRun
        | Raw::ProcessPipe
        | Raw::ProcessFork
        | Raw::ProcessExecve
        | Raw::ProcessWait4
        | Raw::ProcessExit
        | Raw::ProcessOpen
        | Raw::ProcessRead
        | Raw::ProcessWrite
        | Raw::ProcessClose
        | Raw::ProcessEnv
        | Raw::ProcessRss
        | Raw::GpuOpen
        | Raw::GpuClose
        | Raw::GpuGetenv
        | Raw::GpuState
        | Raw::GpuDlOpen
        | Raw::GpuDlSym
        | Raw::GpuCallC
        | Raw::GpuMtlDispatch
        | Raw::CpuCount
        | Raw::PoolState
        | Raw::ThreadSpawn
        | Raw::ThreadCall
        | Raw::ThreadAlloc
        | Raw::AtomicLoad32
        | Raw::AtomicStore32
        | Raw::AtomicLoad64
        | Raw::AtomicStore64
        | Raw::AtomicCas32
        | Raw::AtomicAdd32
        | Raw::FutexWait
        | Raw::FutexWake
        | Raw::CpuPause => {
            unreachable!(
                "which kernel it is, process calls, and what only Linux has, call nothing here"
            )
        }
    }
}

/// Whether the wrapper gives a C `int`, of which only the low 32 bits are
/// what it gave, and not an `ssize_t`.
pub fn gives_int(call: Raw) -> bool {
    !matches!(
        call,
        Raw::SendTo
            | Raw::RecvFrom
            | Raw::RecvMsg
            | Raw::Read
            | Raw::Write
            | Raw::GpuRead
            | Raw::GpuWrite
            | Raw::PRead
            | Raw::PWrite
            | Raw::LSeek
    )
}

/// The symbols a program imports: `mmap` only if it asks for memory, and
/// `getentropy` only if it asks for random bytes, which it says it could not
/// get in a text it asks for memory to write, so it asks for memory too.
///
/// A program that reads standard input or uses the network or the clock
/// imports every one, which costs it nothing it needs, as it asks for memory
/// to hold what it reads. A program that asks for the files imports the calls
/// of the files too, and no other program imports them.
#[allow(clippy::too_many_arguments)]
pub fn imports(
    allocates: bool,
    entropy: bool,
    reads: bool,
    kernel: bool,
    files: bool,
    descriptors: bool,
    process: bool,
    gpu: bool,
    gpu_native: bool,
    uses_gemm: bool,
) -> &'static [&'static str] {
    if gpu_native || uses_gemm {
        &IMPORTS
    } else if gpu || process {
        &IMPORTS[..33]
    } else if descriptors {
        &IMPORTS[..27]
    } else if files {
        &IMPORTS[..26]
    } else if kernel {
        &IMPORTS[..21]
    } else if reads {
        &IMPORTS[..7]
    } else if entropy {
        &IMPORTS[..6]
    } else if allocates {
        &IMPORTS[..5]
    } else {
        &IMPORTS[..3]
    }
}

/// What `mmap` is asked for: pages that are read and written, and fresh
/// pages that only this process sees.
pub const MMAP_REQUEST: (u32, u32) = (0x1 | 0x2, 0x0002 | 0x1000);

/// The error number of a call that a signal interrupted.
pub const EINTR: u32 = 4;

/// What differs between the machines macOS runs on.
pub struct Machine {
    /// The CPU type and subtype the header names.
    pub cpu_type: u32,
    pub cpu_subtype: u32,
    /// The page size. Every segment starts on a page.
    pub page: u64,
    /// The first macOS version the executable runs on, as `0xMMMMmmpp`.
    pub min_os: u32,
}

const MACH_HEADER_SIZE: u64 = 32;
const SEGMENT_SIZE: u32 = 72;
const SECTION_SIZE: u32 = 80;
const DYLINKER: &[u8] = b"/usr/lib/dyld";
const LIBSYSTEM: &[u8] = b"/usr/lib/libSystem.B.dylib";
/// The name the code signature gives the executable.
const IDENTIFIER: &[u8] = b"smith";

const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const LC_DYSYMTAB: u32 = 0xb;
const LC_LOAD_DYLINKER: u32 = 0xe;
const LC_LOAD_DYLIB: u32 = 0xc;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const LC_BUILD_VERSION: u32 = 0x32;
const LC_DYLD_INFO_ONLY: u32 = 0x8000_0022;
const LC_MAIN: u32 = 0x8000_0028;

/// The size of the load commands, which `commands` writes, for an executable
/// whose `__DATA` holds no data of the program.
const COMMANDS_SIZE: u32 = SEGMENT_SIZE // __PAGEZERO
    + SEGMENT_SIZE + SECTION_SIZE // __TEXT
    + SEGMENT_SIZE + SECTION_SIZE // __DATA, with __got
    + SEGMENT_SIZE // __LINKEDIT
    + 48 // LC_DYLD_INFO_ONLY
    + 24 // LC_SYMTAB
    + 80 // LC_DYSYMTAB
    + padded(12 + DYLINKER.len() as u32 + 1) // LC_LOAD_DYLINKER
    + 24 // LC_MAIN
    + padded(24 + LIBSYSTEM.len() as u32 + 1) // LC_LOAD_DYLIB
    + 24 // LC_BUILD_VERSION
    + 16; // LC_CODE_SIGNATURE
const COMMANDS: u32 = 12;

/// The size of the load commands of an executable whose `__data` holds
/// `writable` bytes: those of `COMMANDS_SIZE`, and `__data` when there is one.
fn commands_size(writable: u64) -> u32 {
    COMMANDS_SIZE + if writable > 0 { SECTION_SIZE } else { 0 }
}

const fn padded(size: u32) -> u32 {
    size.next_multiple_of(8)
}

/// Where each part of the file is, in the file and in memory.
struct Layout {
    /// How many symbols are imported.
    imports: u32,
    text_offset: u64,
    text_size: u64,
    text_segment_size: u64,
    data_offset: u64,
    data_segment_size: u64,
    /// How many bytes of the program's data `__data` holds, after `__got`.
    writable: u64,
    linkedit_offset: u64,
    rebase_size: u64,
    bind_size: u64,
    symbols_offset: u64,
    indirect_offset: u64,
    strings_offset: u64,
    strings_size: u64,
    signature_offset: u64,
    signature_size: u64,
}

impl Layout {
    fn code_address(&self) -> u64 {
        BASE + self.text_offset
    }

    fn data_address(&self) -> u64 {
        BASE + self.data_offset
    }

    /// Where `__data` is, in the file and in memory from the start of
    /// `__DATA`: just after `__got` (plus 16-byte `gpu_state`, 8-byte
    /// `sme_caps`, and 8-byte `pool_state` when native GPU, SME GEMM, or
    /// `<parallel_for>` is linked).
    fn writable_offset(&self) -> u64 {
        let extra = if self.imports as usize == IMPORTS.len() {
            EXTRA_SLOTS_BYTES
        } else {
            0
        };
        8 * u64::from(self.imports) + extra
    }

    fn commands_size(&self) -> u32 {
        commands_size(self.writable)
    }

    fn linkedit_size(&self) -> u64 {
        self.signature_offset + self.signature_size - self.linkedit_offset
    }
}

/// Writable runtime state slots reserved immediately after `__got` when the
/// full `IMPORTS` table is linked: 16-byte `gpu_state` (slots 38..40), 8-byte
/// `sme_caps` (slot 40), and 8-byte `pool_state` (slot 41).
const EXTRA_SLOTS_BYTES: u64 = 32;

/// The executable whose `__text` holds `code_size` bytes, which imports
/// `imports`, and whose `__data` holds `writable` bytes of the program's data,
/// with an address at each place of `moved` among them, which the loader moves
/// by as far as it moved the executable. `code` gives the bytes of each, for
/// code placed at its first argument, where the slot `i` of `__got`, which the
/// loader fills with the address of import `i`, is at its second argument plus
/// `8 * i`, and `__data` is at its third.
pub fn executable(
    machine: &Machine,
    code_size: u64,
    imports: &[&str],
    writable: u64,
    moved: &[u64],
    code: impl FnOnce(u64, u64, u64) -> (Vec<u8>, Vec<u8>),
) -> Vec<u8> {
    let page = machine.page;
    let extra = if imports.len() == IMPORTS.len() {
        EXTRA_SLOTS_BYTES
    } else {
        0
    };
    let writable_offset = 8 * imports.len() as u64 + extra;
    let rebase = rebase_info(writable_offset, moved);
    let bind = bind_info(imports);
    let strings = string_table(imports);
    let text_offset = MACH_HEADER_SIZE + u64::from(commands_size(writable));
    let text_size = code_size;
    let text_segment_size = (text_offset + text_size).next_multiple_of(page);
    let data_offset = text_segment_size;
    let data_segment_size = (writable_offset + writable).next_multiple_of(page);
    let linkedit_offset = data_offset + data_segment_size;
    let symbols_offset = linkedit_offset + (rebase.len() + bind.len()) as u64;
    let indirect_offset = symbols_offset + 16 * imports.len() as u64;
    let strings_offset = indirect_offset + 4 * imports.len() as u64;
    let signature_offset = (strings_offset + strings.len() as u64).next_multiple_of(16);
    let layout = Layout {
        imports: imports.len() as u32,
        text_offset,
        text_size,
        text_segment_size,
        data_offset,
        data_segment_size,
        writable,
        linkedit_offset,
        rebase_size: rebase.len() as u64,
        bind_size: bind.len() as u64,
        symbols_offset,
        indirect_offset,
        strings_offset,
        strings_size: strings.len() as u64,
        signature_offset,
        signature_size: signature_size(signature_offset as usize) as u64,
    };

    let mut out = Vec::with_capacity((signature_offset + layout.signature_size) as usize);
    header(&mut out, machine, layout.commands_size());
    commands(&mut out, machine, &layout);
    assert_eq!(out.len() as u64, text_offset);
    let data_address = layout.data_address();
    let (code, data) = code(
        layout.code_address(),
        data_address,
        data_address + writable_offset,
    );
    assert_eq!(code.len() as u64, code_size);
    assert_eq!(data.len() as u64, writable);
    out.extend_from_slice(&code);
    // The rest of `__TEXT`, and `__DATA`, whose `__got` the loader fills,
    // and then `__data`.
    out.resize((data_offset + writable_offset) as usize, 0);
    out.extend_from_slice(&data);
    out.resize(linkedit_offset as usize, 0);
    out.extend_from_slice(&rebase);
    out.extend_from_slice(&bind);
    for i in 0..imports.len() {
        symbol(&mut out, string_index(imports, i));
    }
    for i in 0..imports.len() as u32 {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(&strings);
    out.resize(signature_offset as usize, 0);
    let signature = signature(&out, text_segment_size);
    assert_eq!(signature.len() as u64, layout.signature_size);
    out.extend_from_slice(&signature);
    out
}

fn header(out: &mut Vec<u8>, machine: &Machine, commands_size: u32) {
    put32(out, 0xfeed_facf); // 64-bit Mach-O
    put32(out, machine.cpu_type);
    put32(out, machine.cpu_subtype);
    put32(out, 2); // an executable
    put32(out, COMMANDS);
    put32(out, commands_size);
    // No undefined symbols left for a static link, linked by the loader,
    // two-level names, and loaded at a random address.
    put32(out, 0x1 | 0x4 | 0x80 | 0x20_0000);
    put32(out, 0); // reserved
}

fn commands(out: &mut Vec<u8>, machine: &Machine, l: &Layout) {
    let page = machine.page;
    let start = out.len();
    segment(out, b"__PAGEZERO", 0, 0, BASE, 0, 0, 0);
    segment(
        out,
        b"__TEXT",
        1,
        BASE,
        l.text_segment_size,
        0,
        l.text_segment_size,
        5,
    );
    section(
        out,
        b"__text",
        b"__TEXT",
        BASE + l.text_offset,
        l.text_size,
        l.text_offset as u32,
        2,
        // Holds only instructions, and some of it is instructions.
        0x8000_0400,
        0,
    );
    let data_sections = if l.writable > 0 { 2 } else { 1 };
    segment(
        out,
        b"__DATA",
        data_sections,
        l.data_address(),
        l.data_segment_size,
        l.data_offset,
        l.data_segment_size,
        3,
    );
    section(
        out,
        b"__got",
        b"__DATA",
        l.data_address(),
        8 * u64::from(l.imports),
        l.data_offset as u32,
        3,
        0x6, // pointers the loader binds before the program starts
        0,   // whose symbols start at the first indirect symbol
    );
    if l.writable > 0 {
        section(
            out,
            b"__data",
            b"__DATA",
            l.data_address() + l.writable_offset(),
            l.writable,
            (l.data_offset + l.writable_offset()) as u32,
            3,
            0, // plain data
            0,
        );
    }
    let linkedit_size = l.linkedit_size();
    segment(
        out,
        b"__LINKEDIT",
        0,
        BASE + l.linkedit_offset,
        linkedit_size.next_multiple_of(page),
        l.linkedit_offset,
        linkedit_size,
        1,
    );

    put32(out, LC_DYLD_INFO_ONLY);
    put32(out, 48);
    match l.rebase_size {
        0 => {
            put32(out, 0); // nothing to rebase
            put32(out, 0);
        }
        size => {
            put32(out, l.linkedit_offset as u32);
            put32(out, size as u32);
        }
    }
    put32(out, (l.linkedit_offset + l.rebase_size) as u32);
    put32(out, l.bind_size as u32);
    for _ in 0..6 {
        put32(out, 0); // no weak or lazy binds, and no exports
    }

    put32(out, LC_SYMTAB);
    put32(out, 24);
    put32(out, l.symbols_offset as u32);
    put32(out, l.imports);
    put32(out, l.strings_offset as u32);
    put32(out, l.strings_size as u32);

    put32(out, LC_DYSYMTAB);
    put32(out, 80);
    put32(out, 0); // no local symbols
    put32(out, 0);
    put32(out, 0); // no defined external symbols
    put32(out, 0);
    put32(out, 0); // every symbol is undefined
    put32(out, l.imports);
    for _ in 0..6 {
        put32(out, 0); // no table of contents, modules, or references
    }
    put32(out, l.indirect_offset as u32);
    put32(out, l.imports);
    for _ in 0..4 {
        put32(out, 0); // no relocations
    }

    path_command(out, LC_LOAD_DYLINKER, 12, DYLINKER, &[]);

    put32(out, LC_MAIN);
    put32(out, 24);
    out.extend_from_slice(&l.text_offset.to_le_bytes()); // entry
    out.extend_from_slice(&0u64.to_le_bytes()); // the default stack

    let mut versions = Vec::new();
    put32(&mut versions, 2); // a timestamp, as the linker writes it
    put32(&mut versions, 0x0001_0000); // current version 1.0.0
    put32(&mut versions, 0x0001_0000); // compatible from version 1.0.0
    path_command(out, LC_LOAD_DYLIB, 24, LIBSYSTEM, &versions);

    put32(out, LC_BUILD_VERSION);
    put32(out, 24);
    put32(out, 1); // macOS
    put32(out, machine.min_os); // the first version it runs on
    put32(out, machine.min_os); // built against that version
    put32(out, 0); // no tools listed

    put32(out, LC_CODE_SIGNATURE);
    put32(out, 16);
    put32(out, l.signature_offset as u32);
    put32(out, l.signature_size as u32);

    assert_eq!(out.len() - start, l.commands_size() as usize);
}

#[allow(clippy::too_many_arguments)]
fn segment(
    out: &mut Vec<u8>,
    name: &[u8],
    sections: u32,
    address: u64,
    memory_size: u64,
    offset: u64,
    file_size: u64,
    protection: u32,
) {
    put32(out, LC_SEGMENT_64);
    put32(out, SEGMENT_SIZE + sections * SECTION_SIZE);
    name16(out, name);
    out.extend_from_slice(&address.to_le_bytes());
    out.extend_from_slice(&memory_size.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&file_size.to_le_bytes());
    put32(out, protection); // the most it may ever have
    put32(out, protection); // what it starts with
    put32(out, sections);
    put32(out, 0); // flags
}

#[allow(clippy::too_many_arguments)]
fn section(
    out: &mut Vec<u8>,
    name: &[u8],
    segment: &[u8],
    address: u64,
    size: u64,
    offset: u32,
    align: u32,
    flags: u32,
    first_indirect: u32,
) {
    name16(out, name);
    name16(out, segment);
    out.extend_from_slice(&address.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    put32(out, offset);
    put32(out, align); // as a power of two
    put32(out, 0); // no relocations
    put32(out, 0);
    put32(out, flags);
    put32(out, first_indirect);
    put32(out, 0);
    put32(out, 0);
}

/// A load command that ends in a path, after `fields`.
fn path_command(out: &mut Vec<u8>, cmd: u32, path_at: u32, path: &[u8], fields: &[u8]) {
    let size = padded(path_at + path.len() as u32 + 1);
    put32(out, cmd);
    put32(out, size);
    put32(out, path_at);
    out.extend_from_slice(fields);
    out.extend_from_slice(path);
    out.resize(out.len() + (size - path_at) as usize - path.len(), 0);
}

fn name16(out: &mut Vec<u8>, name: &[u8]) {
    let mut field = [0u8; 16];
    field[..name.len()].copy_from_slice(name);
    out.extend_from_slice(&field);
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// The loader's instructions for filling `__got`: each slot gets its
/// symbol's address in `libSystem`, the first library loaded.
/// Writes the number as a ULEB128: seven bits at a time, the low ones first,
/// each byte but the last with its high bit set.
fn uleb128(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let low = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// The loader's instructions for moving each address of the program's data in
/// `__data`, which starts `from` bytes into `__DATA`, by as far as it moved the
/// executable: none when there is none to move.
fn rebase_info(from: u64, moved: &[u64]) -> Vec<u8> {
    const SET_TYPE_POINTER: u8 = 0x11;
    const SET_SEGMENT_AND_OFFSET: u8 = 0x20;
    const DO_REBASE_ONCE: u8 = 0x51;
    /// `__DATA`, after `__PAGEZERO` and `__TEXT`.
    const DATA_SEGMENT: u8 = 2;
    if moved.is_empty() {
        return Vec::new();
    }
    let mut out = vec![SET_TYPE_POINTER];
    for at in moved {
        out.push(SET_SEGMENT_AND_OFFSET | DATA_SEGMENT);
        uleb128(&mut out, from + at);
        out.push(DO_REBASE_ONCE);
    }
    out.push(0); // done
    out.resize(out.len().next_multiple_of(8), 0);
    out
}

fn bind_info(imports: &[&str]) -> Vec<u8> {
    const SET_DYLIB_ORDINAL: u8 = 0x10;
    const SET_SYMBOL: u8 = 0x40;
    const SET_TYPE_POINTER: u8 = 0x51;
    const SET_SEGMENT_AND_OFFSET: u8 = 0x70;
    const DO_BIND: u8 = 0x90;
    /// `__DATA`, after `__PAGEZERO` and `__TEXT`.
    const DATA_SEGMENT: u8 = 2;
    let mut out = vec![SET_DYLIB_ORDINAL | 1, SET_TYPE_POINTER];
    for (i, name) in imports.iter().enumerate() {
        out.push(SET_SYMBOL);
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.push(SET_SEGMENT_AND_OFFSET | DATA_SEGMENT);
        uleb128(&mut out, 8 * i as u64);
        out.push(DO_BIND);
    }
    out.push(0); // done
    out.resize(out.len().next_multiple_of(8), 0);
    out
}

/// The names of the imports, after the empty name at index 1.
fn string_table(imports: &[&str]) -> Vec<u8> {
    let mut out = b" \0".to_vec();
    for name in imports {
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    out.resize(out.len().next_multiple_of(8), 0);
    out
}

fn string_index(imports: &[&str], import: usize) -> u32 {
    2 + imports[..import]
        .iter()
        .map(|n| n.len() as u32 + 1)
        .sum::<u32>()
}

/// An undefined external symbol, found in the first library.
fn symbol(out: &mut Vec<u8>, name: u32) {
    put32(out, name);
    out.push(0x01); // undefined and external
    out.push(0); // in no section
    out.extend_from_slice(&0x0100u16.to_le_bytes()); // from library 1
    out.extend_from_slice(&0u64.to_le_bytes());
}

/// The size of the signature of the file's first `covered` bytes.
fn signature_size(covered: usize) -> usize {
    let slots = covered.div_ceil(SIGNATURE_PAGE);
    SUPERBLOB_SIZE + CODE_DIRECTORY_SIZE + IDENTIFIER.len() + 1 + 32 * slots
}

const SUPERBLOB_SIZE: usize = 12 + 8;
const CODE_DIRECTORY_SIZE: usize = 88;

/// An ad hoc signature, as the linker writes it: a code directory that
/// holds the SHA-256 of each page of the file before the signature. Its
/// numbers are big-endian.
fn signature(file: &[u8], text_segment_size: u64) -> Vec<u8> {
    let slots = file.len().div_ceil(SIGNATURE_PAGE);
    let hashes_at = CODE_DIRECTORY_SIZE + IDENTIFIER.len() + 1;
    let directory_size = hashes_at + 32 * slots;
    let mut out = Vec::with_capacity(SUPERBLOB_SIZE + directory_size);
    let be32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_be_bytes());
    let be64 = |out: &mut Vec<u8>, v: u64| out.extend_from_slice(&v.to_be_bytes());

    be32(&mut out, 0xfade_0cc0); // a superblob
    be32(&mut out, (SUPERBLOB_SIZE + directory_size) as u32);
    be32(&mut out, 1); // of one blob
    be32(&mut out, 0); // the code directory
    be32(&mut out, SUPERBLOB_SIZE as u32);

    be32(&mut out, 0xfade_0c02); // a code directory
    be32(&mut out, directory_size as u32);
    be32(&mut out, 0x20400); // the version with the executable segment
    be32(&mut out, 0x2 | 0x2_0000); // ad hoc, and signed as the linker signs
    be32(&mut out, hashes_at as u32);
    be32(&mut out, CODE_DIRECTORY_SIZE as u32); // the identifier
    be32(&mut out, 0); // no special slots
    be32(&mut out, slots as u32);
    be32(&mut out, file.len() as u32); // what the hashes cover
    out.push(32); // the size of a hash
    out.push(2); // SHA-256
    out.push(0); // platform
    out.push(SIGNATURE_PAGE.trailing_zeros() as u8);
    be32(&mut out, 0); // spare
    be32(&mut out, 0); // no scatter
    be32(&mut out, 0); // no team
    be32(&mut out, 0); // spare
    be64(&mut out, 0); // what the hashes cover, when it does not fit 32 bits
    be64(&mut out, 0); // the executable segment's offset
    be64(&mut out, text_segment_size);
    be64(&mut out, 1); // the main executable
    out.extend_from_slice(IDENTIFIER);
    out.push(0);
    for page in file.chunks(SIGNATURE_PAGE) {
        out.extend_from_slice(&sha256(page));
    }
    out
}

/// The SHA-256 of the bytes, as FIPS 180-4 defines it.
fn sha256(bytes: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = bytes.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Writes a 64-bit Mach-O relocatable object file (`MH_OBJECT`, `.o`) from an
/// [`ObjectModule`](super::archive::ObjectModule) with
/// `MH_SUBSECTIONS_VIA_SYMBOLS`, strong exported C-ABI thunks in
/// `__TEXT,__text`, and content-addressed `N_WEAK_DEF | N_PEXT` atoms for
/// shared functions (`__TEXT,__text`) and read-only data (`__TEXT,__const`) so
/// Apple `ld` coalesces identical units across separately built archives.
pub fn relocatable_object(machine: &Machine, module: &super::archive::ObjectModule) -> Vec<u8> {
    use std::collections::HashMap;

    use super::archive::ObjectReloc;

    const MH_SUBSECTIONS_VIA_SYMBOLS: u32 = 0x0000_2000;
    const LC_DYSYMTAB: u32 = 0x0b;
    const N_WEAK_DEF: u16 = 0x0080;

    // Pack __TEXT,__text: exports_code followed by each 16-byte-aligned SharedFuncUnit.
    let mut text_bytes = module.exports_code.clone();
    let mut func_offsets: Vec<usize> = Vec::with_capacity(module.shared_funcs.len());
    for u in &module.shared_funcs {
        let off = text_bytes.len().next_multiple_of(16);
        text_bytes.resize(off, 0);
        func_offsets.push(off);
        if u.code.is_empty() {
            // Every atom under MH_SUBSECTIONS_VIA_SYMBOLS must occupy >= 1 byte
            // so adjacent symbols never alias the same address.
            text_bytes.push(0);
        } else {
            text_bytes.extend_from_slice(&u.code);
        }
    }

    // Pack __TEXT,__const (if any shared_data exists).
    let has_const = !module.shared_data.is_empty();
    let const_addr = text_bytes.len().next_multiple_of(16);
    let mut const_bytes = Vec::new();
    let mut data_offsets: Vec<usize> = Vec::with_capacity(module.shared_data.len());
    for d in &module.shared_data {
        let off = const_bytes.len().next_multiple_of(16);
        const_bytes.resize(off, 0);
        data_offsets.push(off);
        if d.bytes.is_empty() {
            const_bytes.push(0);
        } else {
            const_bytes.extend_from_slice(&d.bytes);
        }
    }

    // Collect defined Mach-O symbol names (with leading `_`).
    let mut defined_names: HashMap<String, ()> = HashMap::with_capacity(
        module.exports_symbols.len() + module.shared_funcs.len() + module.shared_data.len(),
    );
    for s in &module.exports_symbols {
        defined_names.insert(format!("_{}", s.name), ());
    }
    for u in &module.shared_funcs {
        defined_names.insert(format!("_{}", u.symbol), ());
    }
    for d in &module.shared_data {
        defined_names.insert(format!("_{}", d.symbol), ());
    }

    // Collect undefined external symbols referenced by relocations.
    let mut externs: Vec<String> = Vec::new();
    let mut collect_extern = |r: &ObjectReloc| {
        if let ObjectReloc::Call {
            symbol,
            is_extern_raw,
            ..
        } = r
        {
            let macho_name = if *is_extern_raw {
                symbol.clone()
            } else {
                format!("_{symbol}")
            };
            if !defined_names.contains_key(&macho_name) && !externs.contains(&macho_name) {
                externs.push(macho_name);
            }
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

    // String table starts with "\0" so index 0 is the empty string.
    let mut strtab = vec![0u8];
    let mut push_str = |s: &str| -> u32 {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        off
    };

    // Build nlist_64 table:
    //   [0..defined_count]             defined external / weak-def private-extern symbols
    //   [defined_count..+externs.len()] undefined external symbols
    let mut nlists = Vec::new();
    let mut sym_by_name: HashMap<String, usize> = HashMap::with_capacity(
        module.exports_symbols.len()
            + module.shared_funcs.len()
            + module.shared_data.len()
            + externs.len(),
    );
    let mut cur_sym_idx = 0usize;

    // Strong exported C-ABI thunks (N_SECT | N_EXT = 0x0f, section 1 = __text).
    for s in &module.exports_symbols {
        let name = format!("_{}", s.name);
        let strx = push_str(&name);
        put32(&mut nlists, strx);
        nlists.push(0x0f);
        nlists.push(1);
        nlists.extend_from_slice(&0u16.to_le_bytes());
        nlists.extend_from_slice(&(s.offset as u64).to_le_bytes());
        sym_by_name.insert(name, cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Weak private-extern shared functions (N_SECT | N_EXT | N_PEXT = 0x1f, N_WEAK_DEF).
    let mut func_sym_idxs: Vec<usize> = Vec::with_capacity(module.shared_funcs.len());
    for (k, u) in module.shared_funcs.iter().enumerate() {
        let name = format!("_{}", u.symbol);
        let strx = push_str(&name);
        put32(&mut nlists, strx);
        nlists.push(0x1f); // N_SECT | N_EXT | N_PEXT
        nlists.push(1); // section 1 (__text)
        nlists.extend_from_slice(&N_WEAK_DEF.to_le_bytes());
        nlists.extend_from_slice(&(func_offsets[k] as u64).to_le_bytes());
        sym_by_name.insert(name, cur_sym_idx);
        func_sym_idxs.push(cur_sym_idx);
        cur_sym_idx += 1;
    }

    // Weak private-extern shared rodata (N_SECT | N_EXT | N_PEXT = 0x1f, N_WEAK_DEF, section 2).
    for (k, d) in module.shared_data.iter().enumerate() {
        let name = format!("_{}", d.symbol);
        let strx = push_str(&name);
        put32(&mut nlists, strx);
        nlists.push(0x1f); // N_SECT | N_EXT | N_PEXT
        nlists.push(2); // section 2 (__const)
        nlists.extend_from_slice(&N_WEAK_DEF.to_le_bytes());
        nlists.extend_from_slice(&((const_addr + data_offsets[k]) as u64).to_le_bytes());
        sym_by_name.insert(name, cur_sym_idx);
        cur_sym_idx += 1;
    }

    let defined_count = cur_sym_idx as u32;
    for name in &externs {
        let strx = push_str(name);
        put32(&mut nlists, strx);
        nlists.push(0x01); // N_UNDF | N_EXT
        nlists.push(0); // NO_SECT
        nlists.extend_from_slice(&0u16.to_le_bytes());
        nlists.extend_from_slice(&0u64.to_le_bytes());
        sym_by_name.insert(name.clone(), cur_sym_idx);
        cur_sym_idx += 1;
    }
    let nsyms = cur_sym_idx as u32;
    strtab.resize(strtab.len().next_multiple_of(8), 0);

    // Build Mach-O relocation_info entries for __TEXT,__text (8 bytes each).
    let mut reloc_bytes = Vec::new();
    let mut nreloc: u32 = 0;
    let push_reloc = |buf: &mut Vec<u8>,
                      count: &mut u32,
                      addr: usize,
                      sym_or_addend: u32,
                      pcrel: u32,
                      len: u32,
                      extern_bit: u32,
                      rtype: u32| {
        put32(buf, addr as u32);
        let packed = (sym_or_addend & 0x00ff_ffff)
            | (pcrel << 24)
            | (len << 25)
            | (extern_bit << 27)
            | (rtype << 28);
        put32(buf, packed);
        *count += 1;
    };

    let mut emit_relocs = |relocs: &[ObjectReloc], base: usize, self_sym: Option<usize>| {
        for r in relocs {
            match r {
                ObjectReloc::Call {
                    at,
                    symbol,
                    is_extern_raw,
                    ..
                } => {
                    let macho_name = if *is_extern_raw {
                        symbol.clone()
                    } else {
                        format!("_{symbol}")
                    };
                    let sym_idx = sym_by_name[&macho_name] as u32;
                    // Both X86_64_RELOC_BRANCH and ARM64_RELOC_BRANCH26 have rtype = 2, pcrel = 1, len = 2.
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at,
                        sym_idx,
                        1,
                        2,
                        1,
                        2,
                    );
                }
                ObjectReloc::X64PcRel32 { at, symbol } => {
                    let sym_idx = sym_by_name[&format!("_{symbol}")] as u32;
                    // X86_64_RELOC_SIGNED: rtype = 1, pcrel = 1, len = 2, extern = 1
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at,
                        sym_idx,
                        1,
                        2,
                        1,
                        1,
                    );
                }
                ObjectReloc::Aarch64SymPageAndOff { at, symbol } => {
                    let sym_idx = sym_by_name[&format!("_{symbol}")] as u32;
                    // ARM64_RELOC_PAGE21 (3) + ARM64_RELOC_PAGEOFF12 (4)
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at,
                        sym_idx,
                        1,
                        2,
                        1,
                        3,
                    );
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at + 4,
                        sym_idx,
                        0,
                        2,
                        1,
                        4,
                    );
                }
                ObjectReloc::Aarch64LocalPageAndOff { at, target_offset } => {
                    let sym_idx = self_sym.expect("unit self symbol") as u32;
                    if *target_offset > 0 {
                        // ARM64_RELOC_ADDEND (10): r_extern = 0, r_symbolnum = addend
                        push_reloc(
                            &mut reloc_bytes,
                            &mut nreloc,
                            base + *at,
                            *target_offset as u32,
                            0,
                            2,
                            0,
                            10,
                        );
                    }
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at,
                        sym_idx,
                        1,
                        2,
                        1,
                        3,
                    );
                    if *target_offset > 0 {
                        push_reloc(
                            &mut reloc_bytes,
                            &mut nreloc,
                            base + *at + 4,
                            *target_offset as u32,
                            0,
                            2,
                            0,
                            10,
                        );
                    }
                    push_reloc(
                        &mut reloc_bytes,
                        &mut nreloc,
                        base + *at + 4,
                        sym_idx,
                        0,
                        2,
                        1,
                        4,
                    );
                }
            }
        }
    };

    emit_relocs(&module.exports_relocs, 0, None);
    for (k, u) in module.shared_funcs.iter().enumerate() {
        emit_relocs(&u.relocs, func_offsets[k], Some(func_sym_idxs[k]));
    }

    let nsects: u32 = if has_const { 2 } else { 1 };
    const OBJ_CMDS: u32 = 4;
    let obj_cmds_size: u32 = (SEGMENT_SIZE + nsects * SECTION_SIZE) + 24 + 24 + 80;
    let text_off = ((MACH_HEADER_SIZE as usize) + obj_cmds_size as usize).next_multiple_of(16);
    let const_off = text_off + const_addr;
    let seg_size = if has_const {
        const_addr + const_bytes.len()
    } else {
        text_bytes.len()
    };
    let reloff = if nreloc > 0 {
        (text_off + seg_size).next_multiple_of(8)
    } else {
        0
    };
    let after_relocs = if nreloc > 0 {
        reloff + reloc_bytes.len()
    } else {
        text_off + seg_size
    };
    let symoff = after_relocs.next_multiple_of(8);
    let stroff = symoff + nlists.len();

    let mut out = Vec::with_capacity(stroff + strtab.len());

    // Mach-O 64-bit Header (MH_OBJECT = 1, MH_SUBSECTIONS_VIA_SYMBOLS)
    put32(&mut out, 0xfeed_facf);
    put32(&mut out, machine.cpu_type);
    put32(&mut out, machine.cpu_subtype);
    put32(&mut out, 1); // MH_OBJECT
    put32(&mut out, OBJ_CMDS);
    put32(&mut out, obj_cmds_size);
    put32(&mut out, MH_SUBSECTIONS_VIA_SYMBOLS);
    put32(&mut out, 0); // reserved

    // 1. LC_SEGMENT_64 (unnamed segment holding __TEXT,__text and optional __TEXT,__const)
    segment(
        &mut out,
        b"",
        nsects,
        0,
        seg_size as u64,
        text_off as u64,
        seg_size as u64,
        7,
    );
    // Section 1: __TEXT,__text
    name16(&mut out, b"__text");
    name16(&mut out, b"__TEXT");
    out.extend_from_slice(&0u64.to_le_bytes()); // addr
    out.extend_from_slice(&(text_bytes.len() as u64).to_le_bytes()); // size
    put32(&mut out, text_off as u32); // offset
    put32(&mut out, 4); // align = 2^4 = 16 bytes
    put32(&mut out, reloff as u32);
    put32(&mut out, nreloc);
    put32(&mut out, 0x8000_0400); // S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS
    put32(&mut out, 0);
    put32(&mut out, 0);
    put32(&mut out, 0);

    if has_const {
        // Section 2: __TEXT,__const
        name16(&mut out, b"__const");
        name16(&mut out, b"__TEXT");
        out.extend_from_slice(&(const_addr as u64).to_le_bytes()); // addr
        out.extend_from_slice(&(const_bytes.len() as u64).to_le_bytes()); // size
        put32(&mut out, const_off as u32); // offset
        put32(&mut out, 4); // align = 2^4 = 16 bytes
        put32(&mut out, 0); // reloff
        put32(&mut out, 0); // nreloc
        put32(&mut out, 0); // flags (S_REGULAR)
        put32(&mut out, 0);
        put32(&mut out, 0);
        put32(&mut out, 0);
    }

    // 2. LC_BUILD_VERSION
    put32(&mut out, LC_BUILD_VERSION);
    put32(&mut out, 24);
    put32(&mut out, 1); // PLATFORM_MACOS
    put32(&mut out, machine.min_os);
    put32(&mut out, machine.min_os);
    put32(&mut out, 0);

    // 3. LC_SYMTAB
    put32(&mut out, LC_SYMTAB);
    put32(&mut out, 24);
    put32(&mut out, symoff as u32);
    put32(&mut out, nsyms);
    put32(&mut out, stroff as u32);
    put32(&mut out, strtab.len() as u32);

    // 4. LC_DYSYMTAB (80 bytes)
    put32(&mut out, LC_DYSYMTAB);
    put32(&mut out, 80);
    put32(&mut out, 0); // ilocalsym
    put32(&mut out, 0); // nlocalsym
    put32(&mut out, 0); // iextdefsym
    put32(&mut out, defined_count); // nextdefsym
    put32(&mut out, defined_count); // iundefsym
    put32(&mut out, externs.len() as u32); // nundefsym
    for _ in 0..12 {
        put32(&mut out, 0);
    }

    out.resize(text_off, 0);
    out.extend_from_slice(&text_bytes);
    if has_const {
        out.resize(const_off, 0);
        out.extend_from_slice(&const_bytes);
    }
    if nreloc > 0 {
        out.resize(reloff, 0);
        out.extend_from_slice(&reloc_bytes);
    }
    out.resize(symoff, 0);
    out.extend_from_slice(&nlists);
    assert_eq!(out.len(), stroff);
    out.extend_from_slice(&strtab);
    out
}
