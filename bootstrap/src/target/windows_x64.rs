//! Windows on x86-64: a PE executable for the console that reaches the
//! kernel through `KERNEL32.dll`, which the system's loader links. The
//! executable is written by `pe`.

use super::Part;
use super::pe::{
    self, ACCEPT, BIND, CLOSE_HANDLE, CLOSE_SOCKET, CONNECT, CREATE_FILE, CREATE_PROCESS,
    EXIT_PROCESS, GET_COMMAND_LINE, GET_ENVIRONMENT_VARIABLE, GET_ENVIRONMENT_VARIABLE_A,
    GET_EXIT_CODE_PROCESS, GET_FILE_SIZE, GET_LAST_ERROR, GET_PROC_ADDRESS, GET_SOCK_NAME,
    GET_STD_HANDLE, LISTEN, LOAD_LIBRARY_A, MEM_COMMIT_RESERVE, MOST_PER_WRITE, Machine,
    PAGE_READWRITE, READ_FILE, RECV_FROM, SEND_TO, SET_SOCK_OPT, SOCKET, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, VIRTUAL_ALLOC, WAIT_FOR_SINGLE_OBJECT, WRITE_FILE,
    WSA_GET_LAST_ERROR, WSA_STARTUP, gpu_state_slot, process_prng, socket_slot,
};
use super::x86_64::{
    self, Asm, NE, Place, R8, R9, R10, RAX, RBX, RCX, RDI, RDX, RSI, Reg, System, Z,
};
use crate::scalar::{Program, Raw, Stream};

const MACHINE: Machine = Machine {
    machine: 0x8664, // x86-64
    // An executable image with no relocations, that can use addresses
    // above 2 GiB.
    characteristics: 0x0001 | 0x0002 | 0x0020,
    // Compatible with data execution prevention, and aware of Terminal
    // Server.
    dll_characteristics: 0x0100 | 0x8000,
    version: (6, 0), // Vista
};

/// The bytes at the bottom of each frame: 32 the callee may use, the fifth
/// argument of `WriteFile`, the count it writes back, and rbx, which the
/// write keeps the handle in and puts back.
const RESERVED: u32 = 64;
const FIFTH_ARGUMENT: i8 = 32;
const WRITTEN: i8 = 40;
const RBX_AT: u32 = 48;

/// The executable for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let net = program.asks_the_network();
    let files = program.asks_the_files();
    let process = program.asks_the_process() || program.asks_process_rss();
    let gpu = program.uses_gpu_native();
    let prng = program.asks_for_entropy();
    let (asm, mut data, parts) = if gpu {
        match (net, prng) {
            (true, true) => x86_64::code::<Windows<true, true, true, true, true, true>>(program),
            (true, false) => x86_64::code::<Windows<true, true, true, true, true, false>>(program),
            (false, true) => x86_64::code::<Windows<true, false, true, true, true, true>>(program),
            (false, false) => {
                x86_64::code::<Windows<true, false, true, true, true, false>>(program)
            }
        }
    } else {
        match (net, program.reads(), files, process) {
            (true, _, _, true) => {
                x86_64::code::<Windows<true, true, true, true, false, false>>(program)
            }
            (true, _, true, false) => {
                x86_64::code::<Windows<true, true, true, false, false, false>>(program)
            }
            (true, _, false, false) => {
                x86_64::code::<Windows<true, true, false, false, false, false>>(program)
            }
            (false, true, _, true) => {
                x86_64::code::<Windows<true, false, true, true, false, false>>(program)
            }
            (false, true, true, false) => {
                x86_64::code::<Windows<true, false, true, false, false, false>>(program)
            }
            (false, true, false, false) => {
                x86_64::code::<Windows<true, false, false, false, false, false>>(program)
            }
            (false, false, _, true) => {
                x86_64::code::<Windows<false, false, true, true, false, false>>(program)
            }
            (false, false, true, false) => {
                x86_64::code::<Windows<false, false, true, false, false, false>>(program)
            }
            (false, false, false, false) => {
                x86_64::code::<Windows<false, false, false, false, false, false>>(program)
            }
        }
    };
    let size = asm.len() + data.iter().map(|(_, d)| d.len()).sum::<usize>();
    let imports = pe::imports(
        program.allocates(),
        program.takes_arguments(),
        prng,
        program.reads(),
        net,
        files,
        process,
        gpu,
    );
    // The image has no relocations and is loaded where it asks to be, so an
    // address among the data is written as the build knows it.
    let load = pe::IMAGE_BASE + u64::from(pe::CODE_RVA);
    super::write_addresses(program, &mut data, asm.code_len(), load);
    let mut at = 0;
    let executable = pe::executable(&MACHINE, size, &imports, &[], |code, iat| {
        at = code;
        asm.finish(&data, code, iat)
    });
    (executable, super::shifted(parts, pe::IMAGE_BASE + at))
}

