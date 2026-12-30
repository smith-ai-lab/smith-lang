---
type: specification
title: URL encoding and queries
description: std.url, with RFC 3986 percent-encoding and decoding and application/x-www-form-urlencoded encoding, decoding, and query string parsing.
status: built
built:
  - "`std.url`, written in Smith, with `percent_encode`, `percent_decode`, `form_encode`, `form_decode`, `parse_query`, and `query_param`"
---

# URL encoding and queries

The module `std.url` encodes and decodes URL components under RFC 3986 and parses `application/x-www-form-urlencoded` query strings and form bodies.

```
fn percent_encode(s: str) -> str <Alloc>
fn percent_decode(s: str) -> str <Alloc>
fn form_encode(s: str) -> str <Alloc>
fn form_decode(s: str) -> str <Alloc>
fn parse_query(qs: str) -> List[(str, str)] <Alloc>
fn query_param(qs: str, name: str) -> Option[str] <Alloc>
```

```
use std.url (form_decode, form_encode, parse_query, percent_decode, percent_encode, query_param)

fn demo() <Alloc> {
  a = percent_encode("café & tea")
  b = percent_decode(a)
  c = form_encode("hello world")
  d = form_decode(c)
  pairs = parse_query("?q=hello+world&tag=a&tag=b")
  q = query_param("?q=hello+world&tag=a", "q")
}
```

`a` is `"caf%C3%A9%20%26%20tea"` and `b` is `"café & tea"`. `c` is `"hello+world"` and `d` is `"hello world"`. `pairs` is `[("q", "hello world"), ("tag", "a"), ("tag", "b")]` and `q` is `.some("hello world")`.

## Percent-encoding and form encoding

- `percent_encode` leaves RFC 3986 unreserved bytes (`A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `~`) untouched and writes every other byte of the UTF-8 text as uppercase `%XX`.
- `form_encode` leaves the same unreserved bytes untouched, writes ASCII space `' '` as `'+'`, and writes every other byte as uppercase `%XX`.
- `percent_decode` decodes each `%XX` escape with two ASCII hex digits (uppercase or lowercase) into its byte. A literal `'%'` not followed by two hex digits — including a trailing `"%"` or `"%2"` or non-hex `"%ZZ"` — is preserved as `'%'`. `'+'` is kept as `'+'`. If the decoded bytes are not valid UTF-8, the input text is returned unchanged.
- `form_decode` behaves like `percent_decode`, except `'+'` is decoded as `' '`.

## Query strings and form bodies

- `parse_query` accepts an optional leading `'?'`, splits on `'&'`, skips empty segments, cuts each segment at its first `'='` (using `""` as the value when there is no `'='`), and applies `form_decode` to both key and value. Duplicate keys are preserved in order.
- `query_param` returns `.some` of the first decoded value matching `name`, or `.none` when `name` is absent.

## The forms

| Written | Gives |
| --- | --- |
| `percent_encode(s)`, `percent_decode(s)` | RFC 3986 percent-encoding and decoding |
| `form_encode(s)`, `form_decode(s)` | `application/x-www-form-urlencoded` encoding and decoding (`' '` as `'+'`) |
| `parse_query(qs)` | Decoded `(key, value)` pairs from a query string or form body |
| `query_param(qs, name)` | First decoded value for `name`, or `.none` |
