//! Linux on x86-64: a static ELF executable that talks to the kernel
//! directly through system calls, written by the shared ELF writer with
//! the shared x86-64 instructions.

use super::Part;
use super::elf::{self, Machine};
use super::x86_64::{self, Asm, LE, Place, R8, R9, R10, RAX, RDI, RDX, RSI, Reg, S, System, Z};
use crate::scalar::{Program, Raw, Stream};

const SYS_READ: u32 = 0;
const SYS_WRITE: u32 = 1;
const SYS_MMAP: u32 = 9;
const SYS_GETRANDOM: u32 = 318;
const SYS_EXIT_GROUP: u32 = 231;
const EINTR: i8 = 4;
const PROT_READ_WRITE: u32 = 0x1 | 0x2;
const MAP_PRIVATE_ANONYMOUS: u32 = 0x02 | 0x20;

/// The executable for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let (asm, mut data, parts) = x86_64::code::<Linux>(program);
    if program.uses_gpu_native() {
        let code_len = asm.len() + data.iter().map(|(_, d)| d.len()).sum::<usize>();
        let (executable, code_addr) =
            elf::dynamic_executable(Machine::X86_64, code_len, |code_addr, got_addr| {
                super::write_addresses(program, &mut data, asm.code_len(), code_addr);
                asm.finish(&data, code_addr, got_addr)
            });
        return (executable, super::shifted(parts, code_addr));
    }
    if program.uses_parallel() {
        let code_len = asm.len() + data.iter().map(|(_, d)| d.len()).sum::<usize>();
        let bss_bytes = ((elf::POOL_STATE_SLOT + 1) * 8) as u64;
        let (executable, code_addr) = elf::executable_with_bss(
            Machine::X86_64,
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
    super::write_addresses(program, &mut data, asm.code_len(), elf::CODE_ADDRESS);
    // Nothing refers to a slot, and every offset is relative.
    let executable = elf::executable(Machine::X86_64, &asm.finish(&data, 0, 0));
    (executable, super::shifted(parts, elf::CODE_ADDRESS))
}

/// Emits a relocatable ELF64 object file (`.o`) exporting C-ABI symbols.
pub fn emit_object(program: &Program, exports: &[(String, usize)]) -> Vec<u8> {
    let (code, symbols, relocs) = x86_64::code_object::<Linux>(program, exports);
    elf::relocatable_object(Machine::X86_64, &code, &symbols, &relocs)
}

struct Linux;

impl System for Linux {
    const RESERVED: u32 = 0;
    const TEXT: (Reg, Reg) = (RSI, RDX);

    /// Writes every byte, retrying a write that is cut short or
    /// interrupted, and jumps to `fail` if the kernel refuses it.
    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.test(RDX);
        asm.jcc(Z, done);
        asm.mov32(RAX, SYS_WRITE);
        asm.mov32(RDI, fd(stream));
        asm.syscall();
        asm.test(RAX);
        asm.jcc(LE, refused);
        asm.add(RSI, RAX);
        asm.sub(RDX, RAX);
        asm.jmp(again);
        asm.bind(refused);
        asm.cmp_imm8(RAX, -EINTR);
        asm.jcc(Z, again);
        asm.jmp(fail);
        asm.bind(done);
    }

    /// Reads from file 0, retrying a read that is interrupted, and jumps to
    /// `fail` if the kernel refuses it. The kernel gives a failure as minus
    /// its error number.
    fn read(asm: &mut Asm, fail: usize) {
        let again = asm.label();
        let done = asm.label();
        let refused = asm.label();
        asm.bind(again);
        asm.mov32(RAX, SYS_READ);
        asm.mov32(RDI, 0);
        asm.syscall();
        asm.test(RAX);
        asm.jcc(S, refused);
        asm.jmp(done);
        asm.bind(refused);
        asm.cmp_imm8(RAX, -EINTR);
        asm.jcc(Z, again);
        asm.jmp(fail);
        asm.bind(done);
    }

    /// Asks the kernel for the bytes until every one is filled, retrying a
    /// call that gives fewer or is interrupted. The kernel gives a failure as
    /// minus its error number.
    fn entropy(asm: &mut Asm) {
        let again = asm.label();
        let filled = asm.label();
        let refused = asm.label();
        let end = asm.label();
        asm.bind(again);
        asm.test(RSI);
        asm.jcc(Z, filled);
        asm.mov32(RAX, SYS_GETRANDOM);
        asm.mov32(RDX, 0);
        asm.syscall();
        asm.test(RAX);
        asm.jcc(LE, refused);
        asm.add(RDI, RAX);
        asm.sub(RSI, RAX);
        asm.jmp(again);
        asm.bind(refused);
        asm.cmp_imm8(RAX, -EINTR);
        asm.jcc(Z, again);
        asm.mov32(RAX, 1);
        asm.jmp(end);
        asm.bind(filled);
        asm.mov32(RAX, 0);
        asm.bind(end);
    }

    fn raw(asm: &mut Asm, call: Raw) {
        let number = match call {
            Raw::Kind => {
                asm.mov32(RAX, 0);
                return;
            }
            Raw::Socket => 41,
            Raw::Connect => 42,
            Raw::Accept => 43,
            Raw::SendTo => 44,
            Raw::RecvFrom => 45,
            Raw::RecvMsg => 47,
            Raw::Bind => 49,
            Raw::Listen => 50,
            Raw::GetSockName => 51,
            Raw::SetSockOpt => 54,
            Raw::Close | Raw::CloseQueue | Raw::CloseFile => 3,
            Raw::Read => 0,
            Raw::Write => 1,
            Raw::PRead => 17,
            Raw::PWrite => 18,
            Raw::LSeek => 8,
            Raw::FChmod => 91,
            Raw::GetRandom => 318,
            Raw::OpenAt => 257,
            Raw::NanoSleep => 35,
            Raw::ClockGetTime | Raw::Now => 228,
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
            | Raw::ProcessEnv
            | Raw::GpuGetenv => {
                // Linux has no `kqueue`, and no host that makes a request, and what is built
                // for them is never run there.
                asm.mov64(RAX, -38i64 as u64);
                return;
            }
            Raw::EpollCreate1 => 291,
            Raw::EpollCtl => 233,
            Raw::EpollWait => 281,
            Raw::ProcessPipe => 293,
            Raw::ProcessFork => 57,
            Raw::ProcessExecve => 59,
            Raw::ProcessWait4 => 61,
            Raw::ProcessExit => 60,
            Raw::ProcessOpen => 257,
            Raw::ProcessRead => 0,
            Raw::ProcessWrite => 1,
            Raw::ProcessClose => 3,
            Raw::ProcessRss => {
                // Read current RSS from `/proc/self/statm` (field 2 * 4096) via raw syscalls.
                // Stack layout (160 bytes):
                //   [rsp+0..17]   "/proc/self/statm\0"
                //   [rsp+16..24]  NUL + saved read count
                //   [rsp+24..32]  saved fd
                //   [rsp+32..160] 128-byte read buffer
                let fail = asm.label();
                let skip_first = asm.label();
                let parse_second = asm.label();
                let parsed = asm.label();
                let done = asm.label();

                asm.reserve_stack(160);
                let w0 = u64::from_le_bytes(*b"/proc/se");
                let w1 = u64::from_le_bytes(*b"lf/statm");
                asm.mov64(RAX, w0);
                asm.store(Place::Frame(0), RAX, 8);
                asm.mov64(RAX, w1);
                asm.store(Place::Frame(8), RAX, 8);
                asm.mov32(RAX, 0);
                asm.store(Place::Frame(16), RAX, 8);

                // openat(AT_FDCWD = -100, "/proc/self/statm", O_RDONLY|O_CLOEXEC = 0x80000, 0)
                asm.mov64(RDI, -100i64 as u64);
                asm.stack_address(RSI, 0);
                asm.mov32(RDX, 0x80000);
                asm.mov32(R10, 0);
                asm.mov32(RAX, 257);
                asm.syscall();
                asm.test(RAX);
                asm.jcc(x86_64::S, fail);
                asm.store(Place::Frame(24), RAX, 8);

                // read(fd, buf = rsp+32, 128)
                asm.mov(RDI, RAX);
                asm.stack_address(RSI, 32);
                asm.mov32(RDX, 128);
                asm.mov32(RAX, 0);
                asm.syscall();
                asm.store(Place::Frame(16), RAX, 8);

                // close(fd)
                asm.load(RDI, 8, false, Place::Frame(24));
                asm.mov32(RAX, 3);
                asm.syscall();

                // Check read length > 0
                asm.load(RDI, 8, false, Place::Frame(16));
                asm.cmp_imm8(RDI, 1);
                asm.jcc(x86_64::L, fail);

                // RSI = ptr (rsp+32), RDX = end (ptr + got), R8 = 1 (step)
                asm.stack_address(RSI, 32);
                asm.mov(RDX, RSI);
                asm.add(RDX, RDI);
                asm.mov32(R8, 1);

                // Skip first whitespace-separated field (total program size)
                asm.bind(skip_first);
                asm.cmp(RSI, RDX);
                asm.jcc(x86_64::AE, fail);
                asm.load(x86_64::RCX, 1, false, Place::At(RSI));
                asm.add(RSI, R8);
                asm.cmp_imm8(x86_64::RCX, b' ' as i8);
                asm.jcc(x86_64::NE, skip_first);

                // Parse second field (resident pages) as unsigned decimal
                // R8 = acc, R9 = 10, R10 = 48 ('0'), R11 = 1
                asm.mov32(R8, 0);
                asm.mov32(R9, 10);
                asm.mov32(R10, b'0' as u32);
                asm.mov32(x86_64::R11, 1);
                asm.bind(parse_second);
                asm.cmp(RSI, RDX);
                asm.jcc(x86_64::AE, parsed);
                asm.load(x86_64::RCX, 1, false, Place::At(RSI));
                asm.sub(x86_64::RCX, R10);
                asm.cmp_imm8(x86_64::RCX, 10);
                asm.jcc(x86_64::AE, parsed);
                asm.imul(R8, R9);
                asm.add(R8, x86_64::RCX);
                asm.add(RSI, x86_64::R11);
                asm.jmp(parse_second);

                asm.bind(parsed);
                asm.mov32(R9, 4096);
                asm.imul(R8, R9);
                asm.mov(RAX, R8);
                asm.jmp(done);

                asm.bind(fail);
                asm.mov32(RAX, 0);

                asm.bind(done);
                asm.release_stack(160);
                return;
            }
            Raw::GpuRead => 0,
            Raw::GpuWrite => 1,
            Raw::GpuOpen => 257,
            Raw::GpuClose => 3,
            Raw::GpuState => {
                asm.slot_address(RAX, elf::GPU_STATE_SLOT);
                return;
            }
            Raw::GpuDlOpen => {
                // RDI = path_cstr; pass RTLD_NOW = 2 in RSI.
                asm.mov32(RSI, 2);
                asm.call_slot(elf::DLOPEN_SLOT);
                return;
            }
            Raw::GpuDlSym => {
                // RDI = handle, RSI = name_cstr.
                asm.call_slot(elf::DLSYM_SLOT);
                return;
            }
            Raw::GpuCallC => {
                // RDI = fn_ptr, RSI = args_ptr ([u64; 8]).
                // System V AMD64 ABI: RDI, RSI, RDX, RCX, R8, R9, [rsp+0], [rsp+8].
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
                    x86_64::RCX,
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
            Raw::GpuMtlDispatch => {
                asm.mov32(RAX, 0);
                return;
            }
            Raw::CpuCount => {
                // Query online CPU count via sched_getaffinity(0, 128, &mask) and
                // popcount all returned 64-bit words (supports up to 1024 CPUs).
                let word_loop = asm.label();
                let bit_loop = asm.label();
                let next_word = asm.label();
                let done = asm.label();

                asm.reserve_stack(128);
                asm.mov32(RDI, 0); // pid = 0
                asm.mov32(RSI, 128); // cpusetsize = 128 bytes (16 u64 words)
                asm.stack_address(RDX, 0); // mask = rsp
                asm.mov32(RAX, 204); // SYS_sched_getaffinity
                asm.syscall();
                // RAX = returned bytes (multiple of 8, <= 128) or < 0 on error.
                // RDI = remaining bytes, RSI = cursor ptr, R8 = total count,
                // R9 = current word, R10 = temp, RDX = 1, R11 = 8.
                asm.mov32(R8, 0);
                asm.mov(RDI, RAX);
                asm.stack_address(RSI, 0);
                asm.mov32(RDX, 1);
                asm.mov32(x86_64::R11, 8);

                asm.bind(word_loop);
                asm.cmp_imm8(RDI, 8);
                asm.jcc(x86_64::L, done);
                asm.load(R9, 8, false, Place::At(RSI));

                asm.bind(bit_loop);
                asm.test(R9);
                asm.jcc(Z, next_word);
                asm.mov(R10, R9);
                asm.sub(R10, RDX);
                asm.and(R9, R10);
                asm.add(R8, RDX);
                asm.jmp(bit_loop);

                asm.bind(next_word);
                asm.add(RSI, x86_64::R11);
                asm.sub(RDI, x86_64::R11);
                asm.jmp(word_loop);

                asm.bind(done);
                asm.mov(RAX, R8);
                asm.release_stack(128);
                return;
            }
            Raw::PoolState => {
                asm.slot_address(RAX, elf::POOL_STATE_SLOT);
                return;
            }
            Raw::FutexWait => {
                // RDI = addr, RSI = expected -> futex(addr, FUTEX_WAIT_PRIVATE, expected, NULL, NULL, 0)
                asm.mov(RDX, RSI);
                asm.mov32(RSI, 128); // FUTEX_WAIT_PRIVATE
                asm.mov32(R10, 0);
                asm.mov32(R8, 0);
                asm.mov32(R9, 0);
                asm.mov32(RAX, 202); // SYS_futex
                asm.syscall();
                return;
            }
            Raw::FutexWake => {
                // RDI = addr, RSI = count -> futex(addr, FUTEX_WAKE_PRIVATE, count, NULL, NULL, 0)
                asm.mov(RDX, RSI);
                asm.mov32(RSI, 129); // FUTEX_WAKE_PRIVATE
                asm.mov32(R10, 0);
                asm.mov32(R8, 0);
                asm.mov32(R9, 0);
                asm.mov32(RAX, 202); // SYS_futex
                asm.syscall();
                return;
            }
            Raw::ThreadSpawn => {
                // RDI = slot_ptr ([gen: u32, sleeping: u32, pool_ptr: u64, tid: u64]).
                // Allocates a 64 KB stack via mmap and spawns a detached persistent worker thread.
                const WORKER_STACK: u32 = 65_536;
                let mmap_fail = asm.label();
                let parent_check = asm.label();
                let clone_fail = asm.label();
                let done = asm.label();

                asm.reserve_stack(16);
                asm.store(Place::Frame(0), RDI, 8); // save slot_ptr

                // mmap(NULL, WORKER_STACK, PROT_RW, MAP_PRIVATE|MAP_ANON, -1, 0)
                asm.mov32(RDI, 0);
                asm.mov32(RSI, WORKER_STACK);
                asm.mov32(RDX, PROT_READ_WRITE);
                asm.mov32(R10, MAP_PRIVATE_ANONYMOUS);
                asm.mov64(R8, u64::MAX);
                asm.mov32(R9, 0);
                asm.mov32(RAX, SYS_MMAP);
                asm.syscall();
                asm.test(RAX);
                asm.jcc(LE, mmap_fail);

                asm.store(Place::Frame(8), RAX, 8); // save stack_base
                asm.mov(RSI, RAX);
                asm.mov32(RDX, WORKER_STACK - 16);
                asm.add(RSI, RDX); // child_stack = stack_base + WORKER_STACK - 16 (16-byte aligned)
                asm.load(RDI, 8, false, Place::Frame(0)); // slot_ptr
                asm.store(Place::At(RSI), RDI, 8);

                // CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD
                asm.mov32(RDI, 0x0001_0f00);
                asm.mov32(RDX, 0); // ptid
                asm.mov32(R10, 0); // ctid
                asm.mov32(R8, 0); // tls
                asm.mov32(RAX, 56); // SYS_clone
                asm.syscall();
                asm.test(RAX);
                asm.jcc(x86_64::NE, parent_check);

                // --- Child persistent worker thread (RSP == child_stack, 16-byte aligned) ---
                let outer_loop = asm.label();
                let spin_loop = asm.label();
                let park = asm.label();
                let clear_sleep = asm.label();
                let have_work = asm.label();
                let end_ok = asm.label();
                let skip_call = asm.label();

                asm.load(x86_64::R12, 8, false, Place::Frame(0)); // slot_ptr
                asm.load(
                    x86_64::R13,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R12,
                        disp: 8,
                    },
                ); // pool_ptr
                asm.load(
                    x86_64::R14,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R12,
                        disp: 16,
                    },
                ); // tid
                asm.mov32(x86_64::R15, 0); // last_gen = 0

                asm.bind(outer_loop);
                asm.mov32(x86_64::RBX, 0); // spin = 0

                asm.bind(spin_loop);
                asm.load(RAX, 4, false, Place::At(x86_64::R12)); // slot.gen
                asm.cmp(RAX, x86_64::R15);
                asm.jcc(x86_64::NE, have_work);
                asm.mov32(RDX, 4096);
                asm.cmp(x86_64::RBX, RDX);
                asm.jcc(x86_64::AE, park);
                asm.pause();
                asm.mov32(RDX, 1);
                asm.add(x86_64::RBX, RDX);
                asm.jmp(spin_loop);

                asm.bind(park);
                asm.mov(RDI, x86_64::R12);
                asm.mov32(RDX, 4);
                asm.add(RDI, RDX); // &slot.sleeping
                asm.mov32(RAX, 1);
                asm.xchg32_rdi_eax(); // slot.sleeping = 1 (seq_cst)
                asm.load(RAX, 4, false, Place::At(x86_64::R12)); // re-check slot.gen
                asm.cmp(RAX, x86_64::R15);
                asm.jcc(x86_64::NE, clear_sleep);
                asm.mov(RDI, x86_64::R12);
                asm.mov32(RSI, 128); // FUTEX_WAIT_PRIVATE
                asm.mov(RDX, x86_64::R15);
                asm.mov32(R10, 0);
                asm.mov32(R8, 0);
                asm.mov32(R9, 0);
                asm.mov32(RAX, 202); // SYS_futex
                asm.syscall();

                asm.bind(clear_sleep);
                asm.mov(RDI, x86_64::R12);
                asm.mov32(RDX, 4);
                asm.add(RDI, RDX);
                asm.mov32(RAX, 0);
                asm.xchg32_rdi_eax(); // slot.sleeping = 0
                asm.jmp(outer_loop);

                asm.bind(have_work);
                asm.mov(x86_64::R15, RAX); // last_gen = new_gen
                asm.load(
                    x86_64::R11,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R13,
                        disp: 64,
                    },
                ); // worker_addr
                asm.load(
                    R8,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R13,
                        disp: 72,
                    },
                ); // ctx
                asm.load(
                    R9,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R13,
                        disp: 80,
                    },
                ); // total
                asm.load(
                    R10,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R13,
                        disp: 88,
                    },
                ); // chunk
                asm.mov(RDI, x86_64::R14);
                asm.imul(RDI, R10); // start = tid * chunk
                asm.mov(RSI, RDI);
                asm.add(RSI, R10); // start + chunk
                asm.cmp(RSI, R9);
                asm.jcc(x86_64::B, end_ok);
                asm.mov(RSI, R9); // end = min(start + chunk, total)
                asm.bind(end_ok);
                asm.cmp(RDI, RSI);
                asm.jcc(x86_64::AE, skip_call);
                asm.call_reg(x86_64::R11);

                asm.bind(skip_call);
                asm.mov(RDI, x86_64::R13);
                asm.mov32(RDX, 128);
                asm.add(RDI, RDX); // &pool.remaining
                asm.mov32(RAX, u32::MAX); // -1
                asm.lock_xadd32_rdi_eax(); // old remaining in RAX
                asm.cmp_imm8(RAX, 1);
                asm.jcc(x86_64::NE, outer_loop);
                asm.load(
                    RAX,
                    4,
                    false,
                    Place::Displaced {
                        base: x86_64::R13,
                        disp: 132,
                    },
                ); // pool.main_sleeping
                asm.test32(RAX);
                asm.jcc(Z, outer_loop);
                asm.mov(RDI, x86_64::R13);
                asm.mov32(RDX, 128);
                asm.add(RDI, RDX);
                asm.mov32(RSI, 129); // FUTEX_WAKE_PRIVATE
                asm.mov32(RDX, 1);
                asm.mov32(R10, 0);
                asm.mov32(R8, 0);
                asm.mov32(R9, 0);
                asm.mov32(RAX, 202); // SYS_futex
                asm.syscall();
                asm.jmp(outer_loop);

                // --- Parent path ---
                asm.bind(parent_check);
                asm.test(RAX);
                asm.jcc(LE, clone_fail);
                asm.release_stack(16);
                asm.jmp(done);

                asm.bind(clone_fail);
                asm.load(RDI, 8, false, Place::Frame(8));
                asm.mov32(RSI, WORKER_STACK);
                asm.mov32(RAX, 11); // SYS_munmap
                asm.syscall();

                asm.bind(mmap_fail);
                asm.mov64(RAX, -1i64 as u64);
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
                unreachable!("architecture raw op is lowered directly in x86_64")
            }
            Raw::ThreadAlloc => {
                // RDI = bytes -> mmap(NULL, bytes, PROT_RW, MAP_PRIVATE|MAP_ANON, -1, 0)
                asm.mov(RSI, RDI);
                asm.mov32(RDI, 0);
                asm.mov32(RDX, PROT_READ_WRITE);
                asm.mov32(R10, MAP_PRIVATE_ANONYMOUS);
                asm.mov64(R8, u64::MAX);
                asm.mov32(R9, 0);
                asm.mov32(RAX, SYS_MMAP);
                asm.syscall();
                return;
            }
        };
        asm.mov32(RAX, number);
        asm.syscall();
    }

    fn end(asm: &mut Asm) {
        asm.mov32(RAX, SYS_EXIT_GROUP);
        asm.syscall();
    }

    /// Maps fresh pages that only this process sees. The kernel gives a
    /// failure as minus its error number.
    fn alloc(asm: &mut Asm, fail: usize) {
        asm.mov32(RDI, 0);
        asm.mov32(RDX, PROT_READ_WRITE);
        asm.mov32(R10, MAP_PRIVATE_ANONYMOUS);
        asm.mov64(R8, u64::MAX);
        asm.mov32(R9, 0);
        asm.mov32(RAX, SYS_MMAP);
        asm.syscall();
        asm.test(RAX);
        asm.jcc(S, fail);
    }

    /// Returns a mapped run of `rsi` bytes starting at `rdi` to the kernel.
    fn dealloc(asm: &mut Asm) {
        const SYS_MUNMAP: u32 = 11;
        asm.mov32(RAX, SYS_MUNMAP);
        asm.syscall();
    }

    /// The kernel starts the program with the stack holding the number of
    /// words, and then the addresses of the words, the program's name first.
    fn arguments_on_entry(asm: &mut Asm) {
        asm.load(RDI, 8, false, Place::Frame(0));
        asm.stack_address(RSI, 8);
        asm.mov32(R8, 0);
    }

    fn arguments_by_call(_: &mut Asm) {}
}

fn fd(stream: Stream) -> u32 {
    match stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    }
}
