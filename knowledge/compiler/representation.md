---
type: specification
title: Representation
description: The forms a program goes through and how whole numbers are represented at run time.
---

# Representation

The pipeline is the classic one: tokenize, parse, collect signatures, check, lower, run the passes over the scalar form, and emit. A run that only checks stops after the fourth step.

The lexer and parser are hand-written: recursive descent for declarations and a Pratt parser for expressions. One syntax tree serves the checker and the formatter. Every node keeps its source span, comments are ordinary nodes attached to what follows them, and an error node holds any tokens the parser skipped, so broken programs and holes are still representable.

| Level | What happens there |
| --- | --- |
| Surface tree | Parsing and formatting |
| Typed core term | Checking and `grad`. About ten node kinds |
| Kernel form | Fusion, contractions, and vectorization. Shared by the CPU backend and both GPU emitters, which leave from here |
| [Scalar form](scalar-form.md) | Inlining, folding, sharing what is worked out twice, and the removal of dead code. The same for every chip |
| Machine form | Instruction selection and register allocation, for one kind of chip |

## How a whole number is kept

Today the compiler keeps a whole number as itself, in the smallest of 8, 16, 32, 64, and 128 bits that holds every value of its range, signed when the range has a negative value, so a range is the size it is kept at and no smaller. A range of 65 to 128 bits is two integers of 64, the low one first, and is built for `+`, `-`, `*`, `/`, `%`, the comparisons, `narrow` and `clamp`, and its digits in `Fmt`; a result that needs more than 128 bits is refused. A range as the distance from its least value is planned.

A whole number is a range, and how it is kept is the compiler's choice, which no program can observe. The choice has three parts.

- **The size is the smallest of 8, 16, 32, 64, and 128 bits that holds the number of its values.** The number of values of `a..b` is `b - a`, whatever `a` and `b` are. A range of 128 bits is two integers of 64 in the scalar form, the low one first, so the form has no wider integer: a sum is an add and an add with the carry, a product of two integers of 64 bits that are both signed or both not is the instruction that gives both halves, which is `mul` or `imul` of one operand on x86-64, and `mul` with `umulh` or `smulh` on arm64, and dividing by a power of two takes a half or shifts across the two. Dividing by any other number calls one function of the runtime, written once in the scalar form, which takes the bits of the number from the top and subtracts the divisor where it can, 128 rounds on every target; a signed number is divided by its size, and the quotient is negated where the signs differ and what is left over where the number divided is negative.
- **The form is as itself when that size holds its values as they are,** signed when the range has a negative value, **and as the distance from its least value otherwise.**
- **A bound that is not a constant,** as the `n` of `0..n`, is kept at the size of the type of `n`.

| Range | Takes | Is kept as |
| --- | --- | --- |
| `0..101` | 1 byte | Itself |
| `-5..6` | 1 byte | Itself, signed |
| `1000..1010` | 1 byte | The distance from 1000 |
| `1900..2100` | 1 byte | The distance from 1900 |
| `0..256`, the `Byte` | 1 byte | Itself |
| `0..18446744073709551616`, the `Nat` | 8 bytes | Itself |
| `0..340282366920938463463374607431768211456` | 16 bytes | Itself, in two words |
| `-9223372036854775808..9223372036854775808`, the `Int` | 8 bytes | Itself, signed |

Kept as a distance, copying, comparing, matching, and adding cost nothing, and subtracting, multiplying, dividing, and passing to a range with another base cost one addition of a constant. A range that fills a size exactly is always kept as itself.
