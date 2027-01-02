//! The targets the compiler builds for. Each target turns the program into
//! the bytes of an executable.

mod aarch64_none;
pub mod alloc;
pub mod archive;
mod arm64;
mod branch;
mod elf;
mod frame;
pub mod gpu_runtime;
mod indexed;
mod linux_arm64;
mod linux_x64;
mod macho;
mod macos_arm64;
mod macos_x64;
pub mod metal;
pub mod moves;
pub mod msl;
mod pe;
mod shrink_wrap;
pub mod spirv;
pub mod vulkan;
pub(crate) mod wasm;
pub use wasm::check_modules_with;
mod wasm_code;
pub mod wasm_component;
pub use wasm_component::{
    COMPONENT_HEADER, CompiledComponent, ValidatedComponent, check_wit, validate_component,
};
mod wasm_host;
mod wasm_module;
use smith_scalar::structure as wasm_structure;
pub mod window;
pub mod window_runtime;
mod windows_arm64;
mod windows_x64;
mod x86_64;

/// Whether the blocks of a function are written as loops and branches by a
/// target that writes a module: every jump back goes to a block that dominates
/// the jump.
pub use wasm_structure::is_structured;

use crate::scalar::{Place, Program, Type};

/// What a part of the code of an executable is: a function of the program, by
/// its place, or a piece the compiler adds, by its name in angle brackets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    Function(usize),
    Piece(&'static str),
}

/// A run of the code of a function that was built from one place in the source:
/// where it is, how many bytes it takes, and the place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub address: u64,
    pub size: u64,
    pub place: Place,
}

/// A part of the code of an executable: where it is, as the address the
/// executable asks to be loaded at, or for a module the place of the byte in
/// the file, how many bytes it takes, and how many bytes of frame it takes of
/// the stack when it runs. The parts of an executable are in the order of their
/// addresses and cover its code, with no gap and no overlap. `at` is the runs
/// of a function that has places, which cover it the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub named: Named,
    pub address: u64,
    pub size: u64,
    pub frame: u32,
    pub at: Vec<Run>,
}

/// What a target lays out for a program: the code, the data it reads each under
/// its label, the program's data first and in their order, and the parts of
/// the code. The data are put after the code, one after another.
type Laid<A> = (A, Vec<(usize, Vec<u8>)>, Vec<Part>);

/// Writes each address the program's data hold into the data as `code` laid
/// them out, after `code` bytes of code that are loaded at `load`, and gives
/// where each address is, from the start of the code.
fn write_addresses(
    program: &Program,
    data: &mut [(usize, Vec<u8>)],
    code: usize,
    load: u64,
) -> Vec<u64> {
    if !program.holds_addresses() {
        return Vec::new();
    }
    let mut starts = Vec::new();
    let mut end = code as u64;
    for (_, bytes) in &data[..program.data.len()] {
        starts.push(end);
        end += bytes.len() as u64;
    }
    let loaded: Vec<u64> = starts.iter().map(|s| load + s).collect();
    let mut at = Vec::new();
    for ((k, d), bytes) in program.data.iter().enumerate().zip(program.placed(&loaded)) {
        at.extend(
            d.addresses
                .iter()
                .map(|&(place, _)| starts[k] + place as u64),
        );
        data[k].1 = bytes;
    }
    at
}

/// The data of a program as `code` laid them out, for an executable whose code
/// cannot be fixed when it is loaded: those that hold no address stay after the
/// code, and those that hold one are put elsewhere, in memory the loader may
/// write, where an address is fixed as the system says.
struct Apart {
    /// The data that stay after the code, in their order.
    kept: Vec<(usize, Vec<u8>)>,
    /// Each datum put elsewhere, by its label and its place among the
    /// program's data, and where it starts, at a multiple of 8.
    moved: Vec<(usize, usize, u64)>,
    /// How many bytes the data put elsewhere take.
    size: u64,
}

impl Apart {
    fn of(program: &Program, data: Vec<(usize, Vec<u8>)>) -> Apart {
        let mut apart = Apart {
            kept: Vec::new(),
            moved: Vec::new(),
            size: 0,
        };
        for (k, (label, bytes)) in data.into_iter().enumerate() {
            match program.data.get(k) {
                Some(d) if !d.addresses.is_empty() => {
                    let at = apart.size.next_multiple_of(8);
                    apart.moved.push((label, k, at));
                    apart.size = at + bytes.len() as u64;
                }
                _ => apart.kept.push((label, bytes)),
            }
        }
        apart
    }

