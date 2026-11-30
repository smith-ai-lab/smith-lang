//! Lowers what `main` reaches to the scalar form, from the checked program,
//! where every value's type is known.
//!
//! Every value is its Smith type's scalars, in order: a text is an address
//! and a length, a struct and a tuple are their parts one after another,
//! and an enum is the number of its case in one byte and then places that
//! its cases share by type. For each scalar type the enum has as many
//! places of that type as the case that needs the most of them, and the
//! k-th scalar of a type of a case's parts, which are split into scalars in
//! the order written, goes to the k-th place of that type. The types are
//! taken in the order they first appear among the cases' scalars, cases in
//! order. A place that the case a value holds does not use holds the zero of
//! its type, and nothing reads it.
//!
//! A number is one scalar of its type's size: 8, 16, 32, or 64 bits, with no
//! sign, since whether it is signed is in the operation that reads it. A
//! struct, a tuple, or an enum with a number in it follows the rules above,
//! the number being one more scalar type when an enum's places are counted.
//!
//! Text built at run time, a number written as its digits, and a comparison
//! of two texts are calls of the functions of `scalar::runtime`, which a
//! program holds only when it reaches them.

use std::rc::Rc;

use super::*;
use crate::scalar as form;
use crate::scalar::runtime::{self, Runtime};

mod for_arrays;
mod frames;
mod functions_calls_and_lambdas;
mod lists_and_text;
pub(super) mod numbers_and_operators;
mod top_values;
mod traits;

use super::lists_and_text::as_list;
use super::ownership::{Site, held_name};
use functions_calls_and_lambdas::{can_stop, has_return};
use lists_and_text::indexed;
use numbers_and_operators::{bits_of, signed};

const BYTE: form::Type = form::Type::Int(form::Bits::B8);
/// What a text is.
const TEXT: [form::Type; 2] = [form::Type::Address, form::Type::Int(form::Bits::B64)];

/// The names of what a `loop` over a value keeps of a `return` in its block,
/// which no name written in a program can be.
const KEPT_RAN: &str = "return@ran";
const KEPT_VALUE: &str = "return@kept";

/// A name for the map of an executable, which is one word.
fn spaceless(name: String) -> String {
    name.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The program that `start` runs, in the scalar form.
pub(super) fn lower(typed: &Typed, start: Instance) -> Result<form::Program, Vec<Error>> {
    lower_with(typed, start, true)
}

/// The program that `start` runs, in the scalar form, with the stacks of tasks
/// and of `alloc` passed when `tasks` says so. A program without them is one
/// the evaluator runs from `start`, which then gives what it gives.
fn lower_with(typed: &Typed, start: Instance, tasks: bool) -> Result<form::Program, Vec<Error>> {
    // A `main` that takes the words it was started with is called by the
    // runtime's `Start`, which the system's start-up code calls.
    let takes = !typed.defs.view(start.template).params.is_empty();
    let mut lowering = Lowering {
        typed,
        bodies: Vec::new(),
        copies: Map::default(),
        runtimes: Vec::new(),
        float_tables: None,
        exp_table: None,
        data: Vec::new(),
        files: Map::default(),
        unders: Map::default(),
        handler_ids: Map::default(),
        contexts: Map::default(),
        lambdas: Vec::new(),
        starters: Vec::new(),
        poll_any: None,
        polling: HashMap::new(),
        detaches: Vec::new(),
        drawn_ats: Vec::new(),
        asking: false,
        closing: false,
        defining_frame: false,
        through_values: None,
        made_frame: None,
        through: None,
        through_scheduled: false,
        errors: Vec::new(),
        worked: Map::default(),
    };
    lowering.add(Body::Copy(start));
    if takes {
        lowering.add(Body::Runtime(Runtime::Start { main: 0 }));
    }
    let mut functions = Vec::new();
    while functions.len() < lowering.bodies.len() {
        let body = lowering.bodies[functions.len()].clone();
        functions.push(match body {
            Body::Copy(instance) => lowering.function(&instance),
            Body::Under(instance, ids) => lowering.function_under(&instance, &ids),
            Body::Runtime(kind) => runtime::build(kind, &mut |k| lowering.place(Body::Runtime(k))),
            Body::Lambda(k) => lowering.lambda_function(k),
            Body::Starter(k) => lowering.starter_function(k),
            // Its types are those of the scheduler's state, which a program
            // that is lowered later may be the first to name.
            Body::PollAny => frames::poll_any_stub(&[]),
            Body::Detach(ty, asked) => lowering.detach_function(&ty, asked),
            Body::DrawnAt(ty) => lowering.drawn_at(&ty),
        });
    }
    if let Some(at) = lowering.poll_any {
        functions[at] = frames::poll_any_stub(&lowering.through.clone().unwrap_or_default());
    }
    if !lowering.errors.is_empty() {
        return Err(lowering.errors);
    }
    // A function that calls itself as the last thing it does is a loop, and one
    // that calls itself otherwise has a stack of its own, before the stacks of
    // `alloc` are passed, so that the stack is asked for as any memory is.
    // A product of floats that one sum or difference reads is fused with it
    // as the program is made, before any pass, as the rules of floats say.
    let program = form::Program {
        data: lowering.data,
        functions,
        main: usize::from(takes),
    };
    let frames = form::Frames {
        poll_any: lowering.poll_any,
        starters: lowering.starters,
        through: lowering.through.clone().unwrap_or_default(),
    };
    let floats = (program.functions.iter())
        .any(|f| f.types.iter().any(|t| matches!(t, form::Type::Float(_))));
    let program = form::tail(if floats {
        form::fuse(&program)
    } else {
        program
    });
    // A function that waits is a state machine, and a lambda made a frame is one
    // whether it waits or not, once the functions that call themselves have a
    // stack of their own.
    match form::suspend_frames(form::recur(program), &frames) {
        Ok(suspended) if !tasks => Ok(suspended.program),
        Ok(suspended) => {
            let roots: Vec<(usize, u64)> = (suspended.tasks.iter())
                .filter_map(|t| t.stack_at.map(|at| (t.poll, at)))
                .collect();
            Ok(form::handler::install_tasks(suspended.program, &roots))
        }
        Err(message) => Err(vec![Error::new(Pos { line: 1, col: 1 }, message)]),
    }
}

/// A function of the program: a copy of one the source defines, or one the
/// program needs at run time, which the scalar form holds once.
#[derive(Clone, PartialEq)]
enum Body {
    Copy(Instance),
    /// A copy of a function that carries an effect a handler answers, for the
    /// handlers it runs under.
    Under(Instance, Vec<HandlerId>),
    Runtime(Runtime),
    /// The function a lambda made a frame of becomes, by its place among the
    /// lambdas that were: it takes the names it reads and gives what it gives.
    Lambda(usize),
    /// The function that makes the frame of that lambda, which `suspend` writes.
    Starter(usize),
    /// The function that polls any frame, which `suspend` writes.
    PollAny,
    /// The function that detaches each child a value of the type holds, which
    /// the compiler writes for the type as it writes `<eq[T]>`.
    Detach(Ty, bool),
    /// The `Random` given to the type, drawn from a key at a depth of cases of
    /// enums, which the compiler writes for a type whose draw is bounded by it.
    DrawnAt(Ty),
}

struct Lowering<'a> {
    typed: &'a Typed<'a>,
    /// The functions, each at its place in the program, in the order they
    /// are first called.
    bodies: Vec<Body>,
    /// The place of each copy among `bodies`, so that a copy is found by
    /// its hash and not by a walk of all that are placed.
    copies: Map<Instance, usize>,
    /// The same for the copies built for the handlers they run under.
    unders: Map<(Instance, Vec<HandlerId>), usize>,
    /// The number of each handler, by where it is installed and the handlers in
    /// force there.
    handler_ids: Map<(usize, Vec<HandlerId>), HandlerId>,
    /// What each choice of handlers a copy runs under is made of.
    contexts: Map<Vec<HandlerId>, Vec<(HandlerId, Rc<HandlerDef<'a>>)>>,
    /// The lambdas that were made frames, which are each a function of its own.
    lambdas: Vec<Rc<frames::LambdaDef<'a>>>,
    /// The function that makes the frame of each, and the function it is of.
    starters: Vec<form::Starter>,
    /// The function that polls any frame, when the program polls one.
    poll_any: Option<usize>,
    /// Whether each function, by its place, polls a frame, itself or by a
    /// function it calls.
    polling: HashMap<usize, bool>,
    /// Whether the value being lowered is the one a name is defined as, which a
    /// call of `__frame` may be, and the lambda it made a frame of when it was.
    defining_frame: bool,
    /// What the call that gives the function a call calls gave, as in `chosen()(x)`,
    /// or what the struct that holds it is, as in `shop.pricing.discount(x)`.
    through_values: Option<(Ty, Vec<form::Value>)>,
    made_frame: Option<usize>,
    /// The function that detaches the children a value of each type holds, by
    /// its place among the program's functions.
    detaches: Vec<(Ty, bool, usize)>,
    /// The place of the function that draws a value of each type at a depth.
    drawn_ats: Vec<(Ty, usize)>,
    /// Whether a child that is dropped is asked to end, as it is where a task that
    /// is asked to end leaves, and not only detached.
    asking: bool,
    /// Whether a value that is dropped has the handles it holds ended, and not
    /// the children, which is so only where a task that was asked to end leaves.
    closing: bool,
    /// The types of the state of the scheduler that polls the frames, once a
    /// program polls one under a handler that holds state.
    through: Option<Vec<form::Type>>,
    /// Whether `through` was found where a scheduler is in force.
    through_scheduled: bool,
    /// What is not built yet and a program uses.
    errors: Vec<Error>,
    /// What each value at the top level that the program reads was worked out
    /// to be.
    worked: Map<Instance, top_values::Fixed>,
    /// The place of each function of the runtime, which are few: a kind of
    /// them has no hash, as it is defined where the runtime is.
    runtimes: Vec<(Runtime, usize)>,
    data: Vec<form::Datum>,
    /// Where the two tables of the text of a float are in the data, once a
    /// program asks for one.
    float_tables: Option<(usize, usize)>,
    /// The place among the data of the table that `exp` reads, once it is made.
    exp_table: Option<usize>,
    /// The number of the name of the file of each module, once it is asked for.
    files: Map<usize, u32>,
}

/// A function being lowered.
struct Out<'a> {
    /// The names defined so far in the function, which is the first frame,
    /// and in each function lowered in place inside it, one frame each.
    frames: Vec<Vec<Bound<'a>>>,
    /// The frame of the code being lowered.
    at: usize,
    types: Vec<form::Type>,
    blocks: Vec<form::Block>,
    /// The block being filled.
    current: usize,
    /// The `loop`s being lowered, the innermost last.
    loops: Vec<Round>,
    /// The functions and lambdas being lowered, the innermost last, each
    /// with the blocks that leave it by a `return`, and the values they give.
    returns: Vec<Returns>,
    /// The calls being lowered, innermost last, by address, which say where the
    /// exit after a call that may suspend drops what the function owns.
    sites: Vec<usize>,
    /// The blocks that follow a `return`, which nothing reaches.
    dead: Vec<usize>,
    /// How many exits for a task that is asked to end have been written.
    exits: usize,
    /// The place in the source of what is being lowered, which each
    /// instruction made holds.
    place: form::Place,
    /// The number of the name of the function the code being lowered is written
    /// in, and of the name of its file's module, for the places made.
    written: u32,
    /// The handlers in force at the code being lowered, the innermost last.
    handlers: Vec<Handler<'a>>,
    /// The names that stand for the frame of a block, with the lambda each was
    /// made of: a block that assigns a name of its function gives it back when the
    /// frame is read.
    roots: Vec<(String, usize)>,
    /// The names that the function being lowered gives back after what it gives,
    /// which a `return` gives back as they are where it leaves.
    give_back: Vec<Slot>,
    /// The handlers whose operation is being lowered in place, the innermost
    /// last, which are not in force while it is: what they are made of, and
    /// where each of their frames is.
    operating: Vec<Operating<'a>>,
    /// The regions of handlers' state made in the blocks being lowered, which the
    /// block that made each gives back where it ends, the innermost last.
    regions: Vec<MadeRegion>,
    /// The names of each function lowered in place whose array is read or
    /// assigned at an index, by the number of the function's name.
    homed: HashMap<u32, HashSet<String>>,
}

/// A handler's number: one for each place a call of an effect's name is
/// lowered, under the handlers in force there.
type HandlerId = u32;

/// A name that the functions of a handler use, and what it stands for where the
/// handler is installed.
#[derive(Clone)]
struct Captured<'a> {
    name: String,
    ty: Ty,
    /// Whether a function of the handler assigns it.
    assigned: bool,
    /// The scalars it is, when it holds a value.
    scalars: Vec<form::Type>,
    /// The function it holds, when it holds one.
    func: Option<Func<'a>>,
    /// For the region of a handler's state, how many handlers that have a region
    /// are outside the handler.
    depth: usize,
}

/// What a handler is made of: the effect it handles, the function that
/// answers each of its operations, and, for each frame of the function being
/// lowered that those functions are written in or reach, the names of it that
/// they use. A copy of a function that runs under the handler is given the
/// values of those names, and nothing else of the frames.
struct HandlerDef<'a> {
    effect: usize,
    operations: Vec<Func<'a>>,
    frames: Vec<(usize, Vec<Captured<'a>>)>,
}

/// A handler in force: its number, the effect it handles, the function that
/// answers each operation in the order the effect lists them, and how many
/// handlers were in force outside it, which are those its own functions run
/// under. `def` is made when a copy first needs it, and `frames` says where
/// each of its frames is in the function being lowered, or is empty where they
/// are the ones it was installed in.
struct Handler<'a> {
    id: HandlerId,
    effect: usize,
    operations: Vec<Func<'a>>,
    def: Option<Rc<HandlerDef<'a>>>,
    frames: Vec<usize>,
    below: usize,
}

/// The region of the state of a handler, made where the handler was installed.
struct MadeRegion {
    /// The handler it is the region of.
    handler: HandlerId,
    /// The frame of the function the handler's operations are written in, where
    /// the name of the region is bound.
    frame: usize,
    /// Whether an operation of the handler gave out memory that its state holds,
    /// which the region is then moved with and not given back.
    escapes: bool,
    /// The outermost handler whose state may keep memory that this state holds,
    /// because it was given to code that may store it there, with how many
    /// handlers that have a region are outside it. The region is then moved into
    /// that handler's region where its block ends, and lives as long as it does.
    into: Option<(HandlerId, usize)>,
}

/// The name of the hidden state that stands for the region of a handler's state,
/// the frame that the memory its operations store in the state is built in.
const REGION: &str = "<region>";

/// A handler whose operation is being lowered in place.
struct Operating<'a> {
    def: Rc<HandlerDef<'a>>,
    frames: Vec<usize>,
}

/// A name of a frame whose value a copy gives back, because a function of a
/// handler it runs under assigns it, with the scalars it is.
#[derive(Clone)]
struct Slot {
    frame: usize,
    name: String,
    types: Vec<form::Type>,
}

/// What a call of a copy takes besides its arguments, and what it gives back
/// besides its results.
struct Prepared {
    function: usize,
    /// The names the functions of its handlers use, by frame and place in it,
    /// whose values it takes after its own arguments. They are read when the
    /// call is made, since an argument may change them.
    reads: Vec<(usize, usize)>,
    /// The names it gives back after its own results.
    slots: Vec<Slot>,
    /// Whether the call may suspend the task, so that the task may be asked to
    /// end while it is in it.
    suspends: bool,
    /// Where the outermost of the handlers the copy runs under whose state has a
    /// region is among the handlers in force, when one is, since what the copy is
    /// given may be kept in that state.
    keeper: Option<usize>,
}

