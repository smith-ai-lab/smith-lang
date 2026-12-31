---
type: specification
title: Smith grammar
description: Lexical rules, operator precedence, the EBNF grammar, and the properties the parser relies on.
status: partial
built:
  - "`effect_def`: `effect IDENT { fn_sig }`, with `pub` in a module, whose operations are signatures with no body"
  - "`group_def`: `effects IDENT = effects`, with `pub` in a module, and a group in any list of `effects`"
  - "`params`: the parameters of a function before a `;` are given by position or by name and those after it by name only, and a call, a statement, and a function type hold no `;`"
  - "`value_def`: a value at the top level, `[ \"pub\" ] IDENT [ \":\" type ] \"=\" expr`, inferring its type from `expr` when `: type` is omitted"
  - "`|>`: left-associative pipe operator sitting below `or` and above `??`, continuing across line breaks before or after `|>`, with a call or `try` call on its right (including a call with a trailing lambda), and a leading `try` before a pipeline wrapping the entire pipeline"
  - "`lambda`: brace lambdas `{ lambda_arg { \",\" lambda_arg } \"->\" { stmt } }` alongside `fn(...) [-> type] { ... }` and zero-arg `{ ... }`, with `_` and `take` or `mut` parameter annotations"
  - "`case_name` and `code` patterns: `.fn`, `.match`, `.for`, and `.loop` accepted as enum case names, and `code { ... }` patterns in `match` arms"
  - "`??`: right-associative fallback operator over `Try` at lowest binary precedence (below `|>`), allowing `return [ expr ]` or `break` as its right side"
  - "`is`: pattern-matching predicate `expr is pattern` at comparison precedence, giving `bool` and refusing variable bindings in `pattern`"
  - "`RAW_STRING`: single-line raw string literals `#\"...\"#`, `##\"...\"##`, and so on (one or more `#` directly before `\"`, closed by `\"` followed by the same number of `#`, with no escapes and no `{...}` interpolation)"
  - "`args`: base-first struct update `\"..\" [ \"take\" ] expr [ \",\" [ arg { \",\" arg } [ \",\" ] ] ]` as the first entry of a struct construction's argument list"
  - "`unit_def`, unit-annotated types, and numeric literal suffixes: `[ \"pub\" ] \"unit\" IDENT [ \"=\" unit_decl ]`, `<unit_expr>` attached directly with no whitespace to numeric or range types (`f32<m>`, `f64<m / s>`, `0..60<s>`), and trailing alphabetic unit suffixes on decimal literals (`250ms`, `1.5m`, `1.5e-3m`, `60Hz`)"
---

# Smith grammar

This grammar is the single source of truth for syntax. It is a first draft, and the examples in [language/](language/index.md) are its first test cases.

## Lexical rules

