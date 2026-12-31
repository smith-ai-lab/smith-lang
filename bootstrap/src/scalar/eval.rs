//! Runs a program in the scalar form, in-process. What it gives is what the
//! program does.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};

use super::vector::{
    lane_of, lane_type, vector_binary, vector_choose, vector_compare, vector_first_set,
    vector_float_binary, vector_float_compare, vector_float_fused, vector_splat, vector_sum,
    with_lane,
};
use super::{
    Binary, Bits, Compare, Constant, End, FloatBinary, FloatBits, FloatCompare, Fused, Jump, Lane,
    Op, Program, Rounding, Stream, System, Type, Value,
};

/// What a program did: what it wrote to standard output, and the status it
/// ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: Vec<u8>,
    pub status: i32,
}

/// What the system gives a program that takes the words it was started with.
#[derive(Clone, Copy)]
enum Given<'a> {
    /// The program's name and then its words, as bytes, which the system lays
    /// out as Linux and macOS do.
    Words(&'a [Vec<u8>]),
    /// A command line, as the units of 16 bits that Windows gives.
    Line(&'a [u16]),
}

/// Where the program's texts start, so that no text is at the address that
/// holds nothing.
const BASE: usize = 0x1000;

/// What a value holds.
#[derive(Clone, Copy, Debug)]
enum Word {
    Int(u64),
    Address(usize),
    /// The bits of a vector, lane 0 in the lowest.
    Vector(u128),
}

struct Machine<'a> {
    program: &'a Program,
    /// The program's texts one after another, which is memory from `BASE`.
    memory: Vec<u8>,
    /// Where each text starts, as an address.
    starts: Vec<usize>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// What standard input holds, and how much of it has been read.
    stdin: Vec<u8>,
    read: usize,
    /// How many bytes the system will still give.
    left: usize,
    /// How many bytes each request to the system for memory has asked for.
    requests: Vec<usize>,
    /// The place of the handler's `take`, when the program has it, and how many
    /// bytes each call of it asked for.
    taking: Option<usize>,
    /// The place of the pool's `take_sized`, when the program has it, for
    /// owned-value allocations made outside `<stack_take>`.
    taking_pool: Option<usize>,
    taken: Vec<usize>,
    /// Current and peak live system bytes (`Allocate` minus `Deallocate`).
    live_bytes: usize,
    peak_bytes: usize,
    /// The place of the runtime's copy, when the program has it, and how many
    /// bytes each call of it moved.
    copying: Option<usize>,
    copied: Vec<usize>,
    /// How many blocks the program may still enter.
    blocks: u64,
    /// When true, running out of `blocks` or `left` ends cleanly with
    /// `budget_exceeded` instead of panicking, for compile-time evaluation.
    soft_limit: bool,
    budget_exceeded: bool,
    /// Address of the 16-byte static GPU runtime state cell `[cpu_depth, ctx_ptr]`.
    gpu_state: Option<usize>,
    /// How many calls are open.
    depth: usize,
    /// What says whether a wait is over at once, and each wait so far.
    ready: Option<&'a mut (dyn FnMut(u64, u64) -> bool + 'a)>,
    waited: Vec<Waited>,
    /// Whether a read or a write inside a frame that was freed is a failure. The
    /// evaluator never gives a frame's memory to another, so what a freed frame
    /// holds is what it held, and a program that reads it after it was freed
    /// would pass by luck without this.
    poison: bool,
    /// The failure a task ended by, when it did: the program ends when nothing
    /// polling the task catches it.
    failed: Option<u64>,
    /// Whether a landing is running, which a failure inside it ends the program.
    in_landing: bool,
    /// Whether the frame that goes on is entering the landing of its call.
    entering_landing: bool,
    /// How many bytes each frame that was made has, by its address, and the frames
    /// that were freed, by their address and where they end.
    frames: HashMap<usize, usize>,
    freed: BTreeMap<usize, usize>,
}

thread_local! {
    static POISON: Cell<bool> = const { Cell::new(false) };
}

/// Runs the program as `run_counting` does, and fails with a panic that says so
/// when it reads or writes the memory of a frame of a task after the frame was
/// freed. The system gives `limit` bytes in all, and a request for more fails
/// the task that makes it.
pub fn run_poisoning_freed_frames(program: &Program, limit: usize) -> (Outcome, Vec<usize>) {
    POISON.with(|p| p.set(true));
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_counting(program, limit)
    }));
    POISON.with(|p| p.set(false));
    match run {
        Ok(done) => done,
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// A wait a program made: its kind and handle, and whether what it waited for
/// was there at once, so that the task went on, or it was not, so that the
/// task was suspended and resumed once it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waited {
    pub kind: u64,
    pub handle: u64,
    pub ready: bool,
}

/// The program ends, with the status.
struct Ended(u8);

/// How many blocks a program may enter before it is taken to never end. A
/// program that has not ended by then has not ended in a time any test can
/// give it, so the evaluator stops it with a panic that says so.
const BLOCKS: u64 = 3_000_000;

/// How many calls may be open at once before the program is taken to never
/// end, as a call that never returns takes the memory of the evaluator, which
/// keeps the open calls in a list. A call is a block or two, so a program that
/// goes this deep and does no more than call has entered `BLOCKS` blocks long
/// before.
const DEPTH: usize = 10_000_000;

/// Runs the program, with standard output going to memory, where no write
/// is refused, and no request for memory is either.
pub fn run(program: &Program) -> Outcome {
    run_with_limit(program, usize::MAX)
}

/// Runs the program as `run` does, except that the system gives no more
/// than `limit` bytes in all, and a request for more ends the program with
/// status 1.
pub fn run_with_limit(program: &Program, limit: usize) -> Outcome {
    run_counting(program, limit).0
}

/// Runs the program as `run_with_limit` does, and also gives how many bytes
/// each request to the system for memory asked for, in order.
pub fn run_counting(program: &Program, limit: usize) -> (Outcome, Vec<usize>) {
    let (outcome, _, requests, _, _, _) = start(program, limit, Given::Words(&[]));
    (outcome, requests)
}

/// Runs the program as `run_counting` does, and gives the peak number of live
/// bytes held from the system (`Allocate` minus `Deallocate`).
pub fn run_peak_memory(program: &Program, limit: usize) -> (Outcome, usize) {
    let (outcome, _, _, _, _, peak) = start(program, limit, Given::Words(&[]));
    (outcome, peak)
}

/// Runs the program as `run_counting` does, and gives how many bytes each call
/// of the handler's `take` asked for, in order, as the program asked, before
/// they are rounded and taken from a piece. A program that has no handler asks
/// for none.
pub fn run_taking(program: &Program, limit: usize) -> (Outcome, Vec<usize>) {
    let (outcome, _, _, taken, _, _) = start(program, limit, Given::Words(&[]));
    (outcome, taken)
}

/// Runs the program as `run_counting` does, and gives how many bytes each call
/// of the runtime's copy moved, in order, which is what a list that grows moves
/// into its new memory.
pub fn run_copying(program: &Program, limit: usize) -> (Outcome, Vec<usize>, Vec<usize>) {
    let (outcome, _, requests, _, copied, _) = start(program, limit, Given::Words(&[]));
    (outcome, requests, copied)
}

/// Runs the program as `run` does, and also gives how many instructions ran,
/// counting the end of each block entered as one.
pub fn run_measured(program: &Program) -> (Outcome, u64) {
    let before = crate::work::steps();
    let (outcome, ..) = start(program, usize::MAX, Given::Words(&[]));
    (outcome, crate::work::steps() - before)
}

/// Runs the program as `run` does, with the bytes as what standard input holds.
pub fn run_with_input(program: &Program, input: &[u8]) -> Outcome {
    start_with(program, usize::MAX, Given::Words(&[]), input).0
}

/// Runs a program that takes the words it was started with, as Linux and
/// macOS give them: its name, which is not one of them, and then the words.
pub fn run_with_words(program: &Program, words: &[Vec<u8>]) -> Outcome {
    run_with_words_and_errors(program, words).0
}

/// Runs a program as `run_with_words` does, and also gives what it wrote to
/// standard error.
pub fn run_with_words_and_errors(program: &Program, words: &[Vec<u8>]) -> (Outcome, Vec<u8>) {
    let (outcome, errors, _, _, _, _) = start(program, usize::MAX, Given::Words(words));
    (outcome, errors)
}

/// Runs a program that takes the words it was started with, as Windows gives
/// them: one command line, whose first word is the program's name.
pub fn run_with_command_line(program: &Program, line: &[u16]) -> Outcome {
    run_with_command_line_and_errors(program, line).0
}

/// Runs a program as `run_with_command_line` does, and also gives what it
/// wrote to standard error.
pub fn run_with_command_line_and_errors(program: &Program, line: &[u16]) -> (Outcome, Vec<u8>) {
    let (outcome, errors, _, _, _, _) = start(program, usize::MAX, Given::Line(line));
    (outcome, errors)
}

