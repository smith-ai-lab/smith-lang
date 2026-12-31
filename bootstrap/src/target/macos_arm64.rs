//! macOS on arm64: a Mach-O executable that reaches the kernel through
//! `libSystem`, and that carries the ad hoc code signature Apple silicon
//! requires. The executable is written by `macho`.

use super::Part;
use super::arm64::{
    self, Asm, EQ, GE, LE, LO, LT, NE, Place, System, X0, X1, X2, X3, X4, X5, X19, X20, X30,
};
use super::macho::{
    self, EINTR, ERROR, EXIT, GETENTROPY, GETENV, MMAP, MMAP_REQUEST, Machine, NS_GET_ENVIRON,
    POSIX_SPAWNP, READ, WAITPID, WRITE,
};
use crate::scalar::{Program, Raw, Stream};

const MACHINE: Machine = Machine {
    cpu_type: 0x0100_000c, // arm64
    cpu_subtype: 0,        // every arm64 processor
    page: 0x4000,
    min_os: 0x000b_0000, // 11.0, the first for Apple silicon
};

/// The executable for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let files = program.asks_the_files();
    let process = program.asks_the_process() || program.asks_process_rss();
    let (mut asm, data, parts) = match (files, process) {
        (true, true) => arm64::code::<Macos<true, true>>(program),
        (true, false) => arm64::code::<Macos<true, false>>(program),
        (false, true) => arm64::code::<Macos<false, true>>(program),
        (false, false) => arm64::code::<Macos<false, false>>(program),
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
        program.uses_gemm() || program.uses_parallel(),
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
    let (code, symbols, relocs) = arm64::code_object::<ObjectMacos>(program, exports, true);
    macho::relocatable_object(&MACHINE, &code, &symbols, &relocs)
}

/// Mach-O object-file system adapter using direct external symbol relocations
/// (`_mmap`, `_munmap`, `__exit`, `_write`, `_read`, `_getentropy`, `___error`)
/// instead of executable `__got` slots.
struct ObjectMacos;

