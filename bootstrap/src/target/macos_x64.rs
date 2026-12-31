//! macOS on x86-64: a Mach-O executable that reaches the kernel through
//! `libSystem`. The executable is written by `macho`, and its instructions
//! by `x86_64`.

use super::Part;
use super::macho::{
    self, EINTR, ERROR, EXIT, GETENTROPY, GETENV, MMAP, MMAP_REQUEST, Machine, NS_GET_ENVIRON,
    POSIX_SPAWNP, READ, WAITPID, WRITE,
};
use super::x86_64::{
    self, Asm, L, LE, NE, Place, R8, R9, R10, R12, RAX, RBX, RCX, RDI, RDX, RSI, Reg, S, System, Z,
};
use crate::scalar::{Program, Raw, Stream};

const MACHINE: Machine = Machine {
    cpu_type: 0x0100_0007, // x86-64
    cpu_subtype: 3,        // every x86-64 processor
    page: 0x1000,
    min_os: 0x000a_0f00, // 10.15
};

/// The executable for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let files = program.asks_the_files();
    let process = program.asks_the_process() || program.asks_process_rss();
    let (mut asm, data, parts) = match (files, process) {
        (true, true) => x86_64::code::<Macos<true, true>>(program),
        (true, false) => x86_64::code::<Macos<true, false>>(program),
        (false, true) => x86_64::code::<Macos<false, true>>(program),
        (false, false) => x86_64::code::<Macos<false, false>>(program),
    };
    // `__TEXT` cannot be written when the program is loaded at a place of the
    // system's choosing, so the data that hold an address are put in
    // `__DATA`, where the loader moves each address as far as it moved the
    // executable.
    let code_size = asm.code_len();
    let apart = super::Apart::of(program, data);
    let moved = apart.addresses(program);
    let size = asm.len() + apart.kept.iter().map(|(_, d)| d.len()).sum::<usize>();
    let imports = macho::imports(
        program.allocates(),
        program.asks_for_entropy(),
        program.reads() || program.uses_gpu_syscalls(),
        program.asks_the_kernel() || program.waits_in_kqueue(),
        files,
        program.asks_for_descriptors(),
        process,
        program.uses_gpu_syscalls(),
        program.uses_gpu_native(),
        false,
    );
    let mut at = 0;
    let writable = apart.size;
    let executable = macho::executable(
        &MACHINE,
        size as u64,
        imports,
        writable,
        &moved,
        |code, got, elsewhere| {
            at = code;
            for &(label, _, place) in &apart.moved {
                asm.bind_at(label, (elsewhere + place - code) as usize);
            }
            let data = apart.bytes(program, code_size, code, elsewhere);
            (asm.finish(&apart.kept, code, got), data)
        },
    );
    (executable, super::shifted(parts, at))
}

/// Emits a relocatable 64-bit Mach-O object file (`.o`) exporting C-ABI symbols.
pub fn emit_object(program: &Program, exports: &[(String, usize)]) -> Vec<u8> {
    let (code, symbols, relocs) = x86_64::code_object::<ObjectMacos>(program, exports);
    macho::relocatable_object(&MACHINE, &code, &symbols, &relocs)
}

/// Mach-O object-file system adapter using direct external symbol relocations
/// (`_mmap`, `_munmap`, `__exit`, `_write`, `_read`, `_getentropy`, `___error`)
/// instead of executable `__got` slots.
struct ObjectMacos;

