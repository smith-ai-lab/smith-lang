# The Smith compiler

Smith's compiler is an optimizing compiler built around `for` expressions. Its optimizations are fixed rules keyed on shape and structure, with no search and no heuristics that vary between builds, so performance is predictable and builds stay fast. It emits machine code and GPU shaders itself, with no LLVM.

## Pipeline and IR

- [structure.md](structure.md): the compiler's stages, keeping nothing of an older Smith, errors and warnings, and commands that report.
- [boundaries.md](boundaries.md): the four compiler crates, the thin CLI driver, and the binary codec schemas at each stage boundary.
- [for.md](for.md): how `for` expressions, element-wise operators, reductions, and `@` lower through the kernel form.
- [scalar-form.md](scalar-form.md): the typed SSA scalar IR shared by all targets, floats, vectors, `Secret`, and the evaluator.
- [scalar-passes.md](scalar-passes.md): the fixed list of optimization and transformation passes over the scalar form.
- [scalar-lowering.md](scalar-lowering.md): how the scalar form is lowered to machine code, register allocation, and calling conventions.
- [lowering.md](lowering.md): how automatic traits, generics, lambdas, function values, `if`, `match`, `loop`, `Iterate`, and `try` are lowered.
- [collections.md](collections.md): how `str`, `List`, `Slice`, and `Map` are held in the scalar form.
- [representation.md](representation.md): the forms a program goes through and how whole numbers are kept.
- [hashing.md](hashing.md): how definitions and builds are hashed.

## Runtime, memory, and effects

- [runtime.md](runtime.md): runtime routines written once in the scalar form (Ryu float formatting, `exp`, `ln`, `sin`, `cos`, byte copy).
- [memory.md](memory.md): runtime memory stacks, owned memory, function return memory, loop round release, and arenas.
- [effects.md](effects.md): how effects, handlers, state passing, suspending functions, and target-provided operations are compiled.
- [memory-of-tasks.md](memory-of-tasks.md): task frames, per-task stacks, and the memory pool.
- [modules.md](modules.md): how the standard library, the prelude, and project modules are stored and loaded.
- [start.md](start.md): how command-line arguments reach `main` and how its return value becomes the exit status.

## Targets and platform

- [backends.md](backends.md): native, WebAssembly, freestanding, and GPU targets, required chip instructions, and the WebAssembly host.
- [standing-alone.md](standing-alone.md): what an executable depends on and why Smith stands alone.
- [platform-layer.md](platform-layer.md): compiler-owned OS runtime shims for windowing and native surfaces.
- [fast-builds.md](fast-builds.md): why builds stay fast.

## Testing, speed, and shipping

- [testing.md](testing.md): test groups, step counting, generated code, and library standards.
- [speed.md](speed.md): performance targets and benchmarks against C.
- [timings.md](timings.md): recording and checking build and run timings.
- [executable-map.md](executable-map.md): `smith map` and the layout of a built executable.
- [releases.md](releases.md): how releases are built and published.
- [mirror.md](mirror.md): how the repository and releases are mirrored.
- [bootstrap.md](bootstrap.md): the Rust bootstrap compiler, `arith`, the port to Smith, and where each feature's code lives.
