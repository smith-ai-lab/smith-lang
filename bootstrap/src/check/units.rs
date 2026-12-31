//! Compile-time dimensional algebra, unit resolution, formatting, and exact
//! rational scaling ratios for units of measure.

use std::sync::Arc;

use super::names::{Resolution, ScopeTable};
use crate::diag::{Error, Pos};
use crate::parser::{File, UnitDef, UnitExpr, gcd_u128};

/// A canonical, normalized physical dimension: sorted list of `(unit_id, exp)`
/// with no zero exponents. Empty means dimensionless (`1`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub(crate) struct Dim(pub(crate) Vec<(usize, i32)>);

impl Dim {
    pub(crate) fn one() -> Dim {
        Dim(Vec::new())
    }

    pub(crate) fn base(id: usize) -> Dim {
        Dim(vec![(id, 1)])
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Multiplies two dimensions by adding their exponents and pruning zeros.
    pub(crate) fn mul(&self, other: &Dim) -> Dim {
        combine(&self.0, &other.0, 1)
    }

    /// Divides `self` by `other` by subtracting exponents and pruning zeros.
    pub(crate) fn div(&self, other: &Dim) -> Dim {
        combine(&self.0, &other.0, -1)
    }

    /// Raises `self` to an integer power `exp`.
    pub(crate) fn pow(&self, exp: i32) -> Dim {
        if exp == 0 || self.0.is_empty() {
            return Dim::one();
        }
        Dim(self
            .0
            .iter()
            .filter_map(|&(id, e)| {
                let ne = e.saturating_mul(exp);
                (ne != 0).then_some((id, ne))
            })
            .collect())
    }

    /// Human-readable representation for diagnostics and type printing,
    /// e.g. `m`, `m / s`, `1 / s`, `kg * m / s^2`.
    pub(crate) fn format(&self, units: &[Arc<UnitDef>]) -> String {
        if self.0.is_empty() {
            return "1".to_string();
        }
        let name_of = |id: usize| -> &str { units.get(id).map(|u| u.name.as_str()).unwrap_or("?") };
        let mut pos_parts = Vec::new();
        let mut neg_parts = Vec::new();
        for &(id, exp) in &self.0 {
            let name = name_of(id);
            if exp > 0 {
                if exp == 1 {
                    pos_parts.push(name.to_string());
                } else {
                    pos_parts.push(format!("{name}^{exp}"));
                }
            } else {
                let abs = exp.unsigned_abs();
                if abs == 1 {
                    neg_parts.push(name.to_string());
                } else {
                    neg_parts.push(format!("{name}^{abs}"));
                }
            }
        }
        let num = if pos_parts.is_empty() {
            "1".to_string()
        } else {
            pos_parts.join(" * ")
        };
        if neg_parts.is_empty() {
            num
        } else if neg_parts.len() == 1 {
            format!("{num} / {}", neg_parts[0])
        } else {
            format!("{num} / ({})", neg_parts.join(" * "))
        }
    }
}

fn combine(a: &[(usize, i32)], b: &[(usize, i32)], sign: i32) -> Dim {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (ia, ea) = a[i];
        let (ib, eb) = b[j];
        if ia < ib {
            out.push((ia, ea));
            i += 1;
        } else if ib < ia {
            let e = eb.saturating_mul(sign);
            if e != 0 {
                out.push((ib, e));
            }
            j += 1;
        } else {
            let e = ea.saturating_add(eb.saturating_mul(sign));
            if e != 0 {
                out.push((ia, e));
            }
            i += 1;
            j += 1;
        }
    }
    while i < a.len() {
        out.push(a[i]);
        i += 1;
    }
    while j < b.len() {
        let (ib, eb) = b[j];
        let e = eb.saturating_mul(sign);
        if e != 0 {
            out.push((ib, e));
        }
        j += 1;
    }
    Dim(out)
}

/// Resolved semantics of one `UnitDef` in `File.units`.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedUnit {
    /// Canonical dimension used for type equality (`Dim::base(id)` for base
    /// and scaled units; expanded `Dim` for unscaled derived aliases).
    pub(crate) dim: Dim,
    /// Dimension expanded all the way to base units, for checking conversion
    /// compatibility across scaled units.
    pub(crate) base_dim: Dim,
    /// Exact reduced positive rational scale factor `scale_num / scale_den`
    /// relating 1 of this unit to `base_dim`.
    pub(crate) scale_num: u128,
    pub(crate) scale_den: u128,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unvisited,
    Visiting,
    Done,
}

/// Reduces `(num, den)` by their GCD.
fn reduce(num: u128, den: u128) -> (u128, u128) {
    if num == 0 || den == 0 {
        return (num, den);
    }
    let g = gcd_u128(num, den);
    (num / g, den / g)
}

fn mul_rat((an, ad): (u128, u128), (bn, bd): (u128, u128)) -> Option<(u128, u128)> {
    let g1 = gcd_u128(an, bd);
    let g2 = gcd_u128(bn, ad);
    let num = (an / g1).checked_mul(bn / g2)?;
    let den = (ad / g2).checked_mul(bd / g1)?;
    Some(reduce(num, den))
}

