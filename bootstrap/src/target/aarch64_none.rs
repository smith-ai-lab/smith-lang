//! Freestanding bare-metal AArch64 (`aarch64-none`): a standalone ELF kernel
//! image loaded at `0x40080000` (the QEMU `virt` standard kernel address) with
//! a minimal boot stub, volatile MMIO, PSCI `SYSTEM_OFF` power-off, and zero OS
//! system calls or C library dependencies.

use super::Part;
use super::arm64::{self, Asm, System, X0, X1, X2, X16};
use super::elf::{self, HEADERS_SIZE, Machine};
use crate::scalar::{Program, Stream};

/// Load address for the QEMU `virt` AArch64 kernel image.
const BASE: u64 = 0x4008_0000;
/// Address the code is loaded at, immediately after the ELF headers.
const CODE_ADDRESS: u64 = BASE + HEADERS_SIZE as u64;
/// Initial top-of-stack address in QEMU `virt` RAM (RAM starts at `0x40000000`
/// with 128 MB default).
const STACK_TOP: u64 = 0x4100_0000;
/// PSCI 0.2 `SYSTEM_OFF` function ID.
const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;

/// The bare-metal ELF kernel image for the program.
pub fn emit(program: &Program) -> (Vec<u8>, Vec<Part>) {
    let (asm, mut data, parts) = arm64::code::<BareMetal>(program);
    super::write_addresses(program, &mut data, asm.code_len(), CODE_ADDRESS);
    let executable =
        elf::executable_at(Machine::Aarch64, BASE, &asm.finish(&data, CODE_ADDRESS, 0));
    (executable, super::shifted(parts, CODE_ADDRESS))
}

struct BareMetal;

impl System for BareMetal {
    const RESERVED: u32 = 0;

    fn start(asm: &mut Asm) {
        // Initialize the stack pointer to a clean top-of-stack in RAM.
        asm.mov64(X16, STACK_TOP);
        // `mov sp, x16` (encoded as `add sp, x16, #0`).
        asm.word(0x9100_001f | X16 << 5);
    }

    fn write(asm: &mut Asm, _stream: Stream, fail: usize) {
        asm.branch(fail);
    }

    fn read(asm: &mut Asm, fail: usize) {
        asm.branch(fail);
    }

    fn entropy(asm: &mut Asm) {
        asm.mov_w(X0, 1);
    }

    fn end(asm: &mut Asm) {
        // Invoke PSCI SYSTEM_OFF via HVC #0, then fall back to a WFI loop.
        asm.mov64(X0, PSCI_SYSTEM_OFF);
        asm.word(0xd400_0002); // hvc #0
        asm.word(0xd503_207f); // wfi
        asm.word(0x17ff_ffff); // b .-4
    }

    fn halt(asm: &mut Asm) {
        Self::end(asm);
    }

    fn alloc(asm: &mut Asm, fail: usize) {
        asm.branch(fail);
    }

    fn dealloc(_: &mut Asm) {}

    fn arguments_on_entry(asm: &mut Asm) {
        asm.mov_w(X0, 0);
        asm.mov_w(X1, 0);
        asm.mov_w(X2, 0);
    }

    fn arguments_by_call(_: &mut Asm) {}
}