    /// Where each address the moved data hold is, from where they start.
    fn addresses(&self, program: &Program) -> Vec<u64> {
        (self.moved.iter())
            .flat_map(|&(_, k, at)| {
                (program.data[k].addresses.iter()).map(move |&(p, _)| at + p as u64)
            })
            .collect()
    }

    /// The bytes of the moved data, which start at `elsewhere`, with every
    /// address written as the executable asks to be loaded, after `code`
    /// bytes of code at `load`.
    fn bytes(&self, program: &Program, code: usize, load: u64, elsewhere: u64) -> Vec<u8> {
        let mut starts = vec![0; program.data.len()];
        let mut end = load + code as u64;
        let mut kept = self.kept.iter();
        for (k, start) in starts.iter_mut().enumerate() {
            match self.moved.iter().find(|m| m.1 == k) {
                Some(&(_, _, at)) => *start = elsewhere + at,
                None => {
                    *start = end;
                    end += kept.next().expect("a datum that stays").1.len() as u64;
                }
            }
        }
        let placed = program.placed(&starts);
        let mut out = vec![0; self.size as usize];
        for &(_, k, at) in &self.moved {
            let at = at as usize;
            out[at..at + placed[k].len()].copy_from_slice(&placed[k]);
        }
        out
    }
}

/// The runs of the code from `from` to `to`, given where the code of each
/// instruction that has a new place begins. A run is the code of the
/// instructions that have one place: a line of the source, or the piece of the
/// runtime or the function that no line wrote, as the code before the first
/// instruction is, which is the function's own, named `piece`. The code of an instruction whose
/// place says nothing, as a constant that a pass makes, is part of the run before
/// it. A function whose code is all of one place, which is its own, as the
/// runtime's is, has no runs.
fn runs(marks: &[(usize, Place)], from: usize, to: usize, piece: Place) -> Vec<Run> {
    let first = marks.partition_point(|(at, _)| *at < from);
    let last = marks.partition_point(|(at, _)| *at < to);
    let marks = &marks[first..last];
    let mut runs: Vec<(usize, Place)> = Vec::new();
    for &(at, place) in marks {
        if place.is_none() || runs.last().is_some_and(|(_, p)| *p == place) {
            continue;
        }
        if runs.last().is_some_and(|(start, _)| *start == at) {
            runs.pop();
        }
        runs.push((at, place));
    }
    if runs.is_empty() {
        return Vec::new();
    }
    // The code before the first instruction, which no line wrote, is the
    // function's own, and a function with no name has it in its first run.
    if runs[0].0 > from && !piece.is_none() {
        runs.insert(0, (from, piece));
        // The code before the first instruction is one run with that of the
        // instructions that are the function's own.
        if runs.get(1).is_some_and(|(_, p)| *p == piece) {
            runs.remove(1);
        }
    } else {
        runs[0].0 = from;
    }
    // One run that is the function's own says nothing that its line does not.
    if runs.len() == 1 && runs[0].1 == piece {
        return Vec::new();
    }
    (0..runs.len())
        .map(|k| {
            let end = runs.get(k + 1).map_or(to, |(at, _)| *at);
            Run {
                address: runs[k].0 as u64,
                size: (end - runs[k].0) as u64,
                place: runs[k].1,
            }
        })
        .collect()
}

/// The parts of the code of a machine code executable, as places in the code,
/// from where each function begins, how large its frame is, where the code
/// ends, and where the code of each instruction that has a new place begins.
/// What comes before the first function is the start of the executable.
fn parts(
    offsets: &[usize],
    frames: &[u32],
    end: usize,
    marks: &[(usize, Place)],
    pieces: &[Place],
) -> Vec<Part> {
    let first = offsets.first().copied().unwrap_or(end);
    let mut parts = vec![Part {
        named: Named::Piece("<start>"),
        address: 0,
        size: first as u64,
        frame: 0,
        at: Vec::new(),
    }];
    for (k, (&at, &frame)) in offsets.iter().zip(frames).enumerate() {
        let to = offsets.get(k + 1).copied().unwrap_or(end);
        parts.push(Part {
            named: Named::Function(k),
            address: at as u64,
            size: (to - at) as u64,
            frame,
            at: runs(marks, at, to, pieces[k]),
        });
    }
    parts
}

