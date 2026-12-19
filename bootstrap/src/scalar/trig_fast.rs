//! The sine and cosine of a float by the way that is fast, which says whether
//! it can tell what the nearest float is, and leaves the rest to
//! [`super::trig`], which is right for every float and is not fast.
//!
//! This is the strategy of Ziv, matching [`super::exp_fast`] and
//! [`super::ln_fast`]: for `|x| <= 65536`, reduce `x = k * (pi / 2) + r` with
//! `|r| <= pi / 4` using 3-part Cody-Waite (`P1`, `P2` each 33 bits so `k * P1`
//! and `k * P2` are exact for `|k| < 2^20`, plus `P3` with residual `< 2^-122`),
//! evaluate `sin(r)` or `cos(r)` as a double-double to >75 bits, and return if
//! the error bound cannot cross a midpoint between two floats of the target
//! size; otherwise fall back to the exact 256-bit Payne-Hanek path.

use super::ln_fast::{two_sum, ziv_check};
use super::ryu::{and, c, eq};
use super::{
    Binary, Bits, Builder, FloatBinary, FloatBits, FloatCompare, Function, Fused, Type, Value,
};

const TWO_OVER_PI: u64 = 0x3fe45f306dc9c883;
const P1: u64 = 0x3ff921fb54400000; // pi/2 top 33 bits
const P2: u64 = 0x3dd0b4611a600000; // pi/2 next 33 bits
const P3: u64 = 0x3ba3198a2e037073; // pi/2 next 53 bits (residual < 2^-122)

const S3_HI: u64 = 0xbfc5555555555555; // -1/3! hi
const S3_LO: u64 = 0xbc65555555555555; // -1/3! lo
const S5_HI: u64 = 0x3f81111111111111; // +1/5! hi
const S5_LO: u64 = 0x3c01111111111111; // +1/5! lo
const S7_HI: u64 = 0xbf2a01a01a01a01a; // -1/7! hi
const S7_LO: u64 = 0xbb6a01a01a01a01a; // -1/7! lo
const S9: u64 = 0x3ec71de3a556c734; // +1/9!
const S11: u64 = 0xbe5ae64567f544e4; // -1/11!
const S13: u64 = 0x3de6124613a86d09; // +1/13!
const S15: u64 = 0xbd6ae7f3e733b81f; // -1/15!
const S17: u64 = 0x3ce952c77030ad4a; // +1/17!
const S19: u64 = 0xbc62f49b46814157; // -1/19!
const S21: u64 = 0x3bd71b8ef6dcf572; // +1/21!

const C4_HI: u64 = 0x3fa5555555555555; // +1/4! hi
const C4_LO: u64 = 0x3c45555555555555; // +1/4! lo
const C6_HI: u64 = 0xbf56c16c16c16c17; // -1/6! hi
const C6_LO: u64 = 0x3bef49f49f49f49f; // -1/6! lo
const C8_HI: u64 = 0x3efa01a01a01a01a; // +1/8! hi
const C8_LO: u64 = 0x3b3a01a01a01a01a; // +1/8! lo
const C10: u64 = 0xbe927e4fb7789f5c; // -1/10!
const C12: u64 = 0x3e21eed8eff8d898; // +1/12!
const C14: u64 = 0xbda93974a8c07c9d; // -1/14!
const C16: u64 = 0x3d2ae7f3e733b81f; // +1/16!
const C18: u64 = 0xbca6827863b97d97; // -1/18!
const C20: u64 = 0x3c1e542ba4020225; // +1/20!
const C22: u64 = 0xbb90ce396db7f853; // -1/22!

const F64: Type = Type::Float(FloatBits::F64);

fn lit(f: &mut Builder, bits: u64) -> Value {
    f.float(FloatBits::F64, bits)
}

fn number(f: &mut Builder, v: f64) -> Value {
    f.float(FloatBits::F64, v.to_bits())
}

fn add(f: &mut Builder, a: Value, b: Value) -> Value {
    f.float_binary(FloatBinary::Add, a, b)
}

fn sub(f: &mut Builder, a: Value, b: Value) -> Value {
    f.float_binary(FloatBinary::Sub, a, b)
}

fn mul(f: &mut Builder, a: Value, b: Value) -> Value {
    f.float_binary(FloatBinary::Mul, a, b)
}