/// A `loop` being lowered: the names its body assigns, which each round
/// carries to the next, and the blocks that leave it, each with the values
/// of those names there. `body` is set for the block of a `loop` over a
/// value, which is lowered as the function `each` is given, and a `break` of
/// which answers `.stop`.
struct Round {
    carried: Vec<(usize, usize)>,
    leaving: Vec<(usize, Vec<form::Value>)>,
    body: bool,
}

/// A function or a lambda being lowered, with the type it gives, how many
/// names each frame held that outlive it, and the blocks that leave it by a
/// `return`. `kept` is set for the block of a `loop` over a value.
struct Returns {
    gives: Ty,
    limits: Vec<usize>,
    ends: Vec<Leaving>,
    kept: Option<Kept>,
    /// The address of the `loop` whose block this is.
    of: Option<usize>,
}

/// A block that leaves a function or a lambda early: what it gives, and the
/// values of the names that outlive it, by frame and place.
struct Leaving {
    block: usize,
    args: Vec<form::Value>,
    names: Vec<Vec<Vec<form::Value>>>,
}

/// Where the block of a `loop` over a value keeps what a `return` in it
/// gives: whether one ran, and the value, as places in the frame of the
/// function the `loop` is written in. The function gives the value once
/// `each` is over.
#[derive(Clone, Copy)]
struct Kept {
    frame: usize,
    ran: usize,
    value: usize,
}

/// What a body that is lowered to give values is: the statements of a
/// function or a lambda, or the block of a `loop` over a value.
#[derive(Clone, Copy)]
enum Code<'a> {
    Stmts(&'a [Stmt]),
    /// The block of a `loop` over a value, which gives a `Flow` unless it
    /// cannot answer `.stop` and nothing reads the `Flow`.
    Each(&'a Loop, bool),
}

/// A name being lowered: what it gives, the values it stands for, and the
/// function it holds, if it holds one.
#[derive(Clone)]
struct Bound<'a> {
    name: String,
    ty: Ty,
    values: Vec<form::Value>,
    func: Option<Func<'a>>,
    /// Where an array that is read or assigned at an index that is not known
    /// when the program is built is kept, in bytes of the function's frame. The
    /// name then stands for no values.
    home: Option<Home>,
}

/// What a `loop` that builds the array of a `for` keeps of each round: the
/// bytes it writes the elements to, the type of an element, and each index
/// with its size.
type Keep<'k> = (&'k Home, &'k Ty, &'k [(&'k str, u64)]);

/// The bytes of the frame an array is kept in, laid out as the elements of a
/// list are.
#[derive(Clone)]
struct Home {
    frame: form::Value,
    /// The scalars of an element, with their places, and how many bytes an
    /// element takes.
    scalars: Vec<(form::Type, u64)>,
    stride: u64,
    size: u64,
}

/// The function a name holds.
#[derive(Clone)]
enum Func<'a> {
    /// A lambda, the frame it is written in, and the types that stand for
    /// the type parameters of the definition it is written in.
    Lambda(&'a Lambda, usize, Vec<Ty>),
    /// A copy of a function with a name.
    Named(Instance),
    /// The block of a `loop` over a value, the frame it is written in, and
    /// the types that stand for the type parameters of the definition it is
    /// written in: the function `each` is given.
    Each(&'a Loop, usize, Vec<Ty>),
}

/// The names of the statements, and of what they hold, that an array is read or
/// assigned through at an index that is not a number written out, which are
/// the ones whose array is kept in the frame.
fn indexed_names(body: &[Stmt], into: &mut HashSet<String>) {
    for stmt in body {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } => indexed_in(value, into),
            Stmt::Assign {
                name,
                fields,
                at,
                value,
                ..
            } => {
                if let Some(at) = at {
                    if fields.is_empty() && !matches!(at.1, Expr::Number { .. }) {
                        into.insert(name.clone());
                    }
                    indexed_in(&at.1, into);
                }
                indexed_in(value, into);
            }
            Stmt::Expr(value) => indexed_in(value, into),
        }
    }
}

fn indexed_in(e: &Expr, into: &mut HashSet<String>) {
    match e {
        Expr::Index { of, index, .. } => {
            if let (Expr::Name { name, .. }, false) =
                (&**of, matches!(**index, Expr::Number { .. }))
            {
                into.insert(name.clone());
            }
            indexed_in(of, into);
            indexed_in(index, into);
        }
        Expr::Call(call) => call.args.iter().for_each(|a| indexed_in(&a.value, into)),
        Expr::Field { of, .. } => indexed_in(of, into),
        Expr::Arith { left, right, .. } => {
            indexed_in(left, into);
            indexed_in(right, into);
        }
        Expr::Case {
            payload: Some(p), ..
        } => indexed_in(p, into),
        Expr::Match(m) => {
            indexed_in(&m.of, into);
            m.arms.iter().for_each(|a| indexed_names(&a.body, into));
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            items.iter().for_each(|i| indexed_in(i, into))
        }
        Expr::Slice { of, from, to, .. } => {
            indexed_in(of, into);
            for end in [from, to].into_iter().flatten() {
                indexed_in(end, into);
            }
        }
        Expr::Lambda(l) => indexed_names(&l.body, into),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                indexed_in(&r.from, into);
                indexed_in(&r.to, into);
            }
            if let Some(o) = &l.over {
                indexed_in(&o.value, into);
            }
            indexed_names(&l.body, into);
        }
        Expr::For(f) => indexed_names(&f.round.body, into),
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    indexed_in(e, into);
                }
            }
        }
        Expr::Return { value: Some(v), .. } => indexed_in(v, into),
        _ => {}
    }
}

impl<'a> Out<'a> {
    fn new() -> Self {
        let mut out = Out {
            frames: vec![Vec::new()],
            at: 0,
            types: Vec::new(),
            blocks: Vec::new(),
            current: 0,
            loops: Vec::new(),
            returns: Vec::new(),
            sites: Vec::new(),
            dead: Vec::new(),
            exits: 0,
            place: form::Place::NONE,
            written: 0,
            handlers: Vec::new(),
            operating: Vec::new(),
            regions: Vec::new(),
            give_back: Vec::new(),
            roots: Vec::new(),
            homed: HashMap::new(),
        };
        out.new_block();
        out
    }

    fn names(&self) -> &Vec<Bound<'a>> {
        &self.frames[self.at]
    }

    fn names_mut(&mut self) -> &mut Vec<Bound<'a>> {
        &mut self.frames[self.at]
    }

    /// The place of a name among those of the frame being lowered.
    fn find(&self, name: &str) -> Option<usize> {
        self.names().iter().rposition(|l| l.name == name)
    }

    /// Defines a name that stands for values.
    fn define(&mut self, name: &str, ty: Ty, values: Vec<form::Value>) {
        let kept = ty.elements().is_some_and(|(_, n)| n > 0)
            && self
                .homed
                .get(&self.written)
                .is_some_and(|s| s.contains(name));
        let (values, home) = if kept {
            let (_, n) = ty.elements().expect("an array");
            let k = values.len() / n as usize;
            let kinds: Vec<form::Type> = values[..k].iter().map(|v| self.types[v.0]).collect();
            let (places, stride) = form::element(&kinds);
            let frame = self.emit(
                form::Op::Frame { bytes: n * stride },
                vec![form::Type::Address],
            )[0];
            let home = Home {
                frame,
                scalars: kinds.into_iter().zip(places).collect(),
                stride,
                size: n,
            };
            self.store_array(&home, &values);
            (Vec::new(), Some(home))
        } else {
            (values, None)
        };
        self.names_mut().push(Bound {
            name: name.to_string(),
            ty,
            values,
            func: None,
            home,
        });
    }

    /// The address `by` bytes on from `at`.
    fn moved(&mut self, at: form::Value, by: u64) -> form::Value {
        match by {
            0 => at,
            _ => {
                let by = self.int(form::Bits::B64, i128::from(by));
                self.binary(form::Binary::Add, at, by)
            }
        }
    }

    /// Writes the scalars of an array to its home.
    fn store_array(&mut self, home: &Home, values: &[form::Value]) {
        for (k, element) in values.chunks(home.scalars.len()).enumerate() {
            for (value, (ty, place)) in element.iter().zip(&home.scalars) {
                let address = self.moved(home.frame, k as u64 * home.stride + place);
                self.emit(
                    form::Op::Store {
                        ty: *ty,
                        address,
                        value: *value,
                    },
                    Vec::new(),
                );
            }
        }
    }

    /// Reads the scalars of an array from its home.
    fn load_array(&mut self, home: &Home) -> Vec<form::Value> {
        let mut all = Vec::new();
        for k in 0..home.size {
            for (ty, place) in &home.scalars {
                let address = self.moved(home.frame, k * home.stride + place);
                all.push(self.emit(form::Op::Load { ty: *ty, address }, vec![*ty])[0]);
            }
        }
        all
    }

    /// The values the name at `at` stands for.
    fn read(&mut self, at: usize) -> Vec<form::Value> {
        match self.names()[at].home.clone() {
            Some(home) => self.load_array(&home),
            None => self.names()[at].values.clone(),
        }
    }

    /// Makes the name at `at` stand for the values, which are written to its
    /// home when it has one.
    fn assign(&mut self, at: usize, values: Vec<form::Value>) {
        match self.names()[at].home.clone() {
            Some(home) => self.store_array(&home, &values),
            None => self.names_mut()[at].values = values,
        }
    }

    fn new_block(&mut self) -> usize {
        self.blocks.push(form::Block {
            params: Vec::new(),
            instructions: Vec::new(),
            end: form::End::Return(Vec::new()),
        });
        self.blocks.len() - 1
    }

    fn fresh(&mut self, ty: form::Type) -> form::Value {
        self.types.push(ty);
        form::Value(self.types.len() - 1)
    }

    /// Adds an instruction to the block being filled, and gives its results.
    fn emit(&mut self, op: form::Op, results: Vec<form::Type>) -> Vec<form::Value> {
        crate::work::step(1);
        let results: Vec<form::Value> = results.into_iter().map(|t| self.fresh(t)).collect();
        self.blocks[self.current]
            .instructions
            .push(form::Instruction {
                results: results.clone(),
                op,
                at: self.place,
            });
        results
    }

    fn constant(&mut self, constant: form::Constant, ty: form::Type) -> form::Value {
        self.emit(form::Op::Constant(constant), vec![ty])[0]
    }

    /// A constant integer of the size, which stands for the number, as its
    /// bits in two's complement when it is negative.
    fn int(&mut self, bits: form::Bits, number: i128) -> form::Value {
        let mask = if bits == form::Bits::B64 {
            u64::MAX
        } else {
            (1 << bits.count()) - 1
        };
        let n = number as u64 & mask;
        self.constant(form::Constant::Int(n), form::Type::Int(bits))
    }

    /// A float of the size whose bits are `n`.
    fn float(&mut self, bits: form::FloatBits, n: u64) -> form::Value {
        self.constant(form::Constant::Float(n), form::Type::Float(bits))
    }

    fn float_binary(
        &mut self,
        op: form::FloatBinary,
        a: form::Value,
        b: form::Value,
    ) -> form::Value {
        let ty = self.types[a.0];
        self.emit(form::Op::FloatBinary { op, a, b }, vec![ty])[0]
    }

    fn float_sqrt(&mut self, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatSqrt(value), vec![ty])[0]
    }

    fn float_round(&mut self, mode: form::Rounding, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatRound { mode, value }, vec![ty])[0]
    }

    fn float_negate(&mut self, value: form::Value) -> form::Value {
        let ty = self.types[value.0];
        self.emit(form::Op::FloatNegate(value), vec![ty])[0]
    }

    /// Whether `a` and `b` stand in the relation, as `bool`, by what floats
    /// say: a float that is not a number is none of them, but is not equal.
    fn float_compare(
        &mut self,
        op: form::FloatCompare,
        a: form::Value,
        b: form::Value,
    ) -> form::Value {
        let ty = form::Type::Int(form::Bits::B8);
        self.emit(form::Op::FloatCompare { op, a, b }, vec![ty])[0]
    }

    /// Whether the float `x` is not a number, as `x != x`.
    fn float_is_nan(&mut self, x: form::Value) -> form::Value {
        self.float_compare(form::FloatCompare::NotEqual, x, x)
    }

    /// `1 / x`, which tells `0.0` from `-0.0`, as one is an infinity and the
    /// other the negative of it.
    fn float_inverse(&mut self, x: form::Value) -> form::Value {
        let form::Type::Float(bits) = self.types[x.0] else {
            unreachable!("a float")
        };
        let one = match bits {
            form::FloatBits::F32 => 0x3f80_0000,
            form::FloatBits::F64 => 0x3ff0_0000_0000_0000,
        };
        let one = self.float(bits, one);
        self.float_binary(form::FloatBinary::Div, one, x)
    }

    /// Whether the floats `a` and `b` are the same value, as `==` says of
    /// floats: a float that is not a number equals itself, and `0.0` and
    /// `-0.0` are two values. It is worked out from `==` and `!=` of the
    /// floats alone, so that no target's choice of the bits of a float that is
    /// not a number is seen.
    fn float_equal(&mut self, a: form::Value, b: form::Value) -> form::Value {
        use form::Binary::{And, Or};
        let same = self.float_compare(form::FloatCompare::Equal, a, b);
        // Where they are equal, they are one value unless they are zeros of two
        // signs, whose inverses are two infinities.
        let (ia, ib) = (self.float_inverse(a), self.float_inverse(b));
        let inverses = self.float_compare(form::FloatCompare::Equal, ia, ib);
        let (na, nb) = (self.float_is_nan(a), self.float_is_nan(b));
        let both_nan = self.binary(And, na, nb);
        let value = self.binary(And, same, inverses);
        self.binary(Or, value, both_nan)
    }

    /// Whether the float `a` is below `b`, as `<` says of floats: `-0.0` is
    /// below `0.0`, and a float that is not a number is above every other.
    fn float_less(&mut self, a: form::Value, b: form::Value) -> form::Value {
        use form::Binary::{And, Or, Xor};
        let one = self.int(form::Bits::B8, 1);
        let below = self.float_compare(form::FloatCompare::Less, a, b);
        let same = self.float_compare(form::FloatCompare::Equal, a, b);
        let (ia, ib) = (self.float_inverse(a), self.float_inverse(b));
        let inverse_below = self.float_compare(form::FloatCompare::Less, ia, ib);
        let zeros = self.binary(And, same, inverse_below);
        let (na, nb) = (self.float_is_nan(a), self.float_is_nan(b));
        let a_number = self.binary(Xor, na, one);
        let number_before_nan = self.binary(And, a_number, nb);
        let value = self.binary(Or, below, zeros);
        self.binary(Or, value, number_before_nan)
    }

    fn float_from_int(
        &mut self,
        signed: bool,
        value: form::Value,
        to: form::FloatBits,
    ) -> form::Value {
        self.emit(
            form::Op::FloatFromInt { signed, value },
            vec![form::Type::Float(to)],
        )[0]
    }

    /// The number `op` gives of `a` and `b` with the bits that do not fit left
    /// off, and whether it did not fit, as a `bool`.
    fn overflows(
        &mut self,
        op: form::Binary,
        signed: bool,
        a: form::Value,
        b: form::Value,
    ) -> (form::Value, form::Value) {
        let ty = self.types[a.0];
        let results = self.emit(
            form::Op::Overflows { op, signed, a, b },
            vec![ty, form::Type::Int(form::Bits::B8)],
        );
        (results[0], results[1])
    }

    fn binary(&mut self, op: form::Binary, a: form::Value, b: form::Value) -> form::Value {
        let ty = self.types[a.0];
        self.emit(form::Op::Binary { op, a, b }, vec![ty])[0]
    }

    /// Whether `a` and `b` stand in the relation, as a `bool`: 1 if they do
    /// and 0 if they do not, which are the numbers of its cases.
    fn compare(&mut self, op: form::Compare, a: form::Value, b: form::Value) -> form::Value {
        let ty = form::Type::Int(form::Bits::B8);
        self.emit(form::Op::Compare { op, a, b }, vec![ty])[0]
    }

    fn widen(&mut self, signed: bool, value: form::Value) -> form::Value {
        let ty = form::Type::Int(form::Bits::B64);
        self.emit(form::Op::Widen { signed, value }, vec![ty])[0]
    }

    /// The value with the size `to`, which stands for the same number when
    /// it fits, read as signed or as unsigned, and keeps the low bits when
    /// it does not. It is the value itself when the size is the same.
    fn resize(&mut self, signed: bool, value: form::Value, to: form::Bits) -> form::Value {
        let form::Type::Int(from) = self.types[value.0] else {
            unreachable!("a whole number")
        };
        match to.count().cmp(&from.count()) {
            std::cmp::Ordering::Less => self.narrow(value, to),
            std::cmp::Ordering::Equal => value,
            std::cmp::Ordering::Greater => {
                let ty = form::Type::Int(to);
                self.emit(form::Op::Widen { signed, value }, vec![ty])[0]
            }
        }
    }

    fn narrow(&mut self, value: form::Value, to: form::Bits) -> form::Value {
        self.emit(form::Op::Narrow(value), vec![form::Type::Int(to)])[0]
    }

    fn choose(
        &mut self,
        on: form::Value,
        then: form::Value,
        otherwise: form::Value,
    ) -> form::Value {
        let ty = self.types[then.0];
        let op = form::Op::Choose {
            on,
            then,
            otherwise,
        };
        self.emit(op, vec![ty])[0]
    }

    /// The value that fills a place nothing reads.
    fn zero(&mut self, ty: form::Type) -> form::Value {
        match ty {
            form::Type::Address => self.constant(form::Constant::Null, ty),
            form::Type::Int(_) => self.constant(form::Constant::Int(0), ty),
            form::Type::Float(_) => self.constant(form::Constant::Float(0), ty),
            form::Type::Vector(_) => self.constant(form::Constant::vector(0), ty),
        }
    }

    /// New parameters of the first block, for a function's parameter.
    fn params(&mut self, types: &[form::Type]) -> Vec<form::Value> {
        let values: Vec<form::Value> = types.iter().map(|t| self.fresh(*t)).collect();
        self.blocks[0].params.extend(values.iter().copied());
        values
    }

    /// Ends the block being filled by choosing between new blocks, one for
    /// each case of the integer `on`, and gives them.
    fn switch(&mut self, on: form::Value, cases: usize) -> Vec<usize> {
        let blocks: Vec<usize> = (0..cases).map(|_| self.new_block()).collect();
        let jumps = blocks
            .iter()
            .map(|&block| form::Jump {
                block,
                args: Vec::new(),
            })
            .collect();
        self.blocks[self.current].end = form::End::Switch { on, jumps };
        blocks
    }

    /// Ends the block being filled by choosing between blocks that are made,
    /// the one at the place of the integer `on`.
    fn switch_to(&mut self, on: form::Value, blocks: Vec<usize>) {
        let jumps = blocks
            .into_iter()
            .map(|block| form::Jump {
                block,
                args: Vec::new(),
            })
            .collect();
        self.blocks[self.current].end = form::End::Switch { on, jumps };
    }

    /// Ends the block being filled by going to the block of the literal that
    /// `value`, a number of `bits` bits, equals, or to `miss` when it equals
    /// none. `literals` are the literals with their blocks, ascending and
    /// all different. The number of instructions that run does not depend on
    /// how many there are when they lie close together, which is when at
    /// most 4 places of a table are used for each, and grows with the
    /// logarithm of how many there are when they do not, as a comparison
    /// splits them into two sets that are chosen between in the same way.
    fn pick(
        &mut self,
        value: form::Value,
        signed: bool,
        bits: form::Bits,
        literals: &[(i128, usize)],
        miss: usize,
    ) {
        let count = literals.len();
        let Some(&(least, _)) = literals.first() else {
            let jump = form::Jump {
                block: miss,
                args: Vec::new(),
            };
            self.blocks[self.current].end = form::End::Jump(jump);
            return;
        };
        let span = (literals[count - 1].0 - least + 1) as u128;
        if count <= 3 {
            // The place of the literal that equals the value, or `count`.
            let mut place = self.int(form::Bits::B8, count as i128);
            for (i, (literal, _)) in literals.iter().enumerate().rev() {
                let literal = self.int(bits, *literal);
                let same = self.compare(form::Compare::Equal, value, literal);
                let here = self.int(form::Bits::B8, i as i128);
                place = self.choose(same, here, place);
            }
            let mut blocks: Vec<usize> = literals.iter().map(|(_, b)| *b).collect();
            blocks.push(miss);
            self.switch_to(place, blocks);
        } else if span <= 4 * count as u128 {
            // The distance from the least, which is the place when it is
            // below the number of places, and the place after them when not.
            let all = span == 1 << bits.count();
            let most = if all { span - 1 } else { span };
            let place_bits = if most < 1 << 8 {
                form::Bits::B8
            } else if most < 1 << 16 {
                form::Bits::B16
            } else {
                form::Bits::B32
            };
            let least_value = self.int(bits, least);
            let distance = self.binary(form::Binary::Sub, value, least_value);
            let mut place = self.resize(false, distance, place_bits);
            if !all {
                let limit = self.int(bits, span as i128);
                let inside = self.compare(form::Compare::LessU, distance, limit);
                let after = self.int(place_bits, span as i128);
                place = self.choose(inside, place, after);
            }
            let mut blocks = vec![miss; span as usize + usize::from(!all)];
            for (literal, block) in literals {
                blocks[(literal - least) as usize] = *block;
            }
            self.switch_to(place, blocks);
        } else {
            // Splits where the literals are furthest apart of the middle
            // half of them, so that each side has at most 3 in 4.
            let split = (count / 4).max(1)..=(count - count / 4).min(count - 1);
            let at = split
                .max_by_key(|&i| {
                    // The furthest apart, and the nearest the middle of those.
                    let nearness = count.abs_diff(2 * i);
                    (
                        literals[i].0 - literals[i - 1].0,
                        std::cmp::Reverse(nearness),
                    )
                })
                .expect("a split");
            let pivot = self.int(bits, literals[at].0);
            let less = if signed {
                form::Compare::LessS
            } else {
                form::Compare::LessU
            };
            let below = self.compare(less, value, pivot);
            let (low, high) = (self.new_block(), self.new_block());
            self.switch_to(below, vec![high, low]);
            self.current = low;
            self.pick(value, signed, bits, &literals[..at], miss);
            self.current = high;
            self.pick(value, signed, bits, &literals[at..], miss);
        }
    }

    /// Makes a block where the blocks that end each of `ends`, which give it
    /// values, meet, and gives its parameters. It is then the block being
    /// filled.
    fn join(
        &mut self,
        types: &[form::Type],
        ends: Vec<(usize, Vec<form::Value>)>,
    ) -> Vec<form::Value> {
        let join = self.new_block();
        let params: Vec<form::Value> = types.iter().map(|t| self.fresh(*t)).collect();
        self.blocks[join].params = params.clone();
        for (block, args) in ends {
            self.blocks[block].end = form::End::Jump(form::Jump { block: join, args });
        }
        self.current = join;
        params
    }
}