/// What a run gave: the outcome, what was written to standard error, each
/// request for memory, each call of `take`, each call of the runtime's copy,
/// and the peak live system bytes.
type Run = (Outcome, Vec<u8>, Vec<usize>, Vec<usize>, Vec<usize>, usize);

fn start(program: &Program, limit: usize, given: Given) -> Run {
    start_with(program, limit, given, &[])
}

fn start_with(program: &Program, limit: usize, given: Given, input: &[u8]) -> Run {
    let (mut memory, starts) = loaded(program);
    let args = if program.takes_arguments() {
        arguments(&mut memory, given)
    } else {
        Vec::new()
    };
    let mut machine = Machine {
        program,
        memory,
        starts,
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdin: input.to_vec(),
        read: 0,
        left: limit,
        requests: Vec::new(),
        taking: (program.functions.iter())
            .position(|f| f.name == "<stack_take>" || *f == super::handler::take()),
        taking_pool: (program.functions.iter()).position(|f| f.name == "<pool_take>"),
        taken: Vec::new(),
        live_bytes: 0,
        peak_bytes: 0,
        copying: (program.functions.iter()).position(|f| *f == super::runtime::copy()),
        copied: Vec::new(),
        blocks: BLOCKS,
        soft_limit: false,
        budget_exceeded: false,
        gpu_state: None,
        depth: 0,
        ready: None,
        waited: Vec::new(),
        poison: POISON.with(Cell::get),
        failed: None,
        in_landing: false,
        entering_landing: false,
        frames: HashMap::new(),
        freed: BTreeMap::new(),
    };
    let status = match machine.call(program.main, args) {
        Ok(_) => 0,
        Err(Ended(status)) => i32::from(status),
    };
    (
        Outcome {
            stdout: machine.stdout,
            status,
        },
        machine.stderr,
        machine.requests,
        machine.taken,
        machine.copied,
        machine.peak_bytes,
    )
}

/// Puts what the system gives in memory after the program's texts, and gives
/// the values `main` starts with.
fn arguments(memory: &mut Vec<u8>, given: Given) -> Vec<Word> {
    match given {
        Given::Words(words) => {
            // The program's name comes first, then the words, each ending
            // with a byte 0, and then the addresses of them, and a last that
            // holds nothing.
            let mut places = Vec::new();
            for text in std::iter::once(&b"program"[..]).chain(words.iter().map(Vec::as_slice)) {
                places.push(BASE + memory.len());
                memory.extend_from_slice(text);
                memory.push(0);
            }
            memory.resize(memory.len().next_multiple_of(8), 0);
            let table = BASE + memory.len();
            for place in places.iter().chain(std::iter::once(&0)) {
                memory.extend_from_slice(&(*place as u64).to_le_bytes());
            }
            vec![
                Word::Int(places.len() as u64),
                Word::Address(table),
                Word::Address(0),
            ]
        }
        Given::Line(line) => {
            memory.resize(memory.len().next_multiple_of(2), 0);
            let at = BASE + memory.len();
            for unit in line.iter().chain(std::iter::once(&0)) {
                memory.extend_from_slice(&unit.to_le_bytes());
            }
            vec![Word::Int(u64::MAX), Word::Address(0), Word::Address(at)]
        }
    }
}

/// Runs one function of the program on integers, and gives the integers it
/// returns, each as its bits in the size of its type. A function that takes
/// or gives an address cannot be run so.
pub fn call(program: &Program, function: usize, args: &[u64]) -> Vec<u64> {
    let mut machine = Machine {
        program,
        memory: Vec::new(),
        starts: Vec::new(),
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdin: Vec::new(),
        read: 0,
        left: usize::MAX,
        requests: Vec::new(),
        taking: None,
        taking_pool: None,
        taken: Vec::new(),
        live_bytes: 0,
        peak_bytes: 0,
        copying: None,
        copied: Vec::new(),
        blocks: BLOCKS,
        soft_limit: false,
        budget_exceeded: false,
        gpu_state: None,
        depth: 0,
        ready: None,
        waited: Vec::new(),
        poison: POISON.with(Cell::get),
        failed: None,
        in_landing: false,
        entering_landing: false,
        frames: HashMap::new(),
        freed: BTreeMap::new(),
    };
    let words = args.iter().map(|n| Word::Int(*n)).collect();
    integers(machine.call(function, words).ok().expect("memory"))
}

/// A scalar a function gave, as `work_out` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    Int(u64),
    /// An address of the memory the run left.
    Address(usize),
    Vector(u128),
}

/// What a function that takes nothing gave, run from the start of a program
/// that holds its texts, and the memory the run left, which `bytes` reads.
pub struct Worked {
    pub scalars: Vec<Scalar>,
    memory: Vec<u8>,
}

impl Worked {
    /// The `count` bytes at `at`, or `None` where the run left no memory.
    pub fn bytes(&self, at: usize, count: usize) -> Option<&[u8]> {
        let from = at.checked_sub(BASE)?;
        self.memory.get(from..from.checked_add(count)?)
    }
}

/// Result of compile-time evaluation with a bounded block and memory budget.
pub enum ComptimeOutcome {
    Ok(Worked),
    BudgetExceeded,
    Ended,
}

/// Runs the function of the program that takes nothing, as a value at the top
/// level is worked out when the program is built, and gives what it gave, or
/// `None` when it ended the run.
pub fn work_out(program: &Program, function: usize) -> Option<Worked> {
    match work_out_with(program, function, BLOCKS, usize::MAX, false) {
        ComptimeOutcome::Ok(worked) => Some(worked),
        ComptimeOutcome::BudgetExceeded | ComptimeOutcome::Ended => None,
    }
}

/// Runs the 0-argument function with a bounded block and memory budget,
/// returning `BudgetExceeded` cleanly instead of panicking if either budget
/// is exhausted.
pub fn work_out_limited(
    program: &Program,
    function: usize,
    blocks: u64,
    memory_limit: usize,
) -> ComptimeOutcome {
    work_out_with(program, function, blocks, memory_limit, true)
}

fn work_out_with(
    program: &Program,
    function: usize,
    blocks: u64,
    memory_limit: usize,
    soft_limit: bool,
) -> ComptimeOutcome {
    let (memory, starts) = loaded(program);
    let mut machine = Machine {
        program,
        memory,
        starts,
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdin: Vec::new(),
        read: 0,
        left: memory_limit,
        requests: Vec::new(),
        taking: None,
        taking_pool: None,
        taken: Vec::new(),
        live_bytes: 0,
        peak_bytes: 0,
        copying: None,
        copied: Vec::new(),
        blocks,
        soft_limit,
        budget_exceeded: false,
        gpu_state: None,
        depth: 0,
        ready: None,
        waited: Vec::new(),
        poison: false,
        failed: None,
        in_landing: false,
        entering_landing: false,
        frames: HashMap::new(),
        freed: BTreeMap::new(),
    };
    let words = match machine.call(function, Vec::new()) {
        Ok(words) => words,
        Err(_) if machine.budget_exceeded => return ComptimeOutcome::BudgetExceeded,
        Err(_) => return ComptimeOutcome::Ended,
    };
    let scalars = words
        .into_iter()
        .map(|w| match w {
            Word::Int(n) => Scalar::Int(n),
            Word::Address(a) => Scalar::Address(a),
            Word::Vector(v) => Scalar::Vector(v),
        })
        .collect();
    ComptimeOutcome::Ok(Worked {
        scalars,
        memory: machine.memory,
    })
}

/// The memory a run starts with, which holds the program's data, one datum
/// after another from `BASE`, and where each datum starts.
fn loaded(program: &Program) -> (Vec<u8>, Vec<usize>) {
    let mut starts = Vec::new();
    let mut end = BASE;
    for d in &program.data {
        starts.push(end);
        end += d.bytes.len();
    }
    let at: Vec<u64> = starts.iter().map(|&s| s as u64).collect();
    (program.placed(&at).concat(), starts)
}

fn integers(words: Vec<Word>) -> Vec<u64> {
    words
        .into_iter()
        .map(|w| match w {
            Word::Int(n) => n,
            Word::Address(_) => panic!("a function that gives an address"),
            Word::Vector(_) => panic!("a function that gives a vector"),
        })
        .collect()
}