fn sin_poly(f: &mut Builder, rhh: Value, rll: Value, r2: Value, r2e: Value) -> (Value, Value) {
    // `r^3 = r3 + r3e`
    let r3 = mul(f, r2, rhh);
    let r3_e1 = f.float_fused(Fused::MulSub, r2, rhh, r3);
    let r3_e2 = f.float_fused(Fused::MulAdd, r2e, rhh, r3_e1);
    let r3e = f.float_fused(Fused::MulAdd, r2, rll, r3_e2);

    let s3_hi = lit(f, S3_HI);
    let s3_lo = lit(f, S3_LO);
    let t3_hi = mul(f, r3, s3_hi);
    let t3_e1 = f.float_fused(Fused::MulSub, r3, s3_hi, t3_hi);
    let t3_e2 = f.float_fused(Fused::MulAdd, r3, s3_lo, t3_e1);
    let t3_lo = f.float_fused(Fused::MulAdd, r3e, s3_hi, t3_e2);

    // `r^5 = r5 + r5e`
    let r5 = mul(f, r3, r2);
    let r5_e1 = f.float_fused(Fused::MulSub, r3, r2, r5);
    let r5_e2 = f.float_fused(Fused::MulAdd, r3e, r2, r5_e1);
    let r5e = f.float_fused(Fused::MulAdd, r3, r2e, r5_e2);

    let s5_hi = lit(f, S5_HI);
    let s5_lo = lit(f, S5_LO);
    let t5_hi = mul(f, r5, s5_hi);
    let t5_e1 = f.float_fused(Fused::MulSub, r5, s5_hi, t5_hi);
    let t5_e2 = f.float_fused(Fused::MulAdd, r5, s5_lo, t5_e1);
    let t5_lo = f.float_fused(Fused::MulAdd, r5e, s5_hi, t5_e2);

    // `r^7 = r7 + r7e`
    let r7 = mul(f, r5, r2);
    let r7_e1 = f.float_fused(Fused::MulSub, r5, r2, r7);
    let r7_e2 = f.float_fused(Fused::MulAdd, r5e, r2, r7_e1);
    let r7e = f.float_fused(Fused::MulAdd, r5, r2e, r7_e2);

    let s7_hi = lit(f, S7_HI);
    let s7_lo = lit(f, S7_LO);
    let t7_hi = mul(f, r7, s7_hi);
    let t7_e1 = f.float_fused(Fused::MulSub, r7, s7_hi, t7_hi);
    let t7_e2 = f.float_fused(Fused::MulAdd, r7, s7_lo, t7_e1);
    let t7_lo = f.float_fused(Fused::MulAdd, r7e, s7_hi, t7_e2);

    // Tail `r^9 * (S9 + r^2 * (...))`
    let mut poly = lit(f, S21);
    for coeff in [S19, S17, S15, S13, S11, S9] {
        let next = lit(f, coeff);
        poly = f.float_fused(Fused::MulAdd, poly, r2, next);
    }
    let r9 = mul(f, r7, r2);
    let q = mul(f, r9, poly);

    let (a1, b1) = two_sum(f, rhh, t3_hi);
    let (a2, b2) = two_sum(f, a1, t5_hi);
    let (a3, b3) = two_sum(f, a2, t7_hi);
    let lo1 = add(f, b1, b2);
    let lo2 = add(f, lo1, b3);
    let lo3 = add(f, lo2, rll);
    let lo4 = add(f, lo3, t3_lo);
    let lo5 = add(f, lo4, t5_lo);
    let lo6 = add(f, lo5, t7_lo);
    let lo7 = add(f, lo6, q);
    two_sum(f, a3, lo7)
}

