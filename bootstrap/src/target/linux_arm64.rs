//! Linux on arm64: a static ELF executable that talks to the kernel
//! directly through system calls. Its instructions are the arm64 ones
//! `macos_arm64` uses, and its file is written by the ELF writer
//! `linux_x64` uses.

use super::Part;
use super::arm64::{self, Asm, EQ, LE, LT, Place, System, X0, X1, X2, X3, X4, X5, X8, X19, X20};
use super::elf::{self, CODE_ADDRESS, Machine};
use crate::scalar::{Program, Raw, Stream};

const SYS_READ: u16 = 63;
const SYS_WRITE: u16 = 64;
const SYS_MMAP: u16 = 222;
const SYS_GETRANDOM: u16 = 278;
const PROT_READ_WRITE: u16 = 0x1 | 0x2;
const MAP_PRIVATE_ANONYMOUS: u16 = 0x02 | 0x20;
const SYS_EXIT_GROUP: u16 = 94;
const EINTR: u32 = 4;

/// The executable for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let (asm, mut data, parts) = arm64::code::<Linux>(program);
    if program.uses_gpu_native() {
        let code_len = asm.len() + data.iter().map(|(_, d)| d.len()).sum::<usize>();
        let (executable, code_addr) =
            elf::dynamic_executable(Machine::Aarch64, code_len, |code_addr, got_addr| {
                super::write_addresses(program, &mut data, asm.code_len(), code_addr);
                asm.finish(&data, code_addr, got_addr)
            });
        return (executable, super::shifted(parts, code_addr));
    }
    if program.uses_gemm() || program.uses_parallel() {
        let code_len = asm.len() + data.iter().map(|(_, d)| d.len()).sum::<usize>();
        let bss_bytes = ((elf::POOL_STATE_SLOT + 1) * 8) as u64;
        let (executable, code_addr) = elf::executable_with_bss(
            Machine::Aarch64,
            code_len,
            bss_bytes,
            |code_addr, bss_addr| {
                super::write_addresses(program, &mut data, asm.code_len(), code_addr);
                asm.finish(&data, code_addr, bss_addr)
            },
        );
        return (executable, super::shifted(parts, code_addr));
    }
    // The executable is loaded where it asks to be, so an address among the
    // data is written as the build knows it.
    super::write_addresses(program, &mut data, asm.code_len(), CODE_ADDRESS);
    // Nothing is called through a table of addresses, so there is none.
    let executable = elf::executable(Machine::Aarch64, &asm.finish(&data, CODE_ADDRESS, 0));
    (executable, super::shifted(parts, CODE_ADDRESS))
}

/// Emits a relocatable ELF64 object file (`.o`) exporting C-ABI symbols.
pub fn emit_object(program: &Program, exports: &[(String, usize)]) -> Vec<u8> {
    let (code, symbols, relocs) = arm64::code_object::<Linux>(program, exports, false);
    elf::relocatable_object(Machine::Aarch64, &code, &symbols, &relocs)
}

struct Linux;

impl System for Linux {
    /// Room for x19 and x20, which the write below keeps its place and its
    /// length in, and puts back.
    const RESERVED: u32 = 16;