/// The parts with each address that was a place in the code moved to where the
/// code is loaded.
fn shifted(mut parts: Vec<Part>, base: u64) -> Vec<Part> {
    for part in &mut parts {
        part.address += base;
        for run in &mut part.at {
            run.address += base;
        }
    }
    parts
}

/// The map of an executable, one `fn` line for each part of its code: the
/// address, the size, the frame, and the name, each word after a space. After a
/// function's line come its `at` lines, one for each run of its code: the
/// address, the size, the file, the line, and the column, and the name of the
/// function the place is written in.
pub fn map(names: &[String], parts: &[Part]) -> String {
    let mut text = String::new();
    for part in parts {
        let name = match &part.named {
            Named::Piece(piece) => piece.to_string(),
            Named::Function(k) => match names[*k].as_str() {
                "" => format!("<function{k}>"),
                name => name.to_string(),
            },
        };
        text.push_str(&format!(
            "fn {:#x} {} {} {name}\n",
            part.address, part.size, part.frame
        ));
        for run in &part.at {
            let place = run.place;
            // Code that no line of the source wrote has a dash for its place.
            let at = match place.is_source() {
                true => format!(
                    "{}:{}:{}",
                    crate::scalar::names::name(place.file),
                    place.line,
                    place.col
                ),
                false => "-".to_string(),
            };
            text.push_str(&format!(
                "at {:#x} {} {at} {}\n",
                run.address,
                run.size,
                crate::scalar::names::name(place.function),
            ));
        }
    }
    text
}

/// Declares the `Target` enum along with `Target::ALL`, its list of cases,
/// and each case's name, so that a case cannot be added without joining
/// the list.
macro_rules! targets {
    ($($case:ident => $name:literal,)*) => {
        /// A target, named as its case in the `Target` enum.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Target {
            $($case,)*
        }

        impl Target {
            /// Every case of the enum, in the order they are declared.
            pub const ALL: &[Target] = &[$(Target::$case,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(Target::$case => $name,)*
                }
            }
        }
    };
}

targets! {
    LinuxX64 => "linux_x64",
    MacosArm64 => "macos_arm64",
    LinuxArm64 => "linux_arm64",
    MacosX64 => "macos_x64",
    WindowsX64 => "windows_x64",
    WindowsArm64 => "windows_arm64",
    Wasm => "wasm",
    WasmComponent => "wasm_component",
    Aarch64None => "aarch64-none",
}

impl Target {
    pub fn from_name(name: &str) -> Option<Target> {
        Target::ALL.iter().copied().find(|t| t.name() == name)
    }

