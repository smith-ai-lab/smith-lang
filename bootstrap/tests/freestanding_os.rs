//! Freestanding bare-metal ELF generation, volatile MMIO via `std.hw`,
//! custom `Hardware` handlers for headless testing, and live QEMU boot.

use std::process::Command;

use smith::scalar::{self, Op, System};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::clock;
use crate::scratch;

pub const ONCE: &[Test] = &[
    (
        "freestanding_hello_os_emits_bare_metal_elf_with_zero_svc_and_boots_in_qemu",
        freestanding_hello_os_emits_bare_metal_elf_with_zero_svc_and_boots_in_qemu,
    ),
    (
        "custom_hardware_handler_captures_mmio_and_halt_in_evaluator_and_native",
        custom_hardware_handler_captures_mmio_and_halt_in_evaluator_and_native,
    ),
    (
        "hardware_mmio_and_halt_ops_survive_optimization_and_non_freestanding_targets_refuse_them",
        hardware_mmio_and_halt_ops_survive_optimization_and_non_freestanding_targets_refuse_them,
    ),
];

const HELLO_OS: &str = r#"use std.hw (Hardware)
use std.hw

fn main() <Hardware> {
  loop b in "Hello from Smith OS!\n" {
    hw.mmio_write_u8(0x0900_0000, b)
  }
}
"#;