/// Whether the program reads standard input, carries `net`, asks for files or
/// processes, uses the native GPU runtime, or asks for entropy (`ProcessPrng`).
struct Windows<
    const READS: bool,
    const NET: bool,
    const FILES: bool,
    const PROCESS: bool,
    const GPU: bool,
    const PRNG: bool,
>;

impl<
    const READS: bool,
    const NET: bool,
    const FILES: bool,
    const PROCESS: bool,
    const GPU: bool,
    const PRNG: bool,
> System for Windows<READS, NET, FILES, PROCESS, GPU, PRNG>
{
    const RESERVED: u32 = RESERVED;
    const STACK_BY_PAGE: bool = true;
    /// rsi and rdi, which calls preserve.
    const TEXT: (Reg, Reg) = (RSI, RDI);

    /// Writes every byte, retrying a write that is cut short, and jumps to
    /// `fail` if the system refuses it or writes nothing. A call goes
    /// through the import address table, slot by slot, and the handle is
    /// kept in rbx, which calls preserve.
    fn write(asm: &mut Asm, stream: Stream, fail: usize) {
        let again = asm.label();
        let done = asm.label();
        let failed = asm.label();
        asm.store(Place::Frame(RBX_AT), RBX, 8);
        asm.mov32(RCX, handle(stream));
        asm.call_slot(GET_STD_HANDLE);
        asm.mov(RBX, RAX);
        asm.bind(again);
        asm.test(RDI);
        asm.jcc(Z, done);
        // WriteFile(handle, text, at most MOST_PER_WRITE bytes, &written, NULL)
        asm.mov(R8, RDI);
        asm.mov32(RAX, MOST_PER_WRITE);
        asm.cmp(R8, RAX);
        asm.cmova(R8, RAX);
        asm.mov(RCX, RBX);
        asm.mov(RDX, RSI);
        asm.stack_address(R9, WRITTEN);
        asm.store_stack_imm32(FIFTH_ARGUMENT, 0);
        asm.call_slot(WRITE_FILE);
        asm.test32(RAX);
        asm.jcc(Z, failed);
        asm.load32_stack(RAX, WRITTEN);
        asm.test32(RAX);
        asm.jcc(Z, failed);
        asm.add(RSI, RAX);
        asm.sub(RDI, RAX);
        asm.jmp(again);
        // What the function kept in rbx is put back before it goes on, since a
        // landing that follows the write reads it.
        asm.bind(failed);
        asm.load(RBX, 8, false, Place::Frame(RBX_AT));
        asm.jmp(fail);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(RBX_AT));
    }

    /// Reads from standard input with `ReadFile`, which gives a `BOOL` and
    /// writes how many bytes it read. A read that fails is the end of the
    /// input, as `ReadFile` reports the end of a pipe that way, and one that
    /// reads nothing is. The address and the count are in rsi and rdi, which
    /// calls preserve, and the handle is kept in rbx, which they preserve too.
    fn read(asm: &mut Asm, _: usize) {
        let ended = asm.label();
        let done = asm.label();
        asm.store(Place::Frame(RBX_AT), RBX, 8);
        asm.mov32(RCX, STD_INPUT_HANDLE);
        asm.call_slot(GET_STD_HANDLE);
        asm.mov(RBX, RAX);
        // ReadFile(handle, bytes, at most MOST_PER_WRITE bytes, &read, NULL)
        asm.mov(R8, RDI);
        asm.mov32(RAX, MOST_PER_WRITE);
        asm.cmp(R8, RAX);
        asm.cmova(R8, RAX);
        asm.mov(RCX, RBX);
        asm.mov(RDX, RSI);
        asm.stack_address(R9, WRITTEN);
        asm.store_stack_imm32(FIFTH_ARGUMENT, 0);
        asm.call_slot(READ_FILE);
        asm.test32(RAX);
        asm.jcc(Z, ended);
        asm.load32_stack(RAX, WRITTEN);
        asm.jmp(done);
        asm.bind(ended);
        asm.mov32(RAX, 0);
        asm.bind(done);
        asm.load(RBX, 8, false, Place::Frame(RBX_AT));
    }

    fn exit(asm: &mut Asm, status: u32) {
        asm.mov32(RCX, status);
        asm.call_slot(EXIT_PROCESS);
    }

    /// Asks `ProcessPrng` for every byte at once, which takes any count and
    /// gives a `BOOL` that is not 0 when it filled them. The address and the
    /// count are in rdi and rsi, which calls preserve.
    fn entropy(asm: &mut Asm) {
        let refused = asm.label();
        let end = asm.label();
        asm.mov(RCX, RDI);
        asm.mov(RDX, RSI);
        asm.call_slot(process_prng(READS, NET, FILES, PROCESS, GPU));
        asm.test32(RAX);
        asm.jcc(Z, refused);
        asm.mov32(RAX, 0);
        asm.jmp(end);
        asm.bind(refused);
        asm.mov32(RAX, 1);
        asm.bind(end);
    }

    fn end(asm: &mut Asm) {
        asm.mov(RCX, RDI);
        asm.call_slot(EXIT_PROCESS);
    }

    /// Asks the system's sockets to start, once, before the first operation of
    /// `net`: `WSAStartup(0x0202, &data)`, with room on the stack for the
    /// 408 bytes it writes, after the 32 the callee may use.
    fn start(asm: &mut Asm) {
        if NET {
            asm.reserve_stack(512);
            asm.mov32(RCX, 0x0202);
            asm.stack_address(RDX, 32);
            asm.call_slot(socket_slot(WSA_STARTUP, FILES, PROCESS, GPU));
            asm.release_stack(512);
        }
    }

    /// The kernel for a program that carries `net` is Windows's, which is 2.
    /// A call is a function of `WS2_32.dll`, which takes its words as Windows
    /// does: in rcx, rdx, r8, and r9, and then on the stack above the 32 bytes
    /// the callee may use. A call that refuses gives -1, and `WSAGetLastError`
    /// says why, which the call gives as minus the number. A call that gives an
    /// `int` leaves the high half of rax as it likes, so the low half is made a
    /// 64-bit number first. Those that give a socket give 64 bits.
    fn raw(asm: &mut Asm, call: Raw) {
        if call == Raw::Kind {
            asm.mov32(RAX, if NET || FILES || PROCESS || GPU { 2 } else { 0 });
            return;
        }
        if GPU && call == Raw::GpuState {
            asm.slot_address(RAX, gpu_state_slot(NET, PRNG));
            return;
        }
        if GPU && call == Raw::GpuDlOpen {
            asm.mov(RCX, RDI);
            asm.reserve_stack(32);
            asm.call_slot(LOAD_LIBRARY_A);
            asm.release_stack(32);
            return;
        }
        if GPU && call == Raw::GpuDlSym {
            asm.mov(RCX, RDI);
            asm.mov(RDX, RSI);
            asm.reserve_stack(32);
            asm.call_slot(GET_PROC_ADDRESS);
            asm.release_stack(32);
            return;
        }
        if GPU && call == Raw::GpuGetenv {
            let no = asm.label();
            let yes = asm.label();
            let done = asm.label();
            asm.reserve_stack(64);
            asm.mov32(RAX, 0);
            asm.store(Place::Frame(32), RAX, 1);
            asm.mov(RCX, RDI);
            asm.stack_address(RDX, 32);
            asm.mov32(R8, 16);
            asm.call_slot(GET_ENVIRONMENT_VARIABLE_A);
            asm.test32(RAX);
            asm.jcc(Z, no);
            asm.load(RAX, 1, false, Place::Frame(32));
            asm.cmp_imm8(RAX, b'1' as i8);
            asm.jcc(Z, yes);
            asm.cmp_imm8(RAX, b't' as i8);
            asm.jcc(NE, no);
            asm.bind(yes);
            asm.mov32(RAX, 1);
            asm.jmp(done);
            asm.bind(no);
            asm.mov32(RAX, 0);
            asm.bind(done);
            asm.release_stack(64);
            return;
        }
        if GPU && call == Raw::GpuCallC {
            asm.mov(R10, RDI);
            asm.mov(x86_64::R11, RSI);
            asm.reserve_stack(64);
            asm.load(RCX, 8, false, Place::At(x86_64::R11));
            asm.load(
                RDX,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 8,
                },
            );
            asm.load(
                R8,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 16,
                },
            );
            asm.load(
                R9,
                8,
                false,
                Place::Displaced {
                    base: x86_64::R11,
                    disp: 24,
                },
            );
            for (i, off) in [32i32, 40, 48, 56].into_iter().enumerate() {
                asm.load(
                    RAX,
                    8,
                    false,
                    Place::Displaced {
                        base: x86_64::R11,
                        disp: off,
                    },
                );
                asm.store(Place::Frame(32 + (i as u32) * 8), RAX, 8);
            }
            asm.call_reg(R10);
            asm.release_stack(64);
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
            asm.mov32(RAX, 0);
            return;
        }
        if PROCESS && call == Raw::ProcessRun {
            // RDI = writable UTF-16LE command line buffer
            let failed = asm.label();
            let done = asm.label();
            asm.reserve_stack(224);
            // Zero STARTUPINFOW (104 bytes at +112..+216) and set cb = 104.
            asm.mov32(RAX, 0);
            for off in (112..216).step_by(8) {
                asm.store(Place::Frame(off), RAX, 8);
            }
            asm.mov32(RAX, 104);
            asm.store(Place::Frame(112), RAX, 4);
            // CreateProcessW(NULL, cmdLine, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi)
            asm.mov32(RCX, 0);
            asm.mov(RDX, RDI);
            asm.mov32(R8, 0);
            asm.mov32(R9, 0);
            asm.mov32(RAX, 1);
            asm.store(Place::Frame(32), RAX, 8);
            asm.mov32(RAX, 0);
            asm.store(Place::Frame(40), RAX, 8);
            asm.store(Place::Frame(48), RAX, 8);
            asm.store(Place::Frame(56), RAX, 8);
            asm.stack_address(RAX, 112);
            asm.store(Place::Frame(64), RAX, 8);
            asm.stack_address(RAX, 88);
            asm.store(Place::Frame(72), RAX, 8);
            asm.call_slot(CREATE_PROCESS);
            asm.test32(RAX);
            asm.jcc(Z, failed);
            // WaitForSingleObject(pi.hProcess, INFINITE)
            asm.load(RCX, 8, false, Place::Frame(88));
            asm.mov32(RDX, u32::MAX);
            asm.call_slot(WAIT_FOR_SINGLE_OBJECT);
            // GetExitCodeProcess(pi.hProcess, &exit_code)
            asm.load(RCX, 8, false, Place::Frame(88));
            asm.stack_address(RDX, 80);
            asm.call_slot(GET_EXIT_CODE_PROCESS);
            // CloseHandle(pi.hProcess) and CloseHandle(pi.hThread)
            asm.load(RCX, 8, false, Place::Frame(88));
            asm.call_slot(CLOSE_HANDLE);
            asm.load(RCX, 8, false, Place::Frame(96));
            asm.call_slot(CLOSE_HANDLE);
            asm.load(RAX, 4, false, Place::Frame(80));
            asm.jmp(done);
            asm.bind(failed);
            refused(asm, &[]);
            asm.bind(done);
            asm.release_stack(224);
            return;
        }
        if PROCESS && call == Raw::ProcessEnv {
            // RDI = name_utf16, RSI = out_buf, RDX = out_cap_wchars
            asm.mov(R8, RDX);
            asm.mov(RCX, RDI);
            asm.mov(RDX, RSI);
            asm.call_slot(GET_ENVIRONMENT_VARIABLE);
            // mov eax, eax, zero-extending the 32-bit DWORD return into RAX
            asm.mov32_rr(RAX, RAX);
            return;
        }
        if PROCESS && call == Raw::ProcessRss {
            // Query WorkingSetSize via K32GetProcessMemoryInfo(GetCurrentProcess(), &pmc, 72).
            // PROCESS_MEMORY_COUNTERS (72 bytes at rsp+32): cb (+0), PageFaultCount (+4),
            // PeakWorkingSetSize (+8), WorkingSetSize (+16).
            let failed = asm.label();
            let done = asm.label();
            asm.reserve_stack(112);
            asm.mov32(RAX, 72);
            asm.store(Place::Frame(32), RAX, 4);
            asm.call_slot(pe::GET_CURRENT_PROCESS);
            asm.mov(RCX, RAX);
            asm.stack_address(RDX, 32);
            asm.mov32(R8, 72);
            asm.call_slot(pe::K32_GET_PROCESS_MEMORY_INFO);
            asm.test32(RAX);
            asm.jcc(Z, failed);
            asm.load(RAX, 8, false, Place::Frame(48));
            asm.jmp(done);
            asm.bind(failed);
            asm.mov32(RAX, 0);
            asm.bind(done);
            asm.release_stack(112);
            return;
        }
        if FILES && files_call(asm, call) {
            return;
        }
        let (function, int) = match call {
            Raw::Socket => (SOCKET, false),
            Raw::Accept => (ACCEPT, false),
            Raw::Bind => (BIND, true),
            Raw::Listen => (LISTEN, true),
            Raw::Connect => (CONNECT, true),
            Raw::GetSockName => (GET_SOCK_NAME, true),
            Raw::SetSockOpt => (SET_SOCK_OPT, true),
            Raw::SendTo => (SEND_TO, true),
            Raw::RecvFrom => (RECV_FROM, true),
            Raw::Close => (CLOSE_SOCKET, true),
            _ => {
                // The calls of the other kernels are asked where a scheduler is
                // built for every machine, and are never run here.
                assert!(
                    !matches!(call, Raw::ClockGetTime | Raw::NanoSleep),
                    "a target that has no such call refuses the program before it is built"
                );
                asm.mov64(RAX, -38i64 as u64);
                return;
            }
        };
        // The words are in rdi, rsi, rdx, r10, r8, and r9.
        asm.store(Place::Frame(40), R9, 8);
        asm.store(Place::Frame(32), R8, 8);
        asm.mov(R9, R10);
        asm.mov(R8, RDX);
        asm.mov(RDX, RSI);
        asm.mov(RCX, RDI);
        asm.call_slot(socket_slot(function, FILES, PROCESS, GPU));
        if int {
            asm.sign_extend32(RAX, RAX);
        }
        let given = asm.label();
        asm.cmp_imm8(RAX, -1);
        asm.jcc(NE, given);
        asm.call_slot(socket_slot(WSA_GET_LAST_ERROR, FILES, PROCESS, GPU));
        asm.sign_extend32(RCX, RAX);
        asm.mov32(RAX, 0);
        asm.sub(RAX, RCX);
        asm.bind(given);
    }

    /// Reserves and commits fresh pages. A failure gives no address.
    fn alloc(asm: &mut Asm, fail: usize) {
        asm.mov32(RCX, 0);
        asm.mov(RDX, RSI);
        asm.mov32(R8, MEM_COMMIT_RESERVE);
        asm.mov32(R9, PAGE_READWRITE);
        asm.call_slot(VIRTUAL_ALLOC);
        asm.test(RAX);
        asm.jcc(Z, fail);
    }

    /// Releases pages previously reserved with `VirtualAlloc`.
    fn dealloc(asm: &mut Asm) {
        asm.mov(RCX, RDI);
        asm.mov32(RDX, 0);
        asm.mov32(R8, super::pe::MEM_RELEASE);
        asm.call_slot(super::pe::VIRTUAL_FREE);
    }

    fn arguments_on_entry(_: &mut Asm) {}

    /// The system gives one command line and no words, which a count of all
    /// ones says.
    fn arguments_by_call(asm: &mut Asm) {
        asm.call_slot(GET_COMMAND_LINE);
        asm.mov(R8, RAX);
        asm.mov64(RDI, u64::MAX);
        asm.mov32(RSI, 0);
    }
}

