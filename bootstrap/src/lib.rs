//! The bootstrap compiler for Smith. It is written in Rust with no
//! dependencies, and is retired once Smith compiles itself.

pub use smith_check::cache;
use smith_check::check;
pub use smith_check::core;
pub use smith_check::diag;
pub use smith_syntax::ast;
pub use smith_syntax::ast_codec;
pub use smith_syntax::comments;
pub mod fmt;
use smith_check::function_args;
use smith_check::item_notes;
pub use smith_check::kernel;
pub use smith_syntax::lexer;
pub use smith_syntax::parser;
pub mod project;
pub use smith_scalar::scalar;
pub use smith_scalar::scalar_codec;
pub use smith_target::target;
mod target_hooks;
pub mod testing;
pub use smith_check::timings;
use smith_check::values;
pub mod wasm_component_aot;
pub use wasm_component_aot as bytecode_component;
pub mod wasm_decode;
pub use wasm_decode as bytecode_decode;
pub mod wasm_lower;
pub use wasm_lower as bytecode_lower;
pub mod work;

use target::Target;
use timings::Timings;

/// The program a source file describes, as the target's executable.
///
/// The errors are those of the earliest stage that finds any, in the order
/// of their places, each once.
pub fn compile(source: &[u8], target: Target) -> Result<Vec<u8>, Vec<diag::Error>> {
    compile_timed(source, target, &mut Timings::new())
}

/// The tokens of a source file in the plain form that the lexer written in
/// Smith, in `compiler/`, prints, or the errors of the lexer.
pub fn lex_plain(source: &[u8]) -> Result<String, Vec<diag::Error>> {
    lexer::lex(source).map(|tokens| lexer::plain(&tokens))
}

/// The comment on each item of a source file that has one, as the item named
/// by where it is: a function `f`, its parameter `f.a`, a struct `S`, its field
/// `S.a`, an enum `E`, its case `E.a`, in the order they are written. It is
/// what `knowledge/language/functions.md` says a comment belongs to, found by
/// the line the item starts on.
pub fn item_comments(source: &[u8]) -> Result<Vec<(String, String)>, Vec<diag::Error>> {
    let tokens = lexer::lex(source).map_err(in_order)?;
    let file = parser::parse(&tokens).map_err(in_order)?;
    let text = std::str::from_utf8(source).unwrap_or_default();
    let mut found: Vec<(usize, String, String)> = Vec::new();
    // A part of an item, which has a comment of its own only where it starts
    // its line.
    let mut add = |name: String, pos: diag::Pos, part: bool| {
        if part && !comments::starts_line(text, pos.line, pos.col) {
            return;
        }
        let comment = comments::above(text, pos.line);
        if !comment.is_empty() {
            found.push((pos.line, name, comment));
        }
    };
    for f in file.functions.iter() {
        add(f.name.clone(), f.pos, false);
        for p in &f.params {
            add(format!("{}.{}", f.name, p.name), p.pos, true);
        }
    }
    for s in &file.structs {
        add(s.name.clone(), s.pos, false);
        for f in &s.fields {
            add(format!("{}.{}", s.name, f.name), f.pos, true);
        }
    }
    for e in &file.enums {
        add(e.name.clone(), e.pos, false);
        for c in &e.cases {
            add(format!("{}.{}", e.name, c.name), c.pos, true);
        }
    }
    found.sort_by_key(|(line, ..)| *line);
    Ok(found
        .into_iter()
        .map(|(_, name, comment)| (name, comment))
        .collect())
}

/// How many tokens a source file has, or the errors of the lexer. It is what
/// `measure/` times, so it does nothing else with the tokens.
pub fn count_tokens(source: &[u8]) -> Result<usize, Vec<diag::Error>> {
    lexer::lex(source).map(|tokens| tokens.len())
}

/// The program a source file describes, in the scalar form. Its errors are
/// those `compile` reports before a target is involved.
pub fn lower(source: &[u8]) -> Result<scalar::Program, Vec<diag::Error>> {
    lower_timed(source, &mut Timings::new())
}

