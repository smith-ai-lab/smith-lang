//! The fast paths for `ln`, `sin`, and `cos` give the exact float nearest the
//! true value wherever they report `certain == 1`: each test builds a program
//! containing both the fast and exact runtime functions, evaluates both across
//! wide ranges and hard inputs (near `1.0`, powers of 2, multiples of `pi / 2`),
//! and asserts zero mismatches and >99.9% fast-path coverage.

use std::cell::RefCell;

use smith::scalar::runtime::{self, Runtime};
use smith::scalar::{
    self, Binary, Bits, Builder, Compare, Constant, FloatBinary, FloatBits, Function, Op, Program,
    Type, Value,
};
use smith::target::Target;

use crate::Test;
use crate::targets::{fingerprinting, record, run, runnable, scalar_runs_as};

pub const ONCE: &[Test] = &[
    (
        "the_fast_logarithm_of_an_f32_is_the_exact_one_wherever_it_is_sure_on_the_evaluator",
        || the_fast_ln_on_evaluator(false),
    ),
    (
        "the_fast_logarithm_of_an_f64_is_the_exact_one_wherever_it_is_sure_on_the_evaluator",
        || the_fast_ln_on_evaluator(true),
    ),
    (
        "the_fast_trig_of_an_f32_is_the_exact_one_wherever_it_is_sure_on_the_evaluator",
        || the_fast_trig_on_evaluator(false),
    ),
    (
        "the_fast_trig_of_an_f64_is_the_exact_one_wherever_it_is_sure_on_the_evaluator",
        || the_fast_trig_on_evaluator(true),
    ),
    (
        "the_fast_trig_of_an_f32_matches_exact_near_pi_over_4_on_the_evaluator",
        || the_fast_trig_boundaries_on_evaluator(false),
    ),
    (
        "the_fast_trig_of_an_f64_matches_exact_near_pi_over_4_on_the_evaluator",
        || the_fast_trig_boundaries_on_evaluator(true),
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "the_fast_logarithm_of_an_f32_is_the_exact_one_wherever_it_is_sure_in_every_executable",
        || the_fast_ln_in_every_executable(false),
    ),
    (
        "the_fast_logarithm_of_an_f64_is_the_exact_one_wherever_it_is_sure_in_every_executable",
        || the_fast_ln_in_every_executable(true),
    ),
    (
        "the_fast_trig_of_an_f32_is_the_exact_one_wherever_it_is_sure_in_every_executable",
        || the_fast_trig_in_every_executable(false),
    ),
    (
        "the_fast_trig_of_an_f64_is_the_exact_one_wherever_it_is_sure_in_every_executable",
        || the_fast_trig_in_every_executable(true),
    ),
    (
        "the_fast_trig_of_an_f32_matches_exact_near_pi_over_4_in_every_executable",
        || the_fast_trig_boundaries_in_every_executable(false),
    ),
    (
        "the_fast_trig_of_an_f64_matches_exact_near_pi_over_4_in_every_executable",
        || the_fast_trig_boundaries_in_every_executable(true),
    ),
];

const LONG: Type = Type::Int(Bits::B64);
const BYTE: Type = Type::Int(Bits::B8);

fn place(kind: Runtime, held: &RefCell<Vec<(Runtime, Option<Function>)>>) -> usize {
    if let Some(at) = held.borrow().iter().position(|(k, _)| *k == kind) {
        return at;
    }
    let at = held.borrow().len();
    held.borrow_mut().push((kind.clone(), None));
    let function = runtime::build(kind, &mut |k| place(k, held));
    held.borrow_mut()[at].1 = Some(function);
    at
}

fn long(b: &mut Builder, n: u64) -> Value {
    b.int(Bits::B64, n)
}

fn double(b: &mut Builder, v: f64) -> Value {
    b.float(FloatBits::F64, v.to_bits())
}

fn xorshift(b: &mut Builder, s: Value) -> (Value, Value) {
    let twelve = long(b, 12);
    let t = b.binary(Binary::ShiftRightU, s, twelve);
    let s1 = b.binary(Binary::Xor, s, t);
    let twenty_five = long(b, 25);
    let t = b.binary(Binary::ShiftLeft, s1, twenty_five);
    let s2 = b.binary(Binary::Xor, s1, t);
    let twenty_seven = long(b, 27);
    let t = b.binary(Binary::ShiftRightU, s2, twenty_seven);
    let s3 = b.binary(Binary::Xor, s2, t);
    let multiplier = long(b, 0x2545_f491_4f6c_dd1d);
    let r = b.binary(Binary::Mul, s3, multiplier);
    (s3, r)
}

