//! Checks lists and text: `push`, a list written out, an index, and a string
//! that holds expressions.

use super::*;

/// Whether a call is of `push` or of `append`, the two functions that give a
/// list more elements, which the compiler builds, and no function of the
/// program takes the name of. The library's own `Text` calls `__append`.
pub(super) fn is_push(defs: &Defs, call: &Call) -> bool {
    let name = call.callee.as_str();
    call.qualifier.is_none()
        && match name {
            "push" | "append" | "push@std.list" | "append@std.list" => {
                defs.function(call.name_pos, name).is_none()
                    && defs.struct_at(call.name_pos, name).is_none()
            }
            _ => is_library_append(call),
        }
}

/// Whether a call is of `__append`, which the library calls where it adds
/// the elements of a list to another.
pub(super) fn is_library_append(call: &Call) -> bool {
    call.qualifier.is_none() && call.callee == "__append" && of_std(call.pos)
}

/// Whether a call is of `__finish`, which `Text` of the library calls where
/// the bytes it holds become a text, with nothing read again.
fn is_library_finish(call: &Call) -> bool {
    call.qualifier.is_none() && call.callee == "__finish" && of_std(call.pos)
}

/// Whether a call is of a function that only the library calls, and that a
/// function of this file builds, rather than an intrinsic of numbers.
pub(super) fn is_library_call(call: &Call) -> bool {
    is_library_append(call) || is_library_finish(call) || is_utf8(call) || is_with_capacity(call)
}

/// Whether a call is of `__with_capacity`, which `with_capacity` of `std.list`
/// calls to allocate an empty list with room for `cap` elements.
pub(super) fn is_with_capacity(call: &Call) -> bool {
    call.qualifier.is_none() && call.callee == "__with_capacity" && of_std(call.pos)
}

/// Whether a call is of `append`, as `push` is of `push`.
fn is_append(call: &Call) -> bool {
    matches!(
        call.callee.as_str(),
        "append" | "append@std.list" | "__append"
    )
}

/// Whether a call lets go of the argument `arg`: both of `push` and the
/// list `append` adds to, which it takes, and not the one it adds from, which
/// it lends.
pub(super) fn gives_away(defs: &Defs, call: &Call, arg: &Arg) -> bool {
    if super::is_kernel(call) {
        return call.callee == "__consume"
            || (call.callee == "__sized" && std::ptr::eq(arg, &call.args[0]));
    }
    if super::frames::takes_frame(call) {
        return true;
    }
    match is_push(defs, call) {
        true => !is_append(call) || std::ptr::eq(arg, &call.args[0]),
        false => is_freeze(defs, call),
    }
}

/// Whether a call is of `__utf8`, which `from_utf8` of `std.text` calls to
/// check a slice of bytes and return it as a `str`.
pub(super) fn is_utf8(call: &Call) -> bool {
    call.qualifier.is_none() && call.callee == "__utf8" && of_std(call.pos)
}

/// Whether a call is of `boundary`, the fact that a place falls between two
/// characters of a text, which the compiler builds, and no function of the
/// program takes the name of.
pub(super) fn is_boundary(defs: &Defs, call: &Call) -> bool {
    call.qualifier.is_none()
        && call.callee == "boundary"
        && defs.function(call.name_pos, "boundary").is_none()
        && defs.struct_at(call.name_pos, "boundary").is_none()
}

/// Whether a text, a slice, or an array is given where a list is needed, which
/// it is used as, with no call and no copy of its elements.
pub(super) fn as_list(given: &Ty, needed: &Ty) -> bool {
    match (given, needed) {
        (Ty::Text, _) => *needed == Ty::list(Ty::Int(Int::U8)),
        (Ty::Slice(of), Ty::List(wanted)) => of == wanted,
        // An array's elements are given to the list in the size they are wanted
        // in, so a range is taken where a wider one is, as it is anywhere.
        (Ty::Array(of, _), Ty::List(wanted)) => match (&of[0], &wanted[0]) {
            (Ty::Int(given), Ty::Int(needed)) => needed.holds(*given),
            (given, needed) => given == needed,
        },
        _ => false,
    }
}