fn check_gpu_kernels_from_source(source: &[u8]) -> Result<check::Checked, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let library = check::Library::standard();
    let mut timings = Timings::new();
    let tokens = lexer::lex(source).map_err(in_order)?;
    values::run(
        tokens,
        &library,
        &mut timings,
        |tokens, unbuilt, _timings| {
            let mut file =
                parser::parse_with_groups(&tokens, &|p, n| library.is_module_group(p, n))
                    .map_err(in_order)?;
            file.unbuilt.extend(unbuilt);
            with_function_args(&mut file, source);
            check::check_gpu_kernels(file, &library).map_err(in_order)
        },
    )
    .map_err(in_order)
}

/// Compiles every GPU compute kernel (`for` comprehension and reduction inside
/// `with device(gpu)` or `std.gpu.run`) reachable from `main` into SPIR-V 1.3
/// compute shader binaries.
pub fn emit_gpu_kernels(
    source: &[u8],
) -> Result<Vec<target::spirv::CompiledKernel>, Vec<diag::Error>> {
    let checked = check_gpu_kernels_from_source(source)?;
    let mut compiled = Vec::with_capacity(checked.gpu_kernels.len());
    for spec in &checked.gpu_kernels {
        let target_spec = target_hooks::to_target_kernel(spec);
        let kernel = target::spirv::emit_kernel(&target_spec).map_err(|msg| {
            vec![diag::Error::new(
                diag::Pos { line: 1, col: 1 },
                format!("SPIR-V emission failed for `{}`: {msg}", spec.name),
            )]
        })?;
        compiled.push(kernel);
    }
    Ok(compiled)
}

/// Compiles every GPU compute kernel (`for` comprehension and reduction inside
/// `with device(gpu)` or `std.gpu.run`) reachable from `main` into Metal
/// Shading Language (MSL) compute shaders.
pub fn emit_gpu_msl_kernels(
    source: &[u8],
) -> Result<Vec<target::msl::CompiledMslKernel>, Vec<diag::Error>> {
    let checked = check_gpu_kernels_from_source(source)?;
    let mut compiled = Vec::with_capacity(checked.gpu_kernels.len());
    for spec in &checked.gpu_kernels {
        let target_spec = target_hooks::to_target_kernel(spec);
        let kernel = target::msl::emit_kernel(&target_spec).map_err(|msg| {
            vec![diag::Error::new(
                diag::Pos { line: 1, col: 1 },
                format!("MSL emission failed for `{}`: {msg}", spec.name),
            )]
        })?;
        compiled.push(kernel);
    }
    Ok(compiled)
}

/// Compiles every GPU graphics pipeline (`std.gpu.pipeline`) reachable from
/// `main` into SPIR-V 1.3 vertex and fragment shader binaries.
pub fn emit_gpu_graphics_pipelines(
    source: &[u8],
) -> Result<Vec<target::spirv::CompiledGraphicsPipeline>, Vec<diag::Error>> {
    let checked = check_gpu_kernels_from_source(source)?;
    let mut compiled = Vec::with_capacity(checked.gpu_graphics_pipelines.len());
    for spec in &checked.gpu_graphics_pipelines {
        let target_spec = target_hooks::to_target_graphics_pipeline(spec);
        let pipe = target::spirv::emit_graphics_pipeline(&target_spec).map_err(|msg| {
            vec![diag::Error::new(
                diag::Pos { line: 1, col: 1 },
                format!("SPIR-V graphics emission failed for `{}`: {msg}", spec.name),
            )]
        })?;
        compiled.push(pipe);
    }
    Ok(compiled)
}

/// Compiles every GPU graphics pipeline (`std.gpu.pipeline`) reachable from
/// `main` into Metal Shading Language (MSL) vertex and fragment shaders.
pub fn emit_gpu_msl_graphics_pipelines(
    source: &[u8],
) -> Result<Vec<target::msl::CompiledMslGraphicsPipeline>, Vec<diag::Error>> {
    let checked = check_gpu_kernels_from_source(source)?;
    let mut compiled = Vec::with_capacity(checked.gpu_graphics_pipelines.len());
    for spec in &checked.gpu_graphics_pipelines {
        let target_spec = target_hooks::to_target_graphics_pipeline(spec);
        let pipe = target::msl::emit_graphics_pipeline(&target_spec).map_err(|msg| {
            vec![diag::Error::new(
                diag::Pos { line: 1, col: 1 },
                format!("MSL graphics emission failed for `{}`: {msg}", spec.name),
            )]
        })?;
        compiled.push(pipe);
    }
    Ok(compiled)
}

