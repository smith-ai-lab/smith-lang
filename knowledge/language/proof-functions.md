---
type: specification
title: Proofs as functions
description: A proof is a value that is passed, returned, and held, a predicate is an ordinary function that returns bool, and arith reads through a call of one.
status: partial
built:
  - "a statement as the result of a function, a comparison of values or comparisons joined with `and`, `or`, and `not` written where a type is, which is checked as a `bool` over the parameters; a function with one is a proof function, which is checked whether or not any code reaches it, never built, and carries no effect; its body is steps that the kernel checks against the statement owed: `same`, which proves `a == a` and any statement with nothing unknown by working it out, and an `if` whose blocks are steps, each proving the statement; `arith` of the proofs named before it and a name given by `unfold` are read too; a call of a proof function is read too, and one that calls itself is held to its `decreases`; `replace` is not read yet. A proof function names the functions its statement is about, which carry `Alloc` as any function may, as it is never run"
  - "a predicate in a contract: a function that returns `bool`, carries no effect, and is one expression of comparisons of whole numbers joined with `and`, `or`, and `not`, or a call of another such function, which `arith` reads as that expression with the arguments put in"
  - "a proof as a result and a name: a proof function whose body is the name of a proof it was given, which proves exactly the statement that proof has, and a call of a proof function, written as a statement, bound to a name, or passed to a proof parameter, which gives the caller its statement with the arguments put in as a fact and as a proof to pass on; a call of one with an argument that is a `mut` where the statement is about it, a `match` or an `if` on a proof, and a function that returns a proof and carries an effect are refused"
---

# Proofs as functions

A proof is a value like any other. It is passed to a function, returned from one, and held in a field, as [a struct that holds a proof](proof-fields.md) shows. Every proof starts from `arith` or from a [`check`](check.md) that passed, and it is erased before code generation.

```
fn cursor[size: Nat](at: Nat) -> Option[Cursor[size]] {
  match check(at <= size) {
    .some(p) { .some(Cursor(at: at)) }
    .none { .none }
  }
}
```

The `check` binds `p`, a proof that `at <= size`, and `arith` uses it as a fact, so `Cursor(at: at)` is proven from it with nothing passed. `Cursor` is the struct of [A struct that holds a proof](proof-fields.md), and `p` is the proof its field `inside` needs.

## A proof function is checked and never built

A function whose result is a statement is a proof function. It is checked with the rest of the file, whether or not any code calls it, as a test is, and it is never lowered, so it is in no executable. A statement is a boolean expression over the parameters, and a proof is erased, so a call of a proof function costs nothing.

## What a proof may not do

A proof is erased before the program runs, so three rules hold of it, which [What is trusted](trust.md) gives the reasons for. A function that returns a proof carries no effect, `Diverge` among them. The statement it proves names no `mut`. And a proof is passed, held, and given where one is owed, and no `match` picks a value by which proof it was given.

## A fact proved once

A function that takes proofs and returns one proves a fact once for every place that needs it. This is how a fact that `arith` does not decide is supplied: the function that supplies it is written once, and each caller calls it. The proof it gives is in scope, so `arith` uses it at a later `requires` with nothing passed.

## A predicate is a function

A predicate used in a contract is an ordinary function that returns `bool`, so the contract can be run on real data too.

```
fn inside(i: Byte, n: Byte) -> bool { i < n }

fn at(i: Byte, n: Byte) -> Byte
  requires inside(i, n)
{
  n - i
}
```

`inside(9, 3)` is `false` and `inside(3, 9)` is `true`. A caller of `at` owes `inside(i, n)`, and `arith` reads through that call to the comparison `i < n` that it returns, so inside `at` it knows that `i < n` and that `n - i` fits.

That is how `arith` proves the `valid` of an [index](indexing.md): `Index.valid(c, i)` is a function that returns a `bool`, and `x[i]` compiles when the comparison it returns is proven.

## The forms

| Written | Is |
| --- | --- |
| `p: a > 0` as a parameter | A proof the caller passes |
| `p: a > 0 = arith` as a parameter | A proof the caller may leave out, where `arith` proves it |
| `-> a > 0` as a result | A proof the function gives |
| `requires f(x)` | A proof parameter of the comparison that `f(x)` returns, with the default `arith` that no call writes |

Next: [Statements](statements.md)
