//! The natural logarithm of a float by the way that is fast, which says whether
//! it can tell what the nearest float is, and leaves the rest to [`super::ln`],
//! which is right for every float and is not fast.
//!
//! This is the strategy of Ziv, matching [`super::exp_fast`]: work the result
//! out to about 20 bits more than an `f64` has, and if the error bound cannot
//! cross a midpoint between two floats of the target size, return that float;
//! otherwise fall back to the exact 256-bit path.

use super::runtime::after;
use super::ryu::{and, c, eq, not, or};
use super::{
    Binary, Bits, Builder, Compare, FloatBinary, FloatBits, FloatCompare, Function, Fused, Type,
    Value,
};

const LN2_HI: u64 = 0x3fe62e42fefa39ef;
const LN2_LO: u64 = 0x3c7abc9e3b39803f;

const C3_HI: u64 = 0x3fd5555555555555; //  1/3 hi
const C3_LO: u64 = 0x3c75555555555555; //  1/3 lo
const C4: u64 = 0xbfd0000000000000; // -1/4
const C5: u64 = 0x3fc999999999999a; //  1/5
const C6: u64 = 0xbfc5555555555555; // -1/6
const C7: u64 = 0x3fc2492492492492; //  1/7
const C8: u64 = 0xbfc0000000000000; // -1/8
const C9: u64 = 0x3fbc71c71c71c71c; //  1/9
const C10: u64 = 0xbfb999999999999a; // -1/10
const C11: u64 = 0x3fb745d1745d1746; //  1/11