- Source text is UTF-8. Spaces and tabs separate tokens, and a line break is a line feed. A carriage return is an error anywhere in a file, inside a string or a comment too. Any other character that belongs to no token, string, or comment is an error.
- A newline ends a statement, except inside `( )` or `[ ]`, after an operator or comma, or before `|>`, `requires`, `ensures`, `decreases`, `invariant`, and the `{` that opens a function's body, or that opens an `impl`'s after a `requires`, or a `loop`'s after an `invariant`. A block inside `( )` or `[ ]` separates its own statements by newlines as usual.
- Commas appear only inside `( )` and `[ ]`, in a list of effects in `< >`, between the indices of a `for`, and between the parameters before `->` of a brace lambda. A semicolon appears only in a list of parameters, where it stands once, after the parameters that may be given by position.
- An identifier, `IDENT`, is a letter or `_` followed by letters, digits, and `_`, and is not a keyword, and is not `_` alone, which is a token of its own: the pattern that throws a value away. The letters are `a` to `z` and `A` to `Z`.
- The keywords are `and`, `as`, `break`, `decreases`, `derive`, `effect`, `effects`, `else`, `ensures`, `enum`, `fn`, `for`, `if`, `impl`, `in`, `invariant`, `is`, `loop`, `match`, `mut`, `not`, `or`, `out`, `pub`, `requires`, `return`, `struct`, `take`, `trait`, `try`, `use`, `with`, and `without`. The words `type` and `unit` are keywords only where an item starts and a name follows them, so each is an identifier anywhere else, as in a parameter named `type` or `unit`.
- A comment starts with `//`, stands on its own line, and attaches to the definition, parameter, field, case, `requires`, or statement that follows it.
- A whole number is written in decimal, as `1000`, in hexadecimal after `0x`, as `0xff`, or in binary after `0b`, as `0b1010`. A float has a digit on both sides of its point, as `2.5`, and may end with an exponent, as `2.5e3`, and a decimal number with an exponent alone is a float too, as `1e-5`. An `_` may stand between two digits, as in `1_000_000`. A decimal whole number or float may end with an alphabetic unit suffix with no space between the digits and the suffix, as `250ms`, `1.5m`, `1.5e-3m`, or `12em`; an `e` or `E` followed by a digit, `+`, `-`, or the end of the token begins an exponent rather than a suffix. Hexadecimal and binary literals take no suffix, and there is no octal form and no suffix that names a numeric width.
- A whole number is also written as one character between single quotes, as `'a'`, and it is that character's code. The character is any but `'`, `\`, and a line break, or one of the escapes `\'`, `\\`, `\n`, `\r`, and `\t`.
- A `-` written where a value may begin, directly before a number, is part of the literal, so `-128` is one literal. After a value, `-` is subtraction.
- Literals keep their source spelling, so `0x10` and `16` stay distinct in the syntax tree.
- A string may hold expressions in braces. The lexer returns the text before a `{`, then ordinary tokens up to the matching `}`, then resumes the string.
- Inside a string, `TEXT` is a run of characters other than `"`, `\`, `{`, `}`, and a line break. `ESCAPE` is a backslash followed by one of `"`, `\`, `{`, `}`, `n`, `r`, or `t`. A backslash before anything else, a `}` that closes no expression, and a line break before the closing quote are errors.
- A raw string, `RAW_STRING`, starts with one or more `#` directly before `"` and ends at `"` followed by the exact same number of `#`. Inside a raw string, every character except a line break is literal: backslashes are not escapes, braces do not interpolate, and a `"` followed by fewer `#` than the opening delimiter is literal text. A line break or end of file before the closing delimiter is an error. A `#` not followed by zero or more `#` and `"` is an unexpected character.

## Precedence

Operators bind more tightly further down the table.

| Operators | Associativity |
| --- | --- |
| `??` | right |
| `|>` | left |
| `or` | left |
| `and` | left |
| `not` | prefix |
| `==` `!=` `<` `<=` `>` `>=` `is` | none |
| `..` | none |
| `+` `-` | left |
| `*` `/` `%` `@` | left |
| unary `-`, `try` | prefix |
| `^` | right |
| call, index, `.` | left |

`not` covers the whole comparison that follows it, so `not a < b` means `not (a < b)` and `not a is .none` means `not (a is .none)`. `|>` requires a call (optionally preceded by `try`) on its right and passes its left side as that call's first positional argument, as [Operators](language/operators.md#the-pipe-operator) says. A leading `try` directly before a pipeline wraps the entire pipeline (`try a |> f() |> g()` means `try (a |> f() |> g())`), while `try` before any other expression binds to its operand (`try a + b` means `(try a) + b`, and `(try a) |> f()` unwraps `a` before piping). `??` groups to the right at lowest binary precedence (below `|>`), evaluates its right side lazily only when `Try.split` of its left side stops, and also accepts `return [ expr ]` or `break` as its right side, as [`try`](language/try.md#a-fallback-value) says. The EBNF below gives the forms an expression can take, and this table alone says how its operators group.

## EBNF

Items inside braces are separated by newlines under the lexical rules above.