fn freestanding_target() -> Target {
    Target::ALL
        .iter()
        .copied()
        .find(|t| t.is_freestanding())
        .expect("a freestanding target in Target::ALL")
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn freestanding_hello_os_emits_bare_metal_elf_with_zero_svc_and_boots_in_qemu() {
    let target = freestanding_target();
    let elf = compile(HELLO_OS.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"));

    // Verify ELF64 little-endian header for EM_AARCH64 (0xb7).
    assert!(elf.starts_with(b"\x7fELF"), "missing ELF magic");
    assert_eq!(u16_at(&elf, 16), 2, "expected ET_EXEC");
    assert_eq!(u16_at(&elf, 18), 0xb7, "expected EM_AARCH64");

    // Verify entry point and single PT_LOAD segment at 0x4008_0000.
    let entry = u64_at(&elf, 24);
    assert_eq!(entry, 0x4008_0000 + 120, "unexpected kernel entry address");
    let phoff = u64_at(&elf, 32) as usize;
    let phnum = u16_at(&elf, 56);
    assert_eq!(phnum, 1, "expected a single PT_LOAD segment");
    assert_eq!(u32_at(&elf, phoff), 1, "expected PT_LOAD");
    assert_eq!(
        u64_at(&elf, phoff + 16),
        0x4008_0000,
        "expected p_vaddr == 0x4008_0000"
    );
    assert_eq!(
        u64_at(&elf, phoff + 24),
        0x4008_0000,
        "expected p_paddr == 0x4008_0000"
    );

    // Scan machine code instructions: zero `svc`, at least one `dsb sy` and `hvc #0`.
    let code_bytes = &elf[120..];
    let mut saw_dsb_sy = false;
    let mut saw_hvc = false;
    let mut saw_strb = false;
    for chunk in code_bytes.chunks_exact(4) {
        let word = u32::from_le_bytes(chunk.try_into().unwrap());
        assert_ne!(
            word & 0xffe0_001f,
            0xd400_0001,
            "freestanding kernel must not contain any OS svc instruction"
        );
        if word == 0xd503_3f9f {
            saw_dsb_sy = true;
        }
        if word == 0xd400_0002 {
            saw_hvc = true;
        }
        if word == 0x3900_0001 {
            saw_strb = true;
        }
    }
    assert!(saw_strb, "expected volatile strb for mmio_write_u8");
    assert!(saw_dsb_sy, "expected dsb sy barrier for volatile MMIO");
    assert!(saw_hvc, "expected PSCI hvc #0 power-off in boot stub");

    // Boot live in qemu-system-aarch64 if installed on PATH.
    let has_qemu = Command::new("qemu-system-aarch64")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_qemu {
        println!("skipped live QEMU boot: qemu-system-aarch64 is not on PATH");
        return;
    }

    let kernel_path = scratch::path("hello_os.elf");
    std::fs::write(&kernel_path, &elf).unwrap();
    let mut cmd = Command::new("qemu-system-aarch64");
    cmd.args([
        "-M",
        "virt",
        "-cpu",
        "cortex-a53",
        "-nographic",
        "-nic",
        "none",
        "-monitor",
        "none",
        "-serial",
        "stdio",
        "-kernel",
    ])
    .arg(&kernel_path);
    let output = clock::output_within(&mut cmd, true).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "QEMU exited with {:?}, stdout={stdout:?}, stderr={stderr:?}",
        output.status.code()
    );
    assert_eq!(stdout, "Hello from Smith OS!\n");
}

fn custom_hardware_handler_captures_mmio_and_halt_in_evaluator_and_native() {
    let source = r#"use std.console (Console, print)
use std.hw (Hardware)
use std.hw

fn uart_driver() -> u64 <Hardware> {
  loop b in "OK" {
    hw.mmio_write_u8(0x0900_0000, b)
  }
  hw.mmio_write_u32(0x0900_0030, 0x301)
  status: u32 = hw.mmio_read_u32(0x0900_0018)
  ch: u8 = hw.mmio_read_u8(0x0900_0000)
  hw.halt()
  status + ch
}

fn main() <Console, Alloc> {
  mut halted: bool = false
  with Hardware(
    mmio_write_u8: fn(addr, val) {
      print("w8:{addr}:{val}")
    },
    mmio_read_u8: fn(addr) { 65 },
    mmio_write_u32: fn(addr, val) {
      print("w32:{addr}:{val}")
    },
    mmio_read_u32: fn(addr) { 100 },
    halt: { halted = true },
  )
  total = uart_driver()
  print("total={total} halted={halted}")
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        !program.asks_for_hardware(),
        "handled Hardware must not emit bare-metal MMIO ops"
    );
    let ran = scalar::run(&program);
    assert_eq!(ran.status, 0);
    let out = String::from_utf8(ran.stdout).unwrap();
    assert_eq!(
        out,
        "w8:150994944:79\nw8:150994944:75\nw32:150994992:769\ntotal=165 halted=true\n"
    );
}

fn hardware_mmio_and_halt_ops_survive_optimization_and_non_freestanding_targets_refuse_them() {
    let source = r#"use std.hw (Hardware)
use std.hw

fn main() <Hardware> {
  hw.mmio_write_u8(0x0900_0000, 65)
  hw.mmio_write_u8(0x0900_0000, 66)
  _ = hw.mmio_read_u8(0x0900_0000)
  _ = hw.mmio_read_u8(0x0900_0000)
  hw.mmio_write_u32(0x0900_0030, 1)
  _ = hw.mmio_read_u32(0x0900_0018)
  hw.halt()
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(program.asks_for_hardware());

    // Verify optimizer passes did not eliminate duplicate volatile MMIO reads/writes or halt.
    let mut w8 = 0usize;
    let mut r8 = 0usize;
    let mut w32 = 0usize;
    let mut r32 = 0usize;
    let mut halts = 0usize;
    for f in &program.functions {
        for b in &f.blocks {
            for ins in &b.instructions {
                if let Op::System { call, .. } = &ins.op {
                    match call {
                        System::MmioWriteU8 => w8 += 1,
                        System::MmioReadU8 => r8 += 1,
                        System::MmioWriteU32 => w32 += 1,
                        System::MmioReadU32 => r32 += 1,
                        System::Halt => halts += 1,
                        _ => {}
                    }
                }
            }
        }
    }
    assert_eq!(w8, 2, "duplicate volatile mmio_write_u8 must not be removed");
    assert_eq!(r8, 2, "duplicate volatile mmio_read_u8 must not be CSE'd or removed");
    assert_eq!(w32, 1, "mmio_write_u32 must not be removed");
    assert_eq!(r32, 1, "mmio_read_u32 must not be removed");
    assert_eq!(halts, 1, "halt must not be removed");

    // Non-freestanding targets refuse unhandled Hardware naming themselves.
    for &target in Target::ALL {
        if target.is_freestanding() {
            let elf = target.emit(&program);
            assert!(elf.starts_with(b"\x7fELF"));
            continue;
        }
        let refused = std::panic::catch_unwind(|| target.emit(&program));
        let msg = match refused {
            Ok(_) => panic!("{} built an unhandled Hardware program", target.name()),
            Err(why) => why.downcast_ref::<String>().cloned().unwrap_or_default(),
        };
        assert!(msg.contains(target.name()), "{msg}");
        assert!(msg.contains("hardware"), "{msg}");
    }
}