    /// The case name of this target in `std.project.Target`.
    pub fn case_name(self) -> &'static str {
        match self {
            Target::Aarch64None => "aarch64_none",
            _ => self.name(),
        }
    }

    /// Parses a `std.project.Target` case name (other than `host`).
    pub fn from_case_name(case: &str) -> Option<Target> {
        Target::ALL.iter().copied().find(|t| t.case_name() == case)
    }

    /// The target of the machine the compiler is running on, if it is one.
    pub fn host() -> Option<Target> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Target::LinuxX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Target::MacosArm64)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some(Target::LinuxArm64)
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            Some(Target::MacosX64)
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some(Target::WindowsX64)
        } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
            Some(Target::WindowsArm64)
        } else {
            None
        }
    }

    /// The machine the compiler is running on, as an error names it.
    pub fn host_description() -> String {
        format!("{} on {}", std::env::consts::OS, std::env::consts::ARCH)
    }

    /// The name of the executable built from an entry file whose name,
    /// without `.smith`, is `stem`.
    pub fn executable_name(self, stem: &str) -> String {
        match self {
            Target::LinuxX64
            | Target::MacosArm64
            | Target::LinuxArm64
            | Target::MacosX64
            | Target::Aarch64None => stem.to_string(),
            Target::WindowsX64 | Target::WindowsArm64 => format!("{stem}.exe"),
            Target::Wasm | Target::WasmComponent => format!("{stem}.wasm"),
        }
    }

    /// The executable for the program. A program with a vector is refused by a
    /// target that does not build them, with one message that names the first
    /// function that has one.
    pub fn emit(self, program: &Program) -> Vec<u8> {
        self.emit_parts(program).0
    }

    /// The executable for the program, and the parts of its code, which the
    /// map of the executable is made of.
    pub fn emit_parts(self, program: &Program) -> (Vec<u8>, Vec<Part>) {
        // A target with no instruction for a fused product is given a call.
        let unfused = if matches!(self, Target::Wasm | Target::WasmComponent) {
            crate::scalar::unfuse(program)
        } else {
            None
        };
        let program = unfused.as_ref().unwrap_or(program);
        if !self.builds_vectors()
            && let Some(function) = (program.functions.iter())
                .position(|f| f.types.iter().any(|ty| matches!(ty, Type::Vector(_))))
        {
            panic!(
                "{} does not build vectors yet: function {function} has one",
                self.name()
            );
        }
        if !self.is_freestanding() && program.asks_for_hardware() {
            panic!(
                "{} does not build bare-metal hardware operations: the program carries hardware",
                self.name()
            );
        }
        if self.is_freestanding() && program.reads() {
            panic!(
                "{} does not read standard input yet: the program calls input",
                self.name()
            );
        }
        if (matches!(self, Target::Wasm | Target::WasmComponent) || self.is_freestanding())
            && program.asks_the_files()
        {
            panic!(
                "{} does not build files yet: the program carries fs",
                self.name()
            );
        }
        if (matches!(self, Target::Wasm | Target::WasmComponent) || self.is_freestanding())
            && program.asks_the_process()
        {
            panic!(
                "{} does not run external processes: the program carries process",
                self.name()
            );
        }
        let windows = matches!(self, Target::WindowsX64 | Target::WindowsArm64);
        if !matches!(
            self,
            Target::LinuxX64 | Target::LinuxArm64 | Target::MacosX64 | Target::MacosArm64
        ) {
            if windows && program.asks_the_clock() {
                panic!(
                    "{} does not build the clock yet: the program carries time",
                    self.name()
                );
            }
            if !windows && program.asks_the_kernel() {
                panic!(
                    "{} does not build the network or the clock yet: the program carries net or time",
                    self.name()
                );
            }
        }
        let stripped = strip_unused_gpu_blobs(program, self);
        let program = stripped.as_ref().unwrap_or(program);
        match self {
            Target::LinuxX64 => linux_x64::emit(program),
            Target::MacosX64 => macos_x64::emit(program),
            Target::WindowsX64 => windows_x64::emit(program),
            Target::MacosArm64 => macos_arm64::emit(program),
            Target::LinuxArm64 => linux_arm64::emit(program),
            Target::WindowsArm64 => windows_arm64::emit(program),
            Target::Wasm => wasm::emit(program),
            Target::WasmComponent => wasm_component::emit(program),
            Target::Aarch64None => aarch64_none::emit(program),
        }
    }

    /// Whether the target supports relocatable `.o` and static library
    /// (`lib<name>.a`) emission via `--emit staticlib`.
    pub fn supports_staticlib(self) -> bool {
        matches!(
            self,
            Target::LinuxX64 | Target::LinuxArm64 | Target::MacosArm64 | Target::MacosX64
        )
    }

    /// Emits a relocatable native object file (`.o`) exporting the C-ABI
    /// functions listed in `exports` as `(c_symbol_name, function_index)`.
    pub fn emit_object(
        self,
        program: &Program,
        exports: &[(String, usize)],
    ) -> Result<Vec<u8>, String> {
        match self {
            Target::LinuxX64 => Ok(linux_x64::emit_object(program, exports)),
            Target::LinuxArm64 => Ok(linux_arm64::emit_object(program, exports)),
            Target::MacosArm64 => Ok(macos_arm64::emit_object(program, exports)),
            Target::MacosX64 => Ok(macos_x64::emit_object(program, exports)),
            _ => Err(format!(
                "target `{}` does not support `--emit staticlib` (supported: linux_x64, linux_arm64, macos_arm64, macos_x64)",
                self.name()
            )),
        }
    }

    /// Emits a POSIX static archive (`lib<name>.a`) containing a relocatable
    /// object file for `program` with C-ABI exports `exports`.
    pub fn emit_staticlib(
        self,
        member_name: &str,
        program: &Program,
        exports: &[(String, usize)],
    ) -> Result<Vec<u8>, String> {
        let obj = self.emit_object(program, exports)?;
        let names: Vec<&str> = exports.iter().map(|(n, _)| n.as_str()).collect();
        match self {
            Target::LinuxX64 | Target::LinuxArm64 => {
                Ok(archive::elf_static_archive(member_name, &obj, &names))
            }
            Target::MacosArm64 | Target::MacosX64 => {
                Ok(archive::macho_static_archive(member_name, &obj, &names))
            }
            _ => Err(format!(
                "target `{}` does not support `--emit staticlib`",
                self.name()
            )),
        }
    }

    /// Whether the target is freestanding (bare-metal, with no host operating system).
    pub fn is_freestanding(self) -> bool {
        matches!(self, Target::Aarch64None)
    }

    /// Whether the target emits a WebAssembly Component Model binary + `.wit`.
    pub fn is_component(self) -> bool {
        matches!(self, Target::WasmComponent)
    }

    /// Whether the target builds a function that has a float.
    pub fn builds_floats(self) -> bool {
        match self {
            Target::LinuxX64
            | Target::MacosX64
            | Target::WindowsX64
            | Target::MacosArm64
            | Target::LinuxArm64
            | Target::WindowsArm64
            | Target::Wasm
            | Target::WasmComponent
            | Target::Aarch64None => true,
        }
    }

    /// Whether the target builds a function that has a vector. A target that
    /// does not stops, with one message that names the function.
    pub fn builds_vectors(self) -> bool {
        match self {
            Target::LinuxX64
            | Target::MacosX64
            | Target::WindowsX64
            | Target::MacosArm64
            | Target::LinuxArm64
            | Target::WindowsArm64
            | Target::Aarch64None => true,
            Target::Wasm | Target::WasmComponent => false,
        }
    }

    /// Whether what `emit` gives is a program for a chip, which the system
    /// runs, and not a module that a host runs.
    pub fn is_machine_code(self) -> bool {
        match self {
            Target::LinuxX64
            | Target::MacosArm64
            | Target::LinuxArm64
            | Target::MacosX64
            | Target::WindowsX64
            | Target::WindowsArm64
            | Target::Aarch64None => true,
            Target::Wasm | Target::WasmComponent => false,
        }
    }

    /// The files that are written beside the executable, each by the
    /// extension its name takes in place of the executable's, and what it holds.
    /// A core Wasm module is loaded by a file of JavaScript; a Wasm Component
    /// is accompanied by its `.wit` interface description.
    pub fn beside(self, program: &Program) -> Vec<(&'static str, Vec<u8>)> {
        match self {
            Target::LinuxX64
            | Target::MacosArm64
            | Target::LinuxArm64
            | Target::MacosX64
            | Target::WindowsX64
            | Target::WindowsArm64
            | Target::Aarch64None => Vec::new(),
            Target::Wasm => vec![(
                "js",
                wasm_host::script(&wasm::imports(program)).into_bytes(),
            )],
            Target::WasmComponent => vec![("wit", wasm_component::wit(program).into_bytes())],
        }
    }
}