/// For each `j` in `0..64`: `(inv_j, log_hi, log_lo)` where `inv_j` is the
/// nearest `f64` to `1 / (1 + j / 64)` and `log_hi + log_lo = -ln(inv_j)`.
const TABLE: [(u64, u64, u64); 64] = [
    (0x3ff0000000000000, 0x0000000000000000, 0x0000000000000000),
    (0x3fef81f81f81f820, 0x3f8fc0a8b0fc03c4, 0xbc183092c5964281),
    (0x3fef07c1f07c1f08, 0x3f9f829b0e7832f8, 0x3c333e3f04f1ef25),
    (0x3fee9131abf0b767, 0x3fa77458f632dcff, 0x3c08d3ca87b92968),
    (0x3fee1e1e1e1e1e1e, 0x3faf0a30c01162a8, 0x3c485f325c5bbacd),
    (0x3fedae6076b981db, 0x3fb341d7961bd1d0, 0xbc53599f227becbb),
    (0x3fed41d41d41d41d, 0x3fb6f0d28ae56b4e, 0xbc420db323097324),
    (0x3fecd85689039b0b, 0x3fba926d3a4ad562, 0xbc4d7a16eab1e2ad),
    (0x3fec71c71c71c71c, 0x3fbe27076e2af2ea, 0xbc361578001e015a),
    (0x3fec0e070381c0e0, 0x3fc0d77e7cd08e5b, 0x3c69a5dc5e9030ad),
    (0x3febacf914c1bad0, 0x3fc29552f81ff521, 0x3c6301771c407dc0),
    (0x3feb4e81b4e81b4f, 0x3fc44d2b6ccb7d1c, 0x3c47d3d950f87e23),
    (0x3feaf286bca1af28, 0x3fc5ff3070a793d6, 0xbc5bc60efafc6f6c),
    (0x3fea98ef606a63be, 0x3fc7ab890210d907, 0xbc61072534a57e7d),
    (0x3fea41a41a41a41a, 0x3fc9525a9cf456b6, 0xbc626fb3e2b1d1da),
    (0x3fe9ec8e951033d9, 0x3fcaf3c94e80bff3, 0x3c6a3398064df33e),
    (0x3fe999999999999a, 0x3fcc8ff7c79a9a20, 0xbc64f689f8434011),
    (0x3fe948b0fcd6e9e0, 0x3fce27076e2af2e8, 0xbc461578001e015e),
    (0x3fe8f9c18f9c18fa, 0x3fcfb9186d5e3e29, 0x3c6355519b0de535),
    (0x3fe8acb90f6bf3aa, 0x3fd0a324e27390e2, 0x3c7bdcfde8061c03),
    (0x3fe8618618618618, 0x3fd1675cababa60f, 0x3c2ce63eab883727),
    (0x3fe8181818181818, 0x3fd22941fbcf7966, 0xbc5dbd7ac258a2bd),
    (0x3fe7d05f417d05f4, 0x3fd2e8e2bae11d31, 0xbc61e99b72bd7bf2),
    (0x3fe78a4c8178a4c8, 0x3fd3a64c556945ea, 0x3c3cbcd735d03424),
    (0x3fe745d1745d1746, 0x3fd4618bc21c5ec2, 0xbc27a42642661c62),
    (0x3fe702e05c0b8170, 0x3fd51aad872df82e, 0xbc7d8db0a7cc1543),
    (0x3fe6c16c16c16c17, 0x3fd5d1bdbf5809ca, 0xbc77dc9c7c23801f),
    (0x3fe6816816816817, 0x3fd686c81e9b14ad, 0x3c7710af840538e3),
    (0x3fe642c8590b2164, 0x3fd739d7f6bbd007, 0x3c5ce24c53fad3f0),
    (0x3fe6058160581606, 0x3fd7eaf83b82afc2, 0xbc4698b43096b576),
    (0x3fe5c9882b931057, 0x3fd89a3386c1425b, 0x3c62d38c40881e0b),
    (0x3fe58ed2308158ed, 0x3fd947941c2116fb, 0x3c61266e8a3e8838),
    (0x3fe5555555555555, 0x3fd9f323ecbf984d, 0xbc4a92e513217f58),
    (0x3fe51d07eae2f815, 0x3fda9cec9a9a084a, 0xbc5ab7b00ad0dabc),
    (0x3fe4e5e0a72f0539, 0x3fdb44f77bcc8f64, 0xbc2a0892a8b38eed),
    (0x3fe4afd6a052bf5b, 0x3fdbeb4d9da71b7a, 0x3c7be1874deaef08),
    (0x3fe47ae147ae147b, 0x3fdc8ff7c79a9a21, 0x3c73097607bcbfee),
    (0x3fe446f86562d9fb, 0x3fdd32fe7e00ebd5, 0x3c64ef6465f5f46e),
    (0x3fe4141414141414, 0x3fddd46a04c1c4a1, 0xbc119d95b62e2476),
    (0x3fe3e22cbce4a902, 0x3fde744261d68789, 0x3c7cdf68dbcf2ed3),
    (0x3fe3b13b13b13b14, 0x3fdf128f5faf06ec, 0xbc7328df13bb38c2),
    (0x3fe3813813813814, 0x3fdfaf588f78f31d, 0x3c6cd7d9f2754362),
    (0x3fe3521cfb2b78c1, 0x3fe02552a5a5d0ff, 0x3c6e9c695d7ee800),
    (0x3fe323e34a2b10bf, 0x3fe0723e5c1cdf41, 0xbc46a1a71dbba44e),
    (0x3fe2f684bda12f68, 0x3fe0be72e4252a83, 0x3c7b4c4bdd99efff),
    (0x3fe2c9fb4d812ca0, 0x3fe109f39e2d4c96, 0x3c8f78fb26c2de46),
    (0x3fe29e4129e4129e, 0x3fe154c3d2f4d5ea, 0x3c698f33a3965e29),
    (0x3fe27350b8812735, 0x3fe19ee6b467c96f, 0xbc6fa3422887e218),
    (0x3fe2492492492492, 0x3fe1e85f5e7040d1, 0xbc8084e99683070e),
    (0x3fe21fb78121fb78, 0x3fe23130d7bebf43, 0xbc8748725e374d6e),
    (0x3fe1f7047dc11f70, 0x3fe2795e1289b11b, 0x3c8ade0fcf6e5a1d),
    (0x3fe1cf06ada2811d, 0x3fe2c0e9ed448e8c, 0xbc88a158f3917586),
    (0x3fe1a7b9611a7b96, 0x3fe307d7334f10be, 0x3c7fdac850fab36d),
    (0x3fe1811811811812, 0x3fe34e289d9ce1d2, 0x3c7775c96c42e729),
    (0x3fe15b1e5f75270d, 0x3fe393e0d3562a1a, 0xbc838eef67f2483a),
    (0x3fe135c81135c811, 0x3fe3d9026a7156fb, 0x3c50084c7a15a4f5),
    (0x3fe1111111111111, 0x3fe41d8fe84672af, 0xbc8ee6d0cf42e7fa),
    (0x3fe0ecf56be69c90, 0x3fe4618bc21c5ec2, 0x3c7e85bd9bd99e3a),
    (0x3fe0c9714fbcda3b, 0x3fe4a4f85db03ebb, 0xbc8d76102e1644f2),
    (0x3fe0a6810a6810a7, 0x3fe4e7d811b75bb0, 0xbc85d3d9ea6e9ea8),
    (0x3fe0842108421084, 0x3fe52a2d265bc5ab, 0x3c773be4578ad97b),
    (0x3fe0624dd2f1a9fc, 0x3fe56bf9d5b3f399, 0x3c611c6217363fcb),
    (0x3fe0410410410410, 0x3fe5ad404c359f2d, 0x3c8eca6aa97c08e7),
    (0x3fe0204081020408, 0x3fe5ee02a9241676, 0xbc8bca7da80b6f7e),
];