/// How many functions and implementations of the prelude a source file reaches,
/// which are the ones the checker checks, or the errors `compile` reports
/// before a target is involved.
pub fn prelude_reached(source: &[u8]) -> Result<(usize, usize), Vec<diag::Error>> {
    checked(source, &mut Timings::new()).map(|checked| checked.prelude_reached)
}

/// How many `impl`s of the prelude are read for a source file: the ones its
/// items reach, and none that nothing reaches. The text of an `impl` is lexed
/// and parsed when it is read.
pub fn prelude_read(source: &[u8]) -> Result<usize, Vec<diag::Error>> {
    checked(source, &mut Timings::new()).map(|checked| checked.prelude_loaded)
}

/// The traits of numbers of the prelude that are read for a source file, which
/// are those that it, or a module it imports, calls for by name.
pub fn prelude_numeric_read(source: &[u8]) -> Result<Vec<String>, Vec<diag::Error>> {
    checked(source, &mut Timings::new()).map(|checked| checked.prelude_numeric)
}

/// `prelude_read`, with `prelude` as the prelude's source, which is divided
/// here as `build.rs` divides `std/prelude.smith`, so that a test can add to a
/// copy of it.
pub fn prelude_read_with(prelude: &str, source: &[u8]) -> Result<usize, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let tokens = lexer::lex(source).map_err(in_order)?;
    let file = parser::parse(&tokens).map_err(in_order)?;
    check::check_with_source(file, &check::Library::standard(), prelude)
        .map(|checked| checked.prelude_loaded)
        .map_err(in_order)
}

/// How many times the named item of an embedded `std/` module has been lexed
/// and parsed into the per-process cache so far.
pub fn std_item_parse_count(module: &str, item: &str) -> usize {
    check::std_item_parse_count(module, item)
}

/// The warnings `smith check` reports about a source file, in the order of
/// their places, or the errors `compile` reports before a target is
/// involved. No code is generated for a target.
pub fn check(source: &[u8]) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    check_timed(source, &mut Timings::new())
}

/// `check`, recording how long each stage takes.
pub fn check_timed(
    source: &[u8],
    timings: &mut Timings,
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(source, &check::Library::standard(), timings).map(check_reports)
}

/// One fact decided by `arith`: its assumed facts, its goal, and the
/// kernel-checked refutation.
pub type ArithProofRecord = (
    Vec<kernel::arith::Formula>,
    kernel::arith::Formula,
    kernel::arith::Refutation,
);

/// Checks a source file and returns every `(facts, goal, proof)` that `arith`
/// decided, each already verified by [`kernel::arith::check`].
pub fn arith_proofs(source: &[u8]) -> Result<Vec<ArithProofRecord>, Vec<diag::Error>> {
    let (res, proofs) = check::record_proofs(|| check(source));
    res.map(|_| proofs)
}

/// The `hole(name)` reports of a source file, in the order they are written,
/// or the errors `compile` reports before a target is involved.
pub fn holes(source: &[u8]) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(source, &check::Library::standard(), &mut Timings::new())
        .map(|checked| in_order(checked.holes.into_iter().map(|h| h.report).collect()))
}

pub use smith_check::Source;

/// The files a project's modules are in.
pub struct Project<'a> {
    pub files: &'a dyn Source,
    /// The module the file that is built is, when its path gives it a name.
    /// Nothing imports from it.
    pub entry: Option<&'a str>,
}

impl Project<'_> {
    fn library(&self) -> check::Library<'_> {
        check::Library::in_project(self.files, self.entry)
    }

    /// The library of a program that `smith --watch` runs.
    fn library_watched(&self) -> check::Library<'_> {
        check::Library::in_project_watched(self.files, self.entry)
    }

    /// The library of the program of the tests that `smith test` runs.
    fn library_tested(&self) -> check::Library<'_> {
        check::Library::in_project_tested(self.files, self.entry)
    }
}

/// `check_timed` for a file that imports the modules of a project.
pub fn check_project_timed(
    source: &[u8],
    project: &Project,
    timings: &mut Timings,
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(source, &project.library(), timings).map(check_reports)
}

/// The `hole(name)` reports of a file that imports the modules of a project,
/// in the order they are written, or the errors found before a target is
/// involved.
pub fn holes_project_timed(
    source: &[u8],
    project: &Project,
    timings: &mut Timings,
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(source, &project.library(), timings)
        .map(|checked| in_order(checked.holes.into_iter().map(|h| h.report).collect()))
}

