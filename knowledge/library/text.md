---
type: specification
title: Text functions
description: The std.text module: building a Text, trimming, slicing and truncating, splitting and walking words, UTF-8 conversion and character encoding/decoding, number bases, ASCII predicates and case helpers, and reading values from text with FromText, ReadText, and parse.
status: built
---

# Text functions

The `size` of a [`str`](../language/text.md) is below 2 to the 48, as that of a [`List`](list.md) is, so a `loop` over one has fewer than 2 to the 48 passes, and a sum of its bytes is below 2 to the 56.

The module `std.text` holds the functions and types for working with text: building a `Text`, trimming, slicing, truncating, and cutting a text into pieces or words, UTF-8 conversion and character encoding/decoding, formatting whole numbers in base 16 or base 2, ASCII byte predicates and case helpers, and reading values from text. A search or a comparison of text is a [list function](list-functions.md), since a [`str`](../language/text.md) is used as its bytes.

```
fn contains(haystack: str, needle: str) -> bool
fn starts_with(text: str, prefix: str) -> bool
fn ends_with(text: str, suffix: str) -> bool
fn split_once(s: str, at: str) -> Option[(str, str)]
fn split(s: str, sep: str) -> Split
fn strip_prefix(s: str, prefix: str) -> Option[str]
fn trim(s: str) -> str
fn trim_start(s: str) -> str
fn trim_end(s: str) -> str
fn truncate_bytes(s: str, max_bytes: Nat) -> str
fn char_count(s: str) -> Nat
fn slice_chars(s: str, start: Nat, end: Nat) -> str
fn take_chars(s: str, count: Nat) -> str
fn next_word(s: str) -> Option[(str, str)]
fn words(s: str) -> Words
fn split_whitespace(s: str) -> List[str] <Alloc>
```

Each piece shares the memory of `s`, so nothing is copied. Only `split_whitespace` carries `Alloc`, for the list of pieces it returns.

## Substrings, prefixes, and suffixes

`contains`, `starts_with`, and `ends_with` check whether a text holds a substring, begins with a prefix, or ends with a suffix, with no `Alloc`.

```
use std.text (contains, ends_with, starts_with)

fn is_flag(arg: str) -> bool { starts_with(arg, "--") }
```

An empty `needle`, `prefix`, or `suffix` matches every text (including `""`), and one longer than the text gives `false`. Because UTF-8 is self-synchronizing, matching on bytes handles multi-byte characters cleanly.

`strip_prefix` gives the text after the prefix, or `.none` when `s` does not begin with it.

```
use std.text (strip_prefix)

fn flag_name(arg: str) -> Option[str] { strip_prefix(arg, "--") }
```

`flag_name("--out")` is `.some("out")`, and `flag_name("out")` is `.none`. An empty prefix is one every text has, so `strip_prefix("out", "")` is `.some("out")`, and `strip_prefix("", "--")` is `.none`, as a prefix longer than the text is not at its front.

When `strip_prefix(s, prefix)` gives `.some(rest)`, it ensures `rest.size + prefix.size == s.size`, so with a non-empty `prefix`, `rest.size < s.size` is known to [`arith`](../language/arith.md) and `loop decreases rest.size` proves termination directly.

## Cutting at a part

`split_once` gives the text before the first `at` and the text after it, as a tuple. It gives `.none` when `s` does not hold `at`.

```
use std.text (split_once)

fn setting(line: str) -> Option[(str, str)] { split_once(line, "=") }
```

`setting("depth=3")` is `.some(("depth", "3"))`. `setting("a=b=c")` is `.some(("a", "b=c"))`, cut at the first `=` only, and `setting("depth")` is `.none`. Nothing is left out: `setting("=3")` is `.some(("", "3"))` and `setting("depth=")` is `.some(("depth", ""))`.

An empty `at` is at the start of every text, as it is for [`find`](list-functions.md), so `split_once("depth", "")` is `.some(("", "depth"))`. So for every `s` and `at`, what `split_once` gives is `.none` or two pieces with `at` between them that make up `s`. When `split_once(s, at)` gives `.some((before, rest))`, it ensures `before.size + at.size + rest.size == s.size`, so with a non-empty `at`, `rest.size < s.size` is known automatically in `loop decreases rest.size`.