/// The type a value of the type `given` has where a `pattern` is needed: a
/// text where a list is needed is the list of bytes it is used as, and a
/// slice is the list of its elements.
pub(super) fn as_read(given: &Ty, pattern: &Ty) -> Ty {
    match (given, pattern) {
        (Ty::Text, Ty::List(_)) => Ty::list(Ty::Int(Int::U8)),
        // An array of a range is the list of a wider one that the call needs.
        (Ty::Array(of, _), Ty::List(wanted)) => match (&of[0], &wanted[0]) {
            (Ty::Int(given), Ty::Int(needed)) if needed.holds(*given) => pattern.clone(),
            _ => Ty::list(of[0].clone()),
        },
        (Ty::Slice(of), Ty::List(_)) => Ty::list(of[0].clone()),
        _ => given.clone(),
    }
}

/// Whether a `Slice[elem]` literal's items can be placed directly in the
/// program's static data without requesting memory (`Alloc`).
pub(super) fn is_static_slice(defs: &Defs, elem: &Ty, items: &[Expr]) -> bool {
    if items.is_empty() {
        return true;
    }
    match elem {
        Ty::Int(_) => items.iter().all(|item| matches!(item, Expr::Number { .. })),
        Ty::Float(_) => items.iter().all(|item| matches!(item, Expr::Float { .. })),
        Ty::Text => items.iter().all(|item| matches!(item, Expr::Text { .. })),
        ty if *ty == defs.bool_ty() => items.iter().all(
            |item| matches!(item, Expr::Name { name, .. } if name == "true" || name == "false"),
        ),
        _ => false,
    }
}

/// Whether a call is of `freeze`, which the compiler builds, and no function
/// of the program takes the name of.
pub(super) fn is_freeze(defs: &Defs, call: &Call) -> bool {
    call.qualifier.is_none()
        && matches!(call.callee.as_str(), "freeze" | "freeze@std.list")
        && defs.function(call.name_pos, &call.callee).is_none()
        && defs.struct_at(call.name_pos, &call.callee).is_none()
        || is_library_finish(call)
}

impl<'a> Checker<'a> {
    /// Whether a function may need `arith` to know that a place falls between
    /// characters: it takes a piece, writes `boundary`, or calls a function
    /// whose contract says it. Only such a function has the bytes of a text
    /// it reads as variables, which the other proofs need not carry.
    pub(super) fn needs_boundaries(&self, f: &Function) -> bool {
        let defs = self.defs;
        let says = |e: &Expr| {
            super::exprs(std::iter::once(e))
                .iter()
                .any(|e| matches!(e, Expr::Call(c) if is_boundary(defs, c)))
        };
        let contract = |g: &Function| g.requires.iter().chain(&g.ensures).any(says);
        contract(f)
            || super::exprs(super::values(&f.body))
                .iter()
                .any(|e| match e {
                    Expr::Slice { .. } => true,
                    Expr::Call(c) if is_boundary(defs, c) => true,
                    Expr::Call(c) if c.qualifier.is_none() => defs
                        .function(c.name_pos, &c.callee)
                        .is_some_and(|k| contract(&defs.file.functions[k])),
                    _ => false,
                })
    }