/// The table as bytes: for each `j`, `(inv_j, log_hi, log_lo)` as three 8-byte
/// little-endian IEEE 754 floats (24 bytes per entry, 1536 bytes total).
pub fn table() -> Vec<u8> {
    let mut out = Vec::with_capacity(64 * 24);
    for (inv, hi, lo) in TABLE {
        out.extend_from_slice(&inv.to_le_bytes());
        out.extend_from_slice(&hi.to_le_bytes());
        out.extend_from_slice(&lo.to_le_bytes());
    }
    out
}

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

/// `a + b` as the sum and its rounding error, exact.
pub(super) fn two_sum(f: &mut Builder, a: Value, b: Value) -> (Value, Value) {
    let s = add(f, a, b);
    let bb = sub(f, s, a);
    let inner = sub(f, s, bb);
    let left = sub(f, a, inner);
    let right = sub(f, b, bb);
    (s, add(f, left, right))
}

/// Signed Ziv rounding check for `(rhi, rlo)` with absolute error bound `err`.
/// Returns `(rounded_value, certain_flag)` where `certain_flag` is `1` iff
/// `rhi + rlo + eps` for all `|eps| <= err` rounds to `rounded_value` and the
/// result is a normal float of the target size.
pub(super) fn ziv_check(
    f: &mut Builder,
    rhi: Value,
    rlo: Value,
    err: Value,
    double: bool,
) -> (Value, Value) {
    let zero = c(f, 0);
    if double {
        let bits = f.float_bits(rhi);
        let abs_mask = c(f, 0x7fff_ffff_ffff_ffff);
        let abs_bits = and(f, bits, abs_mask);
        let sign_shift = c(f, 63);
        let sign = f.binary(Binary::ShiftRightU, bits, sign_shift);
        let sign_zero = eq(f, sign, zero);
        let is_neg = not(f, sign_zero);
        let neg_rlo = f.float_negate(rlo);
        let adj_rlo = f.choose(is_neg, neg_rlo, rlo);

        let mant_mask = c(f, (1u64 << 52) - 1);
        let mantissa = and(f, abs_bits, mant_mask);
        let fifty_two = c(f, 52);
        let field = f.binary(Binary::ShiftRightU, abs_bits, fifty_two);
        // Require `field >= 123` (|rhi| >= 2^-900) and `field < 2047` (finite)
        // so `field - 53 >= 70` is always a normal f64 exponent.
        let min_field = c(f, 123);
        let max_field = c(f, 2047);
        let too_small = f.compare(Compare::LessU, field, min_field);
        let big_enough = not(f, too_small);
        let finite = f.compare(Compare::LessU, field, max_field);
        let normal = f.binary(Binary::And, big_enough, finite);

        let fifty_three = c(f, 53);
        let half_field = f.binary(Binary::Sub, field, fifty_three);
        let safe_field = f.choose(normal, half_field, fifty_three);
        let half_bits = f.binary(Binary::ShiftLeft, safe_field, fifty_two);
        let half = f.float_from_bits(half_bits);
        let power = eq(f, mantissa, zero);
        let quarter_c = number(f, 0.5);
        let quarter = mul(f, half, quarter_c);
        let below_half = f.choose(power, quarter, half);
        let high_edge = add(f, adj_rlo, err);
        let low_edge = sub(f, adj_rlo, err);
        let minus_below = f.float_negate(below_half);
        let up = f.float_compare(FloatCompare::Less, high_edge, half);
        let down = f.float_compare(FloatCompare::Greater, low_edge, minus_below);
        let in_margin = f.binary(Binary::And, up, down);
        let certain = f.binary(Binary::And, normal, in_margin);
        (rhi, certain)
    } else {
        let narrow = f.float_resize(rhi, FloatBits::F32);
        let wide = f.float_resize(narrow, FloatBits::F64);
        let deviation_exact = sub(f, rhi, wide);
        let deviation = add(f, deviation_exact, rlo);
        let bits32 = f.float_bits(narrow);
        let bits = f.widen(false, bits32, Bits::B64);
        let abs_mask = c(f, 0x7fff_ffff);
        let abs_bits = and(f, bits, abs_mask);
        let sign_shift = c(f, 31);
        let sign = f.binary(Binary::ShiftRightU, bits, sign_shift);
        let sign_zero = eq(f, sign, zero);
        let is_neg = not(f, sign_zero);
        let neg_dev = f.float_negate(deviation);
        let adj_dev = f.choose(is_neg, neg_dev, deviation);

        let mant_mask = c(f, (1u64 << 23) - 1);
        let mantissa = and(f, abs_bits, mant_mask);
        let twenty_three = c(f, 23);
        let field = f.binary(Binary::ShiftRightU, abs_bits, twenty_three);
        let min_field = c(f, 10);
        let max_field = c(f, 255);
        let too_small = f.compare(Compare::LessU, field, min_field);
        let big_enough = not(f, too_small);
        let finite = f.compare(Compare::LessU, field, max_field);
        let normal = f.binary(Binary::And, big_enough, finite);

        let shift = c(f, 1023 - 151);
        let half_field = f.binary(Binary::Add, field, shift);
        let fifty_two = c(f, 52);
        let half_bits = f.binary(Binary::ShiftLeft, half_field, fifty_two);
        let half = f.float_from_bits(half_bits);
        let power = eq(f, mantissa, zero);
        let quarter_c = number(f, 0.5);
        let quarter = mul(f, half, quarter_c);
        let below_half = f.choose(power, quarter, half);
        let high_edge = add(f, adj_dev, err);
        let low_edge = sub(f, adj_dev, err);
        let minus_below = f.float_negate(below_half);
        let up = f.float_compare(FloatCompare::Less, high_edge, half);
        let down = f.float_compare(FloatCompare::Greater, low_edge, minus_below);
        let in_margin = f.binary(Binary::And, up, down);
        let certain = f.binary(Binary::And, normal, in_margin);
        (narrow, certain)
    }
}