impl System for ObjectMacos {
    const RESERVED: u32 = 16;
    const TEXT: (Reg, Reg) = (RSI, RDX);

    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RSI);
        asm.mov(R12, RDX);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        let interrupted = asm.label();
        let failed = asm.label();
        asm.bind(again);
        asm.test(R12);
        asm.jcc(Z, done);
        asm.mov32(RDI, fd(stream));
        asm.mov(RSI, RBX);
        asm.mov(RDX, R12);
        asm.call_extern("_write");
        asm.test(RAX);
        asm.jcc(LE, refused);
        asm.add(RBX, RAX);
        asm.sub(R12, RAX);
        asm.jmp(again);
        asm.bind(refused);
        asm.jcc(L, interrupted);
        asm.jmp(failed);
        asm.bind(interrupted);
        asm.call_extern("___error");
        asm.cmp_load32_imm8(RAX, EINTR as i8);
        asm.jcc(Z, again);
        asm.bind(failed);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
        asm.jmp(fail);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    fn read(asm: &mut Asm, fail: usize) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RSI);
        asm.mov(R12, RDX);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov32(RDI, 0);
        asm.mov(RSI, RBX);
        asm.mov(RDX, R12);
        asm.call_extern("_read");
        asm.test(RAX);
        asm.jcc(L, refused);
        asm.jmp(done);
        asm.bind(refused);
        asm.call_extern("___error");
        asm.cmp_load32_imm8(RAX, EINTR as i8);
        asm.jcc(Z, again);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
        asm.jmp(fail);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    fn entropy(asm: &mut Asm) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RDI);
        asm.mov(R12, RSI);
        let again = asm.label();
        let filled = asm.label();
        let refused = asm.label();
        let end = asm.label();
        asm.bind(again);
        asm.test(R12);
        asm.jcc(Z, filled);
        asm.mov(RDI, RBX);
        piece(asm);
        asm.call_extern("_getentropy");
        asm.test(RAX);
        asm.jcc(NE, refused);
        piece(asm);
        asm.add(RBX, RSI);
        asm.sub(R12, RSI);
        asm.jmp(again);
        asm.bind(refused);
        asm.mov32(RAX, 1);
        asm.jmp(end);
        asm.bind(filled);
        asm.mov32(RAX, 0);
        asm.bind(end);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    fn raw(asm: &mut Asm, call: Raw) {
        if call == Raw::Kind {
            asm.mov32(RAX, 1);
            return;
        }
        asm.mov64(RAX, -38i64 as u64);
    }

    fn end(asm: &mut Asm) {
        asm.call_extern("__exit");
    }

    fn alloc(asm: &mut Asm, fail: usize) {
        let (prot, flags) = MMAP_REQUEST;
        asm.mov32(RDI, 0);
        asm.mov32(RDX, prot);
        asm.mov32(RCX, flags);
        asm.mov64(R8, u64::MAX);
        asm.mov32(R9, 0);
        asm.call_extern("_mmap");
        asm.test(RAX);
        asm.jcc(S, fail);
    }

    fn dealloc(asm: &mut Asm) {
        asm.call_extern("_munmap");
    }

    fn arguments_on_entry(_: &mut Asm) {}
    fn arguments_by_call(_: &mut Asm) {}
}

/// `FILES` is whether the program asks for the files, which the calls of the
/// files are built for, and which no other program is built with.
struct Macos<const FILES: bool, const PROCESS: bool>;

impl<const FILES: bool, const PROCESS: bool> System for Macos<FILES, PROCESS> {
    /// Room for rbx and r12, which the write below keeps its place and its
    /// length in, and puts back.
    const RESERVED: u32 = 16;
    const TEXT: (Reg, Reg) = (RSI, RDX);