/// How an enum holds its cases' parts: its places after the case number,
/// and, for each case, the place of each scalar of what it holds.
struct Layout {
    places: Vec<form::Type>,
    cases: Vec<Vec<usize>>,
}

/// Where each block of a `match` ends, and what the names defined before it
/// were then.
struct Leaf {
    block: usize,
    gives: Vec<form::Value>,
    names: Vec<Vec<Vec<form::Value>>>,
}

/// Patterns still to be matched, one for each value, where `None` matches
/// anything.
type Patterns<'p> = Vec<Option<&'p Pattern>>;

/// A pattern still to be matched: the block it leads to, what is left of the
/// pattern, one for each value still to look at, and the names bound so far,
/// each with its type and its values.
#[derive(Clone)]
struct Row<'p> {
    arm: usize,
    patterns: Patterns<'p>,
    binds: Vec<(String, Ty, Vec<form::Value>)>,
}

/// What every block of a `match` being lowered shares: its blocks, the types
/// that stand for the type parameters, the types of what it gives, and how
/// many names each frame held before it.
struct Arms<'a, 'p> {
    arms: &'a [Arm],
    env: &'p [Ty],
    types: Vec<form::Type>,
    before: Vec<usize>,
    /// What the names defined before it stood for when it began.
    was: &'p [Vec<Vec<form::Value>>],
}

impl<'a> Lowering<'a> {
    /// The types of the scalars a value of the type is lowered to: an
    /// address and a length for each text, those of each part for a struct
    /// and each element for a tuple, for an enum the number of its case and
    /// its places, and none for a function, whose calls are lowered in
    /// place.
    fn scalars(&self, ty: &Ty) -> Vec<form::Type> {
        let mut all = Vec::new();
        self.scalars_into(ty, &mut |t| all.push(t));
        all
    }

    /// Whether a value of the type is the address of a node of its scalars,
    /// as a struct or an enum that holds itself with no `List` between is.
    fn boxed(&self, ty: &Ty) -> bool {
        let defs = self.typed.defs;
        match ty {
            Ty::Struct(s, _) => defs.boxed[*s],
            Ty::Enum(e, _) => defs.boxed_enums[*e],
            _ => false,
        }
    }

    /// The scalars a node of the type holds, which are those a value of it
    /// is lowered to when it is not kept in a node.
    fn inner_scalars(&self, ty: &Ty) -> Vec<form::Type> {
        let mut all = Vec::new();
        self.unboxed_into(ty, &mut |t| all.push(t));
        all
    }

    /// The scalars of a value of the type, given its values: those its node
    /// holds, read from it, when it is kept in one, and its values otherwise.
    fn open(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) -> Vec<form::Value> {
        if !self.boxed(ty) {
            return values.to_vec();
        }
        let scalars = self.inner_scalars(ty);
        let (places, _) = form::element(&scalars);
        let at: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        self.load(out, values[0], &at)
    }

    /// The values of a value of the type, given its scalars: the address of
    /// a node they are stored in, asked of `alloc` as one element of a list
    /// is, when it is kept in one, and its scalars otherwise.
    fn close(&mut self, out: &mut Out<'a>, ty: &Ty, scalars: Vec<form::Value>) -> Vec<form::Value> {
        if !self.boxed(ty) {
            return scalars;
        }
        let (places, stride) = form::element(&self.inner_scalars(ty));
        let bytes = out.int(form::Bits::B64, i128::from(stride.max(1)));
        let start = out.emit(
            form::Op::System {
                call: form::System::Allocate,
                args: vec![bytes],
            },
            vec![form::Type::Address],
        )[0];
        for (value, place) in scalars.into_iter().zip(places) {
            let address = match place {
                0 => start,
                _ => {
                    let by = out.int(form::Bits::B64, i128::from(place));
                    out.binary(form::Binary::Add, start, by)
                }
            };
            let ty = out.types[value.0];
            out.emit(form::Op::Store { ty, address, value }, Vec::new());
        }
        vec![start]
    }

    /// Gives each scalar of the type to `put`, in order.
    fn scalars_into(&self, ty: &Ty, put: &mut dyn FnMut(form::Type)) {
        if self.boxed(ty) {
            put(form::Type::Address);
            return;
        }
        self.unboxed_into(ty, put);
    }

    /// Gives each scalar of the type to `put`, in order, as a value of it
    /// that is not kept in a node is lowered to.
    fn unboxed_into(&self, ty: &Ty, put: &mut dyn FnMut(form::Type)) {
        let defs = self.typed.defs;
        match ty {
            Ty::Text | Ty::Slice(_) => {
                put(form::Type::Address);
                put(form::Type::Int(form::Bits::B64));
            }
            Ty::List(_) => {
                put(form::Type::Address);
                put(form::Type::Int(form::Bits::B64));
                put(form::Type::Int(form::Bits::B64));
            }
            // A range of more than 64 bits is two words, the low one first.
            Ty::Int(t) if t.wide() => {
                put(form::Type::Int(form::Bits::B64));
                put(form::Type::Int(form::Bits::B64));
            }
            Ty::Int(t) => put(form::Type::Int(bits_of(*t))),
            Ty::Float(f) => put(form::Type::Float(float_bits(*f))),
            Ty::Struct(s, args) => {
                for f in &defs.fields[*s] {
                    self.scalars_into(&f.subst(args), put);
                }
            }
            Ty::Tuple(items) => {
                for t in items {
                    self.scalars_into(t, put);
                }
            }
            Ty::Array(..) | Ty::Matrix(..) => {
                let (item, n) = ty.elements().expect("an array");
                for _ in 0..n {
                    self.scalars_into(item, put);
                }
            }
            Ty::Enum(e, args) => {
                put(form::Type::Int(form::Bits::B8));
                for place in self.layout(*e, args).places {
                    put(place);
                }
            }
            Ty::Param(_) | Ty::Fn(_) | Ty::Named(_) | Ty::Nothing | Ty::Unknown | Ty::Flex(_) => {}
        }
    }

    /// How many scalars a value of the type is lowered to.
    fn size(&self, ty: &Ty) -> usize {
        let mut n = 0;
        self.scalars_into(ty, &mut |_| n += 1);
        n
    }