fn handle(stream: Stream) -> u32 {
    match stream {
        Stream::Stdout => STD_OUTPUT_HANDLE,
        Stream::Stderr => STD_ERROR_HANDLE,
    }
}

/// What a call of `KERNEL32.dll` that refused gives: minus the system's last
/// error, or 0 where the error is one of `ended`, which a read gives at the end of
/// what there is.
fn refused(asm: &mut Asm, ended: &[i8]) {
    let zero = asm.label();
    let done = asm.label();
    asm.call_slot(GET_LAST_ERROR);
    for &code in ended {
        asm.cmp_imm8(RAX, code);
        asm.jcc(Z, zero);
    }
    asm.sign_extend32(RCX, RAX);
    asm.mov32(RAX, 0);
    asm.sub(RAX, RCX);
    asm.jmp(done);
    asm.bind(zero);
    asm.mov32(RAX, 0);
    asm.bind(done);
}

/// The most bytes one read or write of a file is asked for, and the errors that
/// say a read has nothing more: the end of the file, and a pipe whose other end is
/// closed.
const ERROR_HANDLE_EOF: i8 = 38;
const ERROR_BROKEN_PIPE: i8 = 109;
/// `FILE_ATTRIBUTE_NORMAL` and `FILE_FLAG_BACKUP_SEMANTICS`, which opens a
/// directory too, so that what is read of it is refused as the other systems do.
const OPEN_FLAGS: u32 = 0x80 | 0x0200_0000;
/// Where the call that is made keeps the `OVERLAPPED` that gives a place, and the
/// count it gives back, in the room the call reserves above the 32 bytes the
/// callee may use and the three arguments it takes on the stack.
const OVERLAPPED: i8 = 64;
const COUNT: i8 = 96;