/// Strips the leading `#include` / `using namespace metal;` preamble from a
/// single MSL compute kernel so multiple kernels can be concatenated into one
/// combined Metal library without duplicate headers.
fn strip_msl_preamble(src: &str) -> &str {
    if let Some(pos) = src.find("using namespace metal;") {
        src[pos + "using namespace metal;".len()..].trim_start_matches('\n')
    } else {
        src
    }
}

/// Combines multiple `(entry_point, msl_source)` compute kernels into a single
/// MSL library source with deduplicated headers and unique entry-point/helper
/// names (`k_0`, `k_1`, ...), returning `(combined_source, new_entry_names)`.
pub fn combine_msl_kernels(kernels: &[(&str, &str)]) -> (String, Vec<String>) {
    let any_simdgroup = kernels
        .iter()
        .any(|(_, src)| src.contains("metal_simdgroup_matrix"));
    let total_bytes: usize = kernels.iter().map(|(_, s)| s.len()).sum();
    let mut combined = String::with_capacity(total_bytes + 128);
    combined.push_str("#include <metal_stdlib>\n");
    if any_simdgroup {
        combined.push_str("#ifndef SMITH_NO_SIMDGROUP_MATRIX\n");
        combined.push_str("#include <metal_simdgroup_matrix>\n");
        combined.push_str("#endif\n");
    }
    combined.push_str("using namespace metal;\n");

    let mut entries = Vec::with_capacity(kernels.len());
    for (idx, &(old_entry, src)) in kernels.iter().enumerate() {
        let new_entry = format!("k_{idx}");
        let body = strip_msl_preamble(src);
        let renamed = body
            .replace(
                &format!("kernel void {old_entry}("),
                &format!("kernel void {new_entry}("),
            )
            .replace(
                &format!("{old_entry}_load_tile("),
                &format!("{new_entry}_load_tile("),
            )
            .replace(
                &format!("{old_entry}_store_subtile("),
                &format!("{new_entry}_store_subtile("),
            );
        combined.push('\n');
        combined.push_str(&renamed);
        if !combined.ends_with('\n') {
            combined.push('\n');
        }
        entries.push(new_entry);
    }
    (combined, entries)
}