`split` gives a `Split` over `s` and `sep` that implements [`Iterate`](../language/iterate.md) with elements of type `str`, so `loop part in split(s, sep)` walks every piece in order with no `Alloc`, sharing the memory of `s`.

```
use std.text (split)

fn has_part(csv: str, target: str) -> bool {
  loop part in split(csv, ",") {
    if part == target { return true }
  }
  false
}
```

`split("1,2,3", ",")` yields `"1"`, `"2"`, and `"3"`. Leading, trailing, and consecutive separators keep their empty pieces: `split(",a,,b,", ",")` yields `""`, `"a"`, `""`, `"b"`, and `""`. Multi-byte and multi-character separators match the whole separator: `split("a::b::c", "::")` yields `"a"`, `"b"`, and `"c"`. An empty text `""` with a non-empty separator yields one empty piece `""`, and an empty separator `""` yields `s` once without looping. Leaving early with `break` or `return` stops iteration immediately.

## Trimming whitespace

`trim`, `trim_start`, and `trim_end` drop leading and trailing ASCII whitespace — space (`' '`), tab (`'\t'`), line feed (`'\n'`), and carriage return (byte 13) — and give a piece sharing the memory of `s`, with no `Alloc`.

```
use std.text (trim, trim_end, trim_start)

fn clean(line: str) -> str { trim(line) }
```

`clean("  \t\nhello world\n ")` is `"hello world"`, `trim_start("  hi  ")` is `"hi  "`, and `trim_end("  hi  ")` is `"  hi"`. When `s` is empty or holds only ASCII whitespace, all three give `""`. Non-ASCII whitespace is left untouched, and multi-byte UTF-8 characters are never split: `trim("  café  ")` is `"café"`.

## Slicing and truncating

`truncate_bytes`, `char_count`, `slice_chars`, and `take_chars` slice and measure a text on UTF-8 character boundaries without requiring callers to prove `boundary`, with no `Alloc`.

`truncate_bytes(s, max_bytes)` gives the longest valid UTF-8 prefix of `s` whose byte length is at most `max_bytes`, sharing the memory of `s`. When `max_bytes >= s.size`, it gives `s`; when `max_bytes == 0`, it gives `""`. It never splits a multi-byte character.

`char_count(s)` gives the number of Unicode scalar values in `s`, ensuring `n <= s.size`.

`slice_chars(s, start, end)` gives the piece of `s` spanning Unicode scalar values from `start` up to `end`, clamping both bounds to `[0, char_count(s)]` and giving `""` when `start >= end`. `take_chars(s, count)` gives the prefix of at most `count` Unicode scalar values, equal to `slice_chars(s, 0, count)`.

```
use std.text (char_count, slice_chars, take_chars, truncate_bytes)

fn preview(s: str) -> (str, str, str, Nat) {
  (truncate_bytes(s, 4), slice_chars(s, 1, 3), take_chars(s, 2), char_count(s))
}
```

`preview("aé中😀")` is `("aé", "é中", "aé", 4)`: `"a"` is 1 byte, `"é"` is 2 bytes, `"中"` is 3 bytes, and `"😀"` is 4 bytes, so `truncate_bytes("aé中😀", 4)` stops before `"中"` at 3 bytes rather than splitting it.

## Words

`next_word`, `words`, and `split_whitespace` split a text on ASCII whitespace: space (`' '`), tab (`'\t'`), line feed (`'\n'`), and carriage return (byte 13).

`next_word` skips leading ASCII whitespace and gives `.some((word, rest))`, where `word` is non-empty and holds no ASCII whitespace and `rest` is the text after it, or `.none` when `s` holds no non-whitespace byte. It carries no `Alloc`.

`words` gives a `Words` over `s` that implements [`Iterate`](../language/iterate.md) with elements of type `str`, so `loop w in words(s)` walks every word in order with no `Alloc`, sharing the memory of `s`.

`split_whitespace` gives a `List[str]` of all words of `s` in order, each a piece that shares the memory of `s`.

```
use std.text (next_word, words)

fn first_word(line: str) -> Option[str] {
  match next_word(line) {
    .some((word, _)) { .some(word) }
    .none { .none }
  }
}

fn has_word(line: str, target: str) -> bool {
  loop w in words(line) {
    if w == target { return true }
  }
  false
}
```