fn check_reports(checked: check::Checked) -> Vec<diag::Error> {
    let mut all = checked.warnings;
    all.extend(checked.holes.into_iter().map(|h| h.report));
    in_order(all)
}

/// The errors, or else the warnings, found in reading the file of a module
/// that no file that is built reaches: what its `use` lines and its syntax
/// say.
pub fn check_module(name: &str, project: &Project) -> Vec<diag::Error> {
    target_hooks::ensure_registered();
    let library = project.library();
    match values::run_module(name, &library, || check::check_module(name, &library)) {
        Ok(found) | Err(found) => in_order(found),
    }
}

/// `compile_timed` for a file that imports the modules of a project.
pub fn compile_project_timed(
    source: &[u8],
    project: &Project,
    target: Target,
    timings: &mut Timings,
) -> Result<Vec<u8>, Vec<diag::Error>> {
    compile_project_files_timed(source, project, target, false, false, timings)
        .map(|built| built.executable)
}

/// What a build gives: the executable, and the files that are written beside
/// it, each by its extension.
pub struct Built {
    pub executable: Vec<u8>,
    pub beside: Vec<(&'static str, Vec<u8>)>,
    /// The parts of the code of the executable and the name of each function, when
    /// a map was asked for. The text of the map is made by `map_text`, where it
    /// is written.
    pub map: Option<(Vec<target::Part>, Vec<String>)>,
    /// The numbers of the properties (`smith_test_<k>`) that the checker
    /// proved for every input and did not lower into the test executable.
    pub proved: std::collections::BTreeSet<usize>,
    /// Whether the built program dispatches GPU compute operations.
    pub uses_gpu: bool,
    /// Whether the built program invokes the native windowing runtime.
    pub uses_window: bool,
}

impl Built {
    /// The text of the map of the executable, when one was asked for.
    pub fn map_text(&self) -> Option<String> {
        let (parts, names) = self.map.as_ref()?;
        Some(target::map(names, parts))
    }
}

/// `compile_project_timed`, with the files that go beside the executable, and
/// with the map of the executable among them when `map` says so. `watched` is
/// whether `smith --watch` builds it, which only changes what the library's
/// handler of `net` does: it keeps a socket for the run, as
/// `knowledge/compiler/platform-layer.md` says.
pub fn compile_project_files_timed(
    source: &[u8],
    project: &Project,
    target: Target,
    map: bool,
    watched: bool,
    timings: &mut Timings,
) -> Result<Built, Vec<diag::Error>> {
    let library = if watched {
        project.library_watched()
    } else {
        project.library()
    };
    if target.is_component() {
        let checked = checked_component_in(source, &library, timings)?;
        return emit_component(checked, map, timings);
    }
    let program = checked_in(source, &library, timings)?.program;
    emit(program, target, map, timings)
}

/// Compiles a Smith source file into a self-contained WebAssembly Component
/// (`.wasm` component binary, `.wit` interface description, and embedded core
/// `.wasm` module), mapping unhandled algebraic effects 1:1 to WIT imports and
/// public entrypoints (and/or `main`) to WIT exports.
pub fn compile_component(
    source: &[u8],
) -> Result<target::wasm_component::CompiledComponent, Vec<diag::Error>> {
    let mut timings = Timings::new();
    let checked = checked_component_in(source, &check::Library::standard(), &mut timings)?;
    let mut spec = checked
        .component
        .map(target_hooks::to_target_component_spec)
        .unwrap_or_else(|| target::wasm_component::default_spec(&checked.program));
    let program = optimize_component_program(checked.program, &mut spec, &mut timings);
    Ok(target::wasm_component::emit_with_spec(&program, &spec))
}

/// Returns `true` when a `.smith` source file should be compiled as a
/// WebAssembly Component rather than a core WebAssembly module (when it exports
/// `pub` functions, has no `main`, or its `main` declares a user-defined
/// effect).
pub fn prefers_component(source: &[u8]) -> bool {
    let Ok(tokens) = lexer::lex(source) else {
        return false;
    };
    let Ok(file) = parser::parse(&tokens) else {
        return false;
    };
    let Some(main_fn) = file.functions.iter().find(|f| f.name == "main") else {
        return true;
    };
    let has_pub_fn = file
        .functions
        .iter()
        .any(|f| f.name != "main" && file.exports.iter().any(|e| e == &f.name));
    if has_pub_fn {
        return true;
    }
    let declared_effects: std::collections::HashSet<&str> =
        file.effects.iter().map(|e| e.name.as_str()).collect();
    main_fn
        .effects
        .iter()
        .any(|(name, _)| declared_effects.contains(name.as_str()))
}

/// `compile_project_timed` for the program of the tests that `smith test`
/// runs, which is built with `std.random` as `smith test` builds it, so that a
/// property's choices are recorded, as `knowledge/compiler/platform-layer.md` says.
pub fn compile_tests_timed(
    source: &[u8],
    project: &Project,
    target: Target,
    timings: &mut Timings,
) -> Result<Built, Vec<diag::Error>> {
    let checked = checked_in(source, &project.library_tested(), timings)?;
    let mut built = emit(checked.program, target, false, timings)?;
    built.proved = checked.proved;
    Ok(built)
}

/// Lowers a `smith test` program and returns both its scalar form and the set
/// of proved property numbers (`smith_test_<k>`) that were skipped from
/// lowering.
pub fn lower_tests(
    source: &[u8],
    project: &Project,
) -> Result<(scalar::Program, std::collections::BTreeSet<usize>), Vec<diag::Error>> {
    let checked = checked_in(source, &project.library_tested(), &mut Timings::new())?;
    Ok((checked.program, checked.proved))
}

/// The program a source file describes, in the scalar form, when the modules
/// the file imports are those given, each by its name and its source.
pub fn lower_project(
    source: &[u8],
    modules: &[(&str, &str)],
) -> Result<scalar::Program, Vec<diag::Error>> {
    let files = |name: &str| {
        modules
            .iter()
            .find(|(m, _)| *m == name)
            .map(|(_, s)| s.to_string())
    };
    let project = Project {
        files: &files,
        entry: None,
    };
    let mut library = project.library();
    for &(name, text) in modules {
        if let Some(short) = name.strip_prefix("std.") {
            library.replace_module(short, text);
        }
    }
    checked_in(source, &library, &mut Timings::new()).map(|checked| checked.program)
}

/// `compile`, recording how long each stage takes.
pub fn compile_timed(
    source: &[u8],
    target: Target,
    timings: &mut Timings,
) -> Result<Vec<u8>, Vec<diag::Error>> {
    if target.is_component() {
        let checked = checked_component_in(source, &check::Library::standard(), timings)?;
        return Ok(emit_component(checked, false, timings)?.executable);
    }
    let program = lower_timed(source, timings)?;
    Ok(emit(program, target, false, timings)?.executable)
}

fn optimize_component_program(
    program: scalar::Program,
    spec: &mut target::wasm_component::ComponentSpec,
    timings: &mut Timings,
) -> scalar::Program {
    let single_main = spec.imports.is_empty()
        && spec.exports.len() == 1
        && spec.exports[0].smith_name == "main"
        && spec.exports[0].params.is_empty()
        && spec.exports[0].result.is_none();
    let program = if single_main {
        let program = timings.stage("inline", || scalar::inline(scalar::tail(program)));
        let program = timings.stage("trim", || scalar::trim(program));
        spec.exports[0].index = program.main;
        program
    } else {
        // Preserve multi-entrypoint exported function indices and signatures.
        timings.stage("tail", || scalar::tail(program))
    };
    let program = scalar::optimize_per_function(program, |stage, elapsed| {
        timings.record(stage, elapsed);
    });
    scalar::unfuse(&program).unwrap_or(program)
}

fn emit_component(
    checked: check::Checked,
    map: bool,
    timings: &mut Timings,
) -> Result<Built, Vec<diag::Error>> {
    let mut spec = checked
        .component
        .map(target_hooks::to_target_component_spec)
        .unwrap_or_else(|| target::wasm_component::default_spec(&checked.program));
    let program = optimize_component_program(checked.program, &mut spec, timings);
    Ok(timings.stage("emit", || {
        let uses_gpu = program.uses_gpu();
        let uses_window = program.uses_window();
        let (compiled, parts) = target::wasm_component::emit_with_spec_parts(&program, &spec);
        let beside = vec![("wit", compiled.wit.into_bytes())];
        let map = map.then(|| {
            let names = program.functions.into_iter().map(|f| f.name).collect();
            (parts, names)
        });
        Built {
            executable: compiled.bytes,
            beside,
            map,
            proved: std::collections::BTreeSet::new(),
            uses_gpu,
            uses_window,
        }
    }))
}

fn emit(
    program: scalar::Program,
    target: Target,
    map: bool,
    timings: &mut Timings,
) -> Result<Built, Vec<diag::Error>> {
    // The stage of `inline` is the time of `tail` too, which looks once at each
    // function and changes the few that call themselves last.
    let program = timings.stage("inline", || scalar::inline(scalar::tail(program)));
    let program = timings.stage("trim", || scalar::trim(program));
    let program = scalar::optimize_per_function(program, |stage, elapsed| {
        timings.record(stage, elapsed);
    });
    Ok(timings.stage("emit", || {
        let uses_gpu = program.uses_gpu();
        let uses_window = program.uses_window();
        let (executable, parts) = target.emit_parts(&program);
        let beside = target.beside(&program);
        // The names are kept for the text of the map, which is made where it
        // is written.
        let map = map.then(|| {
            let names = program.functions.into_iter().map(|f| f.name).collect();
            (parts, names)
        });
        Built {
            executable,
            beside,
            map,
            proved: std::collections::BTreeSet::new(),
            uses_gpu,
            uses_window,
        }
    }))
}

fn lower_timed(source: &[u8], timings: &mut Timings) -> Result<scalar::Program, Vec<diag::Error>> {
    checked(source, timings).map(|checked| checked.program)
}

/// The source of a module of the standard library, for the errors that show a
/// line of it.
pub fn library_text(module: &str) -> &'static str {
    check::library_text(module)
}