/// Computes `ln(x)` as `(rhi, rlo)` for a positive normal `f64` `x`, with
/// relative error at most `2^-72 * |rhi|`.
fn core(f: &mut Builder, x: Value, table: Value) -> (Value, Value) {
    let bits = f.float_bits(x);
    let fifty_two = c(f, 52);
    let exp_field = f.binary(Binary::ShiftRightU, bits, fifty_two);
    let bias = c(f, 1023);
    let e_raw = f.binary(Binary::Sub, exp_field, bias);

    let mant_mask = c(f, (1u64 << 52) - 1);
    let mant = and(f, bits, mant_mask);
    let one_exp = c(f, 0x3ff0_0000_0000_0000);
    let m_bits = or(f, mant, one_exp);
    let m_raw = f.float_from_bits(m_bits);

    // Round mantissa to nearest `1 + j / 64`: `j_raw = (mant + 2^45) >> 46` in `0..=64`.
    let half_step = c(f, 1u64 << 45);
    let rounded = f.binary(Binary::Add, mant, half_step);
    let forty_six = c(f, 46);
    let j_raw = f.binary(Binary::ShiftRightU, rounded, forty_six);
    let six = c(f, 6);
    let carry = f.binary(Binary::ShiftRightU, j_raw, six); // 0 or 1
    let sixty_three = c(f, 63);
    let j = and(f, j_raw, sixty_three);
    let e = f.binary(Binary::Add, e_raw, carry);

    let zero = c(f, 0);
    let no_carry = eq(f, carry, zero);
    let has_carry = not(f, no_carry);
    let half_c = number(f, 0.5);
    let m_half = mul(f, m_raw, half_c);
    let m = f.choose(has_carry, m_half, m_raw);

    // Load `(inv_j, log_hi, log_lo)` at offset `j * 24 = (j << 4) + (j << 3)`.
    let four = c(f, 4);
    let three = c(f, 3);
    let off16 = f.binary(Binary::ShiftLeft, j, four);
    let off8 = f.binary(Binary::ShiftLeft, j, three);
    let offset = f.binary(Binary::Add, off16, off8);
    let at_inv = after(f, table, offset);
    let eight = c(f, 8);
    let at_hi = after(f, at_inv, eight);
    let at_lo = after(f, at_hi, eight);
    let inv_j = f.load(F64, at_inv);
    let log_hi = f.load(F64, at_hi);
    let log_lo = f.load(F64, at_lo);

    // `u = m * inv_j - 1` as exact double-double `(uh, ul)`.
    let p = mul(f, m, inv_j);
    let pe = f.float_fused(Fused::MulSub, m, inv_j, p);
    let one = number(f, 1.0);
    let s = sub(f, p, one);
    let (uh, ul) = two_sum(f, s, pe);

    // `ln(1 + u) = u - u^2/2 + u^3/3 + u^4 * P(u)`.
    let u2 = mul(f, uh, uh);
    let u2e = f.float_fused(Fused::MulSub, uh, uh, u2);
    let neg_half = number(f, -0.5);
    let neg_half_u2 = mul(f, u2, neg_half);
    let uh_ul = mul(f, uh, ul);
    let neg_half_u2e_1 = mul(f, u2e, neg_half);
    let neg_half_u2e = sub(f, neg_half_u2e_1, uh_ul);

    // `u^3 / 3` to >80 bits.
    let u3 = mul(f, u2, uh);
    let u3e = f.float_fused(Fused::MulSub, u2, uh, u3);
    let c3_hi = lit(f, C3_HI);
    let c3_lo = lit(f, C3_LO);
    let t3_hi = mul(f, u3, c3_hi);
    let t3_e1 = f.float_fused(Fused::MulSub, u3, c3_hi, t3_hi);
    let t3_e2 = f.float_fused(Fused::MulAdd, u3, c3_lo, t3_e1);
    let u2_ul = mul(f, u2, ul);
    let t3_e3 = add(f, t3_e2, u2_ul);
    let u2e_uh = mul(f, u2e, uh);
    let u3_extra = add(f, u3e, u2e_uh);
    let t3_lo = f.float_fused(Fused::MulAdd, u3_extra, c3_hi, t3_e3);

    // `u^4 * P(u)` from degree 4 through 11.
    let mut poly = lit(f, C11);
    for coeff in [C10, C9, C8, C7, C6, C5, C4] {
        let next = lit(f, coeff);
        poly = f.float_fused(Fused::MulAdd, poly, uh, next);
    }
    let u4 = mul(f, u2, u2);
    let q = mul(f, u4, poly);

    let (p1, e1) = two_sum(f, uh, neg_half_u2);
    let (p2, e2) = two_sum(f, p1, t3_hi);
    let plo1 = add(f, e1, e2);
    let plo2 = add(f, plo1, ul);
    let plo3 = add(f, plo2, neg_half_u2e);
    let plo4 = add(f, plo3, t3_lo);
    let plo5 = add(f, plo4, q);
    let (poly_hi, poly_lo) = two_sum(f, p2, plo5);

    // `e * (LN2_HI + LN2_LO) + (log_hi + log_lo) + (poly_hi + poly_lo)`.
    let ef = f.float_from_int(true, e, FloatBits::F64);
    let ln2_hi = lit(f, LN2_HI);
    let ln2_lo = lit(f, LN2_LO);
    let e_hi = mul(f, ef, ln2_hi);
    let e_err = f.float_fused(Fused::MulSub, ef, ln2_hi, e_hi);
    let e_lo = f.float_fused(Fused::MulAdd, ef, ln2_lo, e_err);

    let (k_hi, k_e1) = two_sum(f, e_hi, log_hi);
    let k_lo_1 = add(f, k_e1, e_lo);
    let k_lo = add(f, k_lo_1, log_lo);

    let (r_s, r_e) = two_sum(f, k_hi, poly_hi);
    let r_lo_1 = add(f, r_e, k_lo);
    let r_lo_2 = add(f, r_lo_1, poly_lo);
    two_sum(f, r_s, r_lo_2)
}