`first_word("  57\t55\n76  ")` is `.some("57")`, and `first_word(" \t\n ")` is `.none`. `next_word("  57\t55\n76  ")` is `.some(("57", "\t55\n76  "))`. `has_word("  57\t55\n76  ", "55")` is `true`. `split_whitespace("  57\t55\n76  ")` is `["57", "55", "76"]`, and `split_whitespace(" \t\n ")` is `[]`. Carriage return, byte 13, is skipped in the same way.

For every text `s`, every word `split_whitespace(s)` gives is non-empty and holds no ASCII whitespace, and both `loop w in words(s)` and repeating `next_word` on each `rest` yield the same words in the same order.

## Building a text

`Text` is a text that a program owns and adds to, as a [`List`](list.md) is to a [`Slice`](slice.md). It always holds valid UTF-8, as a `str` does, so when it is done it becomes a `str` with no byte read again.

```
struct Text {
  bytes: List[Byte]
}

fn new() -> Text
fn append(t: mut Text, s: str) <Alloc>
fn append_ascii(t: mut Text, b: 0..128) <Alloc>
fn finish(t: take Text) -> str
```

Its field is not `pub`, so nothing is put in it but through these functions, and each keeps it valid.

- `new()` is an empty `Text`, and asks for no memory.
- `append` adds the bytes of a text at the end, with one test for room and one copy. A text is valid, and two valid texts one after the other are valid.
- `append_ascii` adds one byte below 128. Every such byte is a whole character, so its range is all that is asked and nothing is tested when the program runs.
- `finish` takes the `Text` and gives its bytes as a `str`, which shares their memory. Nothing is copied or checked.

```
use std.console (Console, print)
use std.text (append, append_ascii, finish, new)

fn pair(name: str, value: str) -> str <Alloc> {
  mut t = new()
  append(mut t, name)
  append_ascii(mut t, '=')
  append(mut t, value)
  finish(take t)
}

fn main() <Console, Alloc> {
  print(pair("depth", "3"))
}
```

This prints `depth=3`.

Bytes that are not known to be valid become a text first, through `from_utf8`, and are then added: `append(mut t, try from_utf8(bytes))`. There is no function that adds bytes as they are.

```
use std.text (append_ascii, new)

fn wrong(b: Byte) -> Text <Alloc> {
  mut t = new()
  append_ascii(mut t, b)
  t
}
```

`wrong` is refused, because a `Byte` may be 128 or above, which is no character alone.

