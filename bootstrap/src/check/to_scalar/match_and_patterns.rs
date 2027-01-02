//! Lowers `match` expressions, decision trees, literal dispatch, and pattern
//! bindings.

use super::*;

/// Where each block of a `match` ends, and what the names defined before it
/// were then.
struct Leaf {
    block: usize,
    gives: Vec<form::Value>,
    owned_flag: Option<form::Value>,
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
    /// Outer list buffers `(ptr, room, stride)` destructured by `Pattern::List`
    /// along this row in a consumed `match`, freed only if this row's arm is chosen.
    list_frees: Vec<(form::Value, form::Value, u64)>,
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
    /// Whether the `match` consumed its scrutinee (so `Pattern::List` arms
    /// free the outer list's backing buffer).
    consumed: bool,
    /// When `Some(owned_arms)`, this `match` is a mixed-ownership `Flow::Lend`
    /// join that threads a 1-byte `B8` flag indicating whether the chosen arm
    /// yielded a newly-owned temporary that must be dropped at statement end.
    mixed: Option<&'p HashSet<usize>>,
}

impl Out<'_> {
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
        max_table_span: u128,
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
        } else if span <= (4 * count as u128).max(max_table_span) {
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
            self.pick(value, signed, bits, &literals[..at], miss, max_table_span);
            self.current = high;
            self.pick(value, signed, bits, &literals[at..], miss, max_table_span);
        }
    }
}