/// A machine with no texts and no input, for a function that is run alone.
fn alone<'a>(
    program: &'a Program,
    ready: &'a mut (dyn FnMut(u64, u64) -> bool + 'a),
) -> Machine<'a> {
    Machine {
        program,
        memory: Vec::new(),
        starts: Vec::new(),
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdin: Vec::new(),
        read: 0,
        left: usize::MAX,
        requests: Vec::new(),
        taking: None,
        taking_pool: None,
        taken: Vec::new(),
        live_bytes: 0,
        peak_bytes: 0,
        copying: None,
        copied: Vec::new(),
        blocks: BLOCKS,
        soft_limit: false,
        budget_exceeded: false,
        gpu_state: None,
        depth: 0,
        ready: Some(ready),
        waited: Vec::new(),
        poison: false,
        failed: None,
        in_landing: false,
        entering_landing: false,
        frames: HashMap::new(),
        freed: BTreeMap::new(),
    }
}

/// Runs one function on integers as `call` does, where each wait it makes is
/// answered by `ready`, which is given its kind and handle, and gives the
/// integers it returns and each wait in order.
pub fn call_waiting(
    program: &Program,
    function: usize,
    args: &[u64],
    ready: &mut dyn FnMut(u64, u64) -> bool,
) -> (Vec<u64>, Vec<Waited>) {
    let mut machine = alone(program, ready);
    let words = args.iter().map(|n| Word::Int(*n)).collect();
    let given = machine.call(function, words).ok().expect("memory");
    (integers(given), machine.waited)
}

/// Runs a function that `suspend` made a state machine, as a scheduler of one
/// task does: it makes a frame of the task's bytes, starts the task with
/// `args`, and polls it through `poll_any`, which finds the poll from the
/// frame, until it is done. Each time it is not, it asks `ready` whether the
/// wait it gives is over, as `call_waiting` does of the same function before it
/// was split, and polls again. It gives what the function returns, which is in
/// the frame once the task is done, each wait in order, and how many times the
/// poll said the task was waiting.
pub fn poll_to_end(
    program: &Program,
    poll_any: usize,
    task: &super::Task,
    args: &[u64],
    ready: &mut dyn FnMut(u64, u64) -> bool,
) -> (Vec<u64>, Vec<Waited>, usize) {
    poll_through(
        program,
        poll_any,
        task,
        args,
        &mut Vec::new(),
        &mut |_| {},
        ready,
    )
}

/// `poll_to_end` for a program whose polls take the state of a scheduler and give
/// it back: `state` is given to the first poll and holds what the last gave,
/// and `between` is run with it after each poll that says the task waits, where
/// the scheduler may change it before the next poll is given it.
pub fn poll_through(
    program: &Program,
    poll_any: usize,
    task: &super::Task,
    args: &[u64],
    state: &mut Vec<u64>,
    between: &mut dyn FnMut(&mut Vec<u64>),
    ready: &mut dyn FnMut(u64, u64) -> bool,
) -> (Vec<u64>, Vec<Waited>, usize) {
    poll_cancelling(program, poll_any, task, args, state, between, ready, None)
}

/// `poll_through` for a task that is asked to end after `cancel_after` of its
/// waits, which is before its first poll when it is 0, and never when it is
/// none: the bit that says so is set in the header of its frame, as a scheduler
/// sets it, and each poll after goes on from where the task waits.
#[allow(clippy::too_many_arguments)]
pub fn poll_cancelling(
    program: &Program,
    poll_any: usize,
    task: &super::Task,
    args: &[u64],
    state: &mut Vec<u64>,
    between: &mut dyn FnMut(&mut Vec<u64>),
    ready: &mut dyn FnMut(u64, u64) -> bool,
    cancel_after: Option<usize>,
) -> (Vec<u64>, Vec<Waited>, usize) {
    let mut machine = alone(program, ready);
    machine.memory.resize(16, 0);
    let frame = BASE + machine.memory.len();
    machine
        .memory
        .resize(machine.memory.len() + task.bytes as usize, 0);
    // A frame that held the last task's values is not what a new task starts
    // with: the start gives the frame what it needs.
    machine.memory[16..].fill(0xA5);
    let mut words = vec![Word::Address(frame)];
    words.extend(args.iter().map(|n| Word::Int(*n)));
    machine.call(task.start, words).ok().expect("memory");
    let mut waiting = 0;
    let ask = |machine: &mut Machine| {
        let at = frame - BASE + super::suspend::CANCEL_AT as usize;
        machine.memory[at..at + 8].copy_from_slice(&super::suspend::CANCEL.to_le_bytes());
    };
    if cancel_after == Some(0) {
        ask(&mut machine);
    }
    loop {
        let mut words = vec![Word::Address(frame)];
        words.extend(state.iter().map(|n| Word::Int(*n)));
        let given = machine.call(poll_any, words).ok().expect("memory");
        let mut given = integers(given);
        let rest = given.split_off(state.len());
        *state = given;
        let mut rest = rest.into_iter();
        let status = rest.next().expect("a status");
        let (kind, handle) = (rest.next().expect("a kind"), rest.next().expect("a handle"));
        if status == 0 {
            let results = (task.result_at.iter().zip(&task.results))
                .map(|(at, ty)| {
                    let from = frame - BASE + *at as usize;
                    let mut bytes = [0u8; 8];
                    bytes[..ty.bytes() as usize]
                        .copy_from_slice(&machine.memory[from..from + ty.bytes() as usize]);
                    u64::from_le_bytes(bytes)
                })
                .collect();
            return (results, machine.waited, waiting);
        }
        waiting += 1;
        machine.wait(kind, handle);
        between(state);
        if cancel_after == Some(waiting) {
            ask(&mut machine);
        }
    }
}

/// Polls the frame of a task that `suspend` made a state machine, each wait
/// answered by `ready`, until it is done or ends by a failure, and gives the
/// failure it ended by, if it did, and each wait.
pub fn poll_failing(
    program: &Program,
    poll_any: usize,
    task: &super::Task,
    args: &[u64],
    state: &mut Vec<u64>,
    ready: &mut dyn FnMut(u64, u64) -> bool,
) -> (Option<u64>, Vec<Waited>) {
    let mut machine = alone(program, ready);
    machine.memory.resize(16, 0);
    let frame = BASE + machine.memory.len();
    machine
        .memory
        .resize(machine.memory.len() + task.bytes as usize, 0);
    machine.memory[16..].fill(0xA5);
    let mut words = vec![Word::Address(frame)];
    words.extend(args.iter().map(|n| Word::Int(*n)));
    machine.call(task.start, words).ok().expect("memory");
    loop {
        let mut words = vec![Word::Address(frame)];
        words.extend(state.iter().map(|n| Word::Int(*n)));
        let given = machine.call(poll_any, words).ok().expect("memory");
        let mut given = integers(given);
        let rest = given.split_off(state.len());
        let mut rest = rest.into_iter();
        let status = rest.next().expect("a status");
        let (kind, handle) = (rest.next().expect("a kind"), rest.next().expect("a handle"));
        match status {
            0 => return (None, machine.waited),
            2 => return (Some(handle), machine.waited),
            _ => machine.wait(kind, handle),
        }
        *state = given;
    }
}

/// The bits of an integer of the size, in a word.
pub(super) fn mask(bits: Bits) -> u64 {
    match bits {
        Bits::B64 => u64::MAX,
        _ => (1u64 << bits.count()) - 1,
    }
}

/// The number the bits stand for as a signed integer of the size.
fn signed(n: u64, bits: Bits) -> i128 {
    let up = 64 - bits.count();
    (((n << up) as i64) >> up) as i128
}

/// Whether `op` is a division or a remainder that is not given what it may be
/// given: a divisor of zero, or, for the signed ones, the least number of the
/// size divided by -1, whose quotient the size cannot hold. A processor faults
/// or gives a number that depends on which it is, so the form does not say
/// what such an instruction does.
pub(super) fn divides_wrongly(op: Binary, bits: Bits, x: u64, y: u64) -> bool {
    match op {
        Binary::DivU | Binary::RemU => y == 0,
        Binary::DivS | Binary::RemS => {
            y == 0 || (signed(y, bits) == -1 && signed(x, bits) == -(1i128 << (bits.count() - 1)))
        }
        _ => false,
    }
}

/// What `op` gives for two integers of the size, as bits of that size. The
/// evaluator and the pass that folds constants both work it out here.
pub(super) fn binary(op: Binary, bits: Bits, x: u64, y: u64) -> u64 {
    let size = bits.count();
    let n = match op {
        Binary::Add => x.wrapping_add(y),
        Binary::Sub => x.wrapping_sub(y),
        Binary::Mul => x.wrapping_mul(y),
        Binary::MulHighU => ((x as u128 * y as u128) >> size) as u64,
        Binary::MulHighS => ((signed(x, bits) * signed(y, bits)) >> size) as u64,
        Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS => {
            assert!(
                !divides_wrongly(op, bits, x, y),
                "{op:?} of {x} and {y} at {size} bits is given a divisor that it may not be"
            );
            match op {
                Binary::DivU => x / y,
                Binary::RemU => x % y,
                Binary::DivS => (signed(x, bits) / signed(y, bits)) as u64,
                _ => (signed(x, bits) % signed(y, bits)) as u64,
            }
        }
        Binary::And => x & y,
        Binary::Xor => x ^ y,
        Binary::Or => x | y,
        Binary::ShiftLeft => x << (y & 63),
        Binary::ShiftRightU => x >> (y & 63),
        Binary::ShiftRightS => (signed(x, bits) as i64 >> (y & 63)) as u64,
    };
    n & mask(bits)
}