`std.list` has an `append` too, which joins two lists. A file that uses both writes one with its module, as [Importing a module](../language/qualified-names.md#a-name-that-two-modules-share) says.

## UTF-8

`from_utf8` turns a `Slice[Byte]` into a `str`, reading its bytes once and copying nothing, as [Text and bytes](../language/text.md) describes. `from_utf8_bytes` takes a `List[Byte]` directly and does the same, without writing `freeze(take bytes)` by hand. `decode` and `encode` turn between one character's number (`u32`) and its bytes.

```
pub struct Utf8Error {
  pub at: Nat
}

fn from_utf8(bytes: Slice[Byte]) -> Result[str, Utf8Error]
fn from_utf8_bytes(bytes: take List[Byte]) -> Result[str, Utf8Error]
fn decode(bytes: List[Byte], at: Nat) -> Option[(u32, 1..5)]
fn encode(code: u32) -> Option[str] <Alloc>
```

`decode` gives the number of the character that begins at `at`, and how many bytes it takes (`1..5`). A `str` is passed as the bytes, and so is any `List[u8]`, which need not be valid text. When `decode(bytes, at)` gives `.some((_, width))`, it ensures `at + width <= bytes.size`, so advancing an index by `width` in `loop decreases bytes.size - at` proves overflow safety and termination directly without extra guards.

```
use std.text (decode, encode)

fn demo() -> (Option[(u32, 1..5)], Option[(u32, 1..5)], Option[str]) <Alloc> {
  (decode("abc", 1), decode("é", 0), encode(233))
}
```

`decode("abc", 1)` is `.some((98, 1))`, `decode("é", 0)` is `.some((233, 2))`, and `decode("a€", 1)` is `.some((8364, 3))`. `decode` gives `.none` when `at` is past the end, no valid character begins at `at`, or `at` falls inside a character.

`encode` gives the text of one character, and `.none` for a number that is no character (55296 to 57343, or above 1114111). `encode(97)` is `.some("a")`, `encode(233)` is `.some("é")`, and `encode(55296)` is `.none`.

## Number bases

`hex` and `binary` write a whole number as the text of its digits in base 16 or base 2, with no prefix. They are ordinary functions: a string's braces hold an expression and no format code, as [Strings that hold expressions](../language/interpolation.md) says.

```
enum Letters {
  upper
  lower
}

fn hex(n: u64; width: Byte = 0, letters: Letters = .upper) -> str <Alloc>
fn binary(n: u64; width: Byte = 0) -> str <Alloc>
```

```
use std.text (binary, hex)

fn demo() -> (str, str, str, str) <Alloc> {
  (hex(255), hex(233, width: 4), hex(255, letters: .lower), binary(5, width: 8))
}
```

`hex(255)` is `"FF"`, `hex(233, width: 4)` is `"00E9"`, `hex(255, letters: .lower)` is `"ff"`, and `binary(5, width: 8)` is `"00000101"`. `width` is the least number of digits, padded with leading zeros; `width: 0` adds none. `hex(0)` and `binary(0)` are `"0"`. A narrower whole number is passed as it is.

## ASCII predicates

Four functions each take one byte and say whether it is a certain kind of ASCII character. A byte of 128 or above is none of the four (`false`).

```
fn is_digit(b: Byte) -> bool
fn is_hex_digit(b: Byte) -> bool
fn is_letter(b: Byte) -> bool
fn is_space(b: Byte) -> bool
```

| Function | True of |
| --- | --- |
| `is_digit` | `'0'` to `'9'` |
| `is_hex_digit` | `'0'` to `'9'`, `'a'` to `'f'`, and `'A'` to `'F'` |
| `is_letter` | `'a'` to `'z'` and `'A'` to `'Z'` |
| `is_space` | a space, a tab, a line feed, and a carriage return |

## ASCII case

`to_ascii_lower` and `to_ascii_upper` return a copy of `s` with ASCII letters (`'A'` to `'Z'` or `'a'` to `'z'`) folded to lower or upper case, leaving all other bytes — including multi-byte UTF-8 characters — unchanged. `eq_ignore_ascii_case` and `contains_ignore_ascii_case` compare and search byte by byte with ASCII case folding and no `Alloc`.

```
fn to_ascii_lower(s: str) -> str <Alloc>
fn to_ascii_upper(s: str) -> str <Alloc>
fn eq_ignore_ascii_case(a: str, b: str) -> bool
fn contains_ignore_ascii_case(haystack: str, needle: str) -> bool
```

```
use std.text (contains_ignore_ascii_case, eq_ignore_ascii_case, to_ascii_lower, to_ascii_upper)

fn is_json_type(header: str) -> bool {
  eq_ignore_ascii_case(header, "application/json")
}
```

`to_ascii_lower("Café")` is `"café"`, and `to_ascii_upper("Café")` is `"CAFé"`. `eq_ignore_ascii_case("Content-Type", "content-type")` is `true`. `contains_ignore_ascii_case` matches an empty `needle` against every text (including `""`) and gives `false` when `needle` is longer than `haystack`.

## Reading a value from a text

A part of a path, a part of a query, and a blank of a prompt each arrive as one text, and are read as the type of the parameter that takes them. `FromText` is the trait of a type that has a reading from one text.

```
trait FromText[T] {
  fn parse(text: str) -> Option[T]
  fn expects() -> str
}

fn parse[T](s: str) -> Option[T]
  requires FromText[T]

trait ReadText[T] {
  fn from_text(name: str, text: str) -> Result[T, ReadError]
}
```

`FromText` is given to every whole number range (decimal digits, with a leading `-` where the range holds numbers below 0, and nothing else), `bool` (`true` or `false`), and `str` (any text as it is). Any other type may write its own `impl FromText[T]`.

`parse[T](s)` calls `FromText[T].parse(s)` and gives `.some` of the value or `.none`. `from_text(name, text)` reads a value of any type that has `FromText`, or gives a [`ReadError`](deserialize.md) whose `path` is `name`, whose `line` and `column` are 0, and whose problem is `range` with what the type `expects` when the text is whole number digits that the type does not take, and `shape` with what it `expects` and `"a text"` otherwise.

```
use std.text

fn id_of(part: str) -> Option[u64] {
  text.parse[u64](part)
}
```

## The forms

| Written | Gives |
| --- | --- |
| `new()` | An empty `Text` |
| `append(mut t, s)` | `t` with the text `s` at its end |
| `append_ascii(mut t, b)` | `t` with the byte `b`, which is below 128, at its end |
| `finish(take t)` | The `str` of what `t` holds, with nothing read again |
| `contains(haystack, needle)` | Whether `haystack` holds `needle` as a substring, with no `Alloc` |
| `starts_with(text, prefix)` | Whether `text` begins with `prefix`, with no `Alloc` |
| `ends_with(text, suffix)` | Whether `text` ends with `suffix`, with no `Alloc` |
| `strip_prefix(s, prefix)` | `.some` of the text after `prefix`, or `.none` when `s` does not begin with it |
| `split_once(s, at)` | `.some` of the text before the first `at` and the text after it, or `.none`; an empty `at` is at the start |
| `split(s, sep)` | A `Split` over `s` and `sep` implementing `Iterate` for `str`, walking each piece with no `Alloc` |
| `trim(s)` | `s` without leading or trailing ASCII whitespace, with no `Alloc` |
| `trim_start(s)` | `s` without leading ASCII whitespace, with no `Alloc` |
| `trim_end(s)` | `s` without trailing ASCII whitespace, with no `Alloc` |
| `truncate_bytes(s, max_bytes)` | The longest valid UTF-8 prefix of `s` of at most `max_bytes` bytes, with no `Alloc` |
| `char_count(s)` | The number of Unicode scalar values in `s`, with no `Alloc` |
| `slice_chars(s, start, end)` | The piece of `s` spanning Unicode scalar values `[start, end)`, clamped, with no `Alloc` |
| `take_chars(s, count)` | The prefix of `s` of at most `count` Unicode scalar values, with no `Alloc` |
| `next_word(s)` | `.some` of the next non-empty word and the text after it, skipping leading ASCII whitespace, or `.none` |
| `words(s)` | A `Words` over `s` implementing `Iterate` for `str`, walking each ASCII-whitespace-separated word with no `Alloc` |
| `split_whitespace(s)` | The `List[str]` of all ASCII-whitespace-separated words of `s` in order, with `Alloc` |
| `from_utf8(bytes)` | `.ok(text)` of the same bytes, or `.err(Utf8Error(at: ...))` |
| `from_utf8_bytes(take bytes)` | `.ok(text)` of the same bytes taken from a `List[Byte]`, or `.err(Utf8Error(at: ...))` |
| `decode(bytes, at)` | `.some` of the number of the character that begins at `at` and the bytes it takes, or `.none` |
| `encode(code)` | `.some` of the text of the character numbered `code`, with `Alloc`, or `.none` |
| `hex(n; width, letters)` | The digits of `n` in base 16, padded with leading zeros to `width`, with `Alloc` |
| `binary(n; width)` | The digits of `n` in base 2, padded with leading zeros to `width`, with `Alloc` |
| `is_digit(b)`, `is_hex_digit(b)`, `is_letter(b)`, `is_space(b)` | Whether `b` is that kind of ASCII byte |
| `to_ascii_lower(s)` | A copy of `s` with ASCII `'A'`..=`'Z'` folded to `'a'`..=`'z'` and all other bytes unchanged, with `Alloc` |
| `to_ascii_upper(s)` | A copy of `s` with ASCII `'a'`..=`'z'` folded to `'A'`..=`'Z'` and all other bytes unchanged, with `Alloc` |
| `eq_ignore_ascii_case(a, b)` | Whether `a` and `b` are equal modulo ASCII case, with no `Alloc` |
| `contains_ignore_ascii_case(haystack, needle)` | Whether `haystack` holds `needle` modulo ASCII case, with no `Alloc` |
| `parse[T](s)` | `.some` of the value of type `T` read from `s` via `FromText[T]`, or `.none` |
| `from_text(name, s)` | `.ok` of the value read from `s`, or `.err` of a `ReadError` at `name` |