impl<'a> Lowering<'a> {
    /// Makes each bare name in a pattern of a binding stand for the values
    /// it matches: a name defined before it, which is a `mut`, from then on,
    /// and any other as a new name.
    pub(super) fn bind(
        &self,
        out: &mut Out<'a>,
        pattern: &Pattern,
        ty: &Ty,
        values: Vec<form::Value>,
    ) {
        match pattern {
            Pattern::Bind { name, pos, var } => {
                let key = super::ownership::discard_slot(name, *pos, var.is_some());
                match out.find(&key) {
                    Some(at) => out.assign(at, values),
                    None => out.define(&key, ty.clone(), values),
                }
                out.fused_scalars.remove(key.as_ref());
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
            | Pattern::Text { .. }
            | Pattern::Code { .. } => {
                unreachable!("checked")
            }
        }
    }

    /// Lowers a `match` that gives `ty`: a decision between its blocks,
    /// which meet in a block that takes what each gives, and the names
    /// defined before it that a block assigns to. Gives the values of what
    /// it gives.
    ///
    /// While a function is lowered in place, a block may run a lambda that
    /// assigns a `mut` of any frame, so every name is compared after it.
    pub(super) fn match_expr(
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
        let mixed_entry = self.typed.drops.mixed_match_temps.get(&addr(m));
        let mixed = mixed_entry.map(|(owned_arms, _)| owned_arms);
        let arms = Arms {
            arms: &m.arms,
            env,
            types: types.clone(),
            before,
            was: &was,
            consumed: self.typed.drops.consumed_matches.contains(&addr(m)),
            mixed,
        };
        let rows = (m.arms.iter().enumerate())
            .map(|(arm, a)| Row {
                arm,
                patterns: vec![Some(&a.pattern)],
                binds: Vec::new(),
                list_frees: Vec::new(),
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
        if mixed.is_some() {
            join_types.push(form::Type::Int(form::Bits::B8));
        }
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
                if mixed.is_some() {
                    let flag = leaf
                        .owned_flag
                        .unwrap_or_else(|| out.zero(form::Type::Int(form::Bits::B8)));
                    args.push(flag);
                }
                out.current = current;
                for &(f, at) in &changed {
                    args.extend(leaf.names[f][at].clone());
                }
                (leaf.block, args)
            })
            .collect();
        let params = out.join(&join_types, ends);
        let result = params[..types.len()].to_vec();
        let mut at_param = types.len();
        if let Some((_, drop_here)) = mixed_entry {
            let flag = params[at_param];
            at_param += 1;
            if *drop_here {
                if !self.holds_none(ty) {
                    if let Some(scope) = out.temp_drops.last_mut() {
                        scope.push((ty.clone(), result.clone(), Some(flag)));
                    } else {
                        self.drop_temp_entry(out, ty, &result, Some(flag));
                    }
                }
            } else {
                out.last_mixed_flag = Some(flag);
            }
        }
        for (f, at) in changed {
            let size = was[f][at].len();
            out.frames[f][at].values = params[at_param..at_param + size].to_vec();
            at_param += size;
        }
        result
    }

    /// Lowers a `match` or `try` on what the block of a `loop` over a value
    /// gives, when the loop exits directly (or its block cannot answer `.stop`):
    /// no `Flow` is built or tested, a `break` or `return` inside the block
    /// jumps straight to the loop exit or enclosing return, and only the `.go`
    /// path is lowered after the block.
    fn after_block(
        &mut self,
        out: &mut Out<'a>,
        m: &'a Match,
        env: &[Ty],
    ) -> Option<Vec<form::Value>> {
        let (call, go) = if matches!(m.form, Form::Try)
            && let Expr::Call(split) = &m.of
            && split.args.len() == 1
            && let Expr::Call(call) = &split.args[0].value
        {
            (call, None)
        } else if let Expr::Call(call) = &m.of {
            let go = (m.arms.iter()).find(
                |arm| matches!(&arm.pattern, Pattern::Case { name, inner: None, .. } if name == "go"),
            )?;
            (call, Some(go))
        } else {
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
        let direct = out.direct_each.iter().any(|d| d.loop_addr == addr(each));
        if !direct && (can_stop(&each.body) || self.may_suspend(&each.body)) {
            return None;
        }
        self.call_value_as(out, call, env, true);
        let Some(go) = go else {
            return Some(Vec::new());
        };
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
                let max_span = constant_table_span(arms, &rows, c);
                out.pick(
                    value[0],
                    t.signed(),
                    bits_of(*t),
                    &sorted,
                    blocks[count],
                    max_span,
                );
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
                out.pick(value[1], false, form::Bits::B64, &sorted, blocks[count], 0);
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
                    let mut cols = columns[..c].to_vec();
                    cols.extend(inner);
                    cols.extend_from_slice(&columns[c + 1..]);
                    let rows: Vec<Row> = rows
                        .iter()
                        .filter_map(|r| {
                            let (sub, destructured) = match r.patterns[c] {
                                None => (vec![None; if j < count { n } else { 0 }], false),
                                Some(Pattern::List { items, .. })
                                    if j < count && items.len() == n =>
                                {
                                    (items.iter().map(Some).collect(), true)
                                }
                                Some(_) => return None,
                            };
                            let mut patterns = r.patterns[..c].to_vec();
                            patterns.extend(sub);
                            patterns.extend_from_slice(&r.patterns[c + 1..]);
                            let mut row = Row {
                                patterns,
                                ..r.clone()
                            };
                            if arms.consumed && destructured {
                                row.list_frees.push((value[0], value[2], stride));
                            }
                            Some(row)
                        })
                        .collect();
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
        for (ptr, room, stride) in row.list_frees {
            self.free_list_buffer(out, ptr, room, stride);
        }
        let saved_fused_scalars = if !out.fused_scalars.is_empty() {
            Some(out.fused_scalars.clone())
        } else {
            None
        };
        for (name, ty, value) in row.binds {
            out.define(&name, ty, value);
            out.fused_scalars.remove(&name);
        }
        let saved_mixed_flag = out.last_mixed_flag.take();
        let gives = self.block(out, &arms.arms[row.arm].body, arms.env);
        let nested_mixed_flag = out.last_mixed_flag.take();
        out.last_mixed_flag = saved_mixed_flag;
        if let Some(prev) = saved_fused_scalars {
            out.fused_scalars = prev;
        }
        // What the pattern bound, and what another arm handed on, ends here.
        self.drop_at(out, Site::Arm(addr(&arms.arms[row.arm])));
        let owned_flag = arms.mixed.map(|owned_arms| {
            nested_mixed_flag.unwrap_or_else(|| {
                let is_owned = owned_arms.contains(&addr(&arms.arms[row.arm]));
                out.int(form::Bits::B8, i128::from(is_owned))
            })
        });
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
            owned_flag,
            names,
        }
    }

    /// A block that nothing reaches, which gives nothing.
    fn leaf_without_block(&self, out: &mut Out<'a>, arms: &Arms<'a, '_>) -> Leaf {
        Leaf {
            block: out.current,
            gives: arms.types.iter().map(|t| out.zero(*t)).collect(),
            owned_flag: None,
            names: self.names(out, arms),
        }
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

/// The widest table span allowed when every surviving row matches only this
/// column and yields a syntactic constant, so that ASCII and small-integer
/// classification tables become a single `Switch` that `scalar::lookup` lowers
/// to a static data table (capped at 512 bytes and 256 entries).
fn constant_table_span(arms: &Arms<'_, '_>, rows: &[Row<'_>], col: usize) -> u128 {
    if arms.types.is_empty()
        || arms
            .types
            .iter()
            .any(|t| matches!(t, form::Type::Vector(_)))
    {
        return 0;
    }
    let all_constant = rows.iter().all(|row| {
        let only_this_col = row
            .patterns
            .iter()
            .enumerate()
            .all(|(i, p)| i == col || p.is_none());
        if !only_this_col {
            return false;
        }
        matches!(&arms.arms[row.arm].body[..], [Stmt::Expr(e)] if is_constant_expr(e))
    });
    if !all_constant {
        return 0;
    }
    let (_, stride) = form::element(&arms.types);
    if stride == 0 {
        return 0;
    }
    (512 / u128::from(stride)).min(256)
}

fn is_constant_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Number { .. } | Expr::Float { .. } | Expr::Text { .. } => true,
        Expr::Arith {
            op: ArithOp::Sub,
            left,
            right,
            ..
        } if matches!(&**left, Expr::Number { magnitude: 0, .. }) => is_constant_expr(right),
        Expr::Name { name, .. } => name == "true" || name == "false",
        Expr::Case { payload, .. } => payload.as_deref().is_none_or(is_constant_expr),
        Expr::Tuple { items, .. } => items.iter().all(is_constant_expr),
        _ => false,
    }
}
