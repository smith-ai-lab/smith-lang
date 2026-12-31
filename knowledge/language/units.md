---
type: specification
title: Units of measure
description: User-extensible compile-time units of measure, numeric literal suffixes, dimensional algebra, exact scaled conversions, and zero-cost erasure.
status: built
---

# Units of measure

A unit of measure tags a numeric type with a compile-time physical or domain dimension, checked by the compiler and erased completely before code generation.

```
use std.console (Console, print)

unit m
unit s

fn speed(distance: f64<m>, time: f64<s>) -> f64<m / s> {
  distance / time
}

fn main() <Console, Alloc> {
  v = speed(100.0m, 10.0s)
  print("{v}")
}
```

This prints `10.0`. At run time `distance`, `time`, and `v` are plain `f64` values with no wrapper and no runtime tag.

## Declaring units

A base unit is declared at the top level with `unit` followed by its name. `unit` is a keyword only where a top-level item starts and a name follows it, so `unit` remains an ordinary identifier everywhere else.

```
unit m
unit s
unit kg
unit deg
unit rad
```

Each base unit introduces a distinct dimension. Two base units declared in different modules are distinct even if they share a name. A unit is private to its module unless marked `pub`, and another module imports it with `use` or refers to it with a qualified name (`physics.m`).

```
pub unit m
pub unit s
pub unit Hz = 1 / s
```

A derived unit is declared with `=` and a dimensional expression built from `*`, `/`, integer powers `^n` and `^-n`, `1` (dimensionless), and parentheses.

```
unit Hz = 1 / s
unit N = kg * m / s^2
```

A derived unit with no scale factor is a dimensional alias: `f64<Hz>` and `f64<1 / s>` are the same type, and `f64<N>` and `f64<kg * m / s^2>` are the same type. A unit may not be defined in terms of itself; cyclic declarations are refused with "unit `a` is defined in terms of itself".

## Unit-annotated numeric types

A unit expression in angle brackets attached directly to a numeric or range type — with no whitespace before `<` — gives that type a dimension.

```
distance: f32<m> = 1.5m
velocity: f64<m / s> = 10.0m / 2.0s
timeout: 0..60<s> = 30s
coords: [3]f32<m> = [1.0m, 2.0m, 3.0m]
```

Because `<` must follow the numeric type with no space, a function return type with a unit and an effect list has no ambiguity:

```
fn measure() -> f64<m> <Console> { 1.0m }
fn bare() -> f64 <Console> { 1.0 }
```

In `measure`, `<m>` is attached to `f64` and `<Console>` is the effect list. In `bare`, the space before `<Console>` ends the return type at `f64`.

Attaching a unit to a non-numeric type is refused:

```
bad: str<m> = "hi"
```

This is refused with "units apply only to numeric types, and this is text".

## Numeric literal suffixes

A decimal integer or float literal may end with an alphabetic unit name resolved in scope, with no space between the digits and the suffix: `250ms`, `5s`, `1.5m`, `90deg`, `60Hz`, `-1.5m`, `1.5e-3m`, `1e5Hz`, `12em`.

- Hexadecimal (`0x10f`) and binary (`0b1010`) literals never take a unit suffix, so `0x10f` remains hexadecimal `271`.
- An `e` or `E` followed by a digit, `+`, `-`, or the end of the token begins a scientific-notation exponent (`1e5`, `1.5e-3`, `1e5Hz`). An `e` or `E` followed by a letter begins a unit suffix (`12em`, `1.5em`).
- A range operator `..` is never consumed as a decimal point, so `0..10` and `0..60<s>` parse as ranges.
- An `_` still stands only between two digits, so `1_000ms` is valid and `1_ms` is refused.

A bare number never silently takes a unit, and a suffixed literal never silently drops its unit:

```
unit m

fn main() {
  x: f64<m> = 1.0
}
```

This is refused with "this is a float, where a `f64<m>` is needed". Writing an undeclared unit suffix is refused with "unknown unit `foo`".

## Dimensional algebra

Operators check and combine dimensions at compile time, normalizing every dimension to a canonical map of base units to non-zero integer exponents:

- `+`, `-`, `%`, and unary `-` require identical dimensions on both sides and keep that dimension.
- `==`, `!=`, `<`, `<=`, `>`, and `>=` require identical dimensions on both sides and give `bool`.
- `*` adds dimension exponents (`f64<m> * f64<m>` gives `f64<m^2>`, and `2.0 * 3.0m` gives `f64<m>`).
- `/` subtracts dimension exponents (`f64<m> / f64<s>` gives `f64<m / s>`, and `6.0m / 2.0m` cancels to dimensionless `f64`).
- `^` with a dimensionless constant integer exponent scales every exponent (`(3.0m)^2` gives `f64<m^2>`).
- Compound assignments (`+=`, `-=`, `*=`, `/=`) follow the same rules as their binary operators.
- Range types with matching units widen and narrow by the same rules as plain ranges (`0..60<s>` widens to `0..3600<s>` or `Int<s>`).

Mixing incompatible dimensions is refused at compile time, naming both dimensions:

```
unit m
unit s

fn bad() -> f64<m> {
  1.0m + 2.0s
}
```

This is refused with "`+` requires matching units, and the sides have units `m` (a `f64<m>`) and `s` (a `f64<s>`)".

Passing a value of the wrong unit to a function is refused the same way:

```
unit deg
unit rad

fn turn(angle: f64<rad>) -> f64<rad> { angle }

fn main() {
  turn(90.0deg)
}
```

This is refused with "this is a float with unit `deg`, where a `f64<rad>` is needed".

## Scaled units and conversion

A unit may be declared as a positive rational multiple of another unit using an integer, a ratio, or an exact decimal:

```
unit ms
unit s = 1000 ms

unit microusd
unit cent = 10_000 microusd
unit usd = 100 cent
```

A scaled unit is a distinct type from its target (`Int<s>` and `Int<ms>` do not mix directly in `+` or `==`), and the compiler records the exact reduced rational ratio between them.

`Convert.convert` scales explicitly between units that share the same underlying base dimension:

```
use std.console (Console, print)

unit ms
unit s = 1000 ms

fn to_millis(t: 0..60<s>) -> 0..60_000<ms> {
  Convert.convert(t)
}

fn main() <Console, Alloc> {
  d: 0..60_000<ms> = to_millis(5s)
  print("{d}")
}
```

This prints `5000`.

- For whole numbers, `Convert.convert` is accepted only when the exact rational ratio from source to target is a whole number (denominator `1`) and the scaled range fits the target range. Scaling uses pure integer multiplication and never widens to `f64`.
- Narrowing whole-number conversions (where the ratio has a denominator other than `1`, such as `ms` to `s`) are refused so that `500ms` never silently truncates to `0s`:

```
unit ms
unit s = 1000 ms

fn wrong(t: Int<ms>) -> Int<s> {
  Convert.convert(t)
}
```

This is refused with "cannot convert whole number `Int<ms>` to `Int<s>` with `Convert.convert`: scaling by `1 / 1000` would truncate whole numbers".

- For floats of the same precision (`f32` to `f32`, or `f64` to `f64`), `Convert.convert` scales in either direction by the exact ratio.
- Converting between incompatible dimensions (such as `f64<m>` to `f64<s>`) is refused with "cannot convert `f64<m>` to `f64<s>`: units `m` and `s` have incompatible dimensions".

## Zero-cost erasure

Units exist only in the type checker. Before lowering to scalar IR, every `T<U>` erases to `T`, so unit-typed functions produce identical scalar IR and native machine code to bare numeric functions.

## The forms

| Written | Means |
| --- | --- |
| `unit m` | A private base unit `m` |
| `pub unit s` | An exported base unit `s` |
| `unit Hz = 1 / s` | A derived unit alias (same type as `1 / s`) |
| `unit N = kg * m / s^2` | A compound derived unit alias |
| `unit s = 1000 ms` | A scaled unit with exact rational factor `1000 / 1` |
| `unit ms = 0.001 s` | A scaled unit with exact rational factor `1 / 1000` |
| `f32<m>`, `f64<m / s>`, `0..60<s>` | A numeric or range type annotated with a unit (no space before `<`) |
| `250ms`, `1.5m`, `1.5e-3m`, `60Hz` | A decimal literal with a unit suffix |
| `Convert.convert(x)` | Explicit conversion between scaled units of the same base dimension |

Next: [Lambdas](lambdas.md)