fn emit_counts(b: &mut Builder, total: Value, sure: Value, wrong: Value) {
    let size_of = long(b, 24);
    let out = b.emit(
        Op::System {
            call: scalar::System::Allocate,
            args: vec![size_of],
        },
        &[Type::Address],
    )[0];
    let eight = long(b, 8);
    let second = b.binary(Binary::Add, out, eight);
    let sixteen = long(b, 16);
    let third = b.binary(Binary::Add, out, sixteen);
    b.store(out, total);
    b.store(second, sure);
    b.store(third, wrong);
    let write = scalar::System::Write(scalar::Stream::Stdout);
    b.emit(
        Op::System {
            call: write,
            args: vec![out, size_of],
        },
        &[],
    );
    b.ret(Vec::new());
}

fn ln_program(is_double: bool, count: u64, seed: u64) -> Program {
    let held: RefCell<Vec<(Runtime, Option<Function>)>> = RefCell::new(Vec::new());
    let fast = place(Runtime::LnFast { double: is_double }, &held);
    let exact = place(Runtime::LnExact { double: is_double }, &held);
    let size = if is_double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);

    let mut b = Builder::new();
    let (head, p) = b.block(&[LONG, LONG, LONG, LONG]);
    let (body, _) = b.block(&[]);
    let (finish, fin) = b.block(&[LONG, LONG]);
    let zero = long(&mut b, 0);
    let start = long(&mut b, seed | 1);
    b.jump(head, vec![zero, start, zero, zero]);
    b.at(head);
    let (i, s, sure, wrong) = (p[0], p[1], p[2], p[3]);
    let total = long(&mut b, count);
    let more = b.compare(Compare::LessU, i, total);
    b.switch(more, vec![(finish, vec![sure, wrong]), (body, vec![])]);
    b.at(body);
    let (s3, r) = xorshift(&mut b, s);

    // Construct positive floats across four regimes:
    // 0: full normal exponent range
    // 1: [0.5, 2.0)
    // 2: near 1.0 (1 + u * 2^-7)
    // 3: very near 1.0 (1 + u * 2^-20)
    let eleven = long(&mut b, 11);
    let top = b.binary(Binary::ShiftRightU, r, eleven);
    let whole = b.float_from_int(false, top, FloatBits::F64);
    let unit = double(&mut b, 2f64.powi(-53));
    let u = b.float_binary(FloatBinary::Mul, whole, unit);
    let two = double(&mut b, 2.0);
    let doubled = b.float_binary(FloatBinary::Mul, u, two);
    let one = double(&mut b, 1.0);
    let signed_u = b.float_binary(FloatBinary::Sub, doubled, one);

    // Wide positive normal float by assembling exponent + mantissa.
    let exp_span = long(&mut b, if is_double { 1800 } else { 200 });
    let exp_base = long(&mut b, if is_double { 120 } else { 923 });
    let exp_raw = b.binary(Binary::RemU, s3, exp_span);
    let exp_field = b.binary(Binary::Add, exp_raw, exp_base);
    let fifty_two = long(&mut b, 52);
    let exp_shifted = b.binary(Binary::ShiftLeft, exp_field, fifty_two);
    let mant_mask = long(&mut b, (1u64 << 52) - 1);
    let mant = b.binary(Binary::And, r, mant_mask);
    let wide_bits = b.binary(Binary::Or, exp_shifted, mant);
    let wide = b.float_from_bits(wide_bits);

    let half = double(&mut b, 0.5);
    let span15 = double(&mut b, 1.5);
    let u15 = b.float_binary(FloatBinary::Mul, u, span15);
    let mid = b.float_binary(FloatBinary::Add, half, u15);
    let eps7 = double(&mut b, 2f64.powi(-7));
    let du7 = b.float_binary(FloatBinary::Mul, signed_u, eps7);
    let near1 = b.float_binary(FloatBinary::Add, one, du7);
    let eps20 = double(&mut b, 2f64.powi(-20));
    let du20 = b.float_binary(FloatBinary::Mul, signed_u, eps20);
    let closer1 = b.float_binary(FloatBinary::Add, one, du20);

    let three = long(&mut b, 3);
    let mode = b.binary(Binary::And, s3, three);
    let mut chosen = wide;
    for (k, val) in [(1u64, mid), (2, near1), (3, closer1)] {
        let kc = long(&mut b, k);
        let is = b.compare(Compare::Equal, mode, kc);
        chosen = b.choose(is, val, chosen);
    }

    let x = if is_double {
        chosen
    } else {
        b.float_resize(chosen, FloatBits::F32)
    };
    let table = b.emit(Op::Constant(Constant::Data(0)), &[Type::Address])[0];
    let result = b.call(fast, vec![x, table], &[float, BYTE]);
    let (value, certain) = (result[0], result[1]);
    let one_long = long(&mut b, 1);
    let next = b.binary(Binary::Add, i, one_long);
    let (check, _) = b.block(&[]);
    let (join, q) = b.block(&[LONG, LONG]);
    b.switch(certain, vec![(join, vec![sure, wrong]), (check, vec![])]);
    b.at(check);
    let right = b.call(exact, vec![x], &[float]);
    let ours = b.float_bits(value);
    let theirs = b.float_bits(right[0]);
    let same = b.compare(Compare::Equal, ours, theirs);
    let sure_one = b.binary(Binary::Add, sure, one_long);
    let wrong_one = b.binary(Binary::Add, wrong, one_long);
    let wrong_next = b.choose(same, wrong, wrong_one);
    b.jump(join, vec![sure_one, wrong_next]);
    b.at(join);
    b.jump(head, vec![next, s3, q[0], q[1]]);
    b.at(finish);
    emit_counts(&mut b, total, fin[0], fin[1]);
    let main = b.finish(&[]);
    let mut functions: Vec<Function> = held
        .into_inner()
        .into_iter()
        .map(|(_, f)| f.expect("built"))
        .collect();
    functions.push(main);
    let main = functions.len() - 1;
    Program {
        data: vec![smith::scalar::ln_table().into()],
        functions,
        main,
    }
}