    /// Checks `utf8(bytes)`, which gives `.ok` of the text that is the same
    /// bytes, or `.err` with the place of the first byte that is not valid.
    pub(super) fn utf8(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        let defs = self.defs;
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 1 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`utf8` takes the one slice of bytes to read",
            ));
            return self.unknown_call(body, call);
        }
        let bytes = Ty::Slice(vec![Ty::Int(Int::U8)]);
        let value = &call.args[0].value;
        let given = self.expr(body, value, &Want::Ty(bytes.clone()));
        if given != Ty::Text {
            self.expect(body, value, &given, &bytes);
        }
        let result = defs
            .enum_prelude("Result")
            .expect("the prelude defines `Result`");
        let error = defs
            .struct_prelude("Utf8Error")
            .expect("the prelude defines `Utf8Error`");
        Ty::Enum(result, vec![Ty::Text, Ty::Struct(error, Vec::new())])
    }

    /// Checks `boundary(s, i)`, the fact that the place `i` falls between two
    /// characters of the text `s`, which is written only where nothing is
    /// computed: in a `requires`, an `ensures`, or an `invariant`.
    pub(super) fn boundary(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 2 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`boundary` takes a text and a place in it",
            ));
            return self.unknown_call(body, call);
        }
        if !body.contract && !self.invariant {
            self.errors.push(
                Error::new(
                    call.pos,
                    "`boundary` is a fact for a `requires`, an `ensures`, or an `invariant`, and is never computed",
                )
                .with_fix(
                    "state it in a `requires`, or show it where the program runs by checking that a byte beside the place is ASCII",
                ),
            );
        }
        let text = &call.args[0].value;
        let given = self.expr(body, text, &Want::Ty(Ty::Text));
        self.expect(body, text, &given, &Ty::Text);
        let place = &call.args[1].value;
        let nat = Ty::Int(Int::U64);
        let given = self.expr(body, place, &Want::Ty(nat.clone()));
        self.expect(body, place, &given, &nat);
        self.defs.bool_ty()
    }

    /// Checks `freeze(list)`, which gives the memory of the list as a slice,
    /// with nothing copied, and `__finish(list)`, which gives the bytes of a
    /// list of bytes as a text, as the library's `Text` knows them valid.
    pub(super) fn freeze(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let defs = self.defs;
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 1 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`freeze` takes the one list to freeze",
            ));
            return self.unknown_call(body, call);
        }
        let list_want = match want {
            Want::Ty(Ty::Slice(of)) => Want::Ty(Ty::List(of.clone())),
            _ => Want::Any,
        };
        let finishes = is_library_finish(call);
        match self.expr(body, &call.args[0].value, &list_want) {
            Ty::List(of) if finishes && of[0] == Ty::Int(Int::U8) => Ty::Text,
            Ty::List(of) if !finishes => Ty::Slice(of),
            Ty::Unknown => Ty::Unknown,
            other => {
                let given = defs.describe(&other, body.scope);
                self.errors.push(Error::new(
                    call.args[0].value.pos(),
                    format!(
                        "`{}` takes a list, and this is {given}",
                        written_name(&call.callee).trim_start_matches("__")
                    ),
                ));
                Ty::Unknown
            }
        }
    }

    /// Checks `__with_capacity(cap)`, which gives an empty list with room for
    /// `cap` elements.
    pub(super) fn with_capacity(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 1 || !plain {
            self.errors.push(Error::new(
                call.pos,
                "`with_capacity` takes the one capacity to allocate",
            ));
            return self.unknown_call(body, call);
        }
        self.needs_named(body, "Alloc", call.pos, "`__with_capacity`");
        let nat = Ty::Int(Int::U64);
        let value = &call.args[0].value;
        let given = self.expr(body, value, &Want::Ty(nat.clone()));
        self.expect(body, value, &given, &nat);
        match want {
            Want::Ty(Ty::List(of)) => Ty::List(of.clone()),
            _ => Ty::Unknown,
        }
    }

    /// Checks `of[a..b]`, `of[..b]`, or `of[a..]`, the part of a slice or a
    /// text from `a` up to `b`, which shares its memory, and compiles only
    /// when `arith` proves that `a <= b` and `b <= of.size`, and for a text
    /// that both ends fall between characters.
    pub(super) fn piece(
        &mut self,
        body: &mut Body<'a>,
        expr: &Expr,
        of: &Expr,
        ends: (Option<&Expr>, Option<&Expr>),
        pos: Pos,
    ) -> Ty {
        let defs = self.defs;
        let slice = self.expr(body, of, &Want::Any);
        for end in [ends.0, ends.1].into_iter().flatten() {
            let wanted = match flexible(end) {
                true => Want::Ty(Ty::Int(Int::U64)),
                false => Want::Any,
            };
            match self.expr(body, end, &wanted) {
                Ty::Unknown => {}
                // An end is a `Nat`, which any range is taken as where it is
                // shown to fit, as at an argument.
                at @ (Ty::Int(_) | Ty::Flex(_)) => self.expect(body, end, &at, &Ty::Int(Int::U64)),
                other => {
                    let given = defs.describe(&other, body.scope);
                    self.errors.push(Error::new(
                        end.pos(),
                        format!("an end of a range is a whole number, and this is {given}"),
                    ));
                }
            }
        }
        match slice {
            Ty::Array(elem, n) => self.array_piece(body, expr, elem, vec![n], ends, pos),
            Ty::Matrix(elem, sizes) => self.array_piece(body, expr, elem, sizes, ends, pos),
            Ty::Slice(_) => {
                self.in_piece(body, of, ends, pos, false);
                slice
            }
            Ty::List(of_ty) => {
                self.in_piece(body, of, ends, pos, false);
                Ty::Slice(of_ty)
            }
            Ty::Text => {
                self.in_piece(body, of, ends, pos, true);
                slice
            }
            Ty::Unknown => Ty::Unknown,
            other => {
                let given = defs.describe(&other, body.scope);
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "a piece is taken from an array, a list, a slice, or a text, and this is \
                         {given}"
                    ),
                ));
                Ty::Unknown
            }
        }
    }

    /// Checks a static slice `a[start..end]` (or `a[..end]`, `a[start..]`, `a[..]`)
    /// along axis 0 of a fixed-size array or matrix, verifying `0 <= start <= end <= axis0`
    /// at compile time.
    fn array_piece(
        &mut self,
        body: &Body<'a>,
        expr: &Expr,
        elem: Vec<Ty>,
        mut sizes: Vec<u64>,
        ends: (Option<&Expr>, Option<&Expr>),
        pos: Pos,
    ) -> Ty {
        let axis0 = sizes[0];
        let mut parse_bound = |bound: Option<&Expr>, default: u64| -> Option<u64> {
            let Some(e) = bound else {
                return Some(default);
            };
            if self.types.get(&addr(e)).is_some_and(Ty::unknown) {
                return None;
            }
            let val = for_arrays::eval_const_nat(
                e,
                &|sub| self.types.get(&addr(sub)).cloned(),
                &|name| body.lookup_const_int(name),
            );
            match val {
                Some(v) if v >= 0 && u64::try_from(v).is_ok() => Some(v as u64),
                Some(v) => {
                    self.errors.push(Error::new(
                        e.pos(),
                        format!("array slice bound ({v}) must be non-negative"),
                    ));
                    None
                }
                None => {
                    self.errors.push(Error::new(
                        e.pos(),
                        "an array slice bound must be a compile-time constant integer",
                    ));
                    None
                }
            }
        };
        let start = parse_bound(ends.0, 0);
        let end = parse_bound(ends.1, axis0);
        let (Some(start), Some(end)) = (start, end) else {
            return Ty::Unknown;
        };
        if start > end {
            self.errors.push(Error::new(
                pos,
                format!("array slice start ({start}) must not exceed end ({end})"),
            ));
            return Ty::Unknown;
        }
        if end > axis0 {
            self.errors.push(Error::new(
                pos,
                format!("array slice end ({end}) is out of bounds for axis of size {axis0}"),
            ));
            return Ty::Unknown;
        }
        self.array_slices.insert(addr(expr), (start, end));
        sizes[0] = end - start;
        if sizes.len() == 1 {
            Ty::Array(elem, sizes[0])
        } else {
            Ty::Matrix(elem, sizes)
        }
    }

    /// Checks `push(list, item)`, which gives the list with the item after
    /// its last element, and asks the system for memory.
    pub(super) fn push(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let defs = self.defs;
        let appends = is_append(call);
        let name = written_name(&call.callee);
        self.needs_named(body, "Alloc", call.pos, &format!("`{name}`"));
        let plain = call.args.iter().all(|a| a.name.is_none() && !a.after);
        if call.args.len() != 2 || !plain {
            let second = match appends {
                true => "the list to add after it",
                false => "the item to add after it",
            };
            self.errors.push(Error::new(
                call.pos,
                format!("`{name}` takes a list and {second}"),
            ));
            return self.unknown_call(body, call);
        }
        let list_want = match want {
            Want::Ty(t @ Ty::List(_)) => Want::Ty(t.clone()),
            _ => Want::Any,
        };
        let list = self.expr(body, &call.args[0].value, &list_want);
        // A list written with nothing, that is pushed to, has the elements pushed.
        if let Ty::List(of) = &list
            && of[0].unknown()
            && !appends
            && let Some(settled) = self.push_to_empty(body, call)
        {
            return settled;
        }
        match list {
            Ty::Slice(_) => {
                self.expr(body, &call.args[1].value, &Want::Ty(Ty::Unknown));
                self.errors.push(
                    Error::new(
                        call.args[0].value.pos(),
                        format!(
                            "`{name}` adds to a list, and this is a slice, which cannot change"
                        ),
                    )
                    .with_fix("write `copy(s)` of the slice, which is a new list"),
                );
                Ty::Unknown
            }
            Ty::List(of) if appends => {
                let more = Ty::List(of.clone());
                let item = self.expr(body, &call.args[1].value, &Want::Ty(more.clone()));
                if !as_list(&item, &more) {
                    self.expect(body, &call.args[1].value, &item, &more);
                }
                if !ownership::copies(defs, body.scope, &of[0]) {
                    self.errors.push(
                        Error::new(
                            call.args[1].value.pos(),
                            "`append` copies the elements it adds, and this list holds elements that cannot be copied",
                        )
                        .with_fix("add the elements one at a time with `push`"),
                    );
                }
                more
            }
            Ty::List(of) => {
                let item = self.expr(body, &call.args[1].value, &Want::Ty(of[0].clone()));
                self.expect(body, &call.args[1].value, &item, &of[0]);
                Ty::List(of)
            }
            other => {
                self.expr(body, &call.args[1].value, &Want::Ty(Ty::Unknown));
                if other != Ty::Unknown {
                    let given = defs.describe(&other, body.scope);
                    self.errors.push(Error::new(
                        call.args[0].value.pos(),
                        format!("`{name}` adds to a list, and this is {given}"),
                    ));
                }
                Ty::Unknown
            }
        }
    }

    /// Checks a list written out, `[]` or `[a, b, c]`, where a list of
    /// known element type is wanted.
    pub(super) fn list_literal(
        &mut self,
        body: &mut Body<'a>,
        pos: Pos,
        items: &[Expr],
        want: &Want,
    ) -> Ty {
        let defs = self.defs;
        match want {
            Want::Ty(Ty::List(of)) => {
                if !items.is_empty() {
                    self.needs_named(body, "Alloc", pos, "a list that holds elements");
                }
                for item in items {
                    let given = self.expr(body, item, &Want::Ty(of[0].clone()));
                    self.expect(body, item, &given, &of[0]);
                }
                Ty::List(of.clone())
            }
            Want::Ty(Ty::Array(of, n)) => {
                for item in items {
                    let given = self.expr(body, item, &Want::Ty(of[0].clone()));
                    self.expect(body, item, &given, &of[0]);
                }
                if items.len() as u64 != *n {
                    self.errors.push(Error::new(
                        pos,
                        format!(
                            "this array is written with {} elements, and its type has {n}",
                            items.len()
                        ),
                    ));
                }
                Ty::Array(of.clone(), *n)
            }
            Want::Ty(Ty::Matrix(of, sizes)) if sizes.len() >= 2 => {
                let row_ty = if sizes.len() == 2 {
                    Ty::Array(of.clone(), sizes[1])
                } else {
                    Ty::Matrix(of.clone(), sizes[1..].to_vec())
                };
                for item in items {
                    let given = self.expr(body, item, &Want::Ty(row_ty.clone()));
                    self.expect(body, item, &given, &row_ty);
                }
                if items.len() as u64 != sizes[0] {
                    self.errors.push(Error::new(
                        pos,
                        format!(
                            "this array is written with {} elements, and its type has {}",
                            items.len(),
                            sizes[0]
                        ),
                    ));
                }
                Ty::Matrix(of.clone(), sizes.clone())
            }
            Want::Ty(slice @ Ty::Slice(of)) => {
                if !is_static_slice(defs, &of[0], items) {
                    self.needs_named(body, "Alloc", pos, "a slice that holds elements");
                }
                for item in items {
                    let given = self.expr(body, item, &Want::Ty(of[0].clone()));
                    self.expect(body, item, &given, &of[0]);
                }
                slice.clone()
            }
            Want::Ty(Ty::Struct(s, args))
                if items.is_empty() && (defs.map == Some(*s) || defs.set == Some(*s)) =>
            {
                Ty::Struct(*s, args.clone())
            }
            Want::Ty(Ty::Unknown) => {
                for item in items {
                    self.expr(body, item, &Want::Ty(Ty::Unknown));
                }
                Ty::Unknown
            }
            Want::Ty(Ty::Enum(e, args))
                if !defs.withouts.contains(&(defs.convert(), Def::Enum(*e)))
                    && !args.iter().any(Ty::unknown) =>
            {
                let seq_cases: Vec<Ty> = defs.cases[*e]
                    .iter()
                    .filter_map(|held| {
                        let t = held.as_ref()?.subst(args);
                        match &t {
                            Ty::List(_) | Ty::Array(..) | Ty::Slice(_) => Some(t),
                            Ty::Struct(s, _)
                                if items.is_empty()
                                    && (defs.map == Some(*s) || defs.set == Some(*s)) =>
                            {
                                Some(t)
                            }
                            _ => None,
                        }
                    })
                    .collect();
                if seq_cases.len() == 1 {
                    return self.list_literal(body, pos, items, &Want::Ty(seq_cases[0].clone()));
                }
                for item in items {
                    self.expr(body, item, &Want::Ty(Ty::Unknown));
                }
                let needed = defs.describe(&Ty::Enum(*e, args.clone()), body.scope);
                self.errors.push(Error::new(
                    pos,
                    format!("this is a list, where {needed} is needed"),
                ));
                Ty::Unknown
            }
            Want::Ty(needed) => {
                for item in items {
                    self.expr(body, item, &Want::Ty(Ty::Unknown));
                }
                let needed = defs.describe(needed, body.scope);
                self.errors.push(Error::new(
                    pos,
                    format!("this is a list, where {needed} is needed"),
                ));
                Ty::Unknown
            }
            Want::Any | Want::Unused => {
                // Nothing says what it is, so it is as long as it is written, of
                // the smallest type that holds every element.
                let given: Vec<Ty> = items
                    .iter()
                    .map(|item| {
                        let given = self.expr(body, item, &Want::Any);
                        match item {
                            // A whole number is the range that holds it alone.
                            Expr::Number {
                                magnitude,
                                negative,
                                ..
                            } if matches!(given, Ty::Int(_) | Ty::Flex(_)) => {
                                let n = *magnitude as i128;
                                Int::between(
                                    if *negative { -n } else { n },
                                    if *negative { -n } else { n },
                                )
                                .map_or(given, Ty::Int)
                            }
                            _ => given,
                        }
                    })
                    .collect();
                let Some(first) = given.first() else {
                    self.errors.push(
                        Error::new(
                            pos,
                            "an array of nothing has no element to say its type, so it is written where a type is expected",
                        )
                        .with_fix("write its type, as in `xs: List[Nat] = []`"),
                    );
                    return Ty::Unknown;
                };
                if given.iter().any(Ty::unknown) {
                    return Ty::Unknown;
                }
                let mut element = first.clone();
                for (item, ty) in items.iter().zip(&given).skip(1) {
                    element = match (&element, ty) {
                        (Ty::Int(a), Ty::Int(b)) => match a.hull(*b) {
                            Some(hull) => Ty::Int(hull),
                            None => {
                                self.errors.push(Error::new(
                                    item.pos(),
                                    "no type of 64 bits holds every element of this array",
                                ));
                                return Ty::Unknown;
                            }
                        },
                        (a, b) if a == b => a.clone(),
                        (a, b) if a.differs_in_function(b) => {
                            self.errors.push(Error::new(item.pos(), WHICH_FUNCTION));
                            return Ty::Unknown;
                        }
                        (a, b) => {
                            let (a, b) = (defs.text(a, body.scope), defs.text(b, body.scope));
                            self.errors.push(
                                Error::new(
                                    item.pos(),
                                    format!(
                                        "an array holds one type, and this holds `{a}` and `{b}`"
                                    ),
                                )
                                .with_fix("write the type the array is to have where it is made"),
                            );
                            return Ty::Unknown;
                        }
                    };
                }
                Ty::Array(vec![element], items.len() as u64)
            }
            Want::Proof => {
                self.errors
                    .push(Error::new(pos, "this is a list, where a proof is needed"));
                Ty::Unknown
            }
        }
    }

    /// Checks `of[index]`, which reads an element of a list, and compiles
    /// only when `arith` proves that the index is below the list's size.
    pub(super) fn index(&mut self, body: &mut Body<'a>, of: &Expr, index: &Expr, pos: Pos) -> Ty {
        let list = self.expr(body, of, &Want::Any);
        if list.unknown() {
            self.expr(body, index, &Want::Any);
            return Ty::Unknown;
        }
        if let Ty::Matrix(element, sizes) = &list {
            return self.matrix_index(body, of, index, (&element[0], sizes), pos);
        }
        if let Ty::DynArray(element, dims) = &list {
            return self.dyn_array_index(body, of, index, (&element[0], dims), pos);
        }
        if let Ty::Struct(s, args) = &list
            && self.defs.secret == Some(*s)
        {
            match args.first() {
                Some(Ty::Array(element, n)) => {
                    let at = self.index_type(body, index);
                    if !at.unknown() {
                        self.in_range(body, of, proof::ArrayBound::Const(*n), index, pos);
                    }
                    return Ty::Struct(*s, vec![element[0].clone()]);
                }
                Some(Ty::Slice(element)) => {
                    let at = self.index_type(body, index);
                    if !at.unknown() {
                        self.in_range(body, of, proof::ArrayBound::List, index, pos);
                    }
                    return Ty::Struct(*s, vec![element[0].clone()]);
                }
                _ => {}
            }
        }
        if self.defs.is_split_keys(&list) {
            return self.split_keys_index(body, of, index, pos);
        }
        if !matches!(list, Ty::List(_) | Ty::Slice(_) | Ty::Array(..) | Ty::Text) {
            return self.indexed(body, (of, index, pos), &list);
        }
        let at = self.index_type(body, index);
        match list {
            // An index that holds a mistake already reported is not proven.
            Ty::List(element) | Ty::Slice(element) | Ty::Array(element, _) if at.unknown() => {
                element[0].clone()
            }
            Ty::List(element) | Ty::Slice(element) => {
                self.in_range(body, of, proof::ArrayBound::List, index, pos);
                element[0].clone()
            }
            Ty::Array(element, n) => {
                self.in_range(body, of, proof::ArrayBound::Const(n), index, pos);
                element[0].clone()
            }
            Ty::Text => {
                self.in_range(body, of, proof::ArrayBound::List, index, pos);
                Ty::Int(Int::U8)
            }
            _ => Ty::Unknown,
        }
    }

    /// Checks `of[index]` where `of` is of a type that is not built in, which
    /// is a call of `at` of the `Index` that the type of `of` and of the index
    /// choose. It compiles where `valid` is proven, as the `requires` of `at`.
    fn indexed(
        &mut self,
        body: &mut Body<'a>,
        (of, index, pos): (&Expr, &Expr, Pos),
        c: &Ty,
    ) -> Ty {
        let defs = self.defs;
        let k = defs.index;
        // A literal is of the index type of the one `impl` (or bound) the container has.
        let bound_indices: Vec<Ty> = (body.scope.requires.iter())
            .filter(|r| r.of == k && r.types.first().is_some_and(|t| t == c))
            .filter_map(|r| r.types.get(1).cloned())
            .collect();
        let want = if !bound_indices.is_empty() {
            match (flexible(index), bound_indices.as_slice()) {
                (true, [one]) if !one.unknown() => Want::Ty(one.clone()),
                (true, _) => Want::Ty(Ty::Int(Int::U64)),
                _ => Want::Any,
            }
        } else {
            let mut indices = (defs.impls_of[k].iter())
                .filter_map(|&n| defs.impls[n].as_ref())
                .filter_map(|info| {
                    let mut sol = vec![None; info.scope.names.len()];
                    if !unify(&info.args[0], c, &mut sol) {
                        return None;
                    }
                    let sol: Vec<Ty> = sol.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect();
                    Some(info.args[1].subst(&sol))
                });
            match (flexible(index), indices.next(), indices.next()) {
                (true, Some(one), None) if !one.unknown() => Want::Ty(one),
                (true, ..) => Want::Ty(Ty::Int(Int::U64)),
                _ => Want::Any,
            }
        };
        let i = self.expr(body, index, &want);
        if i.unknown() {
            return Ty::Unknown;
        }
        let types = vec![c.clone(), i.clone(), Ty::Unknown];
        match defs.find(k, &types, body.scope, &mut Vec::new()) {
            Found::Yes(all, _) => {
                if let (Ty::Int(need), Ty::Int(got)) = (&all[1], &i)
                    && need != got
                    && need.holds(*got)
                {
                    self.widened.insert(addr(index), *need);
                }
                let fi = traits::trait_function(&defs.file.traits[k], "at").expect("a function");
                body.facts.sibling = Some(k);
                self.contract_at(
                    body,
                    (pos, addr(of), None),
                    vec![(of, 0), (index, 1)],
                    &defs.file.traits[k].functions[fi],
                    &defs.trait_sigs[k][fi],
                );
                body.facts.sibling = None;
                all[2].clone()
            }
            Found::No => {
                let because = defs.unmet_impl_bound(k, &types, body.scope);
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "there is no implementation of `Index` for {}{because}",
                        defs.types_of(k, &types, body.scope)
                    ),
                ));
                Ty::Unknown
            }
            Found::Two(a, b) => {
                self.errors.push(defs.ambiguous(pos, a, b));
                Ty::Unknown
            }
            Found::Unknown => Ty::Unknown,
        }
    }

    /// Checks an index, which is a `Nat`, or a whole number of a range that
    /// is not below 0, and gives its type.
    pub(super) fn index_type(&mut self, body: &mut Body<'a>, index: &Expr) -> Ty {
        let defs = self.defs;
        let wanted = match flexible(index) {
            true => Want::Ty(Ty::Int(Int::U64)),
            false => Want::Any,
        };
        let at = self.expr(body, index, &wanted);
        match &at {
            Ty::Int(Int::U64) | Ty::Unknown => {}
            // A range of numbers that are not below 0 is a `Nat` where an index
            // is needed, with nothing written.
            Ty::Int(t) if Int::U64.holds(*t) => {
                self.widened.insert(addr(index), Int::U64);
            }
            Ty::Int(t) => {
                self.errors.push(
                    Error::new(
                        index.pos(),
                        format!(
                            "an index is a `Nat`, and this is a `{}`",
                            self.defs.spelling(*t)
                        ),
                    )
                    .with_fix("use `convert`"),
                );
            }
            Ty::Flex(_) => self.expect(body, index, &at, &Ty::Int(Int::U64)),
            other => {
                let given = defs.describe(other, body.scope);
                self.errors.push(Error::new(
                    index.pos(),
                    format!("an index is a whole number, and this is {given}"),
                ));
            }
        }
        at
    }

    /// Checks a string that holds expressions, discharging `<Alloc>` when
    /// every interpolated expression is known at compile time.
    pub(super) fn interpolation(
        &mut self,
        body: &mut Body<'a>,
        expr_addr: usize,
        pos: Pos,
        parts: &[Part],
    ) -> Ty {
        let needs = "a string that holds an expression";
        if body.default.is_some() {
            self.needs_named(body, "Alloc", pos, needs);
            for part in parts {
                if let Part::Expr(Expr::Call(call)) = part {
                    self.unknown_call(body, call);
                }
            }
            return Ty::Unknown;
        }
        let had_missing_alloc = body.missing.iter().any(Effect::is_alloc);
        let missing_at_len = body.missing_at.len();
        let errors_before = self.errors.len();
        let mut all_comptime = !body.contract;
        for part in parts {
            if let Part::Expr(e) = part {
                self.expr(body, e, &Want::Ty(Ty::Text));
                if !body.comptime_known.contains(&addr(e)) {
                    all_comptime = false;
                }
            }
        }
        if all_comptime
            && self.in_gpu == 0
            && self.errors.len() == errors_before
            && !self.body_has_alloc(body)
        {
            body.comptime_known.insert(expr_addr);
            if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                self.comptime_known.insert(expr_addr);
                let site = self.comptime_site(body, pos, needs.to_string());
                self.comptime_alloc.insert(expr_addr, site);
            }
        } else {
            if !had_missing_alloc
                && let Some(&err_idx) = body.missing_at.get(missing_at_len)
                && let Some(err) = self.errors.get_mut(err_idx)
                && err.message.starts_with("`fmt` needs the `Alloc` effect")
            {
                err.pos = pos;
                err.message = err.message.replacen("`fmt`", needs, 1);
            }
            self.needs_named(body, "Alloc", pos, needs);
        }
        Ty::Text
    }
}