fn cos_poly(f: &mut Builder, r2: Value, r2e: Value) -> (Value, Value) {
    let neg_half = number(f, -0.5);
    let t2_hi = mul(f, r2, neg_half);
    let t2_lo = mul(f, r2e, neg_half);

    // `r^4 = r4 + r4e`
    let r4 = mul(f, r2, r2);
    let r4_e1 = f.float_fused(Fused::MulSub, r2, r2, r4);
    let two = number(f, 2.0);
    let two_r2 = mul(f, two, r2);
    let r4e = f.float_fused(Fused::MulAdd, two_r2, r2e, r4_e1);

    let c4_hi = lit(f, C4_HI);
    let c4_lo = lit(f, C4_LO);
    let t4_hi = mul(f, r4, c4_hi);
    let t4_e1 = f.float_fused(Fused::MulSub, r4, c4_hi, t4_hi);
    let t4_e2 = f.float_fused(Fused::MulAdd, r4, c4_lo, t4_e1);
    let t4_lo = f.float_fused(Fused::MulAdd, r4e, c4_hi, t4_e2);

    // `r^6 = r6 + r6e`
    let r6 = mul(f, r4, r2);
    let r6_e1 = f.float_fused(Fused::MulSub, r4, r2, r6);
    let r6_e2 = f.float_fused(Fused::MulAdd, r4e, r2, r6_e1);
    let r6e = f.float_fused(Fused::MulAdd, r4, r2e, r6_e2);

    let c6_hi = lit(f, C6_HI);
    let c6_lo = lit(f, C6_LO);
    let t6_hi = mul(f, r6, c6_hi);
    let t6_e1 = f.float_fused(Fused::MulSub, r6, c6_hi, t6_hi);
    let t6_e2 = f.float_fused(Fused::MulAdd, r6, c6_lo, t6_e1);
    let t6_lo = f.float_fused(Fused::MulAdd, r6e, c6_hi, t6_e2);

    // `r^8 = r8 + r8e`
    let r8 = mul(f, r4, r4);
    let r8_e1 = f.float_fused(Fused::MulSub, r4, r4, r8);
    let two_r4 = mul(f, two, r4);
    let r8e = f.float_fused(Fused::MulAdd, two_r4, r4e, r8_e1);

    let c8_hi = lit(f, C8_HI);
    let c8_lo = lit(f, C8_LO);
    let t8_hi = mul(f, r8, c8_hi);
    let t8_e1 = f.float_fused(Fused::MulSub, r8, c8_hi, t8_hi);
    let t8_e2 = f.float_fused(Fused::MulAdd, r8, c8_lo, t8_e1);
    let t8_lo = f.float_fused(Fused::MulAdd, r8e, c8_hi, t8_e2);

    // Tail `r^10 * (C10 + r^2 * (...))`
    let mut poly = lit(f, C22);
    for coeff in [C20, C18, C16, C14, C12, C10] {
        let next = lit(f, coeff);
        poly = f.float_fused(Fused::MulAdd, poly, r2, next);
    }
    let r10 = mul(f, r8, r2);
    let q = mul(f, r10, poly);

    let one = number(f, 1.0);
    let (a1, b1) = two_sum(f, one, t2_hi);
    let (a2, b2) = two_sum(f, a1, t4_hi);
    let (a3, b3) = two_sum(f, a2, t6_hi);
    let (a4, b4) = two_sum(f, a3, t8_hi);
    let lo1 = add(f, b1, b2);
    let lo2 = add(f, lo1, b3);
    let lo3 = add(f, lo2, b4);
    let lo4 = add(f, lo3, t2_lo);
    let lo5 = add(f, lo4, t4_lo);
    let lo6 = add(f, lo5, t6_lo);
    let lo7 = add(f, lo6, t8_lo);
    let lo8 = add(f, lo7, q);
    two_sum(f, a4, lo8)
}