/// The program a source file describes, in the scalar form, when the modules
/// that `use std.<name>` reads are those given, each by its name and its source,
/// in place of the standard library.
pub fn lower_in(
    source: &[u8],
    library: &[(&str, &str)],
) -> Result<scalar::Program, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let tokens = lexer::lex(source).map_err(in_order)?;
    let modules = check::Library::new(library);
    values::run(
        tokens,
        &modules,
        &mut Timings::new(),
        |tokens, unbuilt, _| {
            let mut file =
                parser::parse_with_groups(&tokens, &|p, n| modules.is_module_group(p, n))
                    .map_err(in_order)?;
            file.unbuilt.extend(unbuilt);
            with_function_args(&mut file, source);
            check::check(file, &modules).map_err(in_order)
        },
    )
    .map(|checked| checked.program)
    .map_err(in_order)
}

/// The program a source file describes, as the target's executable, when the
/// modules that `use std.<name>` reads are those given, as `lower_in` has them.
pub fn compile_in(
    source: &[u8],
    library: &[(&str, &str)],
    target: Target,
) -> Result<Vec<u8>, Vec<diag::Error>> {
    if target.is_component() {
        let mut timings = Timings::new();
        let checked = checked_component_in(source, &check::Library::new(library), &mut timings)?;
        return Ok(emit_component(checked, false, &mut timings)?.executable);
    }
    let program = lower_in(source, library)?;
    Ok(emit(program, target, false, &mut Timings::new())?.executable)
}