fn pow_rat((mut n, mut d): (u128, u128), exp: i32) -> Option<(u128, u128)> {
    if exp == 0 {
        return Some((1, 1));
    }
    if exp < 0 {
        std::mem::swap(&mut n, &mut d);
    }
    let mut e = exp.unsigned_abs();
    let mut rn = 1u128;
    let mut rd = 1u128;
    let mut bn = n;
    let mut bd = d;
    while e > 0 {
        if e & 1 == 1 {
            rn = rn.checked_mul(bn)?;
            rd = rd.checked_mul(bd)?;
        }
        e >>= 1;
        if e > 0 {
            bn = bn.checked_mul(bn)?;
            bd = bd.checked_mul(bd)?;
        }
    }
    Some(reduce(rn, rd))
}

/// Resolves every `UnitDef` in `file.units`, reporting cycles and unknown unit
/// references.
pub(crate) fn resolve_all_units(
    file: &File,
    unit_names: &ScopeTable<'_, usize>,
    resolution: &Resolution,
    errors: &mut Vec<Error>,
) -> Vec<ResolvedUnit> {
    let n = file.units.len();
    let mut state = vec![State::Unvisited; n];
    let mut resolved: Vec<Option<ResolvedUnit>> = vec![None; n];
    for id in 0..n {
        if state[id] == State::Unvisited {
            resolve_one(
                id,
                file,
                unit_names,
                resolution,
                &mut state,
                &mut resolved,
                errors,
            );
        }
    }
    resolved
        .into_iter()
        .enumerate()
        .map(|(id, r)| {
            r.unwrap_or_else(|| ResolvedUnit {
                dim: Dim::base(id),
                base_dim: Dim::base(id),
                scale_num: 1,
                scale_den: 1,
            })
        })
        .collect()
}

fn resolve_one(
    id: usize,
    file: &File,
    unit_names: &ScopeTable<'_, usize>,
    resolution: &Resolution,
    state: &mut [State],
    resolved: &mut [Option<ResolvedUnit>],
    errors: &mut Vec<Error>,
) -> Option<ResolvedUnit> {
    match state[id] {
        State::Done => return resolved[id].clone(),
        State::Visiting => {
            let def = &file.units[id];
            errors.push(Error::new(
                def.pos,
                format!("unit `{}` is defined in terms of itself", def.name),
            ));
            return None;
        }
        State::Unvisited => {}
    }
    state[id] = State::Visiting;
    let def = &file.units[id];
    let out = match &def.expr {
        None => Some(ResolvedUnit {
            dim: Dim::base(id),
            base_dim: Dim::base(id),
            scale_num: 1,
            scale_den: 1,
        }),
        Some(expr) => {
            let eval = eval_decl_expr(expr, file, unit_names, resolution, state, resolved, errors);
            eval.map(|(dim, base_dim, scale_num, scale_den)| {
                if scale_num == 1 && scale_den == 1 {
                    // Derived dimensional alias (e.g. `unit Hz = 1 / s`):
                    // canonically identical to its expanded dimension.
                    ResolvedUnit {
                        dim,
                        base_dim,
                        scale_num: 1,
                        scale_den: 1,
                    }
                } else {
                    // Scaled unit (e.g. `unit s = 1000 ms`, `unit ms = 0.001 s`):
                    // distinct type from its target, recording exact scale ratio.
                    ResolvedUnit {
                        dim: Dim::base(id),
                        base_dim,
                        scale_num,
                        scale_den,
                    }
                }
            })
        }
    };
    state[id] = State::Done;
    resolved[id] = out.clone();
    out
}