/// 1 if the two integers of the size are as `op` asks, and 0 if not.
/// Whether the number `op` gives of `x` and `y`, read as signed or as unsigned
/// numbers of `bits` bits, does not fit them. This is what the checked
/// functions are, so every target is held to it.
pub(super) fn overflows(op: Binary, signed: bool, bits: Bits, x: u64, y: u64) -> bool {
    let n = bits.count();
    let (least, greatest): (i128, i128) = if signed {
        (-(1i128 << (n - 1)), (1i128 << (n - 1)) - 1)
    } else {
        (0, (1i128 << n) - 1)
    };
    let value = |v: u64| -> i128 {
        if signed {
            i128::from(widen(true, bits, Bits::B64, v) as i64)
        } else {
            i128::from(v & mask(bits))
        }
    };
    let (a, b) = (value(x), value(y));
    let exact = match op {
        Binary::Add => a.checked_add(b),
        Binary::Sub => a.checked_sub(b),
        Binary::Mul => a.checked_mul(b),
        _ => panic!("an operation that is not an addition, a subtraction, or a product"),
    };
    // A product that does not fit 127 bits does not fit 64.
    exact.is_none_or(|e| e < least || e > greatest)
}

pub(super) fn compare(op: Compare, bits: Bits, x: u64, y: u64) -> u64 {
    (match op {
        Compare::Equal => x == y,
        Compare::LessU => x < y,
        Compare::LessS => signed(x, bits) < signed(y, bits),
    }) as u64
}

/// The integer of `from` bits widened to `to` bits, read as signed or not.
pub(super) fn widen(read_signed: bool, from: Bits, to: Bits, n: u64) -> u64 {
    let n = if read_signed {
        signed(n, from) as u64
    } else {
        n
    };
    n & mask(to)
}

/// The low bits of the integer, as many as `to` has.
pub(super) fn narrow(to: Bits, n: u64) -> u64 {
    n & mask(to)
}

/// How many bits an integer type has.
pub(super) fn bits_of(ty: Type) -> Bits {
    match ty {
        Type::Int(bits) => bits,
        Type::Float(_) => panic!("a float where an integer is needed"),
        Type::Vector(_) => panic!("a vector where an integer is needed"),
        Type::Address => panic!("an address where an integer is needed"),
    }
}

/// How many bits a float type has.
pub(super) fn float_bits_of(ty: Type) -> FloatBits {
    match ty {
        Type::Float(bits) => bits,
        _ => panic!("what is not a float where a float is needed"),
    }
}

/// The one float that is not a number which every result that is not a number
/// is: positive, quiet, with no payload. The sign and the payload of such a
/// result are the chip's, so no result holds more than that.
fn not_a_number(bits: FloatBits) -> u64 {
    match bits {
        FloatBits::F32 => 0x7fc0_0000,
        FloatBits::F64 => 0x7ff8_0000_0000_0000,
    }
}

/// The bits of a float of the size, in a word.
pub(super) fn float_mask(bits: FloatBits) -> u64 {
    match bits {
        FloatBits::F32 => u64::from(u32::MAX),
        FloatBits::F64 => u64::MAX,
    }
}

/// The float the bits stand for, as a number of 64 bits, which holds a float
/// of 32 bits exactly.
fn float_value(bits: FloatBits, n: u64) -> f64 {
    match bits {
        FloatBits::F32 => f64::from(f32::from_bits(n as u32)),
        FloatBits::F64 => f64::from_bits(n),
    }
}

/// The bits of a float of the size that is a result: the one float that is not
/// a number when it is not.
fn float_result_f32(x: f32) -> u64 {
    if x.is_nan() {
        not_a_number(FloatBits::F32)
    } else {
        u64::from(x.to_bits())
    }
}

fn float_result_f64(x: f64) -> u64 {
    if x.is_nan() {
        not_a_number(FloatBits::F64)
    } else {
        x.to_bits()
    }
}

/// The square root of a float of the size, rounded once.
pub(super) fn float_sqrt(bits: FloatBits, x: u64) -> u64 {
    match bits {
        FloatBits::F32 => float_result_f32(f32::from_bits(x as u32).sqrt()),
        FloatBits::F64 => float_result_f64(f64::from_bits(x).sqrt()),
    }
}

/// The float of the size rounded to a whole number the way `mode` says. A
/// float that is not a number is the one float that is not a number.
pub(super) fn float_round(mode: Rounding, bits: FloatBits, x: u64) -> u64 {
    match bits {
        FloatBits::F32 => {
            let a = f32::from_bits(x as u32);
            float_result_f32(match mode {
                Rounding::Floor => a.floor(),
                Rounding::Ceil => a.ceil(),
                Rounding::Trunc => a.trunc(),
                Rounding::Nearest => a.round_ties_even(),
            })
        }
        FloatBits::F64 => {
            let a = f64::from_bits(x);
            float_result_f64(match mode {
                Rounding::Floor => a.floor(),
                Rounding::Ceil => a.ceil(),
                Rounding::Trunc => a.trunc(),
                Rounding::Nearest => a.round_ties_even(),
            })
        }
    }
}

/// What `op` gives for two floats of the size, as the bits of a float of that
/// size.
pub(super) fn float_binary(op: FloatBinary, bits: FloatBits, x: u64, y: u64) -> u64 {
    match bits {
        FloatBits::F32 => {
            let (a, b) = (f32::from_bits(x as u32), f32::from_bits(y as u32));
            float_result_f32(match op {
                FloatBinary::Add => a + b,
                FloatBinary::Sub => a - b,
                FloatBinary::Mul => a * b,
                FloatBinary::Div => a / b,
            })
        }
        FloatBits::F64 => {
            let (a, b) = (f64::from_bits(x), f64::from_bits(y));
            float_result_f64(match op {
                FloatBinary::Add => a + b,
                FloatBinary::Sub => a - b,
                FloatBinary::Mul => a * b,
                FloatBinary::Div => a / b,
            })
        }
    }
}

/// What `op` gives for three floats of the size, worked out exactly and
/// rounded once, as the bits of a float of that size.
pub(super) fn float_fused(op: Fused, bits: FloatBits, x: u64, y: u64, z: u64) -> u64 {
    match bits {
        FloatBits::F32 => {
            let (a, b, c) = (
                f32::from_bits(x as u32),
                f32::from_bits(y as u32),
                f32::from_bits(z as u32),
            );
            float_result_f32(match op {
                Fused::MulAdd => a.mul_add(b, c),
                Fused::MulSub => a.mul_add(b, -c),
                Fused::NegMulAdd => (-a).mul_add(b, c),
            })
        }
        FloatBits::F64 => {
            let (a, b, c) = (f64::from_bits(x), f64::from_bits(y), f64::from_bits(z));
            float_result_f64(match op {
                Fused::MulAdd => a.mul_add(b, c),
                Fused::MulSub => a.mul_add(b, -c),
                Fused::NegMulAdd => (-a).mul_add(b, c),
            })
        }
    }
}

/// The float with its sign bit flipped.
pub(super) fn float_negate(bits: FloatBits, x: u64) -> u64 {
    (x ^ (1 << (bits.count() - 1))) & float_mask(bits)
}

/// 1 if the two floats of the size are as `op` asks, and 0 if not.
pub(super) fn float_compare(op: FloatCompare, bits: FloatBits, x: u64, y: u64) -> u64 {
    let (a, b) = (float_value(bits, x), float_value(bits, y));
    (match op {
        FloatCompare::Equal => a == b,
        FloatCompare::NotEqual => a != b,
        FloatCompare::Less => a < b,
        FloatCompare::LessEqual => a <= b,
        FloatCompare::Greater => a > b,
        FloatCompare::GreaterEqual => a >= b,
    }) as u64
}

/// The float of the size nearest the integer of `from` bits, read as signed or
/// as unsigned.
pub(super) fn float_from_int(read_signed: bool, from: Bits, to: FloatBits, n: u64) -> u64 {
    match (to, read_signed) {
        (FloatBits::F32, true) => u64::from((signed(n, from) as i64 as f32).to_bits()),
        (FloatBits::F32, false) => u64::from((n as f32).to_bits()),
        (FloatBits::F64, true) => (signed(n, from) as i64 as f64).to_bits(),
        (FloatBits::F64, false) => (n as f64).to_bits(),
    }
}