    /// Writes every byte, retrying a write that is cut short or
    /// interrupted, and jumps to `fail` if the system refuses it. The place
    /// and the length still to write stay in rbx and r12, which calls keep.
    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RSI);
        asm.mov(R12, RDX);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        let interrupted = asm.label();
        let failed = asm.label();
        asm.bind(again);
        asm.test(R12);
        asm.jcc(Z, done);
        asm.mov32(RDI, fd(stream));
        asm.mov(RSI, RBX);
        asm.mov(RDX, R12);
        asm.call_slot(WRITE);
        asm.test(RAX);
        asm.jcc(LE, refused);
        asm.add(RBX, RAX);
        asm.sub(R12, RAX);
        asm.jmp(again);
        asm.bind(refused);
        // A write of nothing is refused; a failed one may be interrupted.
        asm.jcc(L, interrupted);
        asm.jmp(failed);
        asm.bind(interrupted);
        asm.call_slot(ERROR);
        asm.cmp_load32_imm8(RAX, EINTR as i8);
        asm.jcc(Z, again);
        // What the function kept in rbx and r12 is put back before it goes on, since
        // a landing that follows the write reads it.
        asm.bind(failed);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
        asm.jmp(fail);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    /// Reads from file 0, retrying a read that is interrupted, and jumps to
    /// `fail` if the system refuses it. The place and the count stay in rbx and
    /// r12, which calls keep, as `write` keeps them.
    fn read(asm: &mut Asm, fail: usize) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RSI);
        asm.mov(R12, RDX);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov32(RDI, 0);
        asm.mov(RSI, RBX);
        asm.mov(RDX, R12);
        asm.call_slot(READ);
        asm.test(RAX);
        asm.jcc(L, refused);
        asm.jmp(done);
        asm.bind(refused);
        asm.call_slot(ERROR);
        asm.cmp_load32_imm8(RAX, EINTR as i8);
        asm.jcc(Z, again);
        asm.jmp(fail);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    /// Asks the system for the bytes, `getentropy` taking at most 256 at a
    /// time and giving 0 when it filled them and -1 when it did not, in pieces
    /// of at most 64 until every byte is filled. The place and the count still
    /// to fill stay in rbx and r12, which calls keep.
    fn entropy(asm: &mut Asm) {
        asm.store(Place::Frame(0), RBX, 8);
        asm.store(Place::Frame(8), R12, 8);
        asm.mov(RBX, RDI);
        asm.mov(R12, RSI);
        let again = asm.label();
        let filled = asm.label();
        let refused = asm.label();
        let end = asm.label();
        asm.bind(again);
        asm.test(R12);
        asm.jcc(Z, filled);
        asm.mov(RDI, RBX);
        piece(asm);
        asm.call_slot(GETENTROPY);
        asm.test(RAX);
        asm.jcc(NE, refused);
        piece(asm);
        asm.add(RBX, RSI);
        asm.sub(R12, RSI);
        asm.jmp(again);
        asm.bind(refused);
        asm.mov32(RAX, 1);
        asm.jmp(end);
        asm.bind(filled);
        asm.mov32(RAX, 0);
        asm.bind(end);
        asm.load(RBX, 8, false, Place::Frame(0));
        asm.load(R12, 8, false, Place::Frame(8));
    }

    /// Calls the wrapper of `libSystem`, which gives -1 when the kernel refuses
    /// it and leaves the error number where `__error` says, and gives, as the
    /// kernel does on Linux, minus the error number. The fourth word is in r10
    /// for the kernel and is in rcx for a call of the library. A wrapper that
    /// gives an `int` leaves the high half of rax as it likes, so the low half
    /// is made a 64-bit number first.
    fn raw(asm: &mut Asm, call: Raw) {
        if call == Raw::Kind {
            asm.mov32(RAX, 1);
            return;
        }
        if call == Raw::GpuGetenv {
            asm.call_slot(GETENV);
            return;
        }
        if call == Raw::GpuState {
            asm.slot_address(RAX, macho::GPU_STATE_SLOT);
            return;
        }
        if call == Raw::GpuDlOpen {
            asm.mov32(RSI, 2); // RTLD_NOW
            asm.call_slot(macho::DLOPEN);
            return;
        }
        if call == Raw::GpuDlSym {
            asm.call_slot(macho::DLSYM);
            return;
        }
        if call == Raw::GpuCallC {
            // RDI = fn_ptr, RSI = args_ptr ([u64; 8]).
            asm.mov(R10, RDI);
            asm.mov(x86_64::R11, RSI);
            asm.reserve_stack(16);
            asm.load(
                RAX,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 48,
                },
            );
            asm.store(Place::Frame(0), RAX, 8);
            asm.load(
                RAX,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 56,
                },
            );
            asm.store(Place::Frame(8), RAX, 8);
            asm.load(RDI, 8, false, Place::At(x86_64::R11));
            asm.load(
                RSI,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 8,
                },
            );
            asm.load(
                RDX,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 16,
                },
            );
            asm.load(
                RCX,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 24,
                },
            );
            asm.load(
                R8,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 32,
                },
            );
            asm.load(
                R9,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 40,
                },
            );
            asm.call_reg(R10);
            asm.release_stack(16);
            return;
        }
        if call == Raw::CpuCount {
            asm.mov32(RAX, 1);
            return;
        }
        if call == Raw::PoolState {
            asm.mov32(RAX, 0);
            return;
        }
        if matches!(
            call,
            Raw::ThreadSpawn | Raw::ThreadAlloc | Raw::FutexWait | Raw::FutexWake
        ) {
            asm.mov64(RAX, -38i64 as u64);
            return;
        }
        if call == Raw::GpuMtlDispatch {
            // RDI = objc_msgSend, RSI = enc, RDX = sel, R10 = sizes_ptr ([dx,dy,dz,lx,ly,lz]).
            // System V AMD64 ABI passes two 24-byte MTLSize structs on the stack (48 bytes).
            asm.mov(x86_64::R11, RDI);
            asm.mov(RDI, RSI);
            asm.mov(RSI, RDX);
            asm.reserve_stack(48);
            for off in (0..48).step_by(8) {
                asm.load(
                    RAX,
                    8,
                    false,
                    Place::Displaced {
                        base: R10,
                        disp: off,
                    },
                );
                asm.store(Place::Frame(off as u32), RAX, 8);
            }
            asm.call_reg(x86_64::R11);
            asm.release_stack(48);
            return;
        }
        if call == Raw::ProcessRun && PROCESS {
            // RDI = program_cstr, RSI = argv
            let spawned = asm.label();
            let wait_again = asm.label();
            let wait_failed = asm.label();
            let done = asm.label();
            asm.reserve_stack(32);
            asm.store(Place::Frame(0), RDI, 8);
            asm.store(Place::Frame(8), RSI, 8);
            asm.call_slot(NS_GET_ENVIRON);
            asm.load(R9, 8, false, Place::At(RAX));
            asm.stack_address(RDI, 16);
            asm.load(RSI, 8, false, Place::Frame(0));
            asm.mov32(RDX, 0);
            asm.mov32(RCX, 0);
            asm.load(R8, 8, false, Place::Frame(8));
            asm.call_slot(POSIX_SPAWNP);
            asm.test32(RAX);
            asm.jcc(Z, spawned);
            asm.sign_extend32(RCX, RAX);
            asm.mov32(RAX, 0);
            asm.sub(RAX, RCX);
            asm.jmp(done);
            asm.bind(spawned);
            asm.bind(wait_again);
            asm.load(RDI, 4, false, Place::Frame(16));
            asm.stack_address(RSI, 24);
            asm.mov32(RDX, 0);
            asm.call_slot(WAITPID);
            asm.sign_extend32(RAX, RAX);
            asm.test(RAX);
            asm.jcc(S, wait_failed);
            asm.load(RAX, 4, false, Place::Frame(24));
            asm.jmp(done);
            asm.bind(wait_failed);
            asm.call_slot(ERROR);
            asm.load(RCX, 4, false, Place::At(RAX));
            asm.cmp_imm8(RCX, EINTR as i8);
            asm.jcc(Z, wait_again);
            asm.mov32(RAX, 0);
            asm.sub(RAX, RCX);
            asm.bind(done);
            asm.release_stack(32);
            return;
        }
        if call == Raw::ProcessEnv && PROCESS {
            // RDI = name_cstr, RSI = out_buf, RDX = out_cap
            let copy_loop = asm.label();
            let done = asm.label();
            asm.reserve_stack(16);
            asm.store(Place::Frame(0), RSI, 8);
            asm.store(Place::Frame(8), RDX, 8);
            asm.call_slot(GETENV);
            asm.test(RAX);
            asm.jcc(Z, done);
            asm.mov(RSI, RAX);
            asm.load(RDI, 8, false, Place::Frame(0));
            asm.load(RDX, 8, false, Place::Frame(8));
            asm.mov32(RAX, 0);
            asm.bind(copy_loop);
            asm.cmp(RDX, RAX);
            asm.jcc(LE, done);
            asm.mov(R8, RSI);
            asm.add(R8, RAX);
            asm.load(RCX, 1, false, Place::At(R8));
            asm.test32(RCX);
            asm.jcc(Z, done);
            asm.mov(R8, RDI);
            asm.add(R8, RAX);
            asm.store(Place::At(R8), RCX, 1);
            asm.mov32(R9, 1);
            asm.add(RAX, R9);
            asm.jmp(copy_loop);
            asm.bind(done);
            asm.release_stack(16);
            return;
        }
        if call == Raw::ProcessRss && PROCESS {
            // Query current resident_size via task_info(task_self_trap(), MACH_TASK_BASIC_INFO, &info, &count).
            // struct mach_task_basic_info (48 bytes): virtual_size (+0), resident_size (+8), ...
            let failed = asm.label();
            let done = asm.label();
            asm.reserve_stack(64);
            asm.mov32(RAX, 12); // MACH_TASK_BASIC_INFO_COUNT = 48 / 4 = 12
            asm.store(Place::Frame(48), RAX, 4);
            asm.call_slot(macho::TASK_SELF_TRAP);
            asm.mov(RDI, RAX);
            asm.mov32(RSI, 20); // MACH_TASK_BASIC_INFO = 20
            asm.stack_address(RDX, 0);
            asm.stack_address(RCX, 48);
            asm.call_slot(macho::TASK_INFO);
            asm.test32(RAX);
            asm.jcc(x86_64::NE, failed);
            asm.load(RAX, 8, false, Place::Frame(8));
            asm.jmp(done);
            asm.bind(failed);
            asm.mov32(RAX, 0);
            asm.bind(done);
            asm.release_stack(64);
            return;
        }
        // macOS has no `epoll`, and what is built for it is never run there.
        // The calls of the files are `read`, `write`, and the wrappers that
        // only a program that asks for the files imports, which gives minus 38
        // in every other program, where it is never run.
        let of_files = matches!(
            call,
            Raw::OpenAt
                | Raw::Read
                | Raw::Write
                | Raw::PRead
                | Raw::PWrite
                | Raw::LSeek
                | Raw::FChmod
                | Raw::CloseFile
        );
        if matches!(
            call,
            Raw::EpollCreate1
                | Raw::EpollCtl
                | Raw::EpollWait
                | Raw::GetRandom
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
                | Raw::SqlSend
                | Raw::SqlTake
                | Raw::TelemetryEmit
                | Raw::TelemetrySpanEnter
                | Raw::TelemetrySpanExit
        ) || of_files && !FILES
        {
            asm.mov64(RAX, -38i64 as u64);
            return;
        }
        asm.mov(RCX, R10);
        if call == Raw::OpenAt {
            // `openat` takes the mode as a variadic argument, and a call of
            // one says in al how many registers of vectors it uses.
            asm.mov32(RAX, 0);
        }
        asm.call_slot(macho::slot(call));
        if macho::gives_int(call) {
            asm.sign_extend32(RAX, RAX);
        }
        let refused = asm.label();
        let given = asm.label();
        asm.test(RAX);
        asm.jcc(S, refused);
        asm.jmp(given);
        asm.bind(refused);
        asm.call_slot(ERROR);
        asm.load(RCX, 4, false, Place::At(RAX));
        asm.mov32(RAX, 0);
        asm.sub(RAX, RCX);
        asm.bind(given);
    }

    fn end(asm: &mut Asm) {
        asm.call_slot(EXIT);
    }

    /// Maps fresh pages that only this process sees. A failure gives -1.
    fn alloc(asm: &mut Asm, fail: usize) {
        let (prot, flags) = MMAP_REQUEST;
        asm.mov32(RDI, 0);
        asm.mov32(RDX, prot);
        asm.mov32(RCX, flags);
        asm.mov64(R8, u64::MAX);
        asm.mov32(R9, 0);
        asm.call_slot(MMAP);
        asm.test(RAX);
        asm.jcc(S, fail);
    }

    /// Returns a mapped run of `rsi` bytes starting at `rdi` to the kernel.
    fn dealloc(asm: &mut Asm) {
        asm.call_slot(super::macho::MUNMAP);
    }

    /// The loader starts the program as it starts a C program's `main`, with
    /// the number of words in rdi and the address of their addresses in rsi.
    fn arguments_on_entry(asm: &mut Asm) {
        asm.mov32(R8, 0);
    }

    fn arguments_by_call(_: &mut Asm) {}
}

/// Puts in rsi the most that is filled at a time: the count left, or 64.
fn piece(asm: &mut Asm) {
    let whole = asm.label();
    asm.mov(RSI, R12);
    asm.cmp_imm8(RSI, 64);
    asm.jcc(LE, whole);
    asm.mov32(RSI, 64);
    asm.bind(whole);
}

fn fd(stream: Stream) -> u32 {
    match stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    }
}
