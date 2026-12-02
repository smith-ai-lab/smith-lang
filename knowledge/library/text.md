---
type: specification
title: Text functions
description: The functions of std.text that cut a text in two, take a prefix off it, or split it into words, which give back pieces that share its memory, and Text, a text that grows and becomes a str with nothing read again.
status: built
---

# Text functions

The `size` of a [`str`](../language/text.md) is below 2 to the 48, as that of a [`List`](list.md) is, so a `loop` over one has fewer than 2 to the 48 passes, and a sum of its bytes is below 2 to the 56.

The module `std.text` holds the functions that give text back. A search or a comparison of text is a [list function](list-functions.md), since a [`str`](../language/text.md) is used as its bytes. What is here cuts a text, and gives each piece as a text.

```
fn split_once(s: str, at: str) -> Option[(str, str)]
fn strip_prefix(s: str, prefix: str) -> Option[str]
fn next_word(s: str) -> Option[(str, str)]
fn words(s: str) -> Words
fn split_whitespace(s: str) -> List[str] <alloc>
```

Each piece shares the memory of `s`, so nothing is copied. Only `split_whitespace` carries `alloc`, for the list of pieces it returns.

## Taking a prefix off

`strip_prefix` gives the text after the prefix, or `.none` when `s` does not begin with it.

```
use std.text (strip_prefix)

fn flag_name(arg: str) -> Option[str] { strip_prefix(arg, "--") }
```

`flag_name("--out")` is `.some("out")`, and `flag_name("out")` is `.none`. An empty prefix is one every text has, so `strip_prefix("out", "")` is `.some("out")`, and `strip_prefix("", "--")` is `.none`, as a prefix longer than the text is not at its front.

## Cutting at a part

`split_once` gives the text before the first `at` and the text after it, as a tuple. It gives `.none` when `s` does not hold `at`.

```
use std.text (split_once)

fn setting(line: str) -> Option[(str, str)] { split_once(line, "=") }
```

`setting("depth=3")` is `.some(("depth", "3"))`. `setting("a=b=c")` is `.some(("a", "b=c"))`, cut at the first `=` only, and `setting("depth")` is `.none`. Nothing is left out: `setting("=3")` is `.some(("", "3"))` and `setting("depth=")` is `.some(("depth", ""))`.

An empty `at` is at the start of every text, as it is for [`find`](list-functions.md), so `split_once("depth", "")` is `.some(("", "depth"))`. So for every `s` and `at`, what `split_once` gives is `.none` or two pieces with `at` between them that make up `s`.

## Words

`next_word`, `words`, and `split_whitespace` split a text on ASCII whitespace: space (`' '`), tab (`'\t'`), line feed (`'\n'`), and carriage return (byte 13).

`next_word` skips leading ASCII whitespace and gives `.some((word, rest))`, where `word` is non-empty and holds no ASCII whitespace and `rest` is the text after it, or `.none` when `s` holds no non-whitespace byte. It carries no `alloc`.

`words` gives a `Words` over `s` that implements [`Iterate`](../language/iterate.md) with elements of type `str`, so `loop w in words(s)` walks every word in order with no `alloc`, sharing the memory of `s`.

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

fn text() -> Text
fn append(t: mut Text, s: str) <alloc>
fn append_ascii(t: mut Text, b: 0..128) <alloc>
fn finish(t: take Text) -> str
```

Its field is not `pub`, so nothing is put in it but through these functions, and each keeps it valid.

- `text()` is an empty `Text`, and asks for no memory.
- `append` adds the bytes of a text at the end, with one test for room and one copy. A text is valid, and two valid texts one after the other are valid.
- `append_ascii` adds one byte below 128. Every such byte is a whole character, so its range is all that is asked and nothing is tested when the program runs.
- `finish` takes the `Text` and gives its bytes as a `str`, which shares their memory. Nothing is copied or checked.

```
use std.console (console, print)
use std.text (append, append_ascii, finish, text)

fn pair(name: str, value: str) -> str <alloc> {
  mut t = text()
  append(mut t, name)
  append_ascii(mut t, '=')
  append(mut t, value)
  finish(take t)
}

fn main() <console, alloc> {
  print(pair("depth", "3"))
}
```

This prints `depth=3`.

Bytes that are not known to be valid become a text first, through [`utf8`](../language/text.md), and are then added: `append(mut t, try utf8(bytes))`. There is no function that adds bytes as they are.

```
use std.text (append_ascii, text)

fn wrong(b: Byte) -> Text <alloc> {
  mut t = text()
  append_ascii(mut t, b)
  t
}
```

`wrong` is refused, because a `Byte` may be 128 or above, which is no character alone.

`std.list` has an `append` too, which joins two lists. A file that uses both writes one with its module, as [Importing a module](../language/qualified-names.md#a-name-that-two-modules-share) says.

## The forms

| Written | Gives |
| --- | --- |
| `strip_prefix(s, prefix)` | `.some` of the text after `prefix`, or `.none` when `s` does not begin with it |
| `text()` | An empty `Text` |
| `append(mut t, s)` | `t` with the text `s` at its end |
| `append_ascii(mut t, b)` | `t` with the byte `b`, which is below 128, at its end |
| `finish(take t)` | The `str` of what `t` holds, with nothing read again |
| `split_once(s, at)` | `.some` of the text before the first `at` and the text after it, or `.none`; an empty `at` is at the start |
| `next_word(s)` | `.some` of the next non-empty word and the text after it, skipping leading ASCII whitespace, or `.none` |
| `words(s)` | A `Words` over `s` implementing `Iterate` for `str`, walking each ASCII-whitespace-separated word with no `alloc` |
| `split_whitespace(s)` | The `List[str]` of all ASCII-whitespace-separated words of `s` in order, with `alloc` |