/// The integer of `to` bits the float of the size is cut to, read as signed or
/// as unsigned, as bits: the least or the greatest number that fits when it
/// does not, and 0 when it is not a number.
pub(super) fn int_from_float(read_signed: bool, from: FloatBits, to: Bits, x: u64) -> u64 {
    let f = float_value(from, x);
    if read_signed {
        let size = to.count();
        let least = -(1i128 << (size - 1));
        let greatest = (1i128 << (size - 1)) - 1;
        // The cast gives 0 for a float that is not a number, and saturates.
        ((i128::from(f as i64)).clamp(least, greatest) as u64) & mask(to)
    } else {
        (f as u64).min(mask(to))
    }
}

/// The float of the size `to` that is nearest the float of the size `from`.
pub(super) fn float_resize(from: FloatBits, to: FloatBits, x: u64) -> u64 {
    match (from, to) {
        (FloatBits::F32, FloatBits::F64) => float_result_f64(f64::from(f32::from_bits(x as u32))),
        (FloatBits::F64, FloatBits::F32) => float_result_f32(f64::from_bits(x) as f32),
        _ => x,
    }
}

/// How many bytes a value of the type takes in memory.
fn width(ty: Type) -> usize {
    match ty {
        Type::Float(bits) => bits.count() as usize / 8,
        Type::Int(bits) => bits.count() as usize / 8,
        Type::Vector(_) => 16,
        Type::Address => 8,
    }
}

fn program_name<'p>(program: &'p Program, frame: &Frame) -> &'p str {
    &program.functions[frame.function].name
}

/// Where a failure that is going up goes on: to a frame, or out of the call.
enum Up {
    On(Frame),
    Over(Vec<Word>),
}

/// The landing of the call a frame is at, which is the first jump of the choice
/// on `Unwinding` that follows the call in its block, when there is one.
fn landing_of(program: &Program, frame: &Frame) -> Option<usize> {
    let block = &program.functions[frame.function].blocks[frame.block];
    let call = frame.at.checked_sub(1)?;
    if !matches!(
        block.instructions.get(call)?.op,
        Op::Call { .. }
            | Op::System {
                call: System::Allocate | System::Write(_) | System::Fail,
                ..
            }
    ) {
        return None;
    }
    block.instructions[call..].iter().find(|i| {
        matches!(
            i.op,
            Op::System {
                call: System::Unwinding,
                ..
            }
        )
    })?;
    match &block.end {
        End::Switch { jumps, .. } => jumps.first().map(|j| j.block),
        _ => None,
    }
}

/// A call that is open: where it is in its function, and what its values are.
struct Frame {
    function: usize,
    values: Vec<Option<Word>>,
    /// The block it is in, what the jump that entered it gave, and whether
    /// the block has been entered, which it has when the frame goes on after
    /// a call inside it.
    block: usize,
    args: Vec<Word>,
    /// What the call began with, which a poll that a failure ends gives back.
    entry: Vec<Word>,
    entered: bool,
    /// The place of the instruction to run next in the block.
    at: usize,
    /// The address of each `Frame` of the call that has run, by its value.
    homes: HashMap<usize, usize>,
}

/// Why a frame stopped: it calls a function, or it returns.
enum Stop {
    Call {
        function: usize,
        args: Vec<Word>,
    },
    Return(Vec<Word>),
    /// A landing is over, and the failure goes on up.
    Resume,
}