    /// Writes every byte, retrying a write that is cut short or
    /// interrupted, and branches to `fail` if the kernel refuses it.
    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        asm.store(Place::Frame(0), X19, 8);
        asm.store(Place::Frame(8), X20, 8);
        asm.mov(X19, X1);
        asm.mov(X20, X2);
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.cbz(X20, done);
        asm.mov_w(X0, fd(stream));
        asm.mov(X1, X19);
        asm.mov(X2, X20);
        asm.mov_w(X8, SYS_WRITE);
        asm.svc();
        // cmp x0, #0; b.le refused
        asm.word(0xf100_001f);
        asm.cond(LE, refused);
        // add x19, x19, x0; sub x20, x20, x0; b again
        asm.word(0x8b00_0000 | X0 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X0 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        // The kernel gives a failure as minus its error number.
        // cmn x0, #EINTR; b.eq again; b fail
        asm.word(0xb100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        // What the function kept in them is put back before it goes on, since a
        // landing that follows the write reads it.
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
        asm.branch(fail);
        asm.bind(done);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    /// Reads from file 0, retrying a read that is interrupted, and branches to
    /// `fail` if the kernel refuses it. The kernel gives a failure as minus
    /// its error number.
    fn read(asm: &mut Asm, fail: usize) {
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov_w(X0, 0);
        asm.mov_w(X8, SYS_READ);
        asm.svc();
        // cmp x0, #0; b.lt refused; b done
        asm.word(0xf100_001f);
        asm.cond(LT, refused);
        asm.branch(done);
        asm.bind(refused);
        // cmn x0, #EINTR; b.eq again; b fail
        asm.word(0xb100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        asm.branch(fail);
        asm.bind(done);
    }

    /// Asks the kernel for the bytes until every one is filled, retrying a
    /// call that gives fewer or is interrupted. The kernel gives a failure as
    /// minus its error number.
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
        asm.mov(X1, X20);
        asm.mov_w(X2, 0);
        asm.mov_w(X8, SYS_GETRANDOM);
        asm.svc();
        // cmp x0, #0; b.le refused
        asm.word(0xf100_001f);
        asm.cond(LE, refused);
        // add x19, x19, x0; sub x20, x20, x0; b again
        asm.word(0x8b00_0000 | X0 << 16 | X19 << 5 | X19);
        asm.word(0xcb00_0000 | X0 << 16 | X20 << 5 | X20);
        asm.branch(again);
        asm.bind(refused);
        // cmn x0, #EINTR; b.eq again
        asm.word(0xb100_001f | EINTR << 10 | X0 << 5);
        asm.cond(EQ, again);
        asm.mov_w(X0, 1);
        asm.branch(end);
        asm.bind(filled);
        asm.mov_w(X0, 0);
        asm.bind(end);
        asm.load(X19, 8, false, Place::Frame(0));
        asm.load(X20, 8, false, Place::Frame(8));
    }

    fn raw(asm: &mut Asm, call: Raw) {
        let number = match call {
            Raw::Kind => {
                asm.mov_w(X0, 3);
                return;
            }
            Raw::Socket => 198,
            Raw::Bind => 200,
            Raw::Listen => 201,
            Raw::Accept => 202,
            Raw::Connect => 203,
            Raw::GetSockName => 204,
            Raw::SendTo => 206,
            Raw::RecvFrom => 207,
            Raw::RecvMsg => 212,
            Raw::SetSockOpt => 208,
            Raw::Close | Raw::CloseQueue | Raw::CloseFile => 57,
            Raw::Read => 63,
            Raw::Write => 64,
            Raw::PRead => 67,
            Raw::PWrite => 68,
            Raw::LSeek => 62,
            Raw::FChmod => 52,
            Raw::GetRandom => 278,
            Raw::OpenAt => 56,
            Raw::NanoSleep => 101,
            Raw::ClockGetTime | Raw::Now => 113,
            Raw::Kqueue
            | Raw::Kevent
            | Raw::FetchSend
            | Raw::FetchTake
            | Raw::SqlSend
            | Raw::SqlTake
            | Raw::TelemetryEmit
            | Raw::TelemetrySpanEnter
            | Raw::TelemetrySpanExit
            | Raw::ProcessRun
            | Raw::ProcessEnv => {
                // Linux has no `kqueue`, and no host that makes a request, and what is built
                // for them is never run there.
                asm.mov64(X0, -38i64 as u64);
                return;
            }
            Raw::ProcessFork => {
                // ARM64 Linux has no `fork` syscall; use `clone(SIGCHLD, 0, 0, 0, 0)`.
                asm.mov_w(X0, 17);
                asm.mov_w(X1, 0);
                asm.mov_w(X2, 0);
                asm.mov_w(X3, 0);
                asm.mov_w(X4, 0);
                asm.mov_w(X8, 220);
                asm.svc();
                return;
            }
            Raw::EpollCreate1 => 20,
            Raw::EpollCtl => 21,
            Raw::EpollWait => 22,
            Raw::ProcessPipe => 59,
            Raw::ProcessExecve => 221,
            Raw::ProcessWait4 => 260,
            Raw::ProcessExit => 93,
            Raw::ProcessOpen => 56,
            Raw::ProcessRead => 63,
            Raw::ProcessWrite => 64,
            Raw::ProcessClose => 57,
            Raw::ProcessRss => {
                // Read current RSS from `/proc/self/statm` (field 2 * 4096) via raw syscalls.
                // Stack layout (160 bytes):
                //   [sp+0..17]   "/proc/self/statm\0"
                //   [sp+16..24]  NUL + saved read count
                //   [sp+24..32]  saved fd
                //   [sp+32..160] 128-byte read buffer
                const X9: u32 = 9;
                const X10: u32 = 10;
                const X11: u32 = 11;
                const X12: u32 = 12;
                const X13: u32 = 13;
                const X14: u32 = 14;
                let fail = asm.label();
                let skip_first = asm.label();
                let parse_second = asm.label();
                let parsed = asm.label();
                let done = asm.label();

                asm.reserve_stack(160);
                let w0 = u64::from_le_bytes(*b"/proc/se");
                let w1 = u64::from_le_bytes(*b"lf/statm");
                asm.mov64(X9, w0);
                asm.store(Place::Frame(0), X9, 8);
                asm.mov64(X9, w1);
                asm.store(Place::Frame(8), X9, 8);
                asm.mov_w(X9, 0);
                asm.store(Place::Frame(16), X9, 8);

                // openat(AT_FDCWD = -100, "/proc/self/statm", O_RDONLY|O_CLOEXEC = 0x80000, 0)
                asm.mov64(X0, -100i64 as u64);
                asm.stack_address(X1, 0);
                asm.mov64(X2, 0x80000);
                asm.mov_w(X3, 0);
                asm.mov_w(X8, 56);
                asm.svc();
                asm.mov_w(X9, 0);
                asm.cmp(X0, X9);
                asm.cond(LT, fail);
                asm.store(Place::Frame(24), X0, 8);

                // read(fd, buf = sp+32, 128)
                asm.stack_address(X1, 32);
                asm.mov_w(X2, 128);
                asm.mov_w(X8, 63);
                asm.svc();
                asm.store(Place::Frame(16), X0, 8);

                // close(fd)
                asm.load(X0, 8, false, Place::Frame(24));
                asm.mov_w(X8, 57);
                asm.svc();

                // Check read length > 0
                asm.load(X1, 8, false, Place::Frame(16));
                asm.mov_w(X9, 1);
                asm.cmp(X1, X9);
                asm.cond(LT, fail);

                // X2 = ptr (sp+32), X3 = end (ptr + got), X11 = ' '
                asm.stack_address(X2, 32);
                asm.add(X3, X2, X1);
                asm.mov_w(X11, u16::from(b' '));

                // Skip first whitespace-separated field
                asm.bind(skip_first);
                asm.cmp(X2, X3);
                asm.cond(arm64::GE, fail);
                asm.load(X10, 1, false, Place::At(X2));
                asm.add_or_sub_imm(false, X2, X2, 1);
                asm.cmp(X10, X11);
                asm.cond(arm64::NE, skip_first);

                // Parse second field (resident pages) as unsigned decimal
                // X9 = acc, X12 = 10, X13 = '0' (48), X14 = '9'+1 (58)
                asm.mov_w(X9, 0);
                asm.mov_w(X12, 10);
                asm.mov_w(X13, u16::from(b'0'));
                asm.mov_w(X14, u16::from(b'9' + 1));
                asm.bind(parse_second);
                asm.cmp(X2, X3);
                asm.cond(arm64::GE, parsed);
                asm.load(X10, 1, false, Place::At(X2));
                asm.cmp(X10, X13);
                asm.cond(LT, parsed);
                asm.cmp(X10, X14);
                asm.cond(arm64::GE, parsed);
                asm.add_or_sub_imm(true, X10, X10, u32::from(b'0'));
                // mul x9, x9, x12
                asm.three(0x9b00_7c00, X9, X9, X12);
                asm.add(X9, X9, X10);
                asm.add_or_sub_imm(false, X2, X2, 1);
                asm.branch(parse_second);

                asm.bind(parsed);
                asm.mov_w(X12, 4096);
                // mul x0, x9, x12
                asm.three(0x9b00_7c00, X0, X9, X12);
                asm.branch(done);

                asm.bind(fail);
                asm.mov_w(X0, 0);

                asm.bind(done);
                asm.release_stack(160);
                return;
            }
            Raw::GpuRead => 63,
            Raw::GpuWrite => 64,
            Raw::GpuOpen => 56,
            Raw::GpuClose => 57,
            Raw::GpuGetenv => {
                asm.mov64(X0, -38i64 as u64);
                return;
            }
            Raw::GpuState => {
                asm.slot_address(X0, elf::GPU_STATE_SLOT);
                return;
            }
            Raw::GpuDlOpen => {
                asm.mov_w(X1, 2); // RTLD_NOW
                asm.call(elf::DLOPEN_SLOT);
                return;
            }
            Raw::GpuDlSym => {
                asm.call(elf::DLSYM_SLOT);
                return;
            }
            Raw::GpuCallC => {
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
            Raw::GpuMtlDispatch => {
                asm.mov_w(X0, 0);
                return;
            }
            Raw::CpuCount => {
                // Query online CPU count via sched_getaffinity(0, 128, &mask) and
                // popcount all returned 64-bit words (supports up to 1024 CPUs).
                const X9: u32 = 9;
                const X10: u32 = 10;
                const X11: u32 = 11;
                const X12: u32 = 12;
                let word_loop = asm.label();
                let bit_loop = asm.label();
                let next_word = asm.label();
                let done = asm.label();

                asm.reserve_stack(128);
                asm.mov_w(X0, 0); // pid = 0
                asm.mov_w(X1, 128); // cpusetsize = 128 bytes (16 u64 words)
                asm.stack_address(X2, 0); // mask = sp
                asm.mov_w(X8, 123); // SYS_sched_getaffinity
                asm.svc();
                // X0 = returned bytes (multiple of 8, <= 128) or < 0 on error.
                // X1 = remaining bytes, X2 = cursor ptr, X9 = total count,
                // X10 = current word, X11 = temp, X12 = 8.
                asm.mov(X1, X0);
                asm.stack_address(X2, 0);
                asm.mov_w(X9, 0);
                asm.mov_w(X12, 8);

                asm.bind(word_loop);
                asm.cmp(X1, X12);
                asm.cond(LT, done);
                asm.load(X10, 8, false, Place::At(X2));

                asm.bind(bit_loop);
                asm.cbz(X10, next_word);
                asm.add_or_sub_imm(true, X11, X10, 1);
                asm.three(0x8a00_0000, X10, X10, X11);
                asm.add_or_sub_imm(false, X9, X9, 1);
                asm.branch(bit_loop);

                asm.bind(next_word);
                asm.add_or_sub_imm(false, X2, X2, 8);
                asm.add_or_sub_imm(true, X1, X1, 8);
                asm.branch(word_loop);

                asm.bind(done);
                asm.mov(X0, X9);
                asm.release_stack(128);
                return;
            }
            Raw::PoolState => {
                asm.slot_address(X0, elf::POOL_STATE_SLOT);
                return;
            }
            Raw::FutexWait => {
                // X0 = addr, X1 = expected -> futex(addr, FUTEX_WAIT_PRIVATE, expected, NULL, NULL, 0)
                asm.mov(X2, X1);
                asm.mov_w(X1, 128); // FUTEX_WAIT_PRIVATE
                asm.mov_w(X3, 0);
                asm.mov_w(X4, 0);
                asm.mov_w(X5, 0);
                asm.mov_w(X8, 98); // SYS_futex
                asm.svc();
                return;
            }
            Raw::FutexWake => {
                // X0 = addr, X1 = count -> futex(addr, FUTEX_WAKE_PRIVATE, count, NULL, NULL, 0)
                asm.mov(X2, X1);
                asm.mov_w(X1, 129); // FUTEX_WAKE_PRIVATE
                asm.mov_w(X3, 0);
                asm.mov_w(X4, 0);
                asm.mov_w(X5, 0);
                asm.mov_w(X8, 98); // SYS_futex
                asm.svc();
                return;
            }
            Raw::ThreadSpawn => {
                // X0 = slot_ptr ([gen: u32, sleeping: u32, pool_ptr: u64, tid: u64]).
                // Allocates a 64 KB stack via mmap and spawns a detached persistent worker thread.
                const WORKER_STACK: u64 = 65_536;
                const X9: u32 = 9;
                let mmap_fail = asm.label();
                let parent_check = asm.label();
                let clone_fail = asm.label();
                let done = asm.label();

                asm.reserve_stack(16);
                asm.store(Place::Frame(0), X0, 8); // save slot_ptr

                // mmap(NULL, WORKER_STACK, PROT_RW, MAP_PRIVATE|MAP_ANON, -1, 0)
                asm.mov_w(X0, 0);
                asm.mov64(X1, WORKER_STACK);
                asm.mov_w(X2, PROT_READ_WRITE);
                asm.mov_w(X3, MAP_PRIVATE_ANONYMOUS);
                asm.mov64(X4, u64::MAX);
                asm.mov_w(X5, 0);
                asm.mov_w(X8, SYS_MMAP);
                asm.svc();
                // cmp x0, #0; b.le mmap_fail
                asm.word(0xf100_001f);
                asm.cond(LE, mmap_fail);

                asm.store(Place::Frame(8), X0, 8); // save stack_base
                asm.mov64(X9, WORKER_STACK - 16);
                // add x1, x0, x9 (child_stack = stack_base + WORKER_STACK - 16, 16-byte aligned)
                asm.word(0x8b00_0000 | (X9 << 16) | (X0 << 5) | X1);
                asm.load(X9, 8, false, Place::Frame(0)); // slot_ptr
                asm.store(Place::At(X1), X9, 8);

                // CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD
                asm.mov64(X0, 0x0001_0f00);
                asm.mov_w(X2, 0); // ptid
                asm.mov_w(X3, 0); // tls
                asm.mov_w(X4, 0); // ctid
                asm.mov_w(X8, 220); // SYS_clone
                asm.svc();
                // cmp x0, #0; b.ne parent_check
                asm.word(0xf100_001f);
                asm.cond(arm64::NE, parent_check);

                // --- Child persistent worker thread (SP == child_stack, 16-byte aligned) ---
                asm.load(X0, 8, false, Place::Frame(0)); // slot_ptr
                asm.emit_pool_worker_loop(
                    |a| {
                        a.mov(X2, X1);
                        a.mov_w(X1, 128); // FUTEX_WAIT_PRIVATE
                        a.mov_w(X3, 0);
                        a.mov_w(X4, 0);
                        a.mov_w(X5, 0);
                        a.mov_w(X8, 98); // SYS_futex
                        a.svc();
                    },
                    |a| {
                        a.mov(X2, X1);
                        a.mov_w(X1, 129); // FUTEX_WAKE_PRIVATE
                        a.mov_w(X3, 0);
                        a.mov_w(X4, 0);
                        a.mov_w(X5, 0);
                        a.mov_w(X8, 98); // SYS_futex
                        a.svc();
                    },
                );

                // --- Parent path ---
                asm.bind(parent_check);
                // cmp x0, #0; b.le clone_fail
                asm.word(0xf100_001f);
                asm.cond(LE, clone_fail);
                asm.release_stack(16);
                asm.branch(done);

                asm.bind(clone_fail);
                asm.load(X0, 8, false, Place::Frame(8));
                asm.mov64(X1, WORKER_STACK);
                asm.mov_w(X8, 215); // SYS_munmap
                asm.svc();

                asm.bind(mmap_fail);
                asm.mov64(X0, -1i64 as u64);
                asm.release_stack(16);

                asm.bind(done);
                return;
            }
            Raw::ThreadCall
            | Raw::AtomicLoad32
            | Raw::AtomicStore32
            | Raw::AtomicLoad64
            | Raw::AtomicStore64
            | Raw::AtomicCas32
            | Raw::AtomicAdd32
            | Raw::CpuPause => {
                unreachable!("architecture raw op is lowered directly in arm64")
            }
            Raw::ThreadAlloc => {
                // X0 = bytes -> mmap(NULL, bytes, PROT_RW, MAP_PRIVATE|MAP_ANON, -1, 0)
                asm.mov(X1, X0);
                asm.mov_w(X0, 0);
                asm.mov_w(X2, PROT_READ_WRITE);
                asm.mov_w(X3, MAP_PRIVATE_ANONYMOUS);
                asm.mov64(X4, u64::MAX);
                asm.mov_w(X5, 0);
                asm.mov_w(X8, SYS_MMAP);
                asm.svc();
                return;
            }
        };
        asm.mov_w(X8, number);
        asm.svc();
    }

    fn end(asm: &mut Asm) {
        asm.mov_w(X8, SYS_EXIT_GROUP);
        asm.svc();
    }

    /// Maps fresh pages that only this process sees. The kernel gives a
    /// failure as minus its error number.
    fn alloc(asm: &mut Asm, fail: usize) {
        asm.mov_w(X0, 0);
        asm.mov_w(X2, PROT_READ_WRITE);
        asm.mov_w(X3, MAP_PRIVATE_ANONYMOUS);
        asm.mov64(X4, u64::MAX);
        asm.mov_w(X5, 0);
        asm.mov_w(X8, SYS_MMAP);
        asm.svc();
        // cmp x0, #0; b.lt fail
        asm.word(0xf100_001f);
        asm.cond(LT, fail);
    }

    /// Returns a mapped run of `x1` bytes starting at `x0` to the kernel.
    fn dealloc(asm: &mut Asm) {
        const SYS_MUNMAP: u16 = 215;
        asm.mov_w(X8, SYS_MUNMAP);
        asm.svc();
    }

    /// The kernel starts the program with the stack holding the number of
    /// words, and then the addresses of the words, the program's name first.
    fn arguments_on_entry(asm: &mut Asm) {
        asm.load(X0, 8, false, Place::Frame(0));
        asm.stack_address(X1, 8);
        asm.mov_w(X2, 0);
    }

    fn arguments_by_call(_: &mut Asm) {}

    const HAS_SME: bool = true;

    /// Probes `AT_HWCAP2` (`HWCAP2_SME = 1 << 23`, `HWCAP2_SME_F64F64 = 1 << 25`)
    /// by reading `/proc/self/auxv` via raw Linux syscalls (`openat`, `read`,
    /// `close`, zero libc) and caches the bitmask in `elf::SME_CAPS_SLOT`.
    fn sme_caps(asm: &mut Asm) {
        const SYS_OPENAT: u16 = 56;
        const SYS_CLOSE: u16 = 57;
        const AT_HWCAP2: u16 = 26;
        const HWCAP2_SME_BIT: u32 = 23;
        const HWCAP2_SME_F64F64_BIT: u32 = 25;
        const X9: u32 = 9;
        const X10: u32 = 10;
        const X11: u32 = 11;
        const X12: u32 = 12;
        const X13: u32 = 13;
        const X14: u32 = 14;
        const X15: u32 = 15;

        let done = asm.label();
        let read_loop = asm.label();
        let scan_loop = asm.label();
        let scan_next = asm.label();
        let close_fd = asm.label();
        let store_caps = asm.label();

        // Hot path: return cached capability bitmask if already probed.
        asm.slot_address(X9, elf::SME_CAPS_SLOT);
        asm.load(X0, 8, false, Place::At(X9));
        asm.cbnz(X0, done);

        // Slow path: probe `/proc/self/auxv` once per process.
        asm.reserve_stack(512);
        asm.mov64(X10, u64::from_le_bytes(*b"/proc/se"));
        asm.store(Place::Frame(0), X10, 8);
        asm.mov64(X10, u64::from_le_bytes(*b"lf/auxv\0"));
        asm.store(Place::Frame(8), X10, 8);

        asm.mov_w(X11, 1); // bit 0 = probed
        asm.mov64(X0, -100i64 as u64); // AT_FDCWD
        asm.stack_address(X1, 0);
        asm.mov_w(X2, 0); // O_RDONLY
        asm.mov_w(X3, 0);
        asm.mov_w(X8, SYS_OPENAT);
        asm.svc();
        // cmp x0, #0; b.lt store_caps
        asm.word(0xf100_001f);
        asm.cond(LT, store_caps);

        asm.mov(X10, X0); // fd
        asm.bind(read_loop);
        asm.mov(X0, X10);
        asm.stack_address(X1, 16);
        asm.mov_w(X2, 496); // 31 * 16 bytes
        asm.mov_w(X8, SYS_READ);
        asm.svc();
        // cmp x0, #0; b.le close_fd
        asm.word(0xf100_001f);
        asm.cond(LE, close_fd);
        asm.lsr_imm(X12, X0, 4); // number of 16-byte (key, val) entries
        asm.cbz(X12, close_fd);
        asm.stack_address(X13, 16);

        asm.bind(scan_loop);
        asm.load(X14, 8, false, Place::At(X13)); // key
        asm.cbz(X14, close_fd); // AT_NULL
        asm.mov_w(X15, AT_HWCAP2);
        asm.cmp(X14, X15);
        asm.cond(arm64::NE, scan_next);

        // Found AT_HWCAP2: test HWCAP2_SME and HWCAP2_SME_F64F64.
        asm.load(X14, 8, false, Place::Displaced { base: X13, disp: 8 });
        asm.extract_bit(X15, X14, HWCAP2_SME_BIT);
        asm.cbz(X15, close_fd);
        asm.mov_w(X15, 2); // bit 1 = FEAT_SME
        asm.orr_reg(X11, X11, X15);
        asm.extract_bit(X15, X14, HWCAP2_SME_F64F64_BIT);
        asm.cbz(X15, close_fd);
        asm.mov_w(X15, 4); // bit 2 = FEAT_SME_F64F64
        asm.orr_reg(X11, X11, X15);
        asm.branch(close_fd);

        asm.bind(scan_next);
        asm.add_or_sub_imm(false, X13, X13, 16);
        asm.add_or_sub_imm(true, X12, X12, 1);
        asm.cbnz(X12, scan_loop);
        asm.branch(read_loop);

        asm.bind(close_fd);
        asm.mov(X0, X10);
        asm.mov_w(X8, SYS_CLOSE);
        asm.svc();

        asm.bind(store_caps);
        asm.release_stack(512);
        asm.store(Place::At(X9), X11, 8);
        asm.mov(X0, X11);
        asm.bind(done);
    }
}

fn fd(stream: Stream) -> u16 {
    match stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    }
}