fn trig_program(is_double: bool, cosine: bool, count: u64, seed: u64) -> Program {
    let held: RefCell<Vec<(Runtime, Option<Function>)>> = RefCell::new(Vec::new());
    let fast = place(
        Runtime::TrigFast {
            double: is_double,
            cosine,
        },
        &held,
    );
    let exact = place(
        Runtime::TrigExact {
            double: is_double,
            cosine,
        },
        &held,
    );
    let size = if is_double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);

    let mut b = Builder::new();
    let (head, p) = b.block(&[LONG, LONG, LONG, LONG]);
    let (body, _) = b.block(&[]);
    let (finish, fin) = b.block(&[LONG, LONG]);
    let zero = long(&mut b, 0);
    let start = long(&mut b, seed | 1);
    b.jump(head, vec![zero, start, zero, zero]);
    b.at(head);
    let (i, s, sure, wrong) = (p[0], p[1], p[2], p[3]);
    let total = long(&mut b, count);
    let more = b.compare(Compare::LessU, i, total);
    b.switch(more, vec![(finish, vec![sure, wrong]), (body, vec![])]);
    b.at(body);
    let (s3, r) = xorshift(&mut b, s);

    let eleven = long(&mut b, 11);
    let top = b.binary(Binary::ShiftRightU, r, eleven);
    let whole = b.float_from_int(false, top, FloatBits::F64);
    let unit = double(&mut b, 2f64.powi(-53));
    let u = b.float_binary(FloatBinary::Mul, whole, unit);
    let two = double(&mut b, 2.0);
    let doubled = b.float_binary(FloatBinary::Mul, u, two);
    let one = double(&mut b, 1.0);
    let v = b.float_binary(FloatBinary::Sub, doubled, one);

    // Four scales: up to 60000, up to 100, up to pi, and small angles (< 0.05).
    let three = long(&mut b, 3);
    let mode = b.binary(Binary::And, s3, three);
    let mut scale = double(&mut b, 100.0);
    for (k, sz) in [(0u64, 60000.0), (1, std::f64::consts::PI), (2, 0.05)] {
        let kc = long(&mut b, k);
        let is = b.compare(Compare::Equal, mode, kc);
        let sz_val = double(&mut b, sz);
        scale = b.choose(is, sz_val, scale);
    }
    let wide = b.float_binary(FloatBinary::Mul, v, scale);

    // On half of inputs, place near a multiple of `pi / 2`.
    let step = double(&mut b, std::f64::consts::FRAC_PI_2);
    let over = b.float_binary(FloatBinary::Div, wide, step);
    let whole_steps = b.int_from_float(true, over, Bits::B64);
    let as_float = b.float_from_int(true, whole_steps, FloatBits::F64);
    let on_step = b.float_binary(FloatBinary::Mul, as_float, step);
    let eps = double(&mut b, 1e-7);
    let spread = b.float_binary(FloatBinary::Mul, u, eps);
    let beside = b.float_binary(FloatBinary::Add, on_step, spread);
    let four = long(&mut b, 4);
    let bit = b.binary(Binary::And, s3, four);
    let flag = b.compare(Compare::Equal, bit, four);
    let chosen = b.choose(flag, beside, wide);

    let x = if is_double {
        chosen
    } else {
        b.float_resize(chosen, FloatBits::F32)
    };
    let result = b.call(fast, vec![x], &[float, BYTE]);
    let (value, certain) = (result[0], result[1]);
    let one_long = long(&mut b, 1);
    let next = b.binary(Binary::Add, i, one_long);
    let (check, _) = b.block(&[]);
    let (join, q) = b.block(&[LONG, LONG]);
    b.switch(certain, vec![(join, vec![sure, wrong]), (check, vec![])]);
    b.at(check);
    let right = b.call(exact, vec![x], &[float]);
    let ours = b.float_bits(value);
    let theirs = b.float_bits(right[0]);
    let same = b.compare(Compare::Equal, ours, theirs);
    let sure_one = b.binary(Binary::Add, sure, one_long);
    let wrong_one = b.binary(Binary::Add, wrong, one_long);
    let wrong_next = b.choose(same, wrong, wrong_one);
    b.jump(join, vec![sure_one, wrong_next]);
    b.at(join);
    b.jump(head, vec![next, s3, q[0], q[1]]);
    b.at(finish);
    emit_counts(&mut b, total, fin[0], fin[1]);
    let main = b.finish(&[]);
    let mut functions: Vec<Function> = held
        .into_inner()
        .into_iter()
        .map(|(_, f)| f.expect("built"))
        .collect();
    functions.push(main);
    let main = functions.len() - 1;
    Program {
        data: Vec::new(),
        functions,
        main,
    }
}

