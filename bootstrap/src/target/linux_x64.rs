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
    // The executable is loaded where it asks to be, so an address among the
    // data is written as the build knows it.
    super::write_addresses(program, &mut data, asm.code_len(), elf::CODE_ADDRESS);
    // Nothing refers to a slot, and every offset is relative.
    let executable = elf::executable(Machine::X86_64, &asm.finish(&data, 0, 0));
    (executable, super::shifted(parts, elf::CODE_ADDRESS))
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