pub use check::Library;

/// Checks a source file against the given `Library`, used to verify that
/// unimported modules in the library cost nothing.
pub fn check_with_library(
    source: &[u8],
    library: &Library,
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(source, library, &mut Timings::new()).map(check_reports)
}

/// Checks a source file with one standard library module replaced via
/// `Library::with_module`, matching how watched and tested builds override
/// embedded standard library modules.
pub fn check_with_module(
    source: &[u8],
    name: &str,
    text: &'static str,
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    let library = check::Library::standard().with_module(name, text);
    checked_only_in(source, &library, &mut Timings::new()).map(check_reports)
}

/// Checks a source file against a custom set of embedded standard library
/// modules whose bodies skip re-proving on user builds.
pub fn check_in_embedded(
    source: &[u8],
    library: &[(&str, &str)],
) -> Result<Vec<diag::Error>, Vec<diag::Error>> {
    checked_only_in(
        source,
        &check::Library::embedded(library),
        &mut Timings::new(),
    )
    .map(check_reports)
}

/// The core term of each function of a source file that has one, which is a
/// function made of whole numbers and `bool`, or the errors `compile` reports
/// before a target is involved.
pub fn core_terms(source: &[u8]) -> Result<Vec<core::Function>, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let tokens = lexer::lex(source).map_err(in_order)?;
    let modules = check::Library::standard();
    values::run(
        tokens,
        &modules,
        &mut Timings::new(),
        |tokens, unbuilt, _| {
            let mut file =
                parser::parse_with_groups(&tokens, &|p, n| modules.is_module_group(p, n))
                    .map_err(in_order)?;
            file.unbuilt.extend(unbuilt);
            with_function_args(&mut file, source);
            check::check_core(file, &modules).map_err(in_order)
        },
    )
    .map(|checked| checked.core)
    .map_err(in_order)
}