fn counts(bytes: &[u8]) -> (u64, u64, u64) {
    let word = |k: usize| u64::from_le_bytes(bytes[8 * k..8 * k + 8].try_into().unwrap());
    assert_eq!(bytes.len(), 24, "{bytes:?}");
    (word(0), word(1), word(2))
}

fn the_fast_ln_on_evaluator(is_double: bool) {
    let program = ln_program(is_double, 20, 12345);
    assert_eq!(scalar::check(&program), Ok(()));
    let said = scalar::run(&program);
    assert_eq!(said.status, 0);
    let (total, sure, wrong) = counts(&said.stdout);
    assert_eq!(total, 20);
    assert!(sure >= 19, "ln_fast was sure of {sure} of 20");
    assert_eq!(wrong, 0, "ln_fast disagreed with ln_exact on {wrong} inputs");
}

fn the_fast_ln_in_every_executable(is_double: bool) {
    let small = ln_program(is_double, 20, 12345);
    let said = scalar::run(&small);
    for target in runnable() {
        scalar_runs_as(&small, target, &said);
    }
    let count = 100_000u64;
    let program = ln_program(is_double, count, 987_654_321);
    let Some(target) = Target::host().filter(|t| t.builds_floats()) else {
        return;
    };
    let bytes = target.emit(&program);
    record(target, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let ran = run(&bytes);
    assert_eq!(ran.status, 0);
    let (total, sure, wrong) = counts(&ran.stdout);
    assert_eq!(total, count);
    assert_eq!(wrong, 0, "of {total} floats, {wrong} were wrong in the {sure} ln_fast was sure of");
    assert!(sure * 1000 >= total * 999, "ln_fast was sure of {sure} of {total}");
}

fn the_fast_trig_on_evaluator(is_double: bool) {
    for cosine in [false, true] {
        let program = trig_program(is_double, cosine, 15, 54321);
        assert_eq!(scalar::check(&program), Ok(()));
        let said = scalar::run(&program);
        assert_eq!(said.status, 0);
        let (total, sure, wrong) = counts(&said.stdout);
        assert_eq!(total, 15);
        assert!(sure >= 14, "trig_fast(cos={cosine}) was sure of {sure} of 15");
        assert_eq!(
            wrong, 0,
            "trig_fast(cos={cosine}) disagreed with trig_exact on {wrong} inputs"
        );
    }
}

fn the_fast_trig_in_every_executable(is_double: bool) {
    for cosine in [false, true] {
        let small = trig_program(is_double, cosine, 15, 54321);
        let said = scalar::run(&small);
        for target in runnable() {
            scalar_runs_as(&small, target, &said);
        }
        let count = 100_000u64;
        let program = trig_program(is_double, cosine, count, 123_456_789);
        let Some(target) = Target::host().filter(|t| t.builds_floats()) else {
            return;
        };
        let bytes = target.emit(&program);
        record(target, &[&bytes]);
        if fingerprinting() {
            return;
        }
        let ran = run(&bytes);
        assert_eq!(ran.status, 0);
        let (total, sure, wrong) = counts(&ran.stdout);
        assert_eq!(total, count);
        assert_eq!(
            wrong, 0,
            "of {total} floats, {wrong} were wrong in the {sure} trig_fast(cos={cosine}) was sure of"
        );
        assert!(
            sure * 1000 >= total * 999,
            "trig_fast(cos={cosine}) was sure of {sure} of {total}"
        );
    }
}

fn trig_boundary_anchors(is_double: bool) -> Vec<u64> {
    if is_double {
        vec![
            0x3fe9_1eb8_51eb_bfbb, // 0.7850000000016658, regression witness near pi/4
            std::f64::consts::FRAC_PI_4.to_bits(),
            (-std::f64::consts::FRAC_PI_4).to_bits(),
            (3.0 * std::f64::consts::FRAC_PI_4).to_bits(),
            std::f64::consts::FRAC_PI_2.to_bits(),
            std::f64::consts::PI.to_bits(),
            (3.0 * std::f64::consts::FRAC_PI_2).to_bits(),
            (100.0 * std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_4).to_bits(),
            (10000.0 * std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_4).to_bits(),
            (10000.0 * std::f64::consts::FRAC_PI_2).to_bits(),
        ]
    } else {
        vec![
            u64::from((0.785_000_000_001_665_8_f64 as f32).to_bits()),
            u64::from(std::f32::consts::FRAC_PI_4.to_bits()),
            u64::from((-std::f32::consts::FRAC_PI_4).to_bits()),
            u64::from((3.0_f32 * std::f32::consts::FRAC_PI_4).to_bits()),
            u64::from(std::f32::consts::FRAC_PI_2.to_bits()),
            u64::from(std::f32::consts::PI.to_bits()),
            u64::from((3.0_f32 * std::f32::consts::FRAC_PI_2).to_bits()),
            u64::from((100.0_f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4).to_bits()),
            u64::from(
                (10000.0_f32 * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4).to_bits(),
            ),
            u64::from((10000.0_f32 * std::f32::consts::FRAC_PI_2).to_bits()),
        ]
    }
}

fn trig_boundary_program(is_double: bool, cosine: bool, steps: u64) -> Program {
    let anchors = trig_boundary_anchors(is_double);
    let mut table = Vec::with_capacity(anchors.len() * 8);
    for bits in &anchors {
        table.extend_from_slice(&bits.to_le_bytes());
    }
    let count = (anchors.len() as u64) * steps;

    let held: RefCell<Vec<(Runtime, Option<Function>)>> = RefCell::new(Vec::new());
    let fast = place(
        Runtime::TrigFast {
            double: is_double,
            cosine,
        },
        &held,
    );
    let exact = place(
        Runtime::TrigExact {
            double: is_double,
            cosine,
        },
        &held,
    );
    let size = if is_double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);

    let mut b = Builder::new();
    let (head, p) = b.block(&[LONG, LONG, LONG]);
    let (body, _) = b.block(&[]);
    let (finish, fin) = b.block(&[LONG, LONG]);
    let zero = long(&mut b, 0);
    b.jump(head, vec![zero, zero, zero]);
    b.at(head);
    let (i, sure, wrong) = (p[0], p[1], p[2]);
    let total = long(&mut b, count);
    let more = b.compare(Compare::LessU, i, total);
    b.switch(more, vec![(finish, vec![sure, wrong]), (body, vec![])]);
    b.at(body);

    let steps_val = long(&mut b, steps);
    let anchor_idx = b.binary(Binary::DivU, i, steps_val);
    let step = b.binary(Binary::RemU, i, steps_val);
    let eight = long(&mut b, 8);
    let offset = b.binary(Binary::Mul, anchor_idx, eight);
    let base_ptr = b.emit(Op::Constant(Constant::Data(0)), &[Type::Address])[0];
    let addr = b.binary(Binary::Add, base_ptr, offset);
    let base_bits = b.load(LONG, addr);
    let half_steps = long(&mut b, steps / 2);
    let start_bits = b.binary(Binary::Sub, base_bits, half_steps);
    let bits = b.binary(Binary::Add, start_bits, step);
    let x = if is_double {
        b.float_from_bits(bits)
    } else {
        let bits32 = b.narrow(bits, Bits::B32);
        b.float_from_bits(bits32)
    };

    let result = b.call(fast, vec![x], &[float, BYTE]);
    let (value, certain) = (result[0], result[1]);
    let one_long = long(&mut b, 1);
    let next = b.binary(Binary::Add, i, one_long);
    let (check, _) = b.block(&[]);
    let (join, q) = b.block(&[LONG, LONG]);
    b.switch(certain, vec![(join, vec![sure, wrong]), (check, vec![])]);
    b.at(check);
    let right = b.call(exact, vec![x], &[float]);
    let ours = b.float_bits(value);
    let theirs = b.float_bits(right[0]);
    let same = b.compare(Compare::Equal, ours, theirs);
    let sure_one = b.binary(Binary::Add, sure, one_long);
    let wrong_one = b.binary(Binary::Add, wrong, one_long);
    let wrong_next = b.choose(same, wrong, wrong_one);
    b.jump(join, vec![sure_one, wrong_next]);
    b.at(join);
    b.jump(head, vec![next, q[0], q[1]]);
    b.at(finish);
    emit_counts(&mut b, total, fin[0], fin[1]);
    let main = b.finish(&[]);
    let mut functions: Vec<Function> = held
        .into_inner()
        .into_iter()
        .map(|(_, f)| f.expect("built"))
        .collect();
    functions.push(main);
    let main = functions.len() - 1;
    Program {
        data: vec![table.into()],
        functions,
        main,
    }
}