impl Machine<'_> {
    /// Fails when `size` bytes from `from` are inside a frame that was freed.
    fn check_not_freed(&self, from: usize, size: usize) {
        if let Some((start, end)) = self.freed.range(..from + size).next_back()
            && from < *end
        {
            panic!(
                "a frame was read or written after it was freed: {size} bytes at {from}, in the frame from {start} to {end}"
            );
        }
    }

    /// Runs a call of the function to its end. The calls it makes, and the calls
    /// they make, are open frames in a list and not calls of this function, so
    /// that the depth of the calls is bounded by memory and not by the stack of
    /// the evaluator.
    fn call(&mut self, function: usize, args: Vec<Word>) -> Result<Vec<Word>, Ended> {
        let mut open: Vec<Frame> = Vec::new();
        let mut frame = self.enter(function, args);
        loop {
            let stop = match self.run(&mut frame) {
                Ok(stop) => stop,
                // A task that ended by a failure goes back to the poll that
                // was running it: each frame above the poll that is at a call
                // with a landing runs the landing, and the innermost
                // `<poll any>` that has a caller is given the status 2 and the
                // failure, with nothing else of what it would have given.
                Err(Ended(status)) => {
                    let Some(kind) = self.failed else {
                        return Err(Ended(status));
                    };
                    let program = self.program;
                    let is_poll = |f: &Frame| program.functions[f.function].name == "<poll any>";
                    // A failure inside a landing is a second failure, which ends
                    // the program, as one no poll catches does.
                    if self.in_landing || !(is_poll(&frame) || open.iter().any(is_poll)) {
                        return Err(Ended(status));
                    }
                    // An instruction that failed in the frame, and that the function
                    // owns something across, has a landing, which the frame runs first.
                    if frame.entered && landing_of(program, &frame).is_some() {
                        self.entering_landing = true;
                        self.in_landing = true;
                        continue;
                    }
                    // Otherwise the frame that failed has no landing.
                    let start = if is_poll(&frame) {
                        frame
                    } else {
                        open.pop().expect("a poll is below the frame")
                    };
                    match self.goes_up(start, &mut open, kind, false) {
                        Up::On(next) => {
                            frame = next;
                            continue;
                        }
                        Up::Over(words) => return Ok(words),
                    }
                }
            };
            match stop {
                Stop::Call { function, args } => {
                    let next = self.enter(function, args);
                    open.push(std::mem::replace(&mut frame, next));
                }
                // A landing is over: the frame goes, and the failure goes on up.
                Stop::Resume => {
                    let kind = self.failed.expect("a landing is entered by a failure");
                    self.in_landing = false;
                    // A poll that ran a landing goes on as a poll, and a frame
                    // that ran one is left.
                    let (next, landed) = if program_name(self.program, &frame) == "<poll any>" {
                        (frame, true)
                    } else {
                        (open.pop().expect("a poll is below a landing"), false)
                    };
                    match self.goes_up(next, &mut open, kind, landed) {
                        Up::On(next) => frame = next,
                        Up::Over(words) => return Ok(words),
                    }
                }
                Stop::Return(words) => match open.pop() {
                    None => return Ok(words),
                    Some(mut caller) => {
                        let program = self.program;
                        let call = &program.functions[caller.function].blocks[caller.block]
                            .instructions[caller.at - 1];
                        for (result, word) in call.results.iter().zip(words) {
                            caller.values[result.0] = Some(word);
                        }
                        frame = caller;
                    }
                },
            }
        }
    }

    /// Goes up from `frame`, which a failure is at, to the first frame that has a
    /// landing for the call it is at, which it is given to run, or to the poll,
    /// which it is given the status 2 for. The frame that failed has no landing,
    /// and the frames that are at a call have the landing that follows it.
    fn goes_up(&mut self, mut frame: Frame, open: &mut Vec<Frame>, kind: u64, landed: bool) -> Up {
        let program = self.program;
        let mut landed = landed;
        loop {
            // A frame that is at a call it owns something across ends it first, a
            // poll too, since what a poll has been made of may own.
            if !landed
                && frame.entered
                && let Some(landing) = landing_of(program, &frame)
            {
                // The frame goes on from the call, and the choice on `Unwinding`
                // that follows it takes the jump to the landing, once.
                let _ = landing;
                self.entering_landing = true;
                self.in_landing = true;
                return Up::On(frame);
            }
            landed = false;
            if program.functions[frame.function].name == "<poll any>" {
                self.failed = None;
                self.in_landing = false;
                let results = &program.functions[frame.function].results;
                let mut words: Vec<Word> = results
                    .iter()
                    .map(|ty| match ty {
                        Type::Address => Word::Address(0),
                        Type::Vector(_) => Word::Vector(0),
                        Type::Int(_) | Type::Float(_) => Word::Int(0),
                    })
                    .collect();
                let n = words.len();
                // What the poll was given to pass through, as it was given.
                for (word, given) in words[..n - 3].iter_mut().zip(frame.entry.iter().skip(1)) {
                    *word = *given;
                }
                words[n - 3] = Word::Int(2);
                words[n - 1] = Word::Int(kind);
                let Some(mut caller) = open.pop() else {
                    return Up::Over(words);
                };
                let call = &program.functions[caller.function].blocks[caller.block].instructions
                    [caller.at - 1];
                for (result, word) in call.results.iter().zip(words) {
                    caller.values[result.0] = Some(word);
                }
                return Up::On(caller);
            }
            frame = open.pop().expect("a poll is below the frame");
        }
    }

    /// Notes a wait, and whether it is over, as the one who runs the program
    /// says.
    fn wait(&mut self, kind: u64, handle: u64) {
        let ready = match self.ready.as_mut() {
            Some(ready) => ready(kind, handle),
            None => true,
        };
        self.waited.push(Waited {
            kind,
            handle,
            ready,
        });
    }

    /// A frame for a call of the function that is about to begin.
    fn enter(&mut self, function: usize, args: Vec<Word>) -> Frame {
        self.depth += 1;
        assert!(
            self.depth <= DEPTH,
            "the program never ends: its calls never return"
        );
        Frame {
            function,
            values: vec![None; self.program.functions[function].types.len()],
            block: 0,
            entry: args.clone(),
            args,
            entered: false,
            at: 0,
            homes: HashMap::new(),
        }
    }

    /// Runs the frame until it makes a call or returns.
    fn run(&mut self, frame: &mut Frame) -> Result<Stop, Ended> {
        let program = self.program;
        let current = frame.function;
        let f = &program.functions[current];
        let Frame {
            values,
            block,
            args,
            entered,
            at,
            homes: frame_homes,
            ..
        } = frame;
        loop {
            let b = &f.blocks[*block];
            if !*entered {
                match self.blocks.checked_sub(1) {
                    Some(left) => self.blocks = left,
                    None if self.soft_limit => {
                        self.budget_exceeded = true;
                        return Err(Ended(1));
                    }
                    None => panic!(
                        "the program never ends: it entered more blocks than any test gives it time for"
                    ),
                }
                crate::work::step(b.instructions.len() as u64 + 1);
                for (param, word) in b.params.iter().zip(std::mem::take(args)) {
                    values[param.0] = Some(word);
                }
                *entered = true;
            }
            for (k, instruction) in b.instructions.iter().enumerate().skip(*at) {
                let get = |v: &Value| values[v.0].expect("a value that is defined");
                let given = match &instruction.op {
                    Op::Constant(Constant::Int(n)) => {
                        let bits = bits_of(f.types[instruction.results[0].0]);
                        vec![Word::Int(n & mask(bits))]
                    }
                    Op::Binary { a, b, .. }
                        if f.types[instruction.results[0].0] == Type::Address =>
                    {
                        let (Word::Address(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("a move of what is not an address by a number")
                        };
                        vec![Word::Address(x.wrapping_add(y as usize))]
                    }
                    Op::Binary { op, a, b, .. } => {
                        let bits = bits_of(f.types[instruction.results[0].0]);
                        let (Word::Int(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("arithmetic on what is not an integer")
                        };
                        vec![Word::Int(binary(*op, bits, x, y))]
                    }
                    Op::Constant(Constant::Float(n)) => {
                        let bits = float_bits_of(f.types[instruction.results[0].0]);
                        vec![Word::Int(n & float_mask(bits))]
                    }
                    Op::FloatBinary { op, a, b } => {
                        let bits = float_bits_of(f.types[a.0]);
                        let (Word::Int(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("arithmetic on what is not a float")
                        };
                        vec![Word::Int(float_binary(*op, bits, x, y))]
                    }
                    Op::FloatFused { op, a, b, c } => {
                        let bits = float_bits_of(f.types[a.0]);
                        let (Word::Int(x), Word::Int(y), Word::Int(z)) = (get(a), get(b), get(c))
                        else {
                            panic!("arithmetic on what is not a float")
                        };
                        vec![Word::Int(float_fused(*op, bits, x, y, z))]
                    }
                    Op::FloatNegate(value) => {
                        let bits = float_bits_of(f.types[value.0]);
                        let Word::Int(x) = get(value) else {
                            panic!("a negation of what is not a float")
                        };
                        vec![Word::Int(float_negate(bits, x))]
                    }
                    Op::Swizzle { values, indices } => indices
                        .iter()
                        .map(|&idx| get(&values[usize::from(idx)]))
                        .collect(),
                    Op::FloatSqrt(value) => {
                        let bits = float_bits_of(f.types[value.0]);
                        let Word::Int(x) = get(value) else {
                            panic!("a square root of what is not a float")
                        };
                        vec![Word::Int(float_sqrt(bits, x))]
                    }
                    Op::FloatRound { mode, value } => {
                        let bits = float_bits_of(f.types[value.0]);
                        let Word::Int(x) = get(value) else {
                            panic!("a rounding of what is not a float")
                        };
                        vec![Word::Int(float_round(*mode, bits, x))]
                    }
                    Op::FloatBits(value) | Op::FloatFromBits(value) => {
                        let Word::Int(x) = get(value) else {
                            panic!("the bits of what is not a float")
                        };
                        vec![Word::Int(x)]
                    }
                    Op::FloatCompare { op, a, b } => {
                        let bits = float_bits_of(f.types[a.0]);
                        let (Word::Int(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("a comparison of what is not floats")
                        };
                        vec![Word::Int(float_compare(*op, bits, x, y))]
                    }
                    Op::FloatFromInt {
                        signed: read,
                        value,
                    } => {
                        let from = bits_of(f.types[value.0]);
                        let to = float_bits_of(f.types[instruction.results[0].0]);
                        let Word::Int(n) = get(value) else {
                            panic!("a float made of what is not an integer")
                        };
                        vec![Word::Int(float_from_int(*read, from, to, n))]
                    }
                    Op::IntFromFloat {
                        signed: read,
                        value,
                    } => {
                        let from = float_bits_of(f.types[value.0]);
                        let to = bits_of(f.types[instruction.results[0].0]);
                        let Word::Int(x) = get(value) else {
                            panic!("an integer made of what is not a float")
                        };
                        vec![Word::Int(int_from_float(*read, from, to, x))]
                    }
                    Op::FloatResize(value) => {
                        let from = float_bits_of(f.types[value.0]);
                        let to = float_bits_of(f.types[instruction.results[0].0]);
                        let Word::Int(x) = get(value) else {
                            panic!("a resizing of what is not a float")
                        };
                        vec![Word::Int(float_resize(from, to, x))]
                    }
                    Op::Constant(c @ Constant::Vector(..)) => {
                        vec![Word::Vector(c.vector_bits().expect("a vector"))]
                    }
                    Op::VectorBinary { op, a, b } => {
                        let Lane::Int(bits) = lane_type(f.types[a.0]) else {
                            panic!("arithmetic on lanes that are not integers")
                        };
                        let (Word::Vector(x), Word::Vector(y)) = (get(a), get(b)) else {
                            panic!("arithmetic on what is not a vector")
                        };
                        vec![Word::Vector(vector_binary(*op, bits, x, y))]
                    }
                    Op::VectorFloatBinary { op, a, b } => {
                        let Lane::Float(bits) = lane_type(f.types[a.0]) else {
                            panic!("arithmetic on lanes that are not floats")
                        };
                        let (Word::Vector(x), Word::Vector(y)) = (get(a), get(b)) else {
                            panic!("arithmetic on what is not a vector")
                        };
                        vec![Word::Vector(vector_float_binary(*op, bits, x, y))]
                    }
                    Op::VectorFloatFused { op, a, b, c } => {
                        let Lane::Float(bits) = lane_type(f.types[a.0]) else {
                            panic!("arithmetic on lanes that are not floats")
                        };
                        let (Word::Vector(x), Word::Vector(y), Word::Vector(z)) =
                            (get(a), get(b), get(c))
                        else {
                            panic!("arithmetic on what is not a vector")
                        };
                        vec![Word::Vector(vector_float_fused(*op, bits, x, y, z))]
                    }
                    Op::VectorCompare { op, signed, a, b } => {
                        let Lane::Int(bits) = lane_type(f.types[a.0]) else {
                            panic!("a comparison of lanes that are not integers")
                        };
                        let (Word::Vector(x), Word::Vector(y)) = (get(a), get(b)) else {
                            panic!("a comparison of what is not vectors")
                        };
                        vec![Word::Vector(vector_compare(*op, *signed, bits, x, y))]
                    }
                    Op::VectorFloatCompare { op, a, b } => {
                        let Lane::Float(bits) = lane_type(f.types[a.0]) else {
                            panic!("a comparison of lanes that are not floats")
                        };
                        let (Word::Vector(x), Word::Vector(y)) = (get(a), get(b)) else {
                            panic!("a comparison of what is not vectors")
                        };
                        vec![Word::Vector(vector_float_compare(*op, bits, x, y))]
                    }
                    Op::VectorChoose {
                        mask,
                        then,
                        otherwise,
                    } => {
                        let (Word::Vector(m), Word::Vector(t), Word::Vector(o)) =
                            (get(mask), get(then), get(otherwise))
                        else {
                            panic!("a choice of what is not vectors")
                        };
                        vec![Word::Vector(vector_choose(m, t, o))]
                    }
                    Op::VectorSplat(value) => {
                        let lane = lane_type(f.types[instruction.results[0].0]);
                        let Word::Int(n) = get(value) else {
                            panic!("a vector of what is not a number")
                        };
                        vec![Word::Vector(vector_splat(lane, n))]
                    }
                    Op::VectorExtract { vector, lane: at } => {
                        let lane = lane_type(f.types[vector.0]);
                        let Word::Vector(v) = get(vector) else {
                            panic!("a lane of what is not a vector")
                        };
                        vec![Word::Int(lane_of(lane, v, u32::from(*at)))]
                    }
                    Op::VectorInsert {
                        vector,
                        lane: at,
                        value,
                    } => {
                        let lane = lane_type(f.types[vector.0]);
                        let (Word::Vector(v), Word::Int(n)) = (get(vector), get(value)) else {
                            panic!("a lane put in what is not a vector")
                        };
                        vec![Word::Vector(with_lane(lane, v, u32::from(*at), n))]
                    }
                    Op::VectorSum(vector) => {
                        let lane = lane_type(f.types[vector.0]);
                        let Word::Vector(v) = get(vector) else {
                            panic!("the sum of what is not a vector")
                        };
                        vec![Word::Int(vector_sum(lane, v))]
                    }
                    Op::VectorFirstSet(mask) => {
                        let lane = lane_type(f.types[mask.0]);
                        let Word::Vector(m) = get(mask) else {
                            panic!("the first lane set of what is not a vector")
                        };
                        vec![Word::Int(vector_first_set(lane, m))]
                    }
                    Op::Overflows { op, signed, a, b } => {
                        let bits = bits_of(f.types[a.0]);
                        let (Word::Int(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("arithmetic on what is not an integer")
                        };
                        vec![
                            Word::Int(binary(*op, bits, x, y)),
                            Word::Int(u64::from(overflows(*op, *signed, bits, x, y))),
                        ]
                    }
                    Op::Compare { op, a, b, .. } => {
                        let bits = bits_of(f.types[a.0]);
                        let (Word::Int(x), Word::Int(y)) = (get(a), get(b)) else {
                            panic!("a comparison of what is not integers")
                        };
                        vec![Word::Int(compare(*op, bits, x, y))]
                    }
                    Op::Widen {
                        signed: read,
                        value,
                    } => {
                        let from = bits_of(f.types[value.0]);
                        let to = bits_of(f.types[instruction.results[0].0]);
                        let Word::Int(n) = get(value) else {
                            panic!("a widening of what is not an integer")
                        };
                        vec![Word::Int(widen(*read, from, to, n))]
                    }
                    Op::Narrow(value) => {
                        let to = bits_of(f.types[instruction.results[0].0]);
                        let Word::Int(n) = get(value) else {
                            panic!("a narrowing of what is not an integer")
                        };
                        vec![Word::Int(narrow(to, n))]
                    }
                    Op::Choose {
                        on,
                        then,
                        otherwise,
                        ..
                    } => {
                        let Word::Int(on) = get(on) else {
                            panic!("a choice on what is not an integer")
                        };
                        vec![if on != 0 { get(then) } else { get(otherwise) }]
                    }
                    Op::Constant(Constant::Null) => vec![Word::Address(0)],
                    Op::Constant(Constant::Data(t)) => vec![Word::Address(self.starts[*t])],
                    Op::Call { function, args } => {
                        let args: Vec<Word> = args.iter().map(get).collect();
                        if self.copying == Some(*function) {
                            let Word::Int(count) = args[2] else {
                                panic!("a copy of what is not a number of bytes")
                            };
                            self.copied.push(count as usize);
                        }
                        if self.taking == Some(*function) {
                            let Some(Word::Int(count)) = args.last() else {
                                panic!("a request for room that is not a number")
                            };
                            self.taken.push(*count as usize);
                        } else if self.taking_pool == Some(*function)
                            && self.taking != Some(current)
                        {
                            let Word::Int(count) = args[1] else {
                                panic!("a pool request that is not a number")
                            };
                            self.taken.push(count as usize);
                        }
                        *at = k + 1;
                        return Ok(Stop::Call {
                            function: *function,
                            args,
                        });
                    }
                    // The bytes of a frame are those of the function's first run of
                    // this instruction, and are the same for each run after it.
                    Op::Frame { bytes } => {
                        let result = instruction.results[0].0;
                        let at = *frame_homes.entry(result).or_insert_with(|| {
                            let at = BASE + self.memory.len();
                            self.memory.resize(self.memory.len() + *bytes as usize, 0);
                            at
                        });
                        vec![Word::Address(at)]
                    }
                    Op::Load { ty, address } => {
                        let Word::Address(at) = get(address) else {
                            panic!("a read through what is not an address")
                        };
                        let size = width(*ty);
                        let from = at - BASE;
                        self.check_not_freed(from, size);
                        let mut n = 0u128;
                        for (k, byte) in self.memory[from..from + size].iter().enumerate() {
                            n |= (*byte as u128) << (8 * k);
                        }
                        vec![match ty {
                            Type::Address => Word::Address(n as usize),
                            Type::Int(_) | Type::Float(_) => Word::Int(n as u64),
                            Type::Vector(_) => Word::Vector(n),
                        }]
                    }
                    Op::Store { ty, address, value } => {
                        let Word::Address(at) = get(address) else {
                            panic!("a write through what is not an address")
                        };
                        let n = match get(value) {
                            Word::Int(n) => u128::from(n),
                            Word::Address(a) => a as u128,
                            Word::Vector(v) => v,
                        };
                        let size = width(*ty);
                        let from = at - BASE;
                        self.check_not_freed(from, size);
                        for k in 0..size {
                            self.memory[from + k] = (n >> (8 * k)) as u8;
                        }
                        Vec::new()
                    }
                    Op::System {
                        call: System::Allocate,
                        args,
                    } => {
                        let Word::Int(count) = get(&args[0]) else {
                            panic!("a request for memory that is not a number")
                        };
                        self.requests.push(count as usize);
                        // A request that the system refuses is the failure 0, which the
                        // poll of a task catches.
                        if count > self.left as u64 {
                            if self.soft_limit {
                                self.budget_exceeded = true;
                                return Err(Ended(1));
                            }
                            self.failed = Some(0);
                            // The frame goes on from the request, if a landing follows it.
                            *at = k + 1;
                            return Err(Ended(1));
                        }
                        self.left -= count as usize;
                        self.live_bytes += count as usize;
                        self.peak_bytes = self.peak_bytes.max(self.live_bytes);
                        let at = BASE + self.memory.len();
                        self.memory.resize(self.memory.len() + count as usize, 0);
                        self.frames.insert(at, count as usize);
                        vec![Word::Address(at)]
                    }
                    Op::System {
                        call: System::Deallocate,
                        args,
                    } => {
                        let (Word::Address(addr), Word::Int(count)) =
                            (get(&args[0]), get(&args[1]))
                        else {
                            panic!("a deallocation that is not an address and a count")
                        };
                        let count = count as usize;
                        self.left = self.left.saturating_add(count);
                        self.live_bytes = self.live_bytes.saturating_sub(count);
                        if addr >= BASE && count > 0 {
                            let from = addr - BASE;
                            if self.poison && from + count <= self.memory.len() {
                                self.memory[from..from + count].fill(0xDE);
                                self.freed.insert(from, from + count);
                            }
                        }
                        Vec::new()
                    }
                    Op::System {
                        call: System::OwnedAlloc,
                        args,
                    } => {
                        let Word::Int(count) = get(&args[0]) else {
                            panic!("an owned allocation that is not a number")
                        };
                        self.requests.push(count as usize);
                        if count > self.left as u64 {
                            if self.soft_limit {
                                self.budget_exceeded = true;
                                return Err(Ended(1));
                            }
                            self.failed = Some(0);
                            *at = k + 1;
                            return Err(Ended(1));
                        }
                        self.left -= count as usize;
                        self.live_bytes += count as usize;
                        self.peak_bytes = self.peak_bytes.max(self.live_bytes);
                        let at = BASE + self.memory.len();
                        self.memory.resize(self.memory.len() + count as usize, 0);
                        self.frames.insert(at, count as usize);
                        vec![Word::Address(at), Word::Int(count)]
                    }
                    Op::System {
                        call: System::OwnedFree,
                        ..
                    } => Vec::new(),
                    Op::System {
                        call: System::OwnedFreeze,
                        args,
                    } => vec![get(&args[0])],
                    // Bytes nobody can predict are not what an evaluator that
                    // says the same every time can give: it fills each byte
                    // with its place, which is what no system gives.
                    Op::System {
                        call: System::Entropy,
                        args,
                    } => {
                        let (Word::Address(at), Word::Int(count)) = (get(&args[0]), get(&args[1]))
                        else {
                            panic!("a fill that is not of an address and a count")
                        };
                        let from = at - BASE;
                        for k in 0..count as usize {
                            self.memory[from + k] = k as u8;
                        }
                        vec![Word::Int(0)]
                    }
                    // Only the bytes asked for are taken, so what a program
                    // has not asked for is left for its next read.
                    Op::System {
                        call: System::Read,
                        args,
                    } => {
                        let (Word::Address(at), Word::Int(count)) = (get(&args[0]), get(&args[1]))
                        else {
                            panic!("a read that is not of an address and a count")
                        };
                        let n = (count as usize).min(self.stdin.len() - self.read);
                        let from = at - BASE;
                        self.memory[from..from + n]
                            .copy_from_slice(&self.stdin[self.read..self.read + n]);
                        self.read += n;
                        vec![Word::Int(n as u64)]
                    }
                    // Which kernel the program is built for is not a call, and the
                    // evaluator answers it as Linux, as a WebAssembly module does,
                    // so that a program that chooses by it runs.
                    Op::System {
                        call: System::Raw(super::Raw::Kind),
                        ..
                    } => vec![Word::Int(0)],
                    Op::System {
                        call: System::Raw(super::Raw::GpuState),
                        ..
                    } => {
                        let at = match self.gpu_state {
                            Some(at) => at,
                            None => {
                                let at = BASE + self.memory.len();
                                self.memory.resize(self.memory.len() + 16, 0);
                                self.frames.insert(at, 16);
                                self.gpu_state = Some(at);
                                at
                            }
                        };
                        vec![Word::Address(at)]
                    }
                    Op::System {
                        call:
                            System::Raw(
                                super::Raw::GpuDlOpen
                                | super::Raw::GpuDlSym
                                | super::Raw::GpuCallC
                                | super::Raw::GpuMtlDispatch,
                            ),
                        ..
                    } => vec![Word::Int(0)],
                    Op::System {
                        call: System::Raw(super::Raw::CpuCount),
                        ..
                    } => vec![Word::Int(1)],
                    Op::System {
                        call: System::Raw(super::Raw::ProcessRss),
                        ..
                    } => {
                        let bytes = (self.memory.len() as u64).saturating_add(65536);
                        vec![Word::Int(bytes)]
                    }
                    Op::System {
                        call: System::Raw(super::Raw::PoolState),
                        ..
                    } => vec![Word::Int(0)],
                    Op::System {
                        call:
                            System::Raw(
                                super::Raw::GpuRead
                                | super::Raw::GpuWrite
                                | super::Raw::GpuOpen
                                | super::Raw::GpuClose
                                | super::Raw::GpuGetenv
                                | super::Raw::ThreadSpawn
                                | super::Raw::ThreadCall
                                | super::Raw::ThreadAlloc
                                | super::Raw::AtomicLoad32
                                | super::Raw::AtomicStore32
                                | super::Raw::AtomicLoad64
                                | super::Raw::AtomicStore64
                                | super::Raw::AtomicCas32
                                | super::Raw::AtomicAdd32
                                | super::Raw::FutexWait
                                | super::Raw::FutexWake
                                | super::Raw::CpuPause
                                | super::Raw::SqlSend
                                | super::Raw::SqlTake
                                | super::Raw::TelemetryEmit
                                | super::Raw::TelemetrySpanEnter
                                | super::Raw::TelemetrySpanExit
                                | super::Raw::Now,
                            ),
                        ..
                    } => vec![Word::Int(-38i64 as u64)],
                    Op::System {
                        call: System::Raw(_),
                        ..
                    } => panic!("the evaluator has no network and no clock of its own"),
                    // A wait is answered by what the test says is ready, and is
                    // noted. Whether it is ready at once or the task is
                    // suspended and resumed, the program goes on after it with
                    // every value it held, so the run is the same.
                    Op::System {
                        call: System::Suspend,
                        args,
                    } => {
                        let (Word::Int(kind), Word::Int(handle)) = (get(&args[0]), get(&args[1]))
                        else {
                            panic!("a wait that is not of two numbers")
                        };
                        self.wait(kind, handle);
                        // The state goes on as it was, since nothing else runs
                        // between the wait and what follows it.
                        args[2..].iter().map(get).collect()
                    }
                    // Nothing asks a task of the evaluator to end.
                    Op::System {
                        call: System::Cancelled,
                        ..
                    } => vec![Word::Int(0)],
                    // Only a failure that is going up takes the jump to a landing,
                    // which it does by what this gives once.
                    Op::System {
                        call: System::Unwinding,
                        ..
                    } => vec![Word::Int(u64::from(std::mem::take(
                        &mut self.entering_landing,
                    )))],
                    Op::System {
                        call: System::Resume,
                        ..
                    } => {
                        *at += 1;
                        return Ok(Stop::Resume);
                    }
                    Op::System {
                        call: System::TaskFree,
                        args,
                    } => {
                        if let Word::Address(frame) = get(&args[0])
                            && let Some(&bytes) = self.frames.get(&frame)
                            && self.poison
                        {
                            self.freed.insert(frame - BASE, frame - BASE + bytes);
                        }
                        Vec::new()
                    }
                    Op::System {
                        call: System::TaskMark | System::TaskRelease | System::TaskMove,
                        ..
                    } => Vec::new(),
                    // The evaluator keeps a frame where it is, as it keeps every
                    // request for memory.
                    Op::System {
                        call: System::TaskFrame,
                        args,
                    } => {
                        let Word::Int(count) = get(&args[0]) else {
                            panic!("a frame of a number of bytes that is not one")
                        };
                        self.requests.push(count as usize);
                        if count > self.left as u64 {
                            return Err(Ended(1));
                        }
                        self.left -= count as usize;
                        let at = BASE + self.memory.len();
                        self.memory.resize(self.memory.len() + count as usize, 0);
                        vec![Word::Address(at)]
                    }
                    Op::System {
                        call:
                            System::ArenaOpen
                            | System::ArenaClose
                            | System::RegionNew
                            | System::RegionFree
                            | System::RegionMove
                            | System::RegionKeep,
                        ..
                    } => unreachable!(
                        "an arena or a region is gone once the stacks of `alloc` are passed"
                    ),
                    Op::System {
                        call: System::Exit,
                        args,
                    } => {
                        let Word::Int(status) = get(&args[0]) else {
                            panic!("a status that is not a number")
                        };
                        return Err(Ended(status as u8));
                    }
                    Op::System {
                        call: System::MmioWriteU8 | System::MmioWriteU32,
                        ..
                    } => Vec::new(),
                    Op::System {
                        call: System::MmioReadU8 | System::MmioReadU32,
                        ..
                    } => vec![Word::Int(0)],
                    Op::System {
                        call: System::Halt, ..
                    } => return Err(Ended(0)),
                    Op::System {
                        call: System::ComponentImport(_) | System::CallIndirectC,
                        ..
                    } => return Err(Ended(1)),
                    Op::System {
                        call: System::ParallelFor { worker, .. },
                        args,
                    } => {
                        let total = get(&args[0]);
                        let ctx = get(&args[1]);
                        self.call(*worker, vec![Word::Int(0), total, ctx])?;
                        Vec::new()
                    }
                    // A failure ends the program unless the poll that is running
                    // the task catches it, which `failed` tells.
                    Op::System {
                        call: System::Fail,
                        args,
                    } => {
                        let Word::Int(kind) = get(&args[0]) else {
                            panic!("a failure that is not a number")
                        };
                        self.failed = Some(kind);
                        *at = k + 1;
                        return Err(Ended(1));
                    }
                    Op::System {
                        call: System::Write(stream),
                        args,
                    } => {
                        let (Word::Address(at), Word::Int(count)) = (get(&args[0]), get(&args[1]))
                        else {
                            panic!("a write that is not of an address and a count")
                        };
                        if count > 0 {
                            let from = at - BASE;
                            let to = match stream {
                                Stream::Stdout => &mut self.stdout,
                                Stream::Stderr => &mut self.stderr,
                            };
                            to.extend_from_slice(&self.memory[from..from + count as usize]);
                        }
                        Vec::new()
                    }
                };
                for (result, word) in instruction.results.iter().zip(given) {
                    values[result.0] = Some(word);
                }
            }
            *at = 0;
            *entered = false;
            let jump = |j: &Jump| -> (usize, Vec<Word>) {
                let args = j.args.iter().map(|v| values[v.0].unwrap()).collect();
                (j.block, args)
            };
            match &b.end {
                End::Return(returned) => {
                    self.depth -= 1;
                    return Ok(Stop::Return(
                        returned.iter().map(|v| values[v.0].unwrap()).collect(),
                    ));
                }
                End::Jump(j) => (*block, *args) = jump(j),
                End::Switch { on, jumps } => {
                    let Some(Word::Int(n)) = values[on.0] else {
                        panic!("a choice on what is not an integer")
                    };
                    (*block, *args) = jump(&jumps[n as usize]);
                }
            }
        }
    }
}