fn checked(source: &[u8], timings: &mut Timings) -> Result<check::Checked, Vec<diag::Error>> {
    checked_in(source, &check::Library::standard(), timings)
}

fn checked_in(
    source: &[u8],
    library: &check::Library,
    timings: &mut Timings,
) -> Result<check::Checked, Vec<diag::Error>> {
    checked_in_mode(source, library, timings, true)
}

fn checked_only_in(
    source: &[u8],
    library: &check::Library,
    timings: &mut Timings,
) -> Result<check::Checked, Vec<diag::Error>> {
    checked_in_mode(source, library, timings, false)
}

fn checked_in_mode(
    source: &[u8],
    library: &check::Library,
    timings: &mut Timings,
    build: bool,
) -> Result<check::Checked, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let tokens = timings
        .stage("lex", || lexer::lex(source))
        .map_err(in_order)?;
    values::run(tokens, library, timings, |tokens, unbuilt, timings| {
        let mut file = timings
            .stage("parse", || {
                parser::parse_with_groups(&tokens, &|p, n| library.is_module_group(p, n))
            })
            .map_err(in_order)?;
        timings.stage("prepare", || {
            file.unbuilt.extend(unbuilt);
            with_function_args(&mut file, source);
        });
        timings
            .stage("check", || {
                if build {
                    check::check(file, library)
                } else {
                    check::check_only(file, library)
                }
            })
            .map_err(in_order)
    })
    .map_err(in_order)
}

fn checked_component_in(
    source: &[u8],
    library: &check::Library,
    timings: &mut Timings,
) -> Result<check::Checked, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let tokens = timings
        .stage("lex", || lexer::lex(source))
        .map_err(in_order)?;
    values::run(tokens, library, timings, |tokens, unbuilt, timings| {
        let mut file = timings
            .stage("parse", || {
                parser::parse_with_groups(&tokens, &|p, n| library.is_module_group(p, n))
            })
            .map_err(in_order)?;
        timings.stage("prepare", || {
            file.unbuilt.extend(unbuilt);
            with_function_args(&mut file, source);
        });
        timings
            .stage("check", || check::check_component(file, library))
            .map_err(in_order)
    })
    .map_err(in_order)
}

/// Makes the structs of the arguments of the file's functions, when it writes
/// `Function`, which they are for, and notes the comments of its types, when
/// it writes `Describe`.
fn with_function_args(file: &mut parser::File, source: &[u8]) {
    file.text = Some(std::str::from_utf8(source).unwrap_or_default().into());
    if function_args::asks(file) {
        function_args::add(file, std::str::from_utf8(source).unwrap_or_default(), 0);
    }
    if item_notes::asks(file) {
        item_notes::add(file, std::str::from_utf8(source).unwrap_or_default(), 0);
    }
}

/// The errors in the order of their places, each once: errors that are alike
/// in place, message, fix, and goal are one, wherever they are in the list.
fn in_order(mut errors: Vec<diag::Error>) -> Vec<diag::Error> {
    errors.sort_by_key(|e| e.pos);
    let mut seen = std::collections::HashSet::new();
    errors.retain(|e| seen.insert(e.clone()));
    errors
}

/// The errors in the part `part` of `parts` of the modules of the standard
/// library, each read whole and checked whole, whether or not a program reaches
/// what is in it. The parts, numbered from 0, hold every module once.
pub fn check_standard_library_part(part: usize, parts: usize) -> Vec<diag::Error> {
    target_hooks::ensure_registered();
    in_order(check::check_standard_library_part(part, parts))
}

/// The modules of the standard library for which what is held by the compiler
/// differs between reading the module in pieces and reading it whole.
pub fn modules_whose_held_names_differ() -> Vec<String> {
    check::modules_whose_held_names_differ()
}