/// The function that gives `sin(x)` or `cos(x)` of a float of the size, and
/// whether it is the float nearest the exact one: 1, or 0 when the exact
/// function must say.
pub(super) fn fast(double: bool, cosine: bool) -> Function {
    let size = if double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);
    let mut f = Builder::new();
    let x = f.params(&[float])[0];
    let xd = if double {
        x
    } else {
        f.float_resize(x, FloatBits::F64)
    };
    let bits = f.float_bits(xd);
    let abs_mask = c(&mut f, 0x7fff_ffff_ffff_ffff);
    let abs_bits = and(&mut f, bits, abs_mask);
    let zero_i = c(&mut f, 0);
    let is_zero = eq(&mut f, abs_bits, zero_i);
    let (ret_zero, check_range) = (f.block(&[]).0, f.block(&[]).0);
    f.switch(is_zero, vec![(check_range, vec![]), (ret_zero, vec![])]);

    // Exact at `±0.0`: `cos(±0.0) = 1.0`, `sin(±0.0) = ±0.0`.
    f.at(ret_zero);
    let zval = if cosine {
        if double {
            f.float(FloatBits::F64, 1.0f64.to_bits())
        } else {
            f.float(FloatBits::F32, u64::from(1.0f32.to_bits()))
        }
    } else {
        x
    };
    let yes = f.int(Bits::B8, 1);
    f.ret(vec![zval, yes]);

    f.at(check_range);
    let abs_xd = f.float_from_bits(abs_bits);
    let limit = number(&mut f, 65536.0);
    let in_range = f.float_compare(FloatCompare::LessEqual, abs_xd, limit);
    let (out_of_range, compute) = (f.block(&[]).0, f.block(&[]).0);
    f.switch(in_range, vec![(out_of_range, vec![]), (compute, vec![])]);

    f.at(out_of_range);
    let no = f.int(Bits::B8, 0);
    f.ret(vec![x, no]);

    f.at(compute);
    // `k = round(xd * (2 / pi))`
    let two_over_pi = lit(&mut f, TWO_OVER_PI);
    let scaled = mul(&mut f, xd, two_over_pi);
    let zero_f = number(&mut f, 0.0);
    let non_neg = f.float_compare(FloatCompare::GreaterEqual, scaled, zero_f);
    let half_pos = number(&mut f, 0.5);
    let half_neg = number(&mut f, -0.5);
    let half = f.choose(non_neg, half_pos, half_neg);
    let shifted = add(&mut f, scaled, half);
    let k = f.int_from_float(true, shifted, Bits::B64);
    let kf = f.float_from_int(true, k, FloatBits::F64);

    // 3-part Cody-Waite reduction: `r = xd - kf * (P1 + P2 + P3)`.
    let p1 = lit(&mut f, P1);
    let p2 = lit(&mut f, P2);
    let p3 = lit(&mut f, P3);
    let rh = f.float_fused(Fused::NegMulAdd, kf, p1, xd);
    let prod2 = mul(&mut f, kf, p2);
    let neg_prod2 = f.float_negate(prod2);
    let (s1, e1) = two_sum(&mut f, rh, neg_prod2);
    let prod3 = mul(&mut f, kf, p3);
    let prod3e = f.float_fused(Fused::MulSub, kf, p3, prod3);
    let neg_prod3 = f.float_negate(prod3);
    let (s2, e2) = two_sum(&mut f, s1, neg_prod3);
    let e_sum = add(&mut f, e1, e2);
    let rl = sub(&mut f, e_sum, prod3e);
    let (rhh, rll) = two_sum(&mut f, s2, rl);

    // `r^2 = r2 + r2e`
    let r2 = mul(&mut f, rhh, rhh);
    let r2_e1 = f.float_fused(Fused::MulSub, rhh, rhh, r2);
    let two = number(&mut f, 2.0);
    let two_rhh = mul(&mut f, two, rhh);
    let r2e = f.float_fused(Fused::MulAdd, two_rhh, rll, r2_e1);

    let q_raw = if cosine {
        let one_i = c(&mut f, 1);
        f.binary(Binary::Add, k, one_i)
    } else {
        k
    };
    let three_i = c(&mut f, 3);
    let q = and(&mut f, q_raw, three_i);
    let one_i = c(&mut f, 1);
    let need_cos = and(&mut f, q, one_i);
    let two_i = c(&mut f, 2);
    let neg_bit = and(&mut f, q, two_i);
    let neg_zero = eq(&mut f, neg_bit, zero_i);
    let negate = super::ryu::not(&mut f, neg_zero);

    let (do_sin, do_cos) = (f.block(&[]).0, f.block(&[]).0);
    let (join, joined) = f.block(&[F64, F64]);
    let need_cos_b = f.narrow(need_cos, Bits::B8);
    f.switch(need_cos_b, vec![(do_sin, vec![]), (do_cos, vec![])]);

    f.at(do_sin);
    let (shi, slo) = sin_poly(&mut f, rhh, rll, r2, r2e);
    f.jump(join, vec![shi, slo]);

    f.at(do_cos);
    let (chi, clo) = cos_poly(&mut f, r2, r2e);
    f.jump(join, vec![chi, clo]);

    f.at(join);
    let raw_hi = joined[0];
    let raw_lo = joined[1];
    let neg_hi = f.float_negate(raw_hi);
    let neg_lo = f.float_negate(raw_lo);
    let rhi = f.choose(negate, neg_hi, raw_hi);
    let rlo = f.choose(negate, neg_lo, raw_lo);

    let rhi_bits = f.float_bits(rhi);
    let abs_rhi_bits = and(&mut f, rhi_bits, abs_mask);
    let abs_rhi = f.float_from_bits(abs_rhi_bits);
    let rel_scale = number(
        &mut f,
        if double {
            2f64.powi(-67)
        } else {
            2f64.powi(-66)
        },
    );
    let rel_err = mul(&mut f, abs_rhi, rel_scale);
    let k_is_zero = eq(&mut f, k, zero_i);
    let red_err_nz = number(&mut f, 2f64.powi(-92));
    let red_err = f.choose(k_is_zero, zero_f, red_err_nz);
    let err = add(&mut f, rel_err, red_err);

    let (value, certain) = ziv_check(&mut f, rhi, rlo, err, double);
    f.ret(vec![value, certain]);
    f.finish(&[float, Type::Int(Bits::B8)])
}

/// The function that gives `sin(x)` or `cos(x)`: the float that `fast` gives
/// when it is sure of it, and otherwise the one `exact` gives.
pub(super) fn trig(double: bool, _cosine: bool, fast: usize, exact: usize) -> Function {
    let size = if double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);
    let mut f = Builder::new();
    let x = f.params(&[float])[0];
    let results = f.call(fast, vec![x], &[float, Type::Int(Bits::B8)]);
    let (done, not_done) = (f.block(&[]).0, f.block(&[]).0);
    f.switch(results[1], vec![(not_done, vec![]), (done, vec![])]);
    f.at(done);
    f.ret(vec![results[0]]);
    f.at(not_done);
    let value = f.call(exact, vec![x], &[float]);
    f.ret(value);
    f.finish(&[float])
}