/// The function that gives `ln(x)` of a float of the size, and whether it is
/// the float nearest the exact one: 1, or 0 when the exact function must say.
pub(super) fn fast(double: bool) -> Function {
    let size = if double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);
    let mut f = Builder::new();
    let params = f.params(&[float, Type::Address]);
    let (x, table) = (params[0], params[1]);
    let xd = if double {
        x
    } else {
        f.float_resize(x, FloatBits::F64)
    };
    let bits = f.float_bits(xd);
    // Exact `ln(1.0) = +0.0`.
    let one_bits = c(&mut f, 0x3ff0_0000_0000_0000);
    let is_one = eq(&mut f, bits, one_bits);
    let (ret_zero, check_range) = (f.block(&[]).0, f.block(&[]).0);
    f.switch(is_one, vec![(check_range, vec![]), (ret_zero, vec![])]);

    f.at(ret_zero);
    let zero_val = f.float(size, 0);
    let yes = f.int(Bits::B8, 1);
    f.ret(vec![zero_val, yes]);

    f.at(check_range);
    // Positive normal `f64`: sign == 0 and exponent in `1..=2046`, i.e.,
    // `bits - 0x0010_0000_0000_0000 < 0x7fe0_0000_0000_0000` (unsigned).
    let min_norm = c(&mut f, 0x0010_0000_0000_0000);
    let span = c(&mut f, 0x7fe0_0000_0000_0000);
    let shifted = f.binary(Binary::Sub, bits, min_norm);
    let in_range = f.compare(Compare::LessU, shifted, span);

    let (rhi, rlo) = core(&mut f, xd, table);
    let rhi_bits = f.float_bits(rhi);
    let abs_mask = c(&mut f, 0x7fff_ffff_ffff_ffff);
    let abs_rhi_bits = and(&mut f, rhi_bits, abs_mask);
    let abs_rhi = f.float_from_bits(abs_rhi_bits);
    let scale = number(
        &mut f,
        if double {
            2f64.powi(-70)
        } else {
            2f64.powi(-69)
        },
    );
    let err = mul(&mut f, abs_rhi, scale);
    let (value, done) = ziv_check(&mut f, rhi, rlo, err, double);
    let flag = f.binary(Binary::And, in_range, done);
    f.ret(vec![value, flag]);
    f.finish(&[float, Type::Int(Bits::B8)])
}

/// The function that gives `ln(x)`: the float that `fast` gives when it is
/// sure of it, and otherwise the one `exact` gives.
pub(super) fn ln(double: bool, fast: usize, exact: usize) -> Function {
    let size = if double {
        FloatBits::F64
    } else {
        FloatBits::F32
    };
    let float = Type::Float(size);
    let mut f = Builder::new();
    let params = f.params(&[float, Type::Address]);
    let results = f.call(
        fast,
        vec![params[0], params[1]],
        &[float, Type::Int(Bits::B8)],
    );
    let (done, not_done) = (f.block(&[]).0, f.block(&[]).0);
    f.switch(results[1], vec![(not_done, vec![]), (done, vec![])]);
    f.at(done);
    f.ret(vec![results[0]]);
    f.at(not_done);
    let value = f.call(exact, vec![params[0]], &[float]);
    f.ret(value);
    f.finish(&[float])
}