/// Makes the call of a file that the words ask for, which are those of the
/// kernel of Linux, with `KERNEL32.dll`: `CreateFileW` with a path in UTF-16, an
/// access, and a disposition, `ReadFile` and `WriteFile`, which take a place by an
/// `OVERLAPPED`, `GetFileSizeEx` for the end of a file, and `CloseHandle`. It
/// gives what the call gave, or minus the system's last error, and says whether
/// the call was one of a file.
fn files_call(asm: &mut Asm, call: Raw) -> bool {
    let done = asm.label();
    match call {
        Raw::OpenAt => {
            // The words are the directory, the path, the access, and the disposition.
            let failed = asm.label();
            asm.reserve_stack(64);
            asm.mov(RCX, RSI);
            asm.mov32(R8, 7);
            asm.mov32(R9, 0);
            asm.store(Place::Frame(32), R10, 8);
            asm.mov32(RAX, OPEN_FLAGS);
            asm.store(Place::Frame(40), RAX, 8);
            asm.mov32(RAX, 0);
            asm.store(Place::Frame(48), RAX, 8);
            asm.call_slot(CREATE_FILE);
            asm.cmp_imm8(RAX, -1);
            asm.jcc(Z, failed);
            asm.jmp(done);
            asm.bind(failed);
            refused(asm, &[]);
        }
        Raw::PRead | Raw::PWrite | Raw::Read | Raw::Write => {
            // The words are the handle, the bytes, the count, and the place.
            let places = matches!(call, Raw::PRead | Raw::PWrite);
            let reads = matches!(call, Raw::PRead | Raw::Read);
            let failed = asm.label();
            asm.reserve_stack(128);
            asm.mov32(RAX, 0);
            if places {
                asm.store(Place::Frame(OVERLAPPED as u32), RAX, 8);
                asm.store(Place::Frame(OVERLAPPED as u32 + 8), RAX, 8);
                asm.store(Place::Frame(OVERLAPPED as u32 + 16), R10, 8);
                asm.store(Place::Frame(OVERLAPPED as u32 + 24), RAX, 8);
            }
            asm.mov(R8, RDX);
            asm.mov32(RAX, MOST_PER_WRITE);
            asm.cmp(R8, RAX);
            asm.cmova(R8, RAX);
            asm.mov(RCX, RDI);
            asm.mov(RDX, RSI);
            asm.stack_address(R9, COUNT);
            if places {
                asm.stack_address(RAX, OVERLAPPED);
            } else {
                asm.mov32(RAX, 0);
            }
            asm.store(Place::Frame(32), RAX, 8);
            asm.call_slot(if reads { READ_FILE } else { WRITE_FILE });
            asm.test32(RAX);
            asm.jcc(Z, failed);
            asm.load(RAX, 4, false, Place::Frame(COUNT as u32));
            asm.jmp(done);
            asm.bind(failed);
            if reads {
                refused(asm, &[ERROR_HANDLE_EOF, ERROR_BROKEN_PIPE]);
            } else {
                refused(asm, &[]);
            }
        }
        Raw::LSeek => {
            // The end of the file, which is what the kernel of Linux gives for a
            // place of nothing from the end.
            let failed = asm.label();
            asm.reserve_stack(64);
            asm.mov(RCX, RDI);
            asm.stack_address(RDX, 32);
            asm.call_slot(GET_FILE_SIZE);
            asm.test32(RAX);
            asm.jcc(Z, failed);
            asm.load(RAX, 8, false, Place::Frame(32));
            asm.jmp(done);
            asm.bind(failed);
            refused(asm, &[]);
        }
        Raw::FChmod => {
            // A file of this system has no mode to make it one that runs.
            asm.mov32(RAX, 0);
            return true;
        }
        Raw::CloseFile => {
            let failed = asm.label();
            asm.reserve_stack(32);
            asm.mov(RCX, RDI);
            asm.call_slot(CLOSE_HANDLE);
            asm.test32(RAX);
            asm.jcc(Z, failed);
            asm.mov32(RAX, 0);
            asm.jmp(done);
            asm.bind(failed);
            refused(asm, &[]);
        }
        _ => return false,
    }
    asm.bind(done);
    // Every path above reserved the same room, which is given back where they meet.
    asm.release_stack(match call {
        Raw::OpenAt | Raw::LSeek => 64,
        Raw::CloseFile => 32,
        _ => 128,
    });
    true
}