```
file       = { item } ;
item       = use | [ "pub" ] ( fn_def | struct_def | alias_def | enum_def | trait_def | effect_def | group_def | unit_def | value_def )
           | impl_def
           | derive | without ;

fn_def     = fn_sig block ;
value_def  = IDENT [ ":" type ] "=" expr ;
fn_sig     = "fn" IDENT [ generics ] "(" [ params ] ")" [ "->" result ]
             [ effects ] { contract } ;
result     = [ IDENT ":" ] type | statement ;
statement  = expr ;   (* a comparison, or comparisons joined with `and`, `or`, `not` *)
generics   = "[" generic { "," generic } "]" ;
generic    = [ "out" ] IDENT [ ":" type ] [ "=" ( type | LITERAL ) ] ;   (* a LITERAL is the default of a whole number parameter *)
params     = param { "," param } ( [ "," ] | ";" named )
           | ";" named ;
named      = param { "," param } [ "," ] ;   (* given by name only, as those before the `;` may be given by position or by name *)
param      = ( IDENT | tuple_pat ) ":" [ "take" | "mut" ] type [ "=" expr ] ;   (* the one default of a statement is `arith` *)
tuple_pat  = "(" bind_pat { "," bind_pat } ")" ;
bind_pat   = IDENT | "_" | "mut" IDENT | tuple_pat ;
effects    = "<" [ IDENT "." ] IDENT { "," [ IDENT "." ] IDENT } [ "," ] ">" ;
contract   = ( "requires" | "ensures" ) expr | "decreases" expr { "," expr } ;

struct_def = "struct" IDENT [ generics ] "{" { [ "pub" ] IDENT ":" type [ "=" expr ] } "}" ;   (* a field whose type is a statement holds a proof of it *)
alias_def  = "type" IDENT [ generics ] "=" type ;
enum_def   = "enum" IDENT [ generics ] "{" { case_name [ ":" type ] } "}" ;
case_name  = IDENT | "fn" | "match" | "for" | "loop" ;
trait_def  = "trait" IDENT generics { "requires" expr } "{" { fn_sig } "}" ;
effect_def = "effect" IDENT "{" { fn_sig } "}" ;
group_def  = "effects" IDENT "=" effects ;
unit_def   = "unit" IDENT [ "=" unit_decl ] ;
unit_decl  = [ LITERAL [ "/" LITERAL ] [ "*" ] ] unit_expr ;
unit_expr  = unit_term { ( "*" | "/" ) unit_term } ;
unit_term  = unit_atom [ "^" [ "-" ] LITERAL ] ;
unit_atom  = "1" | [ IDENT "." ] IDENT | "(" unit_expr ")" ;
impl_def   = "impl" [ generics ] IDENT "[" type { "," type } "]" { "requires" expr }
             "{" { fn_def } "}" ;
derive     = "derive" IDENT "for" IDENT ;
without    = "without" IDENT "for" IDENT ;
use        = "use" IDENT { "." IDENT } [ "as" IDENT ]
             [ "(" use_name { "," use_name } [ "," ] ")" ] ;   (* `as` after a module path may be combined with a list of names of that module; a prefix group takes no `as` before `(` *)
use_name   = IDENT [ "as" IDENT ] ;

block      = "{" { stmt } "}" ;
stmt       = define | mut_def | assign | with | "break" | "return" [ expr ] | expr ;
define     = bind_pat [ ":" type ] "=" expr ;
mut_def    = "mut" IDENT [ ":" type ] "=" expr ;
assign     = place ( "=" | "+=" | "-=" | "*=" | "/=" ) expr ;
place      = IDENT { "." IDENT | "[" index { "," index } "]" } ;
with       = "with" [ bind_pat "=" ] expr ;
pattern    = IDENT | "mut" IDENT | [ [ IDENT "." ] IDENT ] "." case_name [ "(" pattern ")" ]
           | "code" block
           | "(" pattern { "," pattern } ")"
           | LITERAL | string | "[" [ pattern { "," pattern } ] "]" ;

expr       = operand { BINOP operand | "is" pattern } ;
operand    = { "not" } unary ;
unary      = [ "-" | "try" ] postfix ;
postfix    = primary { call | "[" index { "," index } "]" | "." case_name } ;
call       = "(" [ args ] ")" [ lambda ] | lambda ;
args       = ".." [ "take" ] expr [ "," [ arg { "," arg } [ "," ] ] ]
           | arg { "," arg } [ "," ] ;
arg        = [ IDENT ":" ] [ "mut" | "take" ] expr ;   (* `mut` before a place a function changes, `take` before a name or a place it is given *)
index      = expr | [ expr ] ".." [ expr ] ;
primary    = IDENT | LITERAL | string | "(" [ expr { "," expr } ] ")" | array
           | case | if | match | for | loop | lambda ;
array      = "[" [ expr { "," expr } [ "," ] ] "]" ;

string     = '"' { TEXT | ESCAPE | "{" expr "}" } '"' | RAW_STRING ;
case       = "." case_name [ "(" [ args ] ")" ] ;
if         = "if" expr block [ "else" ( block | if ) ] ;
match      = "match" expr "{" { pattern block } "}" ;
for        = "for" IDENT { "," IDENT } block ;
loop       = "loop" [ ( IDENT | tuple_pat ) "in" [ "take" ] expr { "invariant" expr } | "decreases" expr { "," expr } ] block ;
lambda     = "fn" [ generics ] "(" lambda_arg { "," lambda_arg } ")" [ "->" type ] block
           | "{" [ lambda_arg { "," lambda_arg } "->" ] { stmt } "}" ;
lambda_arg = ( IDENT | "_" | tuple_pat ) [ ":" [ "take" | "mut" ] type ] ;   (* `mut` before the type of a parameter the lambda changes for its caller, `take` before one it owns *)

type       = statement
           | [ IDENT "." ] IDENT [ "[" type_arg { "," type_arg } "]" | "<" unit_expr ">" ]
           | bound ".." bound [ "<" unit_expr ">" ]
           | "[" size { "," size } "]" type
           | "(" [ type { "," type } ] ")"
           | "fn" "(" [ fn_arg { "," fn_arg } ] ")" [ "->" type ] [ effects ] ;
bound      = [ "-" ] LITERAL | IDENT [ "." "size" ] ;
fn_arg     = [ ( IDENT | "_" ) ":" ] [ "take" | "mut" ] type ;
size       = expr ;
statement  = operand CMP operand ;
type_arg   = type | expr ;
```

## Parsing properties

- **A string that is a pattern holds no expression.** A literal is a pattern only in a `match`.
- **No name lookup.** Parsing never needs to know what a name refers to, so definitions parse independently and in parallel. `x = e` with a bare name is one form to the parser, and the checker decides whether it defines `x` or assigns to a `mut`.
- **One token of lookahead,** with two linear-time exceptions: a statement that starts like a tuple is read as an expression and converted to a pattern when `=` follows; and after `{` of a lambda, the parser scans ahead for a parameter list followed by `->` (distinguishing `{ x -> ... }` and `{ x: fn(i32) -> i32 -> ... }` from zero-argument blocks `{ x }` and `{ x: fn(i32) -> i32 = f }`).
- **A `<` directly attached to a numeric or range type with no whitespace opens a unit annotation** (`f32<m>`, `f64<m / s>`, `0..60<s>`), while a `<` after a parameter list or after a return type with whitespace opens effects (`fn f() -> f32 <Console>`, `fn g() -> f32<m> <Console>`), since no comparison can stand there, and a comma inside the effects never ends a parameter or a type argument. A function type, as `fn() <Console>`, so ends at its `>`, and a parameter, a `,` or `]`, or a `{` can follow it, with one token of lookahead.
- **A `;` ends the parameters that may be given by position.** It stands once in a list of parameters, between two parameters or before the first, and before it a parameter is given by position or by name, and after it by name only, as [Functions](language/functions.md#parameters-by-position-and-by-name) says. It stands in no other place, so a call, a statement, and a function type never hold one.
- **A statement in a type position is a comparison,** such as `value < n`, where `CMP` is one of the comparison operators. It is the type of its proofs.
- **A bound of a range type is a whole number, a name, or the `size` of a name,** as `0..256`, `0..n`, or `0..xs.size`, and `a..b` is a type only where a type is expected, as it is an expression elsewhere. `a.b` in a type position is a range bound only when `..` follows it; otherwise it is a type of an imported module, as in `m: jsonrpc.Message = ...`, because `..` never follows a type name.
- **`f[n](x)` and `a[i]` are the same postfix form,** and the brackets may hold several expressions separated by commas. The type checker tells a type argument from an index. A `requires` that names a trait, as `requires Convert[A, B]`, is that form too, and the checker tells it from a statement about values.
- **`{` continues an expression in one way.** On the same line, directly after a call's `)`, or after what is called when a lambda is its only argument, it opens a lambda that is the call's last argument. In the condition of an `if` or the value of a `match`, `fn(...) { ... }` and a brace lambda with parameters (`{ params -> ... }`) open a trailing lambda, while a bare `{ ... }` without `->` opens that construct's body instead. After the head of a `for` or a contract, `{` opens that construct's body, so a call there takes a lambda after it only inside parentheses. In the head of a `loop`, a `{ ... }` after a call opens a trailing lambda when another `{`, `|>`, or `invariant` follows its closing `}`, and opens the loop's body otherwise. Anywhere else `{` starts a lambda. Construction is a call, so `{` never starts a literal.
- **An `invariant` is read where the loop's counter and the `mut`s it assigns are in scope.** Each `invariant` is an expression of `bool`, and a loop over a value, which has no counter, names only what is outside it.
- **Files split cheaply.** Top-level items start at column zero, with a keyword or with the name being defined, and only edited definitions are re-parsed.