fn eval_decl_expr(
    expr: &UnitExpr,
    file: &File,
    unit_names: &ScopeTable<'_, usize>,
    resolution: &Resolution,
    state: &mut [State],
    resolved: &mut [Option<ResolvedUnit>],
    errors: &mut Vec<Error>,
) -> Option<(Dim, Dim, u128, u128)> {
    match expr {
        UnitExpr::One(_) => Some((Dim::one(), Dim::one(), 1, 1)),
        UnitExpr::Name(name, pos) => {
            let Some(uid) = unit_names.get_at(resolution, *pos, name) else {
                let shown = name.split('@').next().unwrap_or(name);
                errors.push(Error::new(*pos, format!("unknown unit `{shown}`")));
                return None;
            };
            let ru = resolve_one(uid, file, unit_names, resolution, state, resolved, errors)?;
            Some((ru.dim, ru.base_dim, ru.scale_num, ru.scale_den))
        }
        UnitExpr::Scale {
            num,
            den,
            inner,
            pos,
        } => {
            let (dim, base_dim, in_num, in_den) =
                eval_decl_expr(inner, file, unit_names, resolution, state, resolved, errors)?;
            let Some((sn, sd)) = mul_rat((*num, *den), (in_num, in_den)) else {
                errors.push(Error::new(*pos, "unit scale factor overflows"));
                return None;
            };
            Some((dim, base_dim, sn, sd))
        }
        UnitExpr::Mul(a, b, pos) => {
            let (da, ba, na, da_r) =
                eval_decl_expr(a, file, unit_names, resolution, state, resolved, errors)?;
            let (db, bb, nb, db_r) =
                eval_decl_expr(b, file, unit_names, resolution, state, resolved, errors)?;
            let Some((sn, sd)) = mul_rat((na, da_r), (nb, db_r)) else {
                errors.push(Error::new(*pos, "unit scale factor overflows"));
                return None;
            };
            Some((da.mul(&db), ba.mul(&bb), sn, sd))
        }
        UnitExpr::Div(a, b, pos) => {
            let (da, ba, na, da_r) =
                eval_decl_expr(a, file, unit_names, resolution, state, resolved, errors)?;
            let (db, bb, nb, db_r) =
                eval_decl_expr(b, file, unit_names, resolution, state, resolved, errors)?;
            let Some((sn, sd)) = mul_rat((na, da_r), (db_r, nb)) else {
                errors.push(Error::new(*pos, "unit scale factor overflows"));
                return None;
            };
            Some((da.div(&db), ba.div(&bb), sn, sd))
        }
        UnitExpr::Pow(base, exp, pos) => {
            let (db, bb, nb, db_r) =
                eval_decl_expr(base, file, unit_names, resolution, state, resolved, errors)?;
            let Some((sn, sd)) = pow_rat((nb, db_r), *exp) else {
                errors.push(Error::new(*pos, "unit scale factor overflows"));
                return None;
            };
            Some((db.pow(*exp), bb.pow(*exp), sn, sd))
        }
    }
}

/// Evaluates a `<unit_expr>` written on a numeric type annotation into its
/// canonical `Dim`.
pub(crate) fn eval_type_unit(
    expr: &UnitExpr,
    resolved: &[ResolvedUnit],
    unit_names: &ScopeTable<'_, usize>,
    resolution: &Resolution,
    errors: &mut Vec<Error>,
) -> Option<Dim> {
    match expr {
        UnitExpr::One(_) => Some(Dim::one()),
        UnitExpr::Name(name, pos) => {
            let Some(uid) = unit_names.get_at(resolution, *pos, name) else {
                let shown = name.split('@').next().unwrap_or(name);
                errors.push(Error::new(*pos, format!("unknown unit `{shown}`")));
                return None;
            };
            Some(resolved[uid].dim.clone())
        }
        UnitExpr::Scale { pos, .. } => {
            errors.push(Error::new(
                *pos,
                "a scale factor belongs in a `unit` declaration, not in a type annotation",
            ));
            None
        }
        UnitExpr::Mul(a, b, _) => {
            let da = eval_type_unit(a, resolved, unit_names, resolution, errors)?;
            let db = eval_type_unit(b, resolved, unit_names, resolution, errors)?;
            Some(da.mul(&db))
        }
        UnitExpr::Div(a, b, _) => {
            let da = eval_type_unit(a, resolved, unit_names, resolution, errors)?;
            let db = eval_type_unit(b, resolved, unit_names, resolution, errors)?;
            Some(da.div(&db))
        }
        UnitExpr::Pow(base, exp, _) => {
            let db = eval_type_unit(base, resolved, unit_names, resolution, errors)?;
            Some(db.pow(*exp))
        }
    }
}

/// Resolves a single unit name (e.g. a numeric literal suffix like `ms` or `Hz`)
/// at `pos` into its canonical `Dim`.
pub(crate) fn resolve_unit_name(
    name: &str,
    pos: Pos,
    resolved: &[ResolvedUnit],
    unit_names: &ScopeTable<'_, usize>,
    resolution: &Resolution,
) -> Option<Dim> {
    let uid = unit_names.get_at(resolution, pos, name)?;
    Some(resolved[uid].dim.clone())
}

/// Expands a dimension into `(base_dim, scale_num, scale_den)`.
fn expand_to_base(dim: &Dim, resolved: &[ResolvedUnit]) -> Option<(Dim, u128, u128)> {
    let mut base = Dim::one();
    let mut rat = (1u128, 1u128);
    for &(uid, exp) in &dim.0 {
        let ru = resolved.get(uid)?;
        base = base.mul(&ru.base_dim.pow(exp));
        let factor = pow_rat((ru.scale_num, ru.scale_den), exp)?;
        rat = mul_rat(rat, factor)?;
    }
    Some((base, rat.0, rat.1))
}

/// Returns the exact reduced rational scale ratio `(num, den)` to convert a
/// quantity from dimension `from` to dimension `to`, or `None` if the two
/// dimensions are incompatible (different underlying base dimensions).
pub(crate) fn scale_ratio(from: &Dim, to: &Dim, resolved: &[ResolvedUnit]) -> Option<(u128, u128)> {
    let (from_base, fn_, fd) = expand_to_base(from, resolved)?;
    let (to_base, tn, td) = expand_to_base(to, resolved)?;
    if from_base != to_base {
        return None;
    }
    mul_rat((fn_, fd), (td, tn))
}