/// The errors in every module of a library, given as a name and a source each,
/// read whole and checked whole.
pub fn check_library(modules: &[(&str, &str)]) -> Vec<diag::Error> {
    target_hooks::ensure_registered();
    in_order(check::check_library(&check::Library::new(modules)))
}

/// Boundary 1 producer (`smith-syntax`): lexes and parses a Smith source file
/// and encodes the resulting AST (`parser::File`) into binary boundary bytes.
pub fn parse_ast_bytes(source: &[u8]) -> Result<Vec<u8>, Vec<diag::Error>> {
    let library = check::Library::standard();
    let tokens = lexer::lex(source).map_err(in_order)?;
    let file = parser::parse_with_groups(&tokens, &|p, n| library.is_module_group(p, n))
        .map_err(in_order)?;
    Ok(ast_codec::encode_file_bytes(&file))
}

/// Boundary 1 consumer / Boundary 2 producer (`smith-check`): decodes binary
/// AST bytes, checks and lowers the program, and encodes the resulting
/// `scalar::Program` into binary boundary bytes.
pub fn check_ast_bytes(source: &[u8], ast_bytes: &[u8]) -> Result<Vec<u8>, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let mut file = ast_codec::decode_file_bytes(ast_bytes).ok_or_else(|| {
        vec![diag::Error::new(
            diag::Pos { line: 1, col: 1 },
            "malformed binary AST boundary payload",
        )]
    })?;
    with_function_args(&mut file, source);
    let library = check::Library::standard();
    let checked = check::check(file, &library).map_err(in_order)?;
    Ok(scalar_codec::encode_program_bytes(&checked.program))
}

/// Boundary 2 middle stage (`smith-scalar`): decodes binary `scalar::Program`
/// bytes, runs the scalar optimization pipeline, and re-encodes the optimized
/// program into binary boundary bytes.
pub fn optimize_scalar_bytes(program_bytes: &[u8]) -> Option<Vec<u8>> {
    let program = scalar_codec::decode_program_bytes(program_bytes)?;
    let optimized = scalar::passes(&program);
    Some(scalar_codec::encode_program_bytes(&optimized))
}

/// Boundary 2 consumer (`smith-target`): decodes binary `scalar::Program`
/// bytes and emits the target executable or module.
pub fn emit_scalar_bytes(program_bytes: &[u8], target: Target) -> Option<Vec<u8>> {
    let program = scalar_codec::decode_program_bytes(program_bytes)?;
    Some(target.emit(&program))
}

/// Compiles a component program through both binary stage boundaries
/// (`ast_codec` between `smith-syntax` and `smith-check`, and `scalar_codec`
/// around `smith-scalar` optimization before `smith-target` emission).
pub fn compile_component_via_boundaries(
    source: &[u8],
) -> Result<target::wasm_component::CompiledComponent, Vec<diag::Error>> {
    target_hooks::ensure_registered();
    let ast_bytes = parse_ast_bytes(source)?;
    let mut file = ast_codec::decode_file_bytes(&ast_bytes).ok_or_else(|| {
        vec![diag::Error::new(
            diag::Pos { line: 1, col: 1 },
            "malformed binary AST boundary payload",
        )]
    })?;
    with_function_args(&mut file, source);
    let library = check::Library::standard();
    let checked = check::check_component(file, &library).map_err(in_order)?;
    let raw_scalar = scalar_codec::encode_program_bytes(&checked.program);
    let decoded_raw = scalar_codec::decode_program_bytes(&raw_scalar).ok_or_else(|| {
        vec![diag::Error::new(
            diag::Pos { line: 1, col: 1 },
            "malformed binary scalar IR boundary payload",
        )]
    })?;
    let mut spec = checked
        .component
        .map(target_hooks::to_target_component_spec)
        .unwrap_or_else(|| target::wasm_component::default_spec(&decoded_raw));
    let mut timings = Timings::new();
    let optimized = optimize_component_program(decoded_raw, &mut spec, &mut timings);
    let opt_scalar = scalar_codec::encode_program_bytes(&optimized);
    let decoded_opt = scalar_codec::decode_program_bytes(&opt_scalar).ok_or_else(|| {
        vec![diag::Error::new(
            diag::Pos { line: 1, col: 1 },
            "malformed optimized binary scalar IR boundary payload",
        )]
    })?;
    Ok(target::wasm_component::emit_with_spec(&decoded_opt, &spec))
}