fn the_fast_trig_boundaries_on_evaluator(is_double: bool) {
    for cosine in [false, true] {
        let program = trig_boundary_program(is_double, cosine, 1);
        assert_eq!(scalar::check(&program), Ok(()));
        let said = scalar::run(&program);
        assert_eq!(said.status, 0);
        let (total, sure, wrong) = counts(&said.stdout);
        assert_eq!(total, trig_boundary_anchors(is_double).len() as u64);
        assert_eq!(
            wrong, 0,
            "trig_fast(cos={cosine}) disagreed with trig_exact on {wrong} of {sure} boundary inputs"
        );
    }
}

fn the_fast_trig_boundaries_in_every_executable(is_double: bool) {
    for cosine in [false, true] {
        let small = trig_boundary_program(is_double, cosine, 1);
        let said = scalar::run(&small);
        for target in runnable() {
            scalar_runs_as(&small, target, &said);
        }
        let steps = 4096u64;
        let program = trig_boundary_program(is_double, cosine, steps);
        let Some(target) = Target::host().filter(|t| t.builds_floats()) else {
            return;
        };
        let bytes = target.emit(&program);
        record(target, &[&bytes]);
        if fingerprinting() {
            return;
        }
        let ran = run(&bytes);
        assert_eq!(ran.status, 0);
        let (total, sure, wrong) = counts(&ran.stdout);
        assert_eq!(total, (trig_boundary_anchors(is_double).len() as u64) * steps);
        assert_eq!(
            wrong, 0,
            "of {total} boundary floats, {wrong} were wrong in the {sure} trig_fast(cos={cosine}) was sure of"
        );
        assert!(
            sure * 10 >= total * 7,
            "trig_fast(cos={cosine}) was sure of {sure} of {total} boundary floats"
        );
    }
}