impl System for ObjectMacos {
    const DARWIN_STACK: bool = true;
    const RESERVED: u32 = 16;

    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        let interrupted = asm.label();
        let failed = asm.label();
        asm.bind(again);
        asm.cbz(X20, done);
        asm.mov_w(X0, fd(stream));
        asm.mov(X1, X19);
        asm.mov(X2, X20);
        asm.call_extern("_write");
        asm.word(0xf100_001f);
        asm.cond(LE, refused);
        asm.word(0x8b00_0000 | X0 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X0 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        asm.cond(LT, interrupted);
        asm.branch(failed);
        asm.bind(interrupted);
        asm.call_extern("___error");
        asm.word(0xb940_0000 | X0 << 5 | X0);
        asm.word(0x7100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        asm.bind(failed);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
        asm.branch(fail);
        asm.bind(done);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    fn read(asm: &mut Asm, fail: usize) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov_w(X0, 0);
        asm.mov(X1, X19);
        asm.mov(X2, X20);
        asm.call_extern("_read");
        asm.word(0xf100_001f);
        asm.cond(LT, refused);
        asm.branch(done);
        asm.bind(refused);
        asm.call_extern("___error");
        asm.word(0xb940_0000 | X0 << 5 | X0);
        asm.word(0x7100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
        asm.branch(fail);
        asm.bind(done);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    fn entropy(asm: &mut Asm) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let filled = asm.label();
        let refused = asm.label();
        let end = asm.label();
        asm.bind(again);
        asm.cbz(X20, filled);
        asm.mov(X0, X19);
        piece(asm);
        asm.call_extern("_getentropy");
        asm.word(0xf100_001f);
        asm.cond(NE, refused);
        piece(asm);
        asm.word(0x8b00_0000 | X1 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X1 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        asm.mov_w(X0, 1);
        asm.branch(end);
        asm.bind(filled);
        asm.mov_w(X0, 0);
        asm.bind(end);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    fn raw(asm: &mut Asm, call: Raw) {
        if call == Raw::Kind {
            asm.mov_w(X0, 1);
            return;
        }
        asm.mov64(X0, -38i64 as u64);
    }

    fn end(asm: &mut Asm) {
        asm.call_extern("__exit");
    }

    fn alloc(asm: &mut Asm, fail: usize) {
        let (prot, flags) = MMAP_REQUEST;
        asm.mov_w(X0, 0);
        asm.mov_w(X2, prot as u16);
        asm.mov_w(X3, flags as u16);
        asm.mov64(X4, u64::MAX);
        asm.mov_w(X5, 0);
        asm.call_extern("_mmap");
        // cmn x0, #1; b.eq fail
        asm.word(0xb100_041f);
        asm.cond(EQ, fail);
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
    const DARWIN_STACK: bool = true;
    /// Room for x19 and x20, which the write below keeps its place and its
    /// length in, and puts back.
    const RESERVED: u32 = 16;

    /// Writes every byte, retrying a write that is cut short or
    /// interrupted, and branches to `fail` if the system refuses it. The
    /// place and the length still to write stay in x19 and x20, which
    /// calls keep.
    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        let interrupted = asm.label();
        let failed = asm.label();
        asm.bind(again);
        asm.cbz(X20, done);
        asm.mov_w(X0, fd(stream));
        asm.mov(X1, X19);
        asm.mov(X2, X20);
        asm.call(WRITE);
        // cmp x0, #0; b.le refused
        asm.word(0xf100_001f);
        asm.cond(LE, refused);
        // add x19, x19, x0; sub x20, x20, x0; b again
        asm.word(0x8b00_0000 | X0 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X0 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        // A write of nothing is refused; a failed one may be interrupted.
        asm.cond(LT, interrupted);
        asm.branch(failed);
        asm.bind(interrupted);
        asm.call(ERROR);
        // ldr w0, [x0]; cmp w0, #EINTR; b.eq again; b failed
        asm.word(0xb940_0000 | X0 << 5 | X0);
        asm.word(0x7100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        // What the function kept in x19 and x20 is put back before it goes on, since
        // a landing that follows the write reads it.
        asm.bind(failed);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
        asm.branch(fail);
        asm.bind(done);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    /// Reads from file 0, retrying a read that is interrupted, and branches to
    /// `fail` if the system refuses it. The place and the count stay in x19 and
    /// x20, which calls keep, as `write` keeps them.
    fn read(asm: &mut Asm, fail: usize) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov_w(X0, 0);
        asm.mov(X1, X19);
        asm.mov(X2, X20);
        asm.call(READ);
        // cmp x0, #0; b.lt refused; b done
        asm.word(0xf100_001f);
        asm.cond(LT, refused);
        asm.branch(done);
        asm.bind(refused);
        asm.call(ERROR);
        // ldr w0, [x0]; cmp w0, #EINTR; b.eq again; b fail
        asm.word(0xb940_0000 | X0 << 5 | X0);
        asm.word(0x7100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        asm.branch(fail);
        asm.bind(done);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    /// Asks the system for the bytes, `getentropy` taking at most 256 at a
    /// time and giving 0 when it filled them and -1 when it did not, in pieces
    /// of at most 64 until every byte is filled. The place and the count still
    /// to fill stay in x19 and x20, which calls keep.
    fn entropy(asm: &mut Asm) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let filled = asm.label();
        let refused = asm.label();
        let end = asm.label();
        asm.bind(again);
        asm.cbz(X20, filled);
        asm.mov(X0, X19);
        piece(asm);
        asm.call(GETENTROPY);
        // cmp x0, #0; b.ne refused
        asm.word(0xf100_001f);
        asm.cond(NE, refused);
        piece(asm);
        // add x19, x19, x1; sub x20, x20, x1; b again
        asm.word(0x8b00_0000 | X1 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X1 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        asm.mov_w(X0, 1);
        asm.branch(end);
        asm.bind(filled);
        asm.mov_w(X0, 0);
        asm.bind(end);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    /// Calls the wrapper of `libSystem`, which gives -1 when the kernel refuses
    /// it and leaves the error number where `__error` says, and gives, as the
    /// kernel does on Linux, minus the error number. A wrapper that gives an
    /// `int` leaves the high half of x0 as it likes, so the low half is made a
    /// 64-bit number first.
    fn raw(asm: &mut Asm, call: Raw) {
        if call == Raw::Kind {
            asm.mov_w(X0, 1);
            return;
        }
        if call == Raw::GpuGetenv {
            asm.call(GETENV);
            return;
        }
        if call == Raw::GpuState {
            asm.slot_address(X0, macho::GPU_STATE_SLOT);
            return;
        }
        if call == Raw::GpuDlOpen {
            asm.mov_w(X1, 2); // RTLD_NOW
            asm.call(macho::DLOPEN);
            return;
        }
        if call == Raw::GpuDlSym {
            asm.call(macho::DLSYM);
            return;
        }
        if call == Raw::GpuCallC {
            // X0 = fn_ptr, X1 = args_ptr ([u64; 8]).
            const X6: u32 = 6;
            const X7: u32 = 7;
            const X9: u32 = 9;
            const X10: u32 = 10;
            asm.mov(X9, X0);
            asm.mov(X10, X1);
            asm.load(X0, 8, false, Place::At(X10));
            asm.load(X1, 8, false, Place::Displaced { base: X10, disp: 8 });
            asm.load(
                X2,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 16,
                },
            );
            asm.load(
                X3,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 24,
                },
            );
            asm.load(
                X4,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 32,
                },
            );
            asm.load(
                X5,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 40,
                },
            );
            asm.load(
                X6,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 48,
                },
            );
            asm.load(
                X7,
                8,
                false,
                Place::Displaced {
                    base: X10,
                    disp: 56,
                },
            );
            asm.call_reg(X9);
            return;
        }
        if call == Raw::CpuCount {
            // Query active CPU core count via sysctlbyname("hw.activecpu", &val, &len, NULL, 0).
            const X9: u32 = 9;
            let done = asm.label();
            asm.reserve_stack(48);
            let w0 = u64::from_le_bytes(*b"hw.activ");
            let w1 = u64::from_le_bytes(*b"ecpu\0\0\0\0");
            asm.mov64(X9, w0);
            asm.store(Place::Frame(0), X9, 8);
            asm.mov64(X9, w1);
            asm.store(Place::Frame(8), X9, 8);
            asm.mov_w(X9, 1);
            asm.store(Place::Frame(16), X9, 4); // default val = 1
            asm.mov_w(X9, 4);
            asm.store(Place::Frame(24), X9, 8); // len = 4
            asm.stack_address(X0, 0); // name
            asm.stack_address(X1, 16); // &val
            asm.stack_address(X2, 24); // &len
            asm.mov_w(X3, 0); // newp = NULL
            asm.mov_w(X4, 0); // newlen = 0
            asm.call(macho::SYSCTLBYNAME);
            asm.mov_w(X9, 1);
            asm.cbnz_w(X0, done);
            asm.load(X9, 4, false, Place::Frame(16));
            asm.bind(done);
            asm.mov(X0, X9);
            asm.release_stack(48);
            return;
        }
        if call == Raw::PoolState {
            asm.slot_address(X0, macho::POOL_STATE_SLOT);
            return;
        }
        if call == Raw::ThreadAlloc {
            // X0 = bytes -> mmap(NULL, bytes, PROT_RW, MAP_PRIVATE|MAP_ANON, -1, 0)
            let (prot, flags) = MMAP_REQUEST;
            asm.mov(X1, X0);
            asm.mov_w(X0, 0);
            asm.mov_w(X2, prot as u16);
            asm.mov_w(X3, flags as u16);
            asm.mov64(X4, u64::MAX);
            asm.mov_w(X5, 0);
            asm.call(MMAP);
            return;
        }
        if call == Raw::FutexWait {
            // X0 = addr, X1 = expected -> __ulock_wait(UL_COMPARE_AND_WAIT | ULF_NO_ERRNO, addr, expected, 0)
            asm.mov(X2, X1);
            asm.mov(X1, X0);
            asm.mov64(X0, 0x0100_0001);
            asm.mov_w(X3, 0);
            asm.call(macho::ULOCK_WAIT);
            return;
        }
        if call == Raw::FutexWake {
            // X0 = addr, X1 = count -> __ulock_wake(op, addr, 0)
            const X9: u32 = 9;
            const X10: u32 = 10;
            const LS: u32 = 0x9;
            let single = asm.label();
            asm.mov64(X9, 0x0100_0001); // UL_COMPARE_AND_WAIT | ULF_NO_ERRNO
            asm.mov64(X10, 0x0100_0101); // UL_COMPARE_AND_WAIT | ULF_WAKE_ALL | ULF_NO_ERRNO
            // cmp x1, #1; b.ls single
            asm.word(0xf100_043f);
            asm.cond(LS, single);
            asm.mov(X9, X10);
            asm.bind(single);
            asm.mov(X1, X0);
            asm.mov(X0, X9);
            asm.mov_w(X2, 0);
            asm.call(macho::ULOCK_WAKE);
            return;
        }
        if call == Raw::ThreadSpawn {
            // X0 = slot_ptr ([gen: u32, sleeping: u32, pool_ptr: u64, tid: u64]).
            let trampoline = asm.label();
            let after_trampoline = asm.label();
            let spawn_ok = asm.label();
            let spawn_done = asm.label();

            asm.branch(after_trampoline);

            // void *trampoline(void *slot_ptr /* X0 */) — persistent worker loop.
            asm.bind(trampoline);
            // stp x29, x30, [sp, #-16]!
            asm.word(0xa9bf_7bfd);
            asm.emit_pool_worker_loop(
                |a| {
                    a.mov(X2, X1);
                    a.mov(X1, X0);
                    a.mov64(X0, 0x0100_0001);
                    a.mov_w(X3, 0);
                    a.call(macho::ULOCK_WAIT);
                },
                |a| {
                    a.mov(X1, X0);
                    a.mov64(X0, 0x0100_0001);
                    a.mov_w(X2, 0);
                    a.call(macho::ULOCK_WAKE);
                },
            );

            asm.bind(after_trampoline);
            // pthread_create(&tid, NULL, trampoline, slot_ptr) + pthread_detach(tid)
            asm.reserve_stack(16);
            asm.mov(X3, X0); // arg = slot_ptr
            asm.stack_address(X0, 0); // &tid
            asm.mov_w(X1, 0); // attr = NULL
            asm.address(X2, trampoline);
            asm.call(macho::PTHREAD_CREATE);
            asm.cbz_w(X0, spawn_ok);
            asm.mov_w(X0, 0);
            asm.branch(spawn_done);
            asm.bind(spawn_ok);
            asm.load(X0, 8, false, Place::Frame(0));
            asm.call(macho::PTHREAD_DETACH);
            asm.mov_w(X0, 1);
            asm.bind(spawn_done);
            asm.release_stack(16);
            return;
        }
        if call == Raw::GpuMtlDispatch {
            // X0 = objc_msgSend, X1 = enc, X2 = sel, X3 = sizes_ptr ([dx,dy,dz,lx,ly,lz]).
            // AAPCS64 passes 24-byte MTLSize structs (>16 bytes) by pointer in X2 and X3.
            const X9: u32 = 9;
            const X10: u32 = 10;
            asm.mov(X9, X0);
            asm.mov(X10, X3);
            asm.mov(X0, X1);
            asm.mov(X1, X2);
            asm.mov(X2, X10);
            asm.add_or_sub_imm(false, X3, X10, 24);
            asm.call_reg(X9);
            return;
        }
        if call == Raw::ProcessRun && PROCESS {
            // X0 = program_cstr, X1 = argv
            let spawned = asm.label();
            let wait_again = asm.label();
            let wait_failed = asm.label();
            let done = asm.label();
            asm.reserve_stack(32);
            asm.store(Place::Frame(0), X0, 8);
            asm.store(Place::Frame(8), X1, 8);
            asm.call(NS_GET_ENVIRON);
            // ldr x5, [x0]
            asm.word(0xf940_0000 | X0 << 5 | X5);
            asm.stack_address(X0, 16);
            asm.load(X1, 8, false, Place::Frame(0));
            asm.mov_w(X2, 0);
            asm.mov_w(X3, 0);
            asm.load(X4, 8, false, Place::Frame(8));
            asm.call(POSIX_SPAWNP);
            asm.cbz_w(X0, spawned);
            // sxtw x0, w0; neg x0, x0; b done
            asm.word(0x9340_7c00 | X0 << 5 | X0);
            asm.word(0xcb00_03e0 | X0 << 16);
            asm.branch(done);
            asm.bind(spawned);
            asm.bind(wait_again);
            asm.load(X0, 4, false, Place::Frame(16));
            asm.stack_address(X1, 24);
            asm.mov_w(X2, 0);
            asm.call(WAITPID);
            // sxtw x0, w0; cmp x0, #0; b.lt wait_failed
            asm.word(0x9340_7c00 | X0 << 5 | X0);
            asm.word(0xf100_001f);
            asm.cond(LT, wait_failed);
            asm.load(X0, 4, false, Place::Frame(24));
            asm.branch(done);
            asm.bind(wait_failed);
            asm.call(ERROR);
            // ldr w0, [x0]; cmp w0, #EINTR; b.eq wait_again; neg x0, x0
            asm.word(0xb940_0000 | X0 << 5 | X0);
            asm.word(0x7100_001f | EINTR << 10 | X0 << 5);
            asm.cond(EQ, wait_again);
            asm.word(0xcb00_03e0 | X0 << 16);
            asm.bind(done);
            asm.release_stack(32);
            return;
        }
        if call == Raw::ProcessEnv && PROCESS {
            // X0 = name_cstr, X1 = out_buf, X2 = out_cap
            let copy_loop = asm.label();
            let done = asm.label();
            asm.reserve_stack(16);
            asm.store(Place::Frame(0), X1, 8);
            asm.store(Place::Frame(8), X2, 8);
            asm.call(GETENV);
            asm.cbz(X0, done);
            asm.mov(X1, X0);
            asm.load(X2, 8, false, Place::Frame(0));
            asm.load(X3, 8, false, Place::Frame(8));
            asm.mov_w(X0, 0);
            asm.bind(copy_loop);
            asm.cmp(X0, X3);
            asm.cond(GE, done);
            asm.add(X5, X1, X0);
            asm.load(X4, 1, false, Place::At(X5));
            asm.cbz_w(X4, done);
            asm.add(X5, X2, X0);
            asm.store(Place::At(X5), X4, 1);
            asm.add_or_sub_imm(false, X0, X0, 1);
            asm.branch(copy_loop);
            asm.bind(done);
            asm.release_stack(16);
            return;
        }
        if call == Raw::ProcessRss && PROCESS {
            // Query current resident_size via task_info(task_self_trap(), MACH_TASK_BASIC_INFO, &info, &count).
            // struct mach_task_basic_info (48 bytes): virtual_size (+0), resident_size (+8), ...
            const X9: u32 = 9;
            let done = asm.label();
            asm.reserve_stack(64);
            asm.mov_w(X9, 12); // MACH_TASK_BASIC_INFO_COUNT = 48 / 4 = 12
            asm.store(Place::Frame(48), X9, 4);
            asm.call(macho::TASK_SELF_TRAP);
            asm.mov_w(X1, 20); // MACH_TASK_BASIC_INFO = 20
            asm.stack_address(X2, 0);
            asm.stack_address(X3, 48);
            asm.call(macho::TASK_INFO);
            asm.mov_w(X9, 0);
            asm.cbnz_w(X0, done);
            asm.load(X9, 8, false, Place::Frame(8));
            asm.bind(done);
            asm.mov(X0, X9);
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
            asm.mov64(X0, -38i64 as u64);
            return;
        }
        if call == Raw::OpenAt {
            // `openat` takes the mode as a variadic argument, which this system
            // passes on the stack and not in a register.
            asm.reserve_stack(16);
            asm.store(Place::Frame(0), X3, 8);
            asm.call(macho::slot(call));
            asm.release_stack(16);
        } else {
            asm.call(macho::slot(call));
        }
        if macho::gives_int(call) {
            // sxtw x0, w0
            asm.word(0x9340_7c00 | X0 << 5 | X0);
        }
        let given = asm.label();
        // cmp x0, #0; b.ge given
        asm.word(0xf100_001f);
        asm.cond(GE, given);
        asm.call(ERROR);
        // ldr w0, [x0]; neg x0, x0
        asm.word(0xb940_0000 | X0 << 5 | X0);
        asm.word(0xcb00_03e0 | X0 << 16);
        asm.bind(given);
    }

    fn end(asm: &mut Asm) {
        asm.call(EXIT);
    }

    /// Maps fresh pages that only this process sees. A failure gives -1.
    fn alloc(asm: &mut Asm, fail: usize) {
        let (prot, flags) = MMAP_REQUEST;
        asm.mov_w(X0, 0);
        asm.mov_w(X2, prot as u16);
        asm.mov_w(X3, flags as u16);
        asm.mov64(X4, u64::MAX);
        asm.mov_w(X5, 0);
        asm.call(MMAP);
        // cmp x0, #0; b.lt fail
        asm.word(0xf100_001f);
        asm.cond(LT, fail);
    }

    /// Returns a mapped run of `x1` bytes starting at `x0` to the kernel.
    fn dealloc(asm: &mut Asm) {
        asm.call(super::macho::MUNMAP);
    }

    /// The loader starts the program as it starts a C program's `main`, with
    /// the number of words in x0 and the address of their addresses in x1.
    fn arguments_on_entry(asm: &mut Asm) {
        asm.mov_w(X2, 0);
    }

    fn arguments_by_call(_: &mut Asm) {}

    const HAS_SME: bool = true;

    /// Probes `hw.optional.arm.FEAT_SME` and `hw.optional.arm.FEAT_SME_F64F64`
    /// via `libSystem`'s `sysctlbyname` (cached once per process in
    /// `macho::SME_CAPS_SLOT`).
    fn sme_caps(asm: &mut Asm) {
        const X9: u32 = 9;
        const X10: u32 = 10;

        let done = asm.label();
        let store_caps = asm.label();

        // Hot path: return cached capability bitmask if already probed.
        asm.slot_address(X9, macho::SME_CAPS_SLOT);
        asm.load(X0, 8, false, Place::At(X9));
        asm.cbnz(X0, done);

        // Slow path: call sysctlbyname once per process, preserving X19, X20, X30.
        asm.reserve_stack(80);
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.store(Place::Frame(16), X30, 8);
        asm.mov(X19, X9); // cache slot address
        asm.mov_w(X20, 1); // bit 0 = probed

        let emit_sysctl_probe = |asm: &mut Asm, name: &[u8; 32], on_miss: usize| {
            for (i, chunk) in name.chunks_exact(8).enumerate() {
                let word = u64::from_le_bytes(chunk.try_into().unwrap());
                asm.mov64(X10, word);
                asm.store(Place::Frame(48 + (i as u32) * 8), X10, 8);
            }
            asm.mov_w(X10, 0);
            asm.store(Place::Frame(24), X10, 4); // val: u32 = 0
            asm.mov_w(X10, 4);
            asm.store(Place::Frame(32), X10, 8); // len: usize = 4
            asm.stack_address(X0, 48); // name
            asm.stack_address(X1, 24); // &val
            asm.stack_address(X2, 32); // &len
            asm.mov_w(X3, 0); // newp = NULL
            asm.mov_w(X4, 0); // newlen = 0
            asm.call(macho::SYSCTLBYNAME);
            asm.cbnz_w(X0, on_miss);
            asm.load(X10, 4, false, Place::Frame(24));
            asm.cbz_w(X10, on_miss);
        };

        // Probe 1: "hw.optional.arm.FEAT_SME\0" (25 bytes, zero-padded to 32).
        emit_sysctl_probe(asm, b"hw.optional.arm.FEAT_SME\0\0\0\0\0\0\0\0", store_caps);
        asm.mov_w(X10, 2); // bit 1 = FEAT_SME
        asm.orr_reg(X20, X20, X10);

        // Probe 2: "hw.optional.arm.FEAT_SME_F64F64\0" (32 bytes).
        emit_sysctl_probe(asm, b"hw.optional.arm.FEAT_SME_F64F64\0", store_caps);
        asm.mov_w(X10, 4); // bit 2 = FEAT_SME_F64F64
        asm.orr_reg(X20, X20, X10);

        asm.bind(store_caps);
        asm.store(Place::At(X19), X20, 8);
        asm.mov(X0, X20);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
        asm.load(X30, 8, false, Place::Frame(16));
        asm.release_stack(80);
        asm.bind(done);
    }
}

/// Puts in x1 the most that is filled at a time: the count left, or 64.
fn piece(asm: &mut Asm) {
    let whole = asm.label();
    asm.mov(X1, X20);
    // cmp x1, #64; b.lo whole
    asm.word(0xf100_001f | 64 << 10 | X1 << 5);
    asm.cond(LO, whole);
    asm.mov_w(X1, 64);
    asm.bind(whole);
}

fn fd(stream: Stream) -> u16 {
    match stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    }
}