/// Strips the unused shader backend payload from combined `[spirv_len][msl_len][spirv][msl]`
/// compute kernel blobs referenced by `<gpu_dispatch>`:
/// - macOS targets (`MacosArm64`, `MacosX64`) strip SPIR-V bytes and combine all
///   unique MSL compute kernels into one shared MSL library datum referenced by
///   `<gpu_shared_msl>`, so Metal calls `newLibraryWithSource:` once per program.
/// - Linux and Windows targets only run Vulkan/SPIR-V, so MSL bytes are stripped.
fn strip_unused_gpu_blobs(program: &Program, target: Target) -> Option<Program> {
    let keep_msl = match target {
        Target::MacosArm64 | Target::MacosX64 => true,
        Target::LinuxX64 | Target::LinuxArm64 | Target::WindowsX64 | Target::WindowsArm64 => false,
        Target::Wasm | Target::WasmComponent | Target::Aarch64None => return None,
    };
    let disp_fn = program
        .functions
        .iter()
        .position(|f| f.name == "<gpu_dispatch>")?;
    let mut blob_indices = std::collections::HashSet::new();
    for func in &program.functions {
        let mut data_consts = std::collections::HashMap::new();
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let crate::scalar::Op::Constant(crate::scalar::Constant::Data(d)) = ins.op
                    && let Some(&r) = ins.results.first()
                {
                    data_consts.insert(r, d);
                }
            }
        }
        for blk in &func.blocks {
            for ins in &blk.instructions {
                if let crate::scalar::Op::Call { function, args } = &ins.op
                    && *function == disp_fn
                {
                    for arg in args {
                        if let Some(&d) = data_consts.get(arg) {
                            blob_indices.insert(d);
                        }
                    }
                }
            }
        }
    }
    if blob_indices.is_empty() {
        return None;
    }
    let mut sorted_blobs: Vec<usize> = blob_indices.into_iter().collect();
    sorted_blobs.sort_unstable();

    let mut cloned = program.clone();
    let mut changed = false;

    if keep_msl {
        let shared_fn = cloned
            .functions
            .iter()
            .position(|f| f.name == "<gpu_shared_msl>");
        let mut parsed: Vec<(usize, [u8; 40], String, String)> = Vec::new();
        if shared_fn.is_some() {
            for &d in &sorted_blobs {
                let Some(datum) = cloned.data.get(d) else {
                    continue;
                };
                if !datum.addresses.is_empty() || datum.bytes.len() < 8 {
                    continue;
                }
                let spirv_len = u32::from_le_bytes(datum.bytes[0..4].try_into().unwrap()) as usize;
                let msl_len = u32::from_le_bytes(datum.bytes[4..8].try_into().unwrap()) as usize;
                if 8 + spirv_len + msl_len != datum.bytes.len() || msl_len < 48 {
                    continue;
                }
                let msl = &datum.bytes[8 + spirv_len..];
                let entry_len = u32::from_le_bytes(msl[40..44].try_into().unwrap()) as usize;
                let shader_len = u32::from_le_bytes(msl[44..48].try_into().unwrap()) as usize;
                if 48 + entry_len + shader_len != msl.len() || shader_len == 0 {
                    continue;
                }
                let Ok(entry_str) = std::str::from_utf8(&msl[48..48 + entry_len]) else {
                    continue;
                };
                let Ok(src_str) =
                    std::str::from_utf8(&msl[48 + entry_len..48 + entry_len + shader_len])
                else {
                    continue;
                };
                let mut hdr = [0u8; 40];
                hdr.copy_from_slice(&msl[0..40]);
                parsed.push((d, hdr, entry_str.to_string(), src_str.to_string()));
            }
        }

        if !parsed.is_empty()
            && let Some(shared_fn_idx) = shared_fn
        {
            let pairs: Vec<(&str, &str)> = parsed
                .iter()
                .map(|(_, _, e, s)| (e.as_str(), s.as_str()))
                .collect();
            let (combined_src, new_entries) = combine_msl_kernels(&pairs);
            let combined_bytes = combined_src.as_bytes();
            let mut lib_datum = Vec::with_capacity(4 + combined_bytes.len());
            lib_datum.extend_from_slice(&(combined_bytes.len() as u32).to_le_bytes());
            lib_datum.extend_from_slice(combined_bytes);
            let combined_datum_idx = cloned.data.len();
            cloned.data.push(crate::scalar::Datum::from(lib_datum));

            for ((d, hdr, _, _), new_entry) in parsed.into_iter().zip(new_entries) {
                let msl_len = 48 + new_entry.len();
                let mut trimmed = Vec::with_capacity(8 + msl_len);
                trimmed.extend_from_slice(&0u32.to_le_bytes());
                trimmed.extend_from_slice(&(msl_len as u32).to_le_bytes());
                trimmed.extend_from_slice(&hdr);
                trimmed.extend_from_slice(&(new_entry.len() as u32).to_le_bytes());
                trimmed.extend_from_slice(&0u32.to_le_bytes());
                trimmed.extend_from_slice(new_entry.as_bytes());
                cloned.data[d].bytes = trimmed;
            }

            if let Some(func) = cloned.functions.get_mut(shared_fn_idx) {
                for blk in &mut func.blocks {
                    for ins in &mut blk.instructions {
                        if matches!(
                            ins.op,
                            crate::scalar::Op::Constant(crate::scalar::Constant::Null)
                        ) {
                            ins.op = crate::scalar::Op::Constant(crate::scalar::Constant::Data(
                                combined_datum_idx,
                            ));
                        }
                    }
                }
            }
            return Some(cloned);
        }
    }

    for d in sorted_blobs {
        let Some(datum) = cloned.data.get_mut(d) else {
            continue;
        };
        if !datum.addresses.is_empty() || datum.bytes.len() < 8 {
            continue;
        }
        let spirv_len = u32::from_le_bytes(datum.bytes[0..4].try_into().unwrap()) as usize;
        let msl_len = u32::from_le_bytes(datum.bytes[4..8].try_into().unwrap()) as usize;
        if 8 + spirv_len + msl_len != datum.bytes.len() {
            continue;
        }
        if keep_msl && spirv_len > 0 {
            let mut trimmed = Vec::with_capacity(8 + msl_len);
            trimmed.extend_from_slice(&0u32.to_le_bytes());
            trimmed.extend_from_slice(&(msl_len as u32).to_le_bytes());
            trimmed.extend_from_slice(&datum.bytes[8 + spirv_len..]);
            datum.bytes = trimmed;
            changed = true;
        } else if !keep_msl && msl_len > 0 {
            let mut trimmed = Vec::with_capacity(8 + spirv_len);
            trimmed.extend_from_slice(&(spirv_len as u32).to_le_bytes());
            trimmed.extend_from_slice(&0u32.to_le_bytes());
            trimmed.extend_from_slice(&datum.bytes[8..8 + spirv_len]);
            datum.bytes = trimmed;
            changed = true;
        }
    }
    if changed { Some(cloned) } else { None }
}