    /// The places of an enum, as the rule in the head of this file gives.
    fn layout(&self, e: usize, args: &[Ty]) -> Layout {
        let defs = self.typed.defs;
        let mut held = Vec::new();
        for t in &defs.cases[e] {
            held.push(match t {
                Some(t) => self.scalars(&t.subst(args)),
                None => Vec::new(),
            });
        }
        // Each scalar type in the order it first appears, with the most
        // places of it that a case needs.
        let mut kinds: Vec<(form::Type, usize)> = Vec::new();
        for scalars in &held {
            let mut counts: Vec<(form::Type, usize)> = Vec::new();
            for s in scalars {
                match counts.iter_mut().find(|(t, _)| t == s) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((*s, 1)),
                }
            }
            for (t, n) in counts {
                match kinds.iter_mut().find(|(k, _)| *k == t) {
                    Some((_, most)) => *most = (*most).max(n),
                    None => kinds.push((t, n)),
                }
            }
        }
        let mut places = Vec::new();
        let mut start = Vec::new();
        for (t, n) in &kinds {
            start.push(places.len());
            places.extend(std::iter::repeat_n(*t, *n));
        }
        let cases = held
            .iter()
            .map(|scalars| {
                let mut used = vec![0; kinds.len()];
                scalars
                    .iter()
                    .map(|s| {
                        let k = kinds.iter().position(|(t, _)| t == s).expect("a kind");
                        used[k] += 1;
                        start[k] + used[k] - 1
                    })
                    .collect()
            })
            .collect();
        Layout { places, cases }
    }

    /// The values of each element of a tuple of the types `items`, from the
    /// values of the tuple.
    fn elements(&self, items: &[Ty], values: &[form::Value]) -> Vec<Vec<form::Value>> {
        let mut at = 0;
        let mut all = Vec::new();
        for t in items {
            let size = self.size(t);
            at += size;
            all.push(values[at - size..at].to_vec());
        }
        all
    }

    /// Makes each bare name in a pattern of a binding stand for the values
    /// it matches: a name defined before it, which is a `mut`, from then on,
    /// and any other as a new name.
    fn bind(&self, out: &mut Out<'a>, pattern: &Pattern, ty: &Ty, values: Vec<form::Value>) {
        match pattern {
            Pattern::Bind { name, pos, var } => {
                let key = super::ownership::discard_slot(name, *pos, var.is_some());
                match out.find(&key) {
                    Some(at) => out.assign(at, values),
                    None => out.define(&key, ty.clone(), values),
                }
            }
            Pattern::Tuple { items, .. } => {
                let Ty::Tuple(of) = ty else {
                    unreachable!("checked")
                };
                for ((item, t), values) in items.iter().zip(of).zip(self.elements(of, &values)) {
                    self.bind(out, item, t, values);
                }
            }
            Pattern::Case { .. }
            | Pattern::List { .. }
            | Pattern::Number { .. }
            | Pattern::Text { .. } => {
                unreachable!("checked")
            }
        }
    }

    /// Where the values of a field, or of a field of a field for each
    /// further name, are among the values of a value of the type, and how
    /// many there are.
    fn offset(&self, ty: &Ty, fields: &[(String, Pos)]) -> (usize, usize) {
        let mut ty = ty.clone();
        let mut start = 0;
        for (name, _) in fields {
            let Ty::Struct(s, args) = ty else {
                unreachable!("checked")
            };
            let defs = self.typed.defs;
            let mut found = None;
            for (field, t) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
                let t = t.subst(&args);
                if &field.name == name {
                    found = Some(t);
                    break;
                }
                start += self.size(&t);
            }
            ty = found.expect("checked");
        }
        (start, self.size(&ty))
    }

    /// Whether a field of a field, for each name, of a value of the type is
    /// reached through a value kept in a node.
    fn through_node(&self, ty: &Ty, fields: &[(String, Pos)]) -> bool {
        let mut ty = ty.clone();
        for (name, _) in fields {
            if self.boxed(&ty) {
                return true;
            }
            let Ty::Struct(s, args) = ty else {
                unreachable!("checked")
            };
            let defs = self.typed.defs;
            let at = (defs.file.structs[s].fields.iter())
                .position(|f| &f.name == name)
                .expect("checked");
            ty = defs.fields[s][at].subst(&args);
        }
        false
    }

    /// The values of a value of the type with the field of a field, for each
    /// name, given `value`, each value on the way that is kept in a node
    /// built again in a new one.
    fn replaced(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        fields: &[(String, Pos)],
        value: Vec<form::Value>,
    ) -> Vec<form::Value> {
        let Some((first, rest)) = fields.split_first() else {
            return value;
        };
        let mut inner = self.open(out, ty, values);
        let (start, size) = self.offset(ty, std::slice::from_ref(first));
        let Ty::Struct(s, args) = ty else {
            unreachable!("checked")
        };
        let defs = self.typed.defs;
        let at = (defs.file.structs[*s].fields.iter())
            .position(|f| f.name == first.0)
            .expect("checked");
        let part = defs.fields[*s][at].subst(args);
        let held = inner[start..start + size].to_vec();
        let changed = self.replaced(out, &part, &held, rest, value);
        inner.splice(start..start + size, changed);
        self.close(out, ty, inner)
    }

    /// The place of a copy in the program, which it takes if it has none.
    fn place(&mut self, body: Body) -> usize {
        let found = match &body {
            Body::Copy(instance) => self.copies.get(instance).copied(),
            Body::Under(instance, ids) => {
                self.unders.get(&(instance.clone(), ids.clone())).copied()
            }
            Body::Runtime(kind) => (self.runtimes.iter())
                .find(|(k, _)| k == kind)
                .map(|&(_, at)| at),
            Body::PollAny => self.poll_any,
            Body::Detach(ty, asked) => (self.detaches.iter())
                .find(|(t, a, _)| t == ty && a == asked)
                .map(|&(_, _, at)| at),
            Body::DrawnAt(ty) => (self.drawn_ats.iter())
                .find(|(t, _)| t == ty)
                .map(|&(_, at)| at),
            Body::Lambda(_) | Body::Starter(_) => None,
        };
        found.unwrap_or_else(|| self.add(body))
    }

    /// Puts a body at the end of the program's functions.
    fn add(&mut self, body: Body) -> usize {
        let at = self.bodies.len();
        match &body {
            Body::Copy(instance) => {
                self.copies.insert(instance.clone(), at);
            }
            Body::Under(instance, ids) => {
                self.unders.insert((instance.clone(), ids.clone()), at);
            }
            Body::Runtime(kind) => self.runtimes.push((kind.clone(), at)),
            Body::PollAny => self.poll_any = Some(at),
            Body::Detach(ty, asked) => self.detaches.push((ty.clone(), *asked, at)),
            Body::DrawnAt(ty) => self.drawn_ats.push((ty.clone(), at)),
            Body::Lambda(_) | Body::Starter(_) => {}
        }
        self.bodies.push(body);
        at
    }

    /// Calls the function of the runtime, which gives the values it gives.
    fn call_runtime(
        &mut self,
        out: &mut Out<'a>,
        kind: Runtime,
        args: Vec<form::Value>,
        results: Vec<form::Type>,
    ) -> Vec<form::Value> {
        let function = self.place(Body::Runtime(kind));
        out.emit(form::Op::Call { function, args }, results)
    }

    /// What a given implementation is, as the map of an executable names it.
    fn given_name(&self, k: usize, fi: usize) -> &'static str {
        let defs = self.typed.defs;
        if k == defs.function {
            ["function_name", "function_about", "function_call"][fi]
        } else if defs.serialize == Some(k) {
            "serialize"
        } else if defs.deserialize == Some(k) {
            "deserialize"
        } else if defs.describe == Some(k) {
            "describe"
        } else if defs.from_text == Some(k) {
            "from_text"
        } else if k == defs.convert() {
            "convert"
        } else if k == defs.fmt {
            "fmt"
        } else if k == defs.repr {
            "repr"
        } else if k == defs.ord() {
            "ord"
        } else if k == defs.hash() {
            "hash"
        } else {
            "eq"
        }
    }

    /// `true` or `false`.
    fn truth(&self, out: &mut Out<'a>, value: bool) -> form::Value {
        let defs = self.typed.defs;
        let name = if value { "true" } else { "false" };
        let case = defs.case_of(defs.boolean, name).expect("a case");
        out.constant(
            form::Constant::Int(case as u64),
            form::Type::Int(form::Bits::B8),
        )
    }

    /// The values of the names that outlive a body, `limits` of each frame.
    fn names_now(&self, out: &Out<'a>, limits: &[usize]) -> Vec<Vec<Vec<form::Value>>> {
        (limits.iter().enumerate())
            .map(|(f, &n)| {
                out.frames[f][..n]
                    .iter()
                    .map(|b| b.values.clone())
                    .collect()
            })
            .collect()
    }

    /// `.go` or `.stop`, of the prelude's `Flow`.
    fn flow(&self, out: &mut Out<'a>, stop: bool) -> form::Value {
        let defs = self.typed.defs;
        let name = if stop { "stop" } else { "go" };
        let case = defs.case_of(defs.flow, name).expect("a case");
        out.constant(form::Constant::Int(case as u64), BYTE)
    }

    /// Where the block of a `loop` over a value keeps what a `return` in it
    /// gives, if it has one.
    fn kept_of(&self, out: &Out<'a>, l: &Loop) -> Option<Kept> {
        has_return(&l.body).then(|| Kept {
            frame: out.at,
            ran: out.find(KEPT_RAN).expect("kept"),
            value: out.find(KEPT_VALUE).expect("kept"),
        })
    }

    /// Whether no part of a value of the type is a child.
    fn holds_none(&self, ty: &Ty) -> bool {
        !self.holds_child(ty, &mut Vec::new())
    }

    fn holds_child(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        let defs = self.typed.defs;
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if Some(*s) == defs.task => return true,
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
                .map(|t| t.subst(args))
                .collect(),
            Ty::Tuple(items)
            | Ty::Array(items, _)
            | Ty::Matrix(items, _)
            | Ty::List(items)
            | Ty::Slice(items) => items.clone(),
            _ => return false,
        };
        // A type that holds itself holds a child where its other parts do.
        if seen.contains(ty) {
            return false;
        }
        seen.push(ty.clone());
        let any = parts.iter().any(|t| self.holds_child(t, seen));
        seen.pop();
        any
    }

    /// Whether a value of the type holds a handle of `net`, or a file of `fs`.
    fn holds_handle(&self, ty: &Ty, seen: &mut Vec<Ty>) -> bool {
        let defs = self.typed.defs;
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if defs.handles.iter().any(|(h, _)| h == s) => return true,
            Ty::Struct(s, _) if defs.files.iter().any(|(h, _)| h == s) => return true,
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Enum(e, args) => (defs.cases[*e].iter().flatten())
                .map(|t| t.subst(args))
                .collect(),
            Ty::Tuple(items)
            | Ty::Array(items, _)
            | Ty::Matrix(items, _)
            | Ty::List(items)
            | Ty::Slice(items) => items.clone(),
            _ => return false,
        };
        if seen.contains(ty) {
            return false;
        }
        seen.push(ty.clone());
        let any = parts.iter().any(|t| self.holds_handle(t, seen));
        seen.pop();
        any
    }

    /// Ends each handle of `net`, and each file of `fs`, that a value holds, through
    /// the handler in force, where a task that was asked to end leaves.
    fn close_value(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        let defs = self.typed.defs;
        let values = &self.open(out, ty, values)[..];
        if !self.holds_handle(ty, &mut Vec::new()) {
            return;
        }
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if let Some((_, end)) = defs.handles.iter().find(|(h, _)| h == s) => {
                self.end_handle(out, "net", end, ty, values);
                return;
            }
            Ty::Struct(s, _) if let Some((_, end)) = defs.files.iter().find(|(h, _)| h == s) => {
                self.end_handle(out, "fs", end, ty, values);
                return;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Tuple(items) => items.clone(),
            Ty::Array(..) | Ty::Matrix(..) => {
                let (item, n) = ty.elements().expect("an array");
                vec![item.clone(); n as usize]
            }
            Ty::List(of) | Ty::Slice(of) => {
                self.close_elements(out, &of[0], values);
                return;
            }
            Ty::Enum(e, args) => {
                let layout = self.layout(*e, args);
                let holds: Vec<Option<Ty>> = (defs.cases[*e].iter())
                    .map(|t| t.as_ref().map(|t| t.subst(args)))
                    .collect();
                let on = out.switch(values[0], holds.len());
                let mut ends = Vec::new();
                for (k, held) in holds.iter().enumerate() {
                    out.current = on[k];
                    if let Some(held) = held {
                        let payload: Vec<form::Value> =
                            layout.cases[k].iter().map(|&p| values[1 + p]).collect();
                        self.close_value(out, held, &payload);
                    }
                    ends.push((out.current, Vec::new()));
                }
                out.join(&[], ends);
                return;
            }
            _ => return,
        };
        let mut at = 0;
        for part in &parts {
            let size = self.size(part);
            self.close_value(out, part, &values[at..at + size]);
            at += size;
        }
    }

    /// Drops what the checker found dropped at the site.
    fn drop_at(&mut self, out: &mut Out<'a>, site: Site) {
        let Some(items) = self.typed.drops.at.get(&site) else {
            return;
        };
        for item in items {
            let Some(at) = out.find(&item.name) else {
                continue;
            };
            let bound = &out.names()[at];
            let handles = self.asking && self.holds_handle(&bound.ty, &mut Vec::new());
            if bound.home.is_some() || (self.holds_none(&bound.ty) && !handles) {
                continue;
            }
            let (ty, values) = (bound.ty.clone(), bound.values.clone());
            let Some((ty, values)) = self.part_values(out, &ty, &values, &item.part) else {
                continue;
            };
            self.drop_except(out, &ty, &values, &item.except);
            if handles {
                self.closing = true;
                self.drop_except(out, &ty, &values, &item.except);
                self.closing = false;
            }
        }
    }

    /// The type and the values of the part of a value of the type that the
    /// fields name, read from the node of each part on the way that is kept in
    /// one.
    fn part_values(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        fields: &[String],
    ) -> Option<(Ty, Vec<form::Value>)> {
        let (mut ty, mut values) = (ty.clone(), values.to_vec());
        for field in fields {
            let opened = self.open(out, &ty, &values);
            let (start, size, part) = self.part_of(&ty, std::slice::from_ref(field))?;
            values = opened[start..start + size].to_vec();
            ty = part;
        }
        Some((ty, values))
    }

    /// Where the part of a value of the type that the fields name is among its
    /// scalars, how many there are, and its type.
    fn part_of(&self, ty: &Ty, fields: &[String]) -> Option<(usize, usize, Ty)> {
        let defs = self.typed.defs;
        let (mut ty, mut start) = (ty.clone(), 0);
        for field in fields {
            let parts: Vec<(String, Ty)> = match &ty {
                Ty::Struct(s, args) => (defs.file.structs[*s].fields.iter())
                    .zip(&defs.fields[*s])
                    .map(|(f, t)| (f.name.clone(), t.subst(args)))
                    .collect(),
                Ty::Tuple(items) => (items.iter().enumerate())
                    .map(|(k, t)| (k.to_string(), t.clone()))
                    .collect(),
                _ => return None,
            };
            let mut found = None;
            for (name, t) in parts {
                if name == *field {
                    found = Some(t);
                    break;
                }
                start += self.size(&t);
            }
            ty = found?;
        }
        let size = self.size(&ty);
        Some((start, size, ty))
    }

    /// Detaches each child a value holds but for the fields in `except`, which
    /// were handed on.
    fn drop_except(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        values: &[form::Value],
        except: &[Vec<String>],
    ) {
        if except.is_empty() {
            self.drop_value(out, ty, values);
            return;
        }
        if except.iter().any(Vec::is_empty) {
            return;
        }
        let values = &self.open(out, ty, values)[..];
        let defs = self.typed.defs;
        let parts: Vec<(String, Ty)> = match ty {
            Ty::Struct(s, args) => (defs.file.structs[*s].fields.iter())
                .zip(&defs.fields[*s])
                .map(|(f, t)| (f.name.clone(), t.subst(args)))
                .collect(),
            Ty::Tuple(items) => (items.iter().enumerate())
                .map(|(k, t)| (k.to_string(), t.clone()))
                .collect(),
            _ => return,
        };
        let mut at = 0;
        for (name, part) in parts {
            let size = self.size(&part);
            let inside: Vec<Vec<String>> = (except.iter())
                .filter(|e| e[0] == name)
                .map(|e| e[1..].to_vec())
                .collect();
            let held = values[at..at + size].to_vec();
            self.drop_except(out, &part, &held, &inside);
            at += size;
        }
    }

    /// Detaches each child a value holds, as it is dropped, with the function
    /// the compiler writes for its type.
    fn drop_value(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        if self.closing {
            self.close_value(out, ty, values);
            return;
        }
        if self.holds_none(ty) {
            return;
        }
        let function = self.place(Body::Detach(ty.clone(), self.asking));
        out.emit(
            form::Op::Call {
                function,
                args: values.to_vec(),
            },
            Vec::new(),
        );
    }

    /// The function that detaches each child that a value of the type holds,
    /// which takes its scalars. It follows the type as deep as it goes, by the
    /// function it calls for each part, which a type that holds itself calls
    /// for its own.
    fn detach_function(&mut self, ty: &Ty, asked: bool) -> form::Function {
        let before = std::mem::replace(&mut self.asking, asked);
        let mut out = Out::new();
        let values = out.params(&self.scalars(ty));
        self.detach_parts(&mut out, ty, &values);
        self.asking = before;
        out.blocks[out.current].end = form::End::Return(Vec::new());
        form::Function {
            types: out.types,
            results: Vec::new(),
            blocks: out.blocks,
            cold: false,
            name: String::new(),
        }
    }

    fn detach_parts(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        let defs = self.typed.defs;
        let values = &self.open(out, ty, values)[..];
        let parts: Vec<Ty> = match ty {
            Ty::Struct(s, _) if Some(*s) == defs.task => {
                self.detach(out, values[0]);
                return;
            }
            Ty::Struct(s, args) => defs.fields[*s].iter().map(|t| t.subst(args)).collect(),
            Ty::Tuple(items) => items.clone(),
            Ty::Array(..) | Ty::Matrix(..) => {
                let (item, n) = ty.elements().expect("an array");
                vec![item.clone(); n as usize]
            }
            Ty::List(of) | Ty::Slice(of) => {
                self.detach_elements(out, &of[0], values);
                return;
            }
            Ty::Enum(e, args) => {
                let layout = self.layout(*e, args);
                let holds: Vec<Option<Ty>> = (defs.cases[*e].iter())
                    .map(|t| t.as_ref().map(|t| t.subst(args)))
                    .collect();
                let on = out.switch(values[0], holds.len());
                let mut ends = Vec::new();
                for (k, held) in holds.iter().enumerate() {
                    out.current = on[k];
                    if let Some(held) = held.as_ref().filter(|t| !self.holds_none(t)) {
                        let payload: Vec<form::Value> =
                            layout.cases[k].iter().map(|&p| values[1 + p]).collect();
                        self.call_detach(out, held, &payload);
                    }
                    ends.push((out.current, Vec::new()));
                }
                out.join(&[], ends);
                return;
            }
            _ => return,
        };
        let mut at = 0;
        for part in &parts {
            let size = self.size(part);
            self.call_detach(out, part, &values[at..at + size]);
            at += size;
        }
    }

    /// Calls the function that detaches the children of a part, if it holds
    /// any.
    fn call_detach(&mut self, out: &mut Out<'a>, ty: &Ty, values: &[form::Value]) {
        if self.holds_none(ty) {
            return;
        }
        if matches!(ty, Ty::Struct(s, _) if Some(*s) == self.typed.defs.task) {
            self.detach(out, values[0]);
            return;
        }
        self.drop_value(out, ty, values);
    }

    /// Detaches the children of each element of a list or a slice, whose
    /// address and size are the first two of `values`.
    fn detach_elements(&mut self, out: &mut Out<'a>, element: &Ty, values: &[form::Value]) {
        if self.holds_none(element) {
            return;
        }
        let word = form::Type::Int(form::Bits::B64);
        let scalars = self.scalars(element);
        let (places, stride) = form::element(&scalars);
        let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        let stride = out.int(form::Bits::B64, i128::from(stride));
        let zero = out.int(form::Bits::B64, 0);
        let header = out.new_block();
        let i = out.fresh(word);
        out.blocks[header].params = vec![i];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![zero],
        });
        out.current = header;
        let more = out.compare(form::Compare::LessU, i, values[1]);
        let arms = out.switch(more, 2);
        let done = arms[0];
        out.current = arms[1];
        let offset = out.binary(form::Binary::Mul, i, stride);
        let at = out.binary(form::Binary::Add, values[0], offset);
        let held = self.load(out, at, &places);
        self.call_detach(out, element, &held);
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, i, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });
        out.current = done;
    }

    /// Ends the handles of each element of a list or a slice, whose address and
    /// size are the first two of `values`, one element after another.
    fn close_elements(&mut self, out: &mut Out<'a>, element: &Ty, values: &[form::Value]) {
        if !self.holds_handle(element, &mut Vec::new()) {
            return;
        }
        let word = form::Type::Int(form::Bits::B64);
        let scalars = self.scalars(element);
        let (places, stride) = form::element(&scalars);
        let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
        let stride = out.int(form::Bits::B64, i128::from(stride));
        let zero = out.int(form::Bits::B64, 0);
        let header = out.new_block();
        let i = out.fresh(word);
        out.blocks[header].params = vec![i];
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![zero],
        });
        out.current = header;
        let more = out.compare(form::Compare::LessU, i, values[1]);
        let arms = out.switch(more, 2);
        let done = arms[0];
        out.current = arms[1];
        let offset = out.binary(form::Binary::Mul, i, stride);
        let at = out.binary(form::Binary::Add, values[0], offset);
        let held = self.load(out, at, &places);
        self.close_value(out, element, &held);
        let one = out.int(form::Bits::B64, 1);
        let next = out.binary(form::Binary::Add, i, one);
        out.blocks[out.current].end = form::End::Jump(form::Jump {
            block: header,
            args: vec![next],
        });
        out.current = done;
    }

    /// Marks the child with the number `number` as detached, in the word of its
    /// frame that its scheduler keeps its state in, so that the scheduler gives
    /// its frame and its stack back to the pool once it has ended, or at once if
    /// it has. It is `__set_word(number, 1, __word(number, 1) | 8)`.
    fn detach(&mut self, out: &mut Out<'a>, number: form::Value) {
        let word = form::Type::Int(form::Bits::B64);
        let slot = out.emit(form::Op::Frame { bytes: 8 }, vec![form::Type::Address])[0];
        out.emit(
            form::Op::Store {
                ty: word,
                address: slot,
                value: number,
            },
            Vec::new(),
        );
        let frame = out.emit(
            form::Op::Load {
                ty: form::Type::Address,
                address: slot,
            },
            vec![form::Type::Address],
        )[0];
        let by = out.int(form::Bits::B64, form::SCHEDULER_AT as i128 + 8);
        let address = out.binary(form::Binary::Add, frame, by);
        let state = out.emit(form::Op::Load { ty: word, address }, vec![word])[0];
        let mark = out.int(
            form::Bits::B64,
            if self.asking {
                8 | form::CANCEL as i128
            } else {
                8
            },
        );
        let marked = out.binary(form::Binary::Or, state, mark);
        out.emit(
            form::Op::Store {
                ty: word,
                address,
                value: marked,
            },
            Vec::new(),
        );
    }

    /// Says that what the assignment of `name` gives is kept in the region of the
    /// state of the handler whose operation is being lowered, where `name` is a
    /// name of that state that holds memory.
    fn keep_in_region(&mut self, out: &mut Out<'a>, name: &str, kept: &[form::Value]) {
        let Some((region, depth)) = self.region_for(out, name) else {
            return;
        };
        let mut args = vec![region, out.int(form::Bits::B64, depth as i128)];
        args.extend(kept.iter().copied());
        out.emit(
            form::Op::System {
                call: form::System::RegionKeep,
                args,
            },
            Vec::new(),
        );
    }

    /// Lowers the statements of a block, and gives the values of the last
    /// if it is an expression.
    fn block(&mut self, out: &mut Out<'a>, stmts: &'a [Stmt], env: &[Ty]) -> Vec<form::Value> {
        let regions = out.regions.len();
        let mut result = Vec::new();
        for stmt in stmts {
            let outer = out.place;
            out.place = self.place_of(
                out,
                match stmt {
                    Stmt::Define { pos, .. } | Stmt::Assign { pos, .. } => *pos,
                    Stmt::Destructure { pattern, .. } => pattern.pos(),
                    Stmt::Expr(value) => value.pos(),
                },
            );
            result = match stmt {
                Stmt::Define {
                    name,
                    pos,
                    var,
                    value,
                    ..
                } => {
                    // A name stands for the values it is bound to, so a
                    // binding needs no instruction of its own. A block runs
                    // its statements once each, in order, so an assignment
                    // makes the name stand for the new values from then
                    // on, and a name bound to the old ones keeps them.
                    let key = super::ownership::discard_slot(name, *pos, *var);
                    self.defining_frame =
                        matches!(value, Expr::Call(c) if crate::check::frames::is_frame_call(c));
                    let written = value;
                    let (ty, value) = self.expr(out, value, env);
                    // What gives a function with a name is that function, whatever
                    // the call that gives it is lowered to.
                    let ty = match self.typed.types.get(&addr(written)).map(|t| t.subst(env)) {
                        Some(named @ Ty::Named(_)) => named,
                        _ => ty,
                    };
                    self.defining_frame = false;
                    self.keep_in_region(out, &key, &value);
                    // A `mut` that is bound again drops the value it held.
                    self.drop_at(out, Site::Replace(addr(stmt)));
                    let made = self.made_frame.take();
                    // A name bound to a function with a name holds that function,
                    // which is called, passed, and returned by its name.
                    let func = match &ty {
                        Ty::Named(g) => Some(Func::Named(Instance {
                            template: Template::Free(*g),
                            args: Vec::new(),
                        })),
                        _ => None,
                    };
                    match out.find(&key) {
                        Some(at) => out.assign(at, value),
                        None => out.define(&key, ty, value),
                    }
                    if func.is_some() {
                        let at = out.find(&key).expect("defined");
                        out.names_mut()[at].func = func;
                    }
                    if let Some(k) = made {
                        out.roots.push((key.into_owned(), k));
                    }
                    Vec::new()
                }
                Stmt::Assign {
                    name,
                    fields,
                    at: element,
                    value,
                    ..
                } => {
                    // What is built to be kept in the state of a handler is built
                    // in the region of that state.
                    let (_, value) = self.expr(out, value, env);
                    self.keep_in_region(out, name, &value);
                    // The value the name held is dropped where another takes
                    // its place.
                    self.drop_at(out, Site::Replace(addr(stmt)));
                    let at = out.find(name).expect("checked");
                    // An array that is kept in the frame is written there.
                    if let Some(home) = out.names()[at].home.clone() {
                        match element {
                            None => out.store_array(&home, &value),
                            Some(element) => {
                                let array = self.typed.type_of(&element.0, env);
                                let address = match self.constant_index(&array, &element.1, env) {
                                    Some(at) => out.moved(home.frame, at as u64 * home.stride),
                                    None => self.element_address(
                                        out,
                                        home.frame,
                                        home.stride,
                                        (&array, &element.1),
                                        env,
                                    ),
                                };
                                for ((ty, place), value) in home.scalars.iter().zip(&value) {
                                    let to = out.moved(address, *place);
                                    out.emit(
                                        form::Op::Store {
                                            ty: *ty,
                                            address: to,
                                            value: *value,
                                        },
                                        Vec::new(),
                                    );
                                }
                            }
                        }
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    // A part of a value kept in a node is changed in new nodes.
                    let ty = out.names()[at].ty.clone();
                    if element.is_none() && self.through_node(&ty, fields) {
                        let held = out.read(at);
                        let changed = self.replaced(out, &ty, &held, fields, value);
                        out.assign(at, changed);
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    // An element of a list is written where the list holds it,
                    // as the list is held by this name alone.
                    if let Some(element) = element
                        && let list @ Ty::List(_) = self.typed.type_of(&element.0, env)
                    {
                        let held = self.expr(out, &element.0, env).1;
                        let (at, number) = self.expr(out, &element.1, env);
                        let place = match at {
                            Ty::Int(t) if bits_of(t) == form::Bits::B64 => number[0],
                            _ => out.widen(false, number[0]),
                        };
                        let scalars = self.element(&list);
                        let (places, stride) = form::element(&scalars);
                        let width = out.int(form::Bits::B64, i128::from(stride));
                        let offset = out.binary(form::Binary::Mul, place, width);
                        let address = out.binary(form::Binary::Add, held[0], offset);
                        for ((ty, place), value) in scalars.iter().zip(places).zip(&value) {
                            let to = out.moved(address, place);
                            out.emit(
                                form::Op::Store {
                                    ty: *ty,
                                    address: to,
                                    value: *value,
                                },
                                Vec::new(),
                            );
                        }
                        out.place = outer;
                        result = Vec::new();
                        continue;
                    }
                    let (mut start, mut size) = self.offset(&ty, fields);
                    let mut value = value;
                    if let Some(element) = element {
                        let array = self.typed.type_of(&element.0, env);
                        let (of, n) = array.elements().expect("checked");
                        let one = size / n as usize;
                        match self.constant_index(&array, &element.1, env) {
                            Some(place) => {
                                start += place * one;
                                size = one;
                            }
                            None => {
                                // The array is written to the frame, the element
                                // is stored in it, and the array is read back.
                                let held = out.names()[at].values[start..start + size].to_vec();
                                let (frame, scalars, stride) =
                                    self.written_to_frame(out, of, n, &held);
                                let address = self.element_address(
                                    out,
                                    frame,
                                    stride,
                                    (&array, &element.1),
                                    env,
                                );
                                for ((ty, place), value) in scalars.iter().zip(&value) {
                                    let to = match place {
                                        0 => address,
                                        _ => {
                                            let by = out.int(form::Bits::B64, i128::from(*place));
                                            out.binary(form::Binary::Add, address, by)
                                        }
                                    };
                                    out.emit(
                                        form::Op::Store {
                                            ty: *ty,
                                            address: to,
                                            value: *value,
                                        },
                                        Vec::new(),
                                    );
                                }
                                let mut back = Vec::new();
                                for k in 0..n {
                                    let base = out.int(form::Bits::B64, (k * stride) as i128);
                                    let at = out.binary(form::Binary::Add, frame, base);
                                    back.extend(self.load(out, at, &scalars));
                                }
                                // What is assigned is the array, as it was read back.
                                value = back;
                            }
                        }
                    }
                    out.names_mut()[at]
                        .values
                        .splice(start..start + size, value);
                    Vec::new()
                }
                Stmt::Destructure { pattern, value, .. } => {
                    let (ty, value) = self.expr(out, value, env);
                    self.bind(out, pattern, &ty, value);
                    Vec::new()
                }
                Stmt::Expr(value) => self.expr(out, value, env).1,
            };
            out.place = outer;
        }
        // What the block owns and did not hand on ends with it.
        if let Some(last) = stmts.last() {
            self.drop_at(out, Site::After(addr(last)));
        }
        self.end_regions(out, regions, &result);
        result
    }

    /// Ends the regions of the handlers' state that the block made, in the
    /// reverse of the order they were made: the region goes into the region of a
    /// handler outside it whose state may keep memory that its state holds, with
    /// what the block gives when that holds memory, or when an operation of its
    /// handler gave out memory that the state holds, and is given back otherwise.
    fn end_regions(&mut self, out: &mut Out<'a>, from: usize, result: &[form::Value]) {
        while out.regions.len() > from {
            let made = out.regions.pop().expect("a region");
            let at = out.frames[made.frame]
                .iter()
                .rposition(|b| b.name == REGION)
                .expect("the region the handler made");
            let address = out.frames[made.frame][at].values[0];
            out.frames[made.frame].remove(at);
            let holds =
                made.escapes || result.iter().any(|v| out.types[v.0] == form::Type::Address);
            let into = made.into.map(|(keeper, _)| {
                let at = (out.handlers.iter())
                    .position(|h| h.id == keeper)
                    .expect("the handler outside is in force where the block ends");
                self.region_of(out, at)
                    .expect("the handler outside has a region")
            });
            let (call, args) = match into {
                Some(into) => (form::System::RegionMove, vec![address, into]),
                None if holds => (form::System::RegionMove, vec![address]),
                None => (form::System::RegionFree, vec![address]),
            };
            out.emit(form::Op::System { call, args }, Vec::new());
        }
    }

    /// The values an expression gives, and their type, where `env` stands
    /// for the type parameters of the definition it is written in.
    fn expr(&mut self, out: &mut Out<'a>, expr: &'a Expr, env: &[Ty]) -> (Ty, Vec<form::Value>) {
        // What the expression makes is placed where it is written, and what
        // follows it in the expression it is part of is placed there again.
        let outer = out.place;
        out.place = self.place_of(out, expr.pos());
        let call = matches!(expr, Expr::Call(_));
        if call {
            out.sites.push(addr(expr));
        }
        let (ty, values) = self.as_written(out, expr, env);
        if call {
            out.sites.pop();
        }
        // A value that is made and then only looked at is dropped.
        if self.typed.drops.temps.contains(&addr(expr)) {
            self.drop_value(out, &ty, &values);
        }
        let given = match (&ty, self.typed.widened.get(&addr(expr))) {
            (Ty::Int(from), Some(&to)) if to.wide() => {
                (Ty::Int(to), self.wide_from(out, *from, &values))
            }
            (Ty::Int(from), Some(&to)) => {
                // A range taken where a wider one is needed is the same number
                // at the size the wider one is kept at.
                let wide = out.resize(from.signed(), values[0], bits_of(to));
                (Ty::Int(to), vec![wide])
            }
            _ => (ty, values),
        };
        out.place = outer;
        given
    }

    /// The place in the source a position is, in the function being lowered.
    /// The code of the prelude has none.
    fn place_of(&mut self, out: &Out<'a>, pos: Pos) -> form::Place {
        // The code of the prelude has no line to name: what it makes is placed
        // where the call or the loop that it is lowered for is.
        if of_prelude(pos) {
            return out.place;
        }
        let module = module_of(pos);
        let defs = self.typed.defs;
        let file = *self.files.entry(module).or_insert_with(|| {
            let name = (defs.file.modules.iter())
                .find(|(n, _)| *n == module)
                .map_or("main", |(_, name)| name.as_str());
            form::names::intern(&format!("{}.smith", name.replace('.', "/")))
        });
        form::Place {
            file,
            function: out.written,
            line: (pos.line % STEP) as u32,
            col: pos.col as u32,
        }
    }

    /// The values an expression gives as it is written, and their type.
    fn as_written(
        &mut self,
        out: &mut Out<'a>,
        expr: &'a Expr,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let typed = self.typed;
        let defs = typed.defs;
        match expr {
            Expr::Unbuilt { .. } => unreachable!("what is not built is an error"),
            Expr::Text { text, .. } => (Ty::Text, self.text(out, text)),
            Expr::Number {
                magnitude,
                negative,
                ..
            } => self.number(out, expr, (*magnitude, *negative), env),
            Expr::Float { text, negative, .. } => {
                let Ty::Float(float) = typed.type_of(expr, env) else {
                    unreachable!("checked")
                };
                let bits = float.bits_of(text, *negative).expect("checked");
                (Ty::Float(float), vec![out.float(float_bits(float), bits)])
            }
            Expr::Interp { parts, .. } => self.interpolation(out, parts, env),
            Expr::Name { name, .. } => match out.find(name) {
                Some(at) => (out.names()[at].ty.clone(), out.read(at)),
                // A function passed as a value is lowered to no values.
                None if typed.fn_values.contains_key(&addr(expr)) => {
                    (typed.type_of(expr, env), Vec::new())
                }
                // A proof is erased: it has no value.
                None if typed.proof_names.contains(&addr(expr)) => (Ty::Nothing, Vec::new()),
                None => {
                    let k = defs.case_of(defs.boolean, name).expect("checked");
                    (
                        defs.bool_ty(),
                        vec![out.constant(
                            form::Constant::Int(k as u64),
                            form::Type::Int(form::Bits::B8),
                        )],
                    )
                }
            },
            // A call of a proof function is a proof, which is erased.
            Expr::Call(call)
                if call.qualifier.is_none()
                    && defs
                        .function(call.name_pos, &call.callee)
                        .is_some_and(|f| is_proof(&defs.file.functions[f])) =>
            {
                (Ty::Nothing, Vec::new())
            }
            Expr::Call(call) if self.bits_function(call).is_some() => {
                let op = self.bits_function(call).expect("a function of `Bits`");
                self.bits_call(out, expr, call, op, env)
            }
            Expr::Call(call) if self.compares_scalars(call, "eq", env) => {
                self.equal_scalars(out, call, env)
            }
            Expr::Call(call) if self.compares_wide(call, env) => self.compare_wide(out, call, env),
            Expr::Call(call) if self.formats_wide(call, env) => self.format_wide(out, call, env),
            Expr::Call(call) if self.compares_mixed(call, env) => {
                self.compare_mixed(out, call, env)
            }
            Expr::Call(call) => match self.callee_after_through(out, call, env) {
                Callee::Env(s, args) => {
                    let values = self.held_values(out, call, s);
                    self.call_env(out, call, (s, args), values, env)
                }
                Callee::Construct(s, args) => {
                    let inner = args.clone();
                    let values = self.construction(out, call, s, env, &inner);
                    let ty = Ty::Struct(s, args);
                    let values = self.close(out, &ty, values);
                    (ty, values)
                }
                Callee::Case(k) => {
                    let ty = typed.type_of(expr, env);
                    let payload = call.args.first().map(|a| &a.value);
                    let values = self.case(out, &ty, k, payload, env);
                    (ty, values)
                }
                Callee::Eprint => {
                    let stream = form::Stream::Stderr;
                    let (_, text) = self.expr(out, &call.args[0].value, env);
                    let newline = self.text(out, b"\n");
                    for args in [text, newline] {
                        out.emit(
                            form::Op::System {
                                call: form::System::Write(stream),
                                args,
                            },
                            Vec::new(),
                        );
                    }
                    (Ty::Nothing, Vec::new())
                }
                Callee::End => {
                    let (_, status) = self.expr(out, &call.args[0].value, env);
                    out.emit(
                        form::Op::System {
                            call: form::System::Exit,
                            args: status,
                        },
                        Vec::new(),
                    );
                    (Ty::Nothing, Vec::new())
                }
                Callee::Push => self.push(out, call, env),
                Callee::Freeze => self.freeze(out, expr, call, env),
                Callee::Utf8 => self.utf8(out, expr, call, env),
                Callee::Boundary => unreachable!("a fact is never computed"),
                Callee::Narrow(narrowing) => self.narrow_call(out, expr, call, narrowing, env),
                Callee::Float => self.float_call(out, expr, call, env),
                Callee::Value => self.call_value(out, call, env),
                Callee::Handle(effect) => self.handle(out, expr, call, effect, env),
                Callee::Arena => self.arena(out, expr, call, env),
                Callee::Intrinsic => self.intrinsic_call(out, expr, call, env),
                Callee::Kernel => self.kernel_call(out, expr, call, env),
                Callee::Frames(kind) => self.frames_call(out, expr, call, kind, env),
                Callee::Run(instance, _)
                    if !matches!(instance.template, Template::Given(..))
                        && numbers_and_operators::number_function(
                            defs.view(instance.template).f,
                        )
                        .is_some() =>
                {
                    let f = defs.view(instance.template).f;
                    let named = numbers_and_operators::number_function(f).expect("checked");
                    let places = params_of(
                        &defs.params(instance.template),
                        defs.by_position(instance.template),
                        &call.args,
                    )
                    .expect("checked");
                    self.number_call(out, expr, call, named, &places, env)
                }
                Callee::Run(instance, gives)
                    if matches!(instance.template, Template::Free(f)
                        if crate::parser::value_name(&defs.file.functions[f].name).is_some()) =>
                {
                    self.read_value(out, &instance, &gives)
                }
                Callee::Run(instance, gives) if defs.is_operation_of(&instance) => {
                    self.operation_call(out, call, instance, gives, env)
                }
                Callee::Run(instance, gives)
                    if (defs.params(instance.template).iter())
                        .any(|(_, t)| t.subst(&instance.args).holds_fn()) =>
                {
                    self.in_place(out, call, instance, gives, env)
                }
                Callee::Run(instance, gives) => {
                    let inner = typed.env_of(&Callee::Run(instance.clone(), gives.clone()));
                    let params = defs.params(instance.template);
                    // `Function.call` of a function that carries an effect a
                    // handler answers calls the function here, under the
                    // handlers in force, and not through a function of its
                    // own that has none.
                    let prepared = match self.handled_function_call(out, &instance) {
                        Some(f) => self.copy_for(
                            out,
                            &Instance {
                                template: Template::Free(f),
                                args: Vec::new(),
                            },
                        ),
                        None => self.copy_for(out, &instance),
                    };
                    // Arguments are worked out in the order they are
                    // written, and then passed in the order of the
                    // parameters.
                    let mut args: Vec<Vec<form::Value>> = vec![Vec::new(); params.len()];
                    for (arg, at) in call.args.iter().zip(
                        params_of(&params, defs.by_position(instance.template), &call.args)
                            .expect("checked"),
                    ) {
                        let param = params[at].1.subst(&instance.args);
                        args[at] = self.passed(out, &arg.value, &param, env);
                    }
                    // Then the defaults it leaves out, in the order of the
                    // parameters, as if they were written after the rest.
                    for (at, default) in defs.left_out(call) {
                        args[at] = self.expr(out, default, &inner).1;
                    }
                    let results = self.finish_call(out, prepared, args.concat(), &gives);
                    (gives, results)
                }
            },
            Expr::Field { of, name, .. } => {
                let names: Vec<(String, Ty)> = (out.names().iter())
                    .map(|l| (l.name.clone(), l.ty.clone()))
                    .collect();
                if defs.qualified_case(of, &names).is_some() {
                    let ty = typed.type_of(expr, env);
                    let Ty::Enum(e, _) = ty else {
                        unreachable!("checked")
                    };
                    let k = defs.case_of(e, name).expect("checked");
                    let values = self.case(out, &ty, k, None, env);
                    return (ty, values);
                }
                if indexed(of) && !self.over_array(of, env) && !self.by_trait(of, env) {
                    let (ty, address, scalars) = self.element_at(out, expr, env);
                    return (ty, self.load(out, address, &scalars));
                }
                let (of_ty, values) = self.expr(out, of, env);
                if matches!(of_ty, Ty::Text) && name == "bytes" {
                    return (typed.type_of(expr, env), values);
                }
                if matches!(of_ty, Ty::List(_) | Ty::Slice(_) | Ty::Text) {
                    return (typed.type_of(expr, env), vec![values[1]]);
                }
                let values = self.open(out, &of_ty, &values);
                let Ty::Struct(s, args) = of_ty else {
                    unreachable!("checked")
                };
                let mut at = 0;
                for (field, ty) in defs.file.structs[s].fields.iter().zip(&defs.fields[s]) {
                    let ty = ty.subst(&args);
                    let size = self.size(&ty);
                    if &field.name == name {
                        return (ty, values[at..at + size].to_vec());
                    }
                    at += size;
                }
                unreachable!("checked")
            }
            Expr::Case { name, payload, .. } => {
                let ty = typed.type_of(expr, env);
                let Ty::Enum(e, _) = ty else {
                    unreachable!("checked")
                };
                let k = defs.case_of(e, name).expect("checked");
                let values = self.case(out, &ty, k, payload.as_deref(), env);
                (ty, values)
            }
            Expr::Match(m) => {
                let ty = typed.type_of(expr, env);
                let values = self.match_expr(out, m, &ty, env);
                (ty, values)
            }
            // The result was proven to fit, so the operation is the one
            // instruction, and no result is tested.
            Expr::Arith {
                op,
                left,
                right,
                op_pos,
            } => self.operation(out, expr, (*op, left, right, *op_pos), env),
            Expr::Tuple { items, .. } => {
                let mut types = Vec::new();
                let mut values = Vec::new();
                for item in items {
                    let (ty, value) = self.expr(out, item, env);
                    types.push(ty);
                    values.extend(value);
                }
                (Ty::tuple(types), values)
            }
            Expr::List { items, .. } => self.list_literal(out, expr, items, env),
            Expr::Slice { of, from, to, .. } => {
                self.piece(out, expr, (of, from.as_deref(), to.as_deref()), env)
            }
            Expr::Index { of, index, .. } if self.by_trait(expr, env) => {
                let (instance, gives) = typed.indexer(expr, env).expect("checked");
                self.operator_call(out, instance, gives, (of, index), env)
            }
            Expr::Index { of, index, .. } if self.over_array(expr, env) => {
                self.array_element(out, expr, (of, index), env)
            }
            Expr::Index { .. } => {
                let (ty, address, scalars) = self.element_at(out, expr, env);
                (ty, self.load(out, address, &scalars))
            }
            // A lambda that reads names, stored or returned, is the values it holds.
            Expr::Lambda(l) if defs.env_of(l).is_some() => self.env_value(out, l, env),
            Expr::Lambda(_) => unreachable!("checked"),
            Expr::Loop(l) => {
                match &l.over {
                    Some(o) => self.each_loop(out, l, o, env),
                    None => self.round(out, l, None, env),
                }
                (Ty::Nothing, Vec::new())
            }
            Expr::For(f) => self.for_expr(out, expr, f, env),
            Expr::Return { value, .. } => {
                let values = match value {
                    Some(value) => self.expr(out, value, env).1,
                    None => Vec::new(),
                };
                // What the function owns and did not hand on ends where it
                // returns.
                self.drop_at(out, Site::Leave(addr(expr)));
                match out.returns.last().and_then(|r| r.kept) {
                    // The block of a `loop` over a value keeps what it gives
                    // and answers `.stop`, and the function gives it once
                    // `each` is over.
                    Some(kept) => {
                        let ran = self.truth(out, true);
                        out.frames[kept.frame][kept.ran].values = vec![ran];
                        out.frames[kept.frame][kept.value].values = values;
                        let stop = self.flow(out, true);
                        self.leave(out, vec![stop]);
                    }
                    None => self.leave(out, values),
                }
                (Ty::Nothing, Vec::new())
            }
            Expr::Break { .. } => {
                self.drop_at(out, Site::Leave(addr(expr)));
                if out.loops.last().expect("checked").body {
                    let stop = self.flow(out, true);
                    self.leave(out, vec![stop]);
                    return (Ty::Nothing, Vec::new());
                }
                let round = out.loops.last().expect("checked");
                let values = round
                    .carried
                    .iter()
                    .flat_map(|&(f, at)| out.frames[f][at].values.clone())
                    .collect();
                let from = out.current;
                out.loops
                    .last_mut()
                    .expect("checked")
                    .leaving
                    .push((from, values));
                // What follows a `break` is reached by nothing.
                out.current = out.new_block();
                (Ty::Nothing, Vec::new())
            }
        }
    }

    /// Lowers a `loop`. Each round is the block `head`, which takes the
    /// number it is on, when the `loop` runs over a range, and the values
    /// of the names the body assigns, and goes to the next round, or leaves
    /// when the range is used up. A `break` leaves too, and the blocks that
    /// leave meet in one, which gives the names their values after the
    /// `loop`. For the `loop` of a `for`, `keep` is where the array is built
    /// and the type of its element: the counter runs from 0 to the size, and
    /// what the block gives on each round is written to the element at the
    /// counter.
    fn round(&mut self, out: &mut Out<'a>, l: &'a Loop, keep: Option<Keep>, env: &[Ty]) {
        // A name is a `mut` of the frame it is written in, so a name that
        // the body assigns is of this frame, and one that a lambda assigns
        // is of the frame the lambda is written in. A lambda written outside
        // the `loop` may be called inside it, so what the lambdas in any
        // frame assign is carried too.
        let names_of = |body: &'a [Stmt]| -> Vec<&'a str> {
            statements(body)
                .into_iter()
                .flat_map(|stmt| match stmt {
                    Stmt::Define { name, .. } | Stmt::Assign { name, .. } => vec![name.as_str()],
                    Stmt::Destructure { pattern, .. } => {
                        pattern_names(pattern).into_iter().map(|(n, _)| n).collect()
                    }
                    Stmt::Expr(_) => Vec::new(),
                })
                .collect()
        };
        let mut assigned: Vec<(usize, &str)> = (names_of(&l.body).into_iter())
            .map(|name| (out.at, name))
            .collect();
        for bound in out.frames.iter().flatten() {
            match &bound.func {
                Some(Func::Lambda(lambda, frame, _)) => {
                    assigned.extend(names_of(&lambda.body).into_iter().map(|n| (*frame, n)));
                }
                // The block of a `loop` over a value assigns what it keeps
                // of a `return` as well.
                // The block of a `loop` over a value assigns what it keeps of
                // a `return`, and the names it assigns itself, which a loop
                // in the block that is being lowered does not carry for it,
                // as the block is not called in itself.
                Some(Func::Each(each, frame, _)) => {
                    let lowering = out.returns.iter().any(|r| r.of == Some(addr(*each)));
                    if !lowering {
                        assigned.extend(names_of(&each.body).into_iter().map(|n| (*frame, n)));
                    }
                    if has_return(&each.body) {
                        assigned.push((*frame, KEPT_RAN));
                        assigned.push((*frame, KEPT_VALUE));
                    }
                }
                _ => {}
            }
        }
        // What the functions of the handlers in force assign, which a call of
        // an operation inside the `loop` runs.
        for handler in &out.handlers {
            for func in &handler.operations {
                if let Func::Lambda(lambda, frame, _) = func {
                    assigned.extend(names_of(&lambda.body).into_iter().map(|n| (*frame, n)));
                }
            }
        }
        // The state of a scheduler is given and taken by every wait and every
        // call of an operation, which the body may make, so it is carried too.
        let kept: Vec<(usize, String)> = (self.scheduler_state(out).into_iter())
            .map(|slot| (slot.frame, slot.name))
            .collect();
        let mut carried = Vec::new();
        for (f, frame) in out.frames.iter().enumerate() {
            for (at, bound) in frame.iter().enumerate() {
                if !bound.values.is_empty()
                    && (assigned.contains(&(f, bound.name.as_str()))
                        || kept.iter().any(|(kf, kn)| *kf == f && *kn == bound.name))
                {
                    carried.push((f, at));
                }
            }
        }
        let held = |out: &Out<'a>| -> Vec<form::Value> {
            (carried.iter())
                .flat_map(|&(f, at)| out.frames[f][at].values.clone())
                .collect()
        };
        let range = match (&l.range, keep) {
            (Some(r), Some((home, ..))) => {
                let t = Int::between(0, i128::from(home.size)).expect("a size");
                let from = vec![out.int(bits_of(t), 0)];
                let to = vec![out.int(bits_of(t), i128::from(home.size))];
                Some((r.name.as_str(), t, from, to))
            }
            (Some(r), None) => {
                // The counter has the type the ends are taken as, which is
                // that of the first end as it is widened.
                let (Ty::Int(t), from) = self.expr(out, &r.from, env) else {
                    unreachable!("checked")
                };
                let to = self.expr(out, &r.to, env).1;
                Some((r.name.as_str(), t, from, to))
            }
            (None, _) => None,
        };
        let start = held(out);
        let mut types: Vec<form::Type> = start.iter().map(|v| out.types[v.0]).collect();
        let counter_types: Vec<form::Type> = match &range {
            Some((_, t, ..)) if t.wide() => {
                vec![
                    form::Type::Int(form::Bits::B64),
                    form::Type::Int(form::Bits::B64),
                ]
            }
            Some((_, t, ..)) => vec![form::Type::Int(bits_of(*t))],
            None => Vec::new(),
        };
        let counter_len = counter_types.len();
        types.splice(0..0, counter_types);
        let head = out.new_block();
        let params: Vec<form::Value> = types.iter().map(|t| out.fresh(*t)).collect();
        out.blocks[head].params = params.clone();
        let mut args = start;
        if let Some((.., from, _)) = &range {
            args.splice(0..0, from.iter().copied());
        }
        let before = out.current;
        out.blocks[before].end = form::End::Jump(form::Jump { block: head, args });
        out.current = head;
        let mut at_param = counter_len;
        for &(f, at) in &carried {
            let size = out.frames[f][at].values.len();
            out.frames[f][at].values = params[at_param..at_param + size].to_vec();
            at_param += size;
        }
        let mut round = Round {
            carried: carried.clone(),
            leaving: Vec::new(),
            body: false,
        };
        let names = out.names().len();
        if let Some((name, t, _, to)) = &range {
            // A number below the end is on this round, and the rest leave.
            let signed = t.signed();
            let below = if t.wide() {
                self.wide_less(out, (signed, signed), &params[..2], to)
            } else {
                out.compare(
                    if signed {
                        form::Compare::LessS
                    } else {
                        form::Compare::LessU
                    },
                    params[0],
                    to[0],
                )
            };
            let [leave, inside] = out.switch(below, 2)[..] else {
                unreachable!("two cases")
            };
            // What the loop's owner did not hand on, and another path did, is
            // dropped where the range ends.
            out.current = leave;
            self.drop_at(out, Site::Done(addr(l)));
            round.leaving.push((out.current, held(out)));
            out.current = inside;
            match keep {
                // Each index of a `for` is below its size.
                Some((.., indices)) => self.define_indices(out, indices, (params[0], *t)),
                None => out.define(name, Ty::Int(*t), params[..counter_len].to_vec()),
            }
        }
        out.loops.push(round);
        let gives = self.block(out, &l.body, env);
        if let Some((home, element, _)) = keep {
            self.keep_round(out, l, (home, element), params[0], gives, env);
        }
        let round = out.loops.pop().expect("pushed");
        out.names_mut().truncate(names);
        let mut args = held(out);
        if let Some((_, t, ..)) = &range {
            if t.wide() {
                let one = out.int(form::Bits::B64, 1);
                let low = out.binary(form::Binary::Add, params[0], one);
                let carried = out.compare(form::Compare::LessU, low, params[0]);
                let carry = out.resize(false, carried, form::Bits::B64);
                let high = out.binary(form::Binary::Add, params[1], carry);
                args.splice(0..0, [low, high]);
            } else {
                let one = out.int(bits_of(*t), 1);
                args.insert(0, out.binary(form::Binary::Add, params[0], one));
            }
        }
        let last = out.current;
        out.blocks[last].end = form::End::Jump(form::Jump { block: head, args });
        let after: Vec<form::Type> = types[counter_len..].to_vec();
        let joined = out.join(&after, round.leaving);
        let mut at_param = 0;
        for (f, at) in carried {
            let size = out.frames[f][at].values.len();
            out.frames[f][at].values = joined[at_param..at_param + size].to_vec();
            at_param += size;
        }
    }

    /// Lowers a call of a function that takes a function, in place: its
    /// body, with its parameters standing for the arguments, in a frame of
    /// its own.
    fn in_place(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        instance: Instance,
        gives: Ty,
        env: &[Ty],
    ) -> (Ty, Vec<form::Value>) {
        let typed = self.typed;
        let defs = typed.defs;
        let inner = typed.env_of(&Callee::Run(instance.clone(), gives.clone()));
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = (view.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();
        // Arguments are worked out in the order they are written, and then
        // the defaults the call leaves out, as for any call.
        let mut args: Vec<Option<Bound<'a>>> = vec![None; params.len()];
        for (arg, at) in call.args.iter().zip(
            params_of(&params, defs.by_position(instance.template), &call.args).expect("checked"),
        ) {
            args[at] = Some(self.argument(out, &arg.value, &params[at], env));
        }
        for (at, default) in defs.left_out(call) {
            args[at] = Some(self.argument(out, default, &params[at], &inner));
        }
        let frame = args.into_iter().map(|a| a.expect("given")).collect();
        let limits = out.frames.iter().map(Vec::len).collect();
        out.frames.push(frame);
        let caller = std::mem::replace(&mut out.at, out.frames.len() - 1);
        let written = out.written;
        if !of_prelude(view.f.pos) {
            out.written = form::names::intern(&self.name_of(&instance));
        }
        let code = Code::Stmts(&view.f.body);
        let mut result = self.leaving(out, code, &instance.args, (&gives, false), limits);
        out.written = written;
        out.frames.pop();
        out.at = caller;
        if gives == Ty::Nothing {
            result.clear();
        }
        (gives, result)
    }

    /// Lowers a `loop` over a value: the `each` of its `Iterate`, in place,
    /// given the block of the loop as the function it calls on each
    /// element. A `return` in the block is kept, and the function gives it
    /// once `each` is over.
    fn each_loop(&mut self, out: &mut Out<'a>, l: &'a Loop, o: &'a Over, env: &[Ty]) {
        let exits = out.exits;
        self.each_loop_blocks(out, l, o, env);
        // A task that was asked to end in the block leaves the function once the
        // loop has stopped.
        if out.exits > exits {
            self.cancel_exit(out);
        }
    }

    fn each_loop_blocks(&mut self, out: &mut Out<'a>, l: &'a Loop, o: &'a Over, env: &[Ty]) {
        let typed = self.typed;
        let defs = typed.defs;
        let instance = typed.each_of(o, env);
        let view = defs.view(instance.template);
        let params: Vec<(String, Ty)> = (view.params.iter())
            .map(|(n, t)| (n.clone(), t.subst(&instance.args)))
            .collect();
        let flow = Ty::Enum(defs.flow, vec![Ty::Nothing, Ty::Nothing]);
        let outer = out.names().len();
        if has_return(&l.body) {
            let gives = out.returns.last().expect("checked").gives.clone();
            let ran = self.truth(out, false);
            out.define(KEPT_RAN, Ty::Enum(defs.boolean, Vec::new()), vec![ran]);
            let zeros = self
                .scalars(&gives)
                .into_iter()
                .map(|t| out.zero(t))
                .collect();
            out.define(KEPT_VALUE, gives, zeros);
        }
        let walked = Bound {
            name: params[0].0.clone(),
            ty: params[0].1.clone(),
            values: self.passed(out, &o.value, &params[0].1, env),
            func: None,
            home: None,
        };
        let body = Bound {
            name: params[1].0.clone(),
            ty: params[1].1.clone(),
            values: Vec::new(),
            func: Some(Func::Each(l, out.at, env.to_vec())),
            home: None,
        };
        // A value that the loop is made over where it is written is a name of
        // the block around the loop, until it is dropped there.
        let hidden = (self.typed.drops.held.contains(&addr(l)))
            .then(|| (walked.ty.clone(), walked.values.clone()));
        let limits: Vec<usize> = out.frames.iter().map(Vec::len).collect();
        out.frames.push(vec![walked, body]);
        let caller = std::mem::replace(&mut out.at, out.frames.len() - 1);
        let written = out.written;
        if !of_prelude(view.f.pos) {
            out.written = form::names::intern(&self.name_of(&instance));
        }
        let code = Code::Stmts(&view.f.body);
        let result = self.leaving(out, code, &instance.args, (&flow, false), limits);
        out.written = written;
        out.frames.pop();
        out.at = caller;
        // What a path that leaves the loop by a `break` handed on, and the path
        // that runs it to its end did not, is dropped where `each` is over, which
        // it tells by the `Flow` it gives.
        let done = self.typed.drops.at.contains_key(&Site::Done(addr(l)));
        if let (true, [flow]) = (done, &result[..]) {
            let on = defs.case_of(defs.flow, "go").expect("a case");
            let arms = out.switch(*flow, 2);
            let mut ends = Vec::new();
            for (k, &block) in arms.iter().enumerate() {
                out.current = block;
                if k == on {
                    self.drop_at(out, Site::Done(addr(l)));
                }
                ends.push((out.current, Vec::new()));
            }
            out.join(&[], ends);
        }
        // A loop reads nothing of the `Flow` that `each` gives, so a constant
        // that was only built to give it is not kept.
        if let ([value], false) = (&result[..], done) {
            let value = *value;
            let last = out.blocks[out.current].instructions.last();
            let built =
                last.is_some_and(|i| i.results == [value] && matches!(i.op, form::Op::Constant(_)));
            if built && value.0 + 1 == out.types.len() {
                out.blocks[out.current].instructions.pop();
                out.types.pop();
            }
        }
        if out.names().len() > outer {
            // The function gives what a `return` in the block kept, when
            // one ran.
            let ran = out.names()[outer].values[0];
            let kept = out.names()[outer + 1].values.clone();
            let [no, yes] = out.switch(ran, 2)[..] else {
                unreachable!("two cases")
            };
            let limits = out.returns.last().expect("checked").limits.clone();
            out.current = yes;
            let names = self.names_now(out, &limits);
            let returns = out.returns.last_mut().expect("checked");
            returns.ends.push(Leaving {
                block: yes,
                args: kept,
                names,
            });
            out.current = no;
            out.names_mut().truncate(outer);
        }
        if let Some((ty, values)) = hidden {
            out.define(&held_name(l), ty, values);
        }
    }

    /// The values of case `k` of the enum `ty`, holding the payload's
    /// values, if it has one: the case, and the places, which the payload's
    /// scalars fill by the rule and the zero of their type fills otherwise.
    fn case(
        &mut self,
        out: &mut Out<'a>,
        ty: &Ty,
        k: usize,
        payload: Option<&'a Expr>,
        env: &[Ty],
    ) -> Vec<form::Value> {
        let Ty::Enum(e, args) = ty else {
            unreachable!("checked")
        };
        let layout = self.layout(*e, args);
        let mut places: Vec<Option<form::Value>> = vec![None; layout.places.len()];
        if let Some(p) = payload {
            let (_, values) = self.expr(out, p, env);
            for (value, &place) in values.iter().zip(&layout.cases[k]) {
                places[place] = Some(*value);
            }
        }
        let case = out.constant(
            form::Constant::Int(k as u64),
            form::Type::Int(form::Bits::B8),
        );
        let mut values = vec![case];
        for (place, ty) in places.into_iter().zip(&layout.places) {
            values.push(match place {
                Some(v) => v,
                None => out.zero(*ty),
            });
        }
        self.close(out, ty, values)
    }

    /// Lowers a `match` that gives `ty`: a decision between its blocks,
    /// which meet in a block that takes what each gives, and the names
    /// defined before it that a block assigns to. Gives the values of what
    /// it gives.
    ///
    /// While a function is lowered in place, a block may run a lambda that
    /// assigns a `mut` of any frame, so every name is compared after it.
    fn match_expr(
        &mut self,
        out: &mut Out<'a>,
        m: &'a Match,
        ty: &Ty,
        env: &[Ty],
    ) -> Vec<form::Value> {
        if let Some(values) = self.after_block(out, m, env) {
            return values;
        }
        if let Some(values) = self.if_scheduled(out, m, env) {
            return values;
        }
        if let Some(values) = self.comparison(out, m, env) {
            return values;
        }
        let (of_ty, of) = self.expr(out, &m.of, env);
        let types = self.scalars(ty);
        let before: Vec<usize> = out.frames.iter().map(Vec::len).collect();
        let was: Vec<Vec<Vec<form::Value>>> = (out.frames.iter())
            .map(|f| f.iter().map(|l| l.values.clone()).collect())
            .collect();
        let arms = Arms {
            arms: &m.arms,
            env,
            types: types.clone(),
            before,
            was: &was,
        };
        let rows = (m.arms.iter().enumerate())
            .map(|(arm, a)| Row {
                arm,
                patterns: vec![Some(&a.pattern)],
                binds: Vec::new(),
            })
            .collect();
        let mut leaves = Vec::new();
        self.decide(out, &arms, &mut leaves, rows, &[(of_ty, of)]);
        // The names that a block changed, by their frame and place.
        let mut changed = Vec::new();
        for (f, frame) in was.iter().enumerate() {
            for (at, was_at) in frame.iter().enumerate() {
                if leaves.iter().any(|l| l.names[f][at] != *was_at) {
                    changed.push((f, at));
                }
            }
        }
        let mut join_types = types.clone();
        for &(f, at) in &changed {
            join_types.extend(was[f][at].iter().map(|v| out.types[v.0]));
        }
        let ends = leaves
            .into_iter()
            .map(|leaf| {
                let mut args = leaf.gives;
                args.truncate(types.len());
                // A block that leaves by a `return` gives nothing, and what
                // it jumps with is never read.
                let current = std::mem::replace(&mut out.current, leaf.block);
                while args.len() < types.len() {
                    args.push(out.zero(types[args.len()]));
                }
                out.current = current;
                for &(f, at) in &changed {
                    args.extend(leaf.names[f][at].clone());
                }
                (leaf.block, args)
            })
            .collect();
        let params = out.join(&join_types, ends);
        let mut at_param = types.len();
        for (f, at) in changed {
            let size = was[f][at].len();
            out.frames[f][at].values = params[at_param..at_param + size].to_vec();
            at_param += size;
        }
        params[..types.len()].to_vec()
    }

    /// What a call runs, after the call that gives the function it calls, as
    /// in `chosen()(x)`, is run for what it does, as an argument is.
    fn callee_after_through(&mut self, out: &mut Out<'a>, call: &'a Call, env: &[Ty]) -> Callee {
        let given = (call.through.as_ref()).map(|inner| self.expr(out, inner, env));
        let callee = self.typed.callee(call, env);
        self.through_values = given;
        callee
    }

    /// The values of the lambda that a call calls, which holds the values of what
    /// it read: those of the call that gave it, or of its field in the struct
    /// that holds it.
    fn held_values(&mut self, out: &mut Out<'a>, call: &'a Call, s: usize) -> Vec<form::Value> {
        let (ty, values) = match (self.through_values.take(), &call.qualifier) {
            (Some(given), _) => given,
            (None, Some((q, _))) => {
                let at = out.find(q).expect("checked");
                (out.names()[at].ty.clone(), out.read(at))
            }
            (None, None) => unreachable!("checked"),
        };
        // What gave the lambda is the lambda itself, or the struct that holds it.
        if matches!(ty, Ty::Struct(held, _) if held == s) {
            return values;
        }
        let (start, size) = self.offset(&ty, &[(call.callee.clone(), call.name_pos)]);
        values[start..start + size].to_vec()
    }

    /// Lowers a `match` on what the block of a `loop` over a value gives,
    /// when the block cannot answer `.stop`: it answers `.go`, which the
    /// compiler knows, so no `Flow` is built or tested, and only the block
    /// of `.go` is lowered, after the block of the loop.
    fn after_block(
        &mut self,
        out: &mut Out<'a>,
        m: &'a Match,
        env: &[Ty],
    ) -> Option<Vec<form::Value>> {
        let Expr::Call(call) = &m.of else {
            return None;
        };
        if !self.typed.value_calls.contains(&addr(call)) {
            return None;
        }
        let Some(Func::Each(each, ..)) = out
            .find(&call.callee)
            .and_then(|at| out.names()[at].func.clone())
        else {
            return None;
        };
        let go = (m.arms.iter()).find(
            |arm| matches!(&arm.pattern, Pattern::Case { name, inner: None, .. } if name == "go"),
        );
        let go = go.filter(|_| !can_stop(&each.body) && !self.may_suspend(&each.body))?;
        self.call_value_as(out, call, env, true);
        // A name the block defines is not there after it.
        let before: Vec<usize> = out.frames.iter().map(Vec::len).collect();
        let values = self.block(out, &go.body, env);
        self.drop_at(out, Site::Arm(addr(go)));
        for (frame, n) in out.frames.iter_mut().zip(before) {
            frame.truncate(n);
        }
        Some(values)
    }

    /// An `if` on `__scheduled()`, which is lowered as the one block that holds,
    /// since whether a scheduler is in force is known where the copy is built, and
    /// the other block is not part of it.
    fn if_scheduled(
        &mut self,
        out: &mut Out<'a>,
        m: &'a Match,
        env: &[Ty],
    ) -> Option<Vec<form::Value>> {
        let Expr::Call(call) = &m.of else {
            return None;
        };
        if !matches!(m.form, Form::If { .. })
            || crate::check::frames::kind(call) != Some(crate::check::frames::Kind::Scheduled)
        {
            return None;
        }
        let name = if self.scheduler_state(out).is_empty() {
            "false"
        } else {
            "true"
        };
        let arm = (m.arms.iter())
            .find(|arm| matches!(&arm.pattern, Pattern::Case { name: n, .. } if n == name))?;
        let before: Vec<usize> = out.frames.iter().map(Vec::len).collect();
        let values = self.block(out, &arm.body, env);
        self.drop_at(out, Site::Arm(addr(arm)));
        for (frame, n) in out.frames.iter_mut().zip(before) {
            frame.truncate(n);
        }
        Some(values)
    }

    /// Chooses between the blocks of the first of `rows` that matches the
    /// values in `columns`, each with its type, which the patterns of each
    /// row match in order. Each block ends a leaf.
    fn decide(
        &mut self,
        out: &mut Out<'a>,
        arms: &Arms<'a, '_>,
        leaves: &mut Vec<Leaf>,
        rows: Vec<Row>,
        columns: &[(Ty, Vec<form::Value>)],
    ) {
        let defs = self.typed.defs;
        // A bare name names what it matches, and then matches anything.
        let rows: Vec<Row> = (rows.into_iter())
            .map(|mut row| {
                for (pattern, (ty, value)) in row.patterns.iter_mut().zip(columns) {
                    if let Some(Pattern::Bind { name, pos, var }) = pattern {
                        let key = super::ownership::discard_slot(name, *pos, var.is_some());
                        row.binds
                            .push((key.into_owned(), ty.clone(), value.clone()));
                        *pattern = None;
                    }
                }
                row
            })
            .collect();
        let Some(first) = rows.first() else {
            // No block matches, which a checked `match` never reaches.
            leaves.push(self.leaf_without_block(out, arms));
            return;
        };
        // The first value the first row takes apart.
        let Some(c) = first.patterns.iter().position(Option::is_some) else {
            let leaf = self.leaf(out, arms, first.clone());
            leaves.push(leaf);
            return;
        };
        // The rows and the columns with column `c` replaced by `inner`, and
        // the pattern of each row there by what `replace` gives for it, or
        // without the row if it gives `None`.
        let around = |inner: Vec<(Ty, Vec<form::Value>)>,
                      replace: &dyn Fn(Option<&Pattern>) -> Option<Patterns>| {
            let mut cols = columns[..c].to_vec();
            cols.extend(inner);
            cols.extend_from_slice(&columns[c + 1..]);
            let rows: Vec<Row> = (rows.iter())
                .filter_map(|r| {
                    let inner = replace(r.patterns[c])?;
                    let mut patterns = r.patterns[..c].to_vec();
                    patterns.extend(inner);
                    patterns.extend_from_slice(&r.patterns[c + 1..]);
                    Some(Row {
                        patterns,
                        ..r.clone()
                    })
                })
                .collect();
            (rows, cols)
        };
        let (ty, value) = &columns[c];
        match ty {
            Ty::Tuple(items) => {
                let inner = (items.iter().cloned())
                    .zip(self.elements(items, value))
                    .collect();
                let (rows, cols) = around(inner, &|p| {
                    Some(match p {
                        Some(Pattern::Tuple { items, .. }) => items.iter().map(Some).collect(),
                        _ => vec![None; items.len()],
                    })
                });
                self.decide(out, arms, leaves, rows, &cols)
            }
            Ty::Enum(e, args) => {
                let value = self.open(out, &Ty::Enum(*e, args.clone()), value);
                let layout = self.layout(*e, args);
                let cases = defs.file.enums[*e].cases.len();
                let blocks = out.switch(value[0], cases);
                for (k, case) in defs.file.enums[*e].cases.iter().enumerate() {
                    let holds = defs.cases[*e][k].as_ref().map(|t| t.subst(args));
                    let inner: Vec<(Ty, Vec<form::Value>)> = (holds.iter())
                        .map(|t| {
                            let parts = layout.cases[k].iter().map(|&p| value[1 + p]).collect();
                            (t.clone(), parts)
                        })
                        .collect();
                    let held = holds.is_some();
                    let (rows, cols) = around(inner, &|p| match p {
                        None => Some(if held { vec![None] } else { Vec::new() }),
                        Some(Pattern::Case { name, inner, .. }) if *name == case.name => {
                            Some(if held {
                                vec![inner.as_deref()]
                            } else {
                                Vec::new()
                            })
                        }
                        Some(_) => None,
                    });
                    out.current = blocks[k];
                    self.decide(out, arms, leaves, rows, &cols);
                }
            }
            Ty::Int(t) => {
                // One block for each literal, in the order they are written,
                // and one for a value that equals none.
                let literals = distinct(rows.iter().filter_map(|r| match r.patterns[c] {
                    Some(Pattern::Number {
                        magnitude,
                        negative,
                        ..
                    }) => Some(signed(*magnitude, *negative)),
                    _ => None,
                }));
                let count = literals.len();
                let blocks: Vec<usize> = (0..=count).map(|_| out.new_block()).collect();
                let mut sorted: Vec<(i128, usize)> = literals
                    .iter()
                    .copied()
                    .zip(blocks.iter().copied())
                    .collect();
                sorted.sort();
                out.pick(value[0], t.signed(), bits_of(*t), &sorted, blocks[count]);
                for (j, block) in blocks.iter().enumerate() {
                    let (rows, cols) = around(Vec::new(), &|p| match p {
                        None => Some(Vec::new()),
                        Some(Pattern::Number {
                            magnitude,
                            negative,
                            ..
                        }) if literals.get(j) == Some(&signed(*magnitude, *negative)) => {
                            Some(Vec::new())
                        }
                        Some(_) => None,
                    });
                    out.current = *block;
                    self.decide(out, arms, leaves, rows, &cols);
                }
            }
            Ty::List(of) => {
                // One block for each number of elements a pattern has, in the
                // order they are written, and one for a list of any other.
                let lengths = distinct(rows.iter().filter_map(|r| match r.patterns[c] {
                    Some(Pattern::List { items, .. }) => Some(items.len()),
                    _ => None,
                }));
                let count = lengths.len();
                let blocks: Vec<usize> = (0..=count).map(|_| out.new_block()).collect();
                let mut sorted: Vec<(i128, usize)> = lengths
                    .iter()
                    .map(|&n| n as i128)
                    .zip(blocks.iter().copied())
                    .collect();
                sorted.sort();
                out.pick(value[1], false, form::Bits::B64, &sorted, blocks[count]);
                let scalars = self.element(ty);
                let (places, stride) = form::element(&scalars);
                let places: Vec<(form::Type, u64)> = scalars.into_iter().zip(places).collect();
                for (j, block) in blocks.iter().enumerate() {
                    out.current = *block;
                    let n = lengths.get(j).copied().unwrap_or(0);
                    let inner: Vec<(Ty, Vec<form::Value>)> = if j < count {
                        (0..n as u64)
                            .map(|k| {
                                let by = out.int(form::Bits::B64, i128::from(k * stride));
                                let address = out.binary(form::Binary::Add, value[0], by);
                                (of[0].clone(), self.load(out, address, &places))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let (rows, cols) = around(inner, &|p| match p {
                        None => Some(vec![None; if j < count { n } else { 0 }]),
                        Some(Pattern::List { items, .. }) if j < count && items.len() == n => {
                            Some(items.iter().map(Some).collect())
                        }
                        Some(_) => None,
                    });
                    self.decide(out, arms, leaves, rows, &cols);
                }
            }
            Ty::Text => {
                // The literals are tried in order, each by comparing bytes.
                let literals = distinct(rows.iter().filter_map(|r| match r.patterns[c] {
                    Some(Pattern::Text { text, .. }) => Some(text.clone()),
                    _ => None,
                }));
                for literal in &literals {
                    let mut args = value.clone();
                    args.extend(self.text(out, literal));
                    let same = self.call_runtime(
                        out,
                        Runtime::Equal,
                        args,
                        vec![form::Type::Int(form::Bits::B8)],
                    )[0];
                    let blocks = out.switch(same, 2);
                    let (rows, cols) = around(Vec::new(), &|p| match p {
                        None => Some(Vec::new()),
                        Some(Pattern::Text { text, .. }) if text == literal => Some(Vec::new()),
                        Some(_) => None,
                    });
                    out.current = blocks[1];
                    self.decide(out, arms, leaves, rows, &cols);
                    out.current = blocks[0];
                }
                let (rows, cols) = around(Vec::new(), &|p| match p {
                    None => Some(Vec::new()),
                    Some(_) => None,
                });
                self.decide(out, arms, leaves, rows, &cols);
            }
            _ => unreachable!("checked"),
        }
    }

    /// What the names defined before a `match` are now.
    fn names(&self, out: &Out<'a>, arms: &Arms<'a, '_>) -> Vec<Vec<Vec<form::Value>>> {
        (arms.before.iter().enumerate())
            .map(|(f, &n)| {
                out.frames[f][..n]
                    .iter()
                    .map(|l| l.values.clone())
                    .collect()
            })
            .collect()
    }

    /// The block a row leads to, with the names it binds, which ends a leaf.
    fn leaf(&mut self, out: &mut Out<'a>, arms: &Arms<'a, '_>, row: Row) -> Leaf {
        for (name, ty, value) in row.binds {
            out.define(&name, ty, value);
        }
        let gives = self.block(out, &arms.arms[row.arm].body, arms.env);
        // What the pattern bound, and what another arm handed on, ends here.
        self.drop_at(out, Site::Arm(addr(&arms.arms[row.arm])));
        let names = self.names(out, arms);
        // A block defines names and assigns to those before it, and nothing
        // else: put each frame back as it was.
        for (f, (frame, was)) in out.frames.iter_mut().zip(arms.was).enumerate() {
            frame.truncate(arms.before[f]);
            for (bound, was) in frame.iter_mut().zip(was) {
                if bound.values != *was {
                    bound.values.clone_from(was);
                }
            }
        }
        Leaf {
            block: out.current,
            gives,
            names,
        }
    }

    /// A block that nothing reaches, which gives nothing.
    fn leaf_without_block(&self, out: &mut Out<'a>, arms: &Arms<'a, '_>) -> Leaf {
        Leaf {
            block: out.current,
            gives: arms.types.iter().map(|t| out.zero(*t)).collect(),
            names: self.names(out, arms),
        }
    }

    /// Works out the fields in the order they are written, and then the
    /// defaults of those left out in the order the struct declares them,
    /// and gives their values in the order the struct declares them. `inner`
    /// stands for the struct's type parameters, which its defaults are
    /// written among.
    fn construction(
        &mut self,
        out: &mut Out<'a>,
        call: &'a Call,
        s: usize,
        env: &[Ty],
        inner: &[Ty],
    ) -> Vec<form::Value> {
        let defs = self.typed.defs;
        let def = &defs.file.structs[s];
        let mut fields: Vec<Vec<form::Value>> = vec![Vec::new(); def.fields.len()];
        for Arg { name, value, .. } in &call.args {
            let (_, value) = self.expr(out, value, env);
            let (name, _) = name.as_ref().expect("checked");
            let at = def.fields.iter().position(|f| &f.name == name);
            fields[at.expect("checked")] = value;
        }
        for (at, default) in defs.left_out(call) {
            fields[at] = self.expr(out, default, inner).1;
        }
        fields.concat()
    }
}

/// The items, each once, in the order they first come.
fn distinct<T: PartialEq>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// The size of the float that a type of the checker says.
fn float_bits(float: Float) -> form::FloatBits {
    match float {
        Float::F32 => form::FloatBits::F32,
        Float::F64 => form::FloatBits::F64,
    }
}
