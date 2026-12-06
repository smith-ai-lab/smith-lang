//! `Map[K, V]` of `std.map`: `[]`, `insert(mut m, k, v)`, `m[k]`, `m.size`,
//! `m.keys`, and `m.values`, checked against a list-of-pairs model in the
//! evaluator and in every executable the machine can run, plus O(1) key
//! comparisons across 10, 1,000, and 100,000 keys.

use smith::lower;
use smith::scalar::{self, Constant, Datum, Instruction, Op, Program, Stream, System, Type};

use crate::Test;
use crate::generate::{self, Gen};
use crate::targets::{fingerprinting, record, run, runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "ages_age_of_and_oldest_of_map_md_work",
        ages_age_of_and_oldest_of_map_md_work,
    ),
    (
        "a_map_matches_a_list_of_pairs_for_every_sequence_of_inserts",
        a_map_matches_a_list_of_pairs_for_every_sequence_of_inserts,
    ),
    (
        "a_map_is_a_value_and_refuses_bad_keys_and_field_writes",
        a_map_is_a_value_and_refuses_bad_keys_and_field_writes,
    ),
    (
        "map_keys_and_values_have_the_same_size_with_no_runtime_cost",
        map_keys_and_values_have_the_same_size_with_no_runtime_cost,
    ),
    (
        "update_inserts_or_updates_in_place_and_keeps_insertion_order",
        update_inserts_or_updates_in_place_and_keeps_insertion_order,
    ),
    (
        "update_matches_check_and_insert_with_one_lookup_per_call",
        update_matches_check_and_insert_with_one_lookup_per_call,
    ),
    (
        "map_iterate_yields_entries_in_insertion_order_and_supports_break_and_return",
        map_iterate_yields_entries_in_insertion_order_and_supports_break_and_return,
    ),
    (
        "map_iterate_carries_no_alloc_and_allocates_no_memory",
        map_iterate_carries_no_alloc_and_allocates_no_memory,
    ),
    (
        "map_probing_uses_proofs_with_fewer_branches_and_steps",
        map_probing_uses_proofs_with_fewer_branches_and_steps,
    ),
    (
        "insert_if_absent_and_get_or_insert_match_model_with_one_lookup_per_call",
        insert_if_absent_and_get_or_insert_match_model_with_one_lookup_per_call,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "every_executable_agrees_with_the_evaluator_on_maps",
        every_executable_agrees_with_the_evaluator_on_maps,
    ),
    (
        "lookup_key_comparisons_do_not_grow_with_map_size",
        lookup_key_comparisons_do_not_grow_with_map_size,
    ),
];

/// The `ages`, `age_of`, and `oldest` functions of `knowledge/library/map.md`.
const MAP_MD_EXAMPLE: &str = r#"use std.console (Console, print)
use std.map (Map, insert)

fn ages() -> Map[str, Byte] <Alloc> {
  mut m: Map[str, Byte] = []
  insert(mut m, "ada", 36)
  insert(mut m, "alan", 41)
  m
}

fn age_of(m: Map[str, Byte], name: str) -> Byte {
  match m[name] {
    .some(age) { age }
    .none { 0 }
  }
}

fn oldest(m: Map[str, Byte]) -> Byte {
  mut top: Byte = 0
  loop i in 0..m.values.size {
    if m.values[i] > top { top = m.values[i] }
  }
  top
}

fn main() <Console, Alloc> {
  m = ages()
  print("{age_of(m, "ada")} {age_of(m, "alan")} {age_of(m, "grace")} {oldest(m)} {m.size} {m.keys} {m.values}")
}
"#;

const MAP_MD_SAID: &str = "36 41 0 41 2 [\"ada\", \"alan\"] [36, 41]\n";

fn ages_age_of_and_oldest_of_map_md_work() {
    let program = lower(MAP_MD_EXAMPLE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), MAP_MD_SAID);
}

const KEY_POOL: &[&str] = &[
    "ada", "alan", "grace", "edsger", "barbara", "donald", "leslie", "ken", "dennis", "niklaus",
    "tony", "john", "marvin", "claude", "kurt", "alonzo",
];

#[derive(Debug)]
struct InsertCase {
    /// `(key_index, value)` pairs inserted into the `Map[str, Byte]`.
    str_ops: Vec<(usize, u8)>,
    /// Keys looked up in the `Map[str, Byte]`.
    str_asked: Vec<usize>,
    /// `(key, value)` pairs inserted into a `Map[u64, u64]` (triggers table growth).
    int_ops: Vec<(u64, u64)>,
    /// Keys looked up in the `Map[u64, u64]`.
    int_asked: Vec<u64>,
}

fn gen_case(g: &mut Gen) -> InsertCase {
    let str_len = g.below(18);
    let str_ops = (0..str_len)
        .map(|_| (g.below(KEY_POOL.len()), g.below(256) as u8))
        .collect();
    let str_asked = (0..4 + g.below(6))
        .map(|_| g.below(KEY_POOL.len()))
        .collect();
    // Up to 16 inserts with distinct keys so `grow` runs (initial threshold is 6).
    let int_len = g.below(16);
    let int_ops = (0..int_len)
        .map(|_| (g.below(14) as u64, g.below(1000) as u64))
        .collect();
    let int_asked = (0..4 + g.below(6)).map(|_| g.below(18) as u64).collect();
    InsertCase {
        str_ops,
        str_asked,
        int_ops,
        int_asked,
    }
}

/// Model of a `Map` as a list of `(K, V)` pairs in first-inserted order.
fn model_apply<K: PartialEq + Copy, V: Copy>(ops: &[(K, V)]) -> Vec<(K, V)> {
    let mut pairs: Vec<(K, V)> = Vec::new();
    for &(k, v) in ops {
        if let Some(entry) = pairs.iter_mut().find(|(ek, _)| *ek == k) {
            entry.1 = v;
        } else {
            pairs.push((k, v));
        }
    }
    pairs
}

fn case_program_and_expected(case: &InsertCase) -> (String, String) {
    let mut src = String::from(
        "use std.console (Console, print)\nuse std.map (Map, insert)\n\n\
         fn show_byte(o: Option[Byte]) -> str <Alloc> {\n  match o {\n    .some(v) { \"{v}\" }\n    .none { \"-\" }\n  }\n}\n\n\
         fn show_u64(o: Option[u64]) -> str <Alloc> {\n  match o {\n    .some(v) { \"{v}\" }\n    .none { \"-\" }\n  }\n}\n\n\
         fn main() <Console, Alloc> {\n  mut sm: Map[str, Byte] = []\n",
    );
    for &(k, v) in &case.str_ops {
        src.push_str(&format!("  insert(mut sm, {:?}, {v})\n", KEY_POOL[k]));
    }
    src.push_str("  print(\"{sm.size} {sm.keys} {sm.values}\")\n");
    for &k in &case.str_asked {
        src.push_str(&format!("  print(show_byte(sm[{:?}]))\n", KEY_POOL[k]));
    }
    src.push_str("  mut im: Map[u64, u64] = []\n");
    for &(k, v) in &case.int_ops {
        src.push_str(&format!("  insert(mut im, {k}, {v})\n"));
    }
    src.push_str("  print(\"{im.size} {im.keys} {im.values}\")\n");
    for &k in &case.int_asked {
        src.push_str(&format!("  print(show_u64(im[{k}]))\n"));
    }
    src.push_str("}\n");

    let str_model = model_apply(&case.str_ops);
    let mut expected = String::new();
    let str_keys: Vec<String> = str_model
        .iter()
        .map(|&(k, _)| format!("{:?}", KEY_POOL[k]))
        .collect();
    let str_vals: Vec<String> = str_model.iter().map(|&(_, v)| v.to_string()).collect();
    expected.push_str(&format!(
        "{} [{}] [{}]\n",
        str_model.len(),
        str_keys.join(", "),
        str_vals.join(", ")
    ));
    for &k in &case.str_asked {
        match str_model.iter().find(|&&(ek, _)| ek == k) {
            Some(&(_, v)) => expected.push_str(&format!("{v}\n")),
            None => expected.push_str("-\n"),
        }
    }

    let int_model = model_apply(&case.int_ops);
    let int_keys: Vec<String> = int_model.iter().map(|&(k, _)| k.to_string()).collect();
    let int_vals: Vec<String> = int_model.iter().map(|&(_, v)| v.to_string()).collect();
    expected.push_str(&format!(
        "{} [{}] [{}]\n",
        int_model.len(),
        int_keys.join(", "),
        int_vals.join(", ")
    ));
    for &k in &case.int_asked {
        match int_model.iter().find(|&&(ek, _)| ek == k) {
            Some(&(_, v)) => expected.push_str(&format!("{v}\n")),
            None => expected.push_str("-\n"),
        }
    }

    (src, expected)
}

fn a_map_matches_a_list_of_pairs_for_every_sequence_of_inserts() {
    generate::check(0x4d41_5001, 6, gen_case, |c| {
        let (src, expected) = case_program_and_expected(c);
        let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0, "status {}\n{src}", outcome.status);
        let got = String::from_utf8_lossy(&outcome.stdout);
        assert_eq!(got, expected, "expected:\n{expected}\ngot:\n{got}\n{src}");
    });
}

fn a_map_is_a_value_and_refuses_bad_keys_and_field_writes() {
    // 1. Key without Eq is refused on insert and on indexing, naming Eq.
    // The struct name does not contain "Eq" so the check tests the trait name.
    let no_eq_insert = "use std.map (Map, insert)\n\nstruct Plain {\n  x: Byte\n}\nwithout Eq for Plain\n\nfn main() <Alloc> {\n  mut m: Map[Plain, Byte] = []\n  insert(mut m, Plain(x: 1), 2)\n}\n";
    let errs = smith::check(no_eq_insert.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Eq`")),
        "expected error naming Eq, got {errs:?}"
    );

    let no_eq_index = "use std.map (Map)\n\nstruct Plain {\n  x: Byte\n}\nwithout Eq for Plain\n\nfn f(m: Map[Plain, Byte]) -> Option[Byte] {\n  m[Plain(x: 1)]\n}\n\nfn main() {\n  _ = f([])\n}\n";
    let errs = smith::check(no_eq_index.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Eq`")),
        "expected error naming Eq, got {errs:?}"
    );

    // 2. Key without Hash is refused on insert and on indexing, naming Hash.
    // The struct name does not contain "Hash" so the check tests the trait name.
    let no_hash_insert = "use std.map (Map, insert)\n\nstruct Tag {\n  x: Byte\n}\nwithout Hash for Tag\n\nfn main() <Alloc> {\n  mut m: Map[Tag, Byte] = []\n  insert(mut m, Tag(x: 1), 2)\n}\n";
    let errs = smith::check(no_hash_insert.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Hash`")),
        "expected error naming Hash, got {errs:?}"
    );

    let no_hash_index = "use std.map (Map)\n\nstruct Tag {\n  x: Byte\n}\nwithout Hash for Tag\n\nfn f(m: Map[Tag, Byte]) -> Option[Byte] {\n  m[Tag(x: 1)]\n}\n\nfn main() {\n  _ = f([])\n}\n";
    let errs = smith::check(no_hash_index.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Hash`")),
        "expected error naming Hash, got {errs:?}"
    );

    // 2b. Indexing a Map whose value type lacks Copy is refused, naming Copy.
    let list_val_index = "use std.map (Map, insert)\n\nfn main() <Alloc> {\n  mut m: Map[str, List[Byte]] = []\n  insert(mut m, \"a\", [1, 2])\n  _ = m[\"a\"]\n}\n";
    let errs = smith::check(list_val_index.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Copy`")),
        "expected error naming Copy for List value, got {errs:?}"
    );

    let token_val_index = "use std.map (Map, insert)\n\nstruct Token {\n  x: Byte\n}\nwithout Copy for Token\n\nfn main() <Alloc> {\n  mut m: Map[str, Token] = []\n  insert(mut m, \"a\", Token(x: 1))\n  _ = m[\"a\"]\n}\n";
    let errs = smith::check(token_val_index.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Copy`")),
        "expected error naming Copy for Token value, got {errs:?}"
    );

    // 3. A map is a value with no Copy: using it after moving it is refused.
    let moved = "use std.console (Console, print)\nuse std.map (Map, insert)\n\nfn main() <Console, Alloc> {\n  mut a: Map[str, Byte] = []\n  insert(mut a, \"ada\", 36)\n  mut b = a\n  insert(mut b, \"alan\", 41)\n  print(\"{a.size} {b.size}\")\n}\n";
    assert!(
        smith::check(moved.as_bytes()).is_err(),
        "using a moved map should be refused"
    );

    // 4. insert on a lent (non-mut) map is refused.
    let lent = "use std.map (Map, insert)\n\nfn add(m: Map[str, Byte]) <Alloc> {\n  insert(mut m, \"ada\", 36)\n}\n\nfn main() <Alloc> {\n  add([])\n}\n";
    assert!(
        smith::check(lent.as_bytes()).is_err(),
        "insert on a lent map should be refused"
    );

    // 5. Assigning pub fields of Map from outside std.map is refused.
    for bad in [
        "use std.map (Map)\n\nfn main() {\n  mut m: Map[str, Byte] = []\n  m.size = 1\n}\n",
        "use std.map (Map)\n\nfn main() {\n  mut m: Map[str, Byte] = []\n  m.keys = []\n}\n",
        "use std.map (Map)\nuse std.list (push)\n\nfn main() <Alloc> {\n  mut m: Map[str, Byte] = []\n  push(mut m.keys, \"ada\")\n}\n",
    ] {
        let errs = smith::check(bad.as_bytes()).unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains("std.map")),
            "expected error naming std.map, got {errs:?}"
        );
    }

    // 6. Map held in a struct field and passed mut grows in place.
    let in_struct = r#"use std.console (Console, print)
use std.map (Map, insert)

struct Holder {
  entries: Map[str, Byte]
}

fn put(h: mut Holder, k: str, v: Byte) <Alloc> {
  insert(mut h.entries, k, v)
}

fn main() <Console, Alloc> {
  mut h = Holder(entries: [])
  put(mut h, "ada", 36)
  put(mut h, "alan", 41)
  put(mut h, "ada", 37)
  match h.entries["ada"] {
    .some(v) { print("{h.entries.size} {v}") }
    .none { print("missing") }
  }
}
"#;
    let program = lower(in_struct.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "2 37\n");
}

fn map_keys_and_values_have_the_same_size_with_no_runtime_cost() {
    // 1. Looping over `0..m.keys.size` indexes `m.values[i]` with no
    // `if i < m.values.size` guard, and likewise `0..m.values.size` indexes
    // `m.keys[i]`, on both `[]` and maps grown by `insert` (including updates
    // and growth past the initial 6-entry threshold).
    let loop_over_keys = r#"use std.console (Console, print)
use std.map (Map, insert)

fn sum_values(m: Map[str, Byte]) -> Nat {
  mut total: Nat = 0
  loop i in 0..m.keys.size {
    if total <= 10000 {
      total = total + m.values[i]
    }
  }
  total
}

fn count_keys_via_values(m: Map[str, Byte]) -> Nat {
  mut count: Nat = 0
  loop i in 0..m.values.size {
    if m.keys[i].size > 0 and count < 10000 {
      count = count + 1
    }
  }
  count
}

fn main() <Console, Alloc> {
  empty: Map[str, Byte] = []
  mut m: Map[str, Byte] = []
  insert(mut m, "a", 10)
  insert(mut m, "b", 20)
  insert(mut m, "c", 30)
  insert(mut m, "d", 40)
  insert(mut m, "e", 50)
  insert(mut m, "f", 60)
  insert(mut m, "g", 70)
  insert(mut m, "b", 25)
  print("{sum_values(empty)} {sum_values(m)} {count_keys_via_values(m)}")
}
"#;
    let program = lower(loop_over_keys.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    // The proof fields have zero runtime cost: `Map` has 14 scalars (size: 1,
    // keys: 3, values: 3, ctrl: 3, slots: 3, cap: 1) and 0 for `same_size`,
    // `ctrl_size`, and `slots_size`.
    let sum_fn = program
        .functions
        .iter()
        .find(|f| f.name.contains("sum_values"))
        .expect("sum_values function");
    assert_eq!(
        sum_fn.blocks[0].params.len(),
        14,
        "Map[str, Byte] should carry 0 scalars for proof fields, got {} params",
        sum_fn.blocks[0].params.len()
    );
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "0 285 7\n");

    // 2. A generic struct with `same_size: keys.size == values.size` refuses
    // mismatched `keys` and `values` lengths at build time and refuses
    // mutating `keys` or `values` directly, while allowing element assignment
    // `values[i] = v` (which preserves `values.size`) and zero runtime cost.
    let pair_with_proof = r#"use std.list (push)

struct Pair[K, V] {
  keys: List[K]
  values: List[V]
  same_size: keys.size == values.size
}
"#;
    let mismatched = format!(
        "{pair_with_proof}\nfn main() <Alloc> {{\n  p: Pair[str, Byte] = Pair(keys: [\"a\"], values: [1, 2])\n  _ = p.keys.size\n}}\n"
    );
    let errs = smith::check(mismatched.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("same_size")),
        "expected error naming same_size, got {errs:?}"
    );

    let bad_push = format!(
        "{pair_with_proof}\nfn main() <Alloc> {{\n  mut p: Pair[str, Byte] = Pair(keys: [\"a\"], values: [1])\n  push(mut p.keys, \"b\")\n}}\n"
    );
    let errs = smith::check(bad_push.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("same_size")),
        "expected error naming same_size, got {errs:?}"
    );

    let elem_write_and_erasure = |proof_line: &str| {
        format!(
            r#"use std.console (Console, print)

struct Pair[K, V] {{
  keys: List[K]
  values: List[V]
  {proof_line}
}}

fn set_first(p: mut Pair[str, Byte], v: Byte) {{
  if 0 < p.values.size {{
    p.values[0] = v
  }}
}}

fn main() <Console, Alloc> {{
  mut p: Pair[str, Byte] = Pair(keys: ["a"], values: [1])
  set_first(mut p, 9)
  if 0 < p.values.size {{
    print("{{p.values[0]}}")
  }}
}}
"#
        )
    };
    let with_proof = lower(elem_write_and_erasure("same_size: keys.size == values.size").as_bytes())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let without_proof =
        lower(elem_write_and_erasure("").as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        with_proof, without_proof,
        "proof field on generic struct with list fields must have zero runtime cost"
    );
    let outcome = scalar::run(&scalar::passes(&with_proof));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "9\n");

    // 3. Assigning an element of a list field is refused when a proof field
    // mentions the list beyond `.size` (not just `xs.size`).
    let beyond_size = r#"struct Head {
  xs: List[Byte]
  head: xs.size > 0 and xs[0] > 0
}

fn overwrite(h: mut Head) {
  if 0 < h.xs.size {
    h.xs[0] = 0
  }
}

fn main() <Alloc> {
  xs: List[Byte] = [1]
  match check(xs.size > 0 and xs[0] > 0) {
    .some(p) {
      mut h = Head(xs: xs, head: p)
      overwrite(mut h)
    }
    .none { }
  }
}
"#;
    let errs = smith::check(beyond_size.as_bytes()).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.message.contains("cannot be assigned") && e.message.contains("head")),
        "expected field-assignment error naming `head` when assigning element of list named beyond .size, got {errs:?}"
    );

    // 4. Constructing `std.map.Map` with mismatched `keys` and `values` is
    // refused at build time.
    let bad_map = r#"use std.map (Map)

fn main() <Alloc> {
  _ = Map(size: 1, keys: ["a"], values: [1, 2], table: [], groups: 0)
}
"#;
    assert!(
        smith::check(bad_map.as_bytes()).is_err(),
        "constructing Map with mismatched keys and values must be refused"
    );
}

/// The `count_words` example for `update` in `knowledge/library/map.md`.
const UPDATE_MD_EXAMPLE: &str = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, update)

fn count_words(words: List[str]) -> Map[str, Nat] <Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words {
    update(mut counts, w, 1, fn(c) { saturating_add(c, 1) })
  }
  counts
}

fn main() <Console, Alloc> {
  m = count_words(["a", "b", "a", "c", "a", "b"])
  print("{m.size} {m.keys} {m.values}")
}
"#;

const UPDATE_MD_SAID: &str = "3 [\"a\", \"b\", \"c\"] [3, 2, 1]\n";

fn update_inserts_or_updates_in_place_and_keeps_insertion_order() {
    // 1. The `count_words` example of `knowledge/library/map.md` works.
    let program = lower(UPDATE_MD_EXAMPLE.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), UPDATE_MD_SAID);

    // 2. Calling `update` three times on `"a"` gives `.some(3)` and `size == 1`,
    //    and adding more keys preserves first-insertion order and `same_size`.
    let three_times = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, update)

fn sum_via_keys(m: Map[str, Nat]) -> Nat {
  mut total: Nat = 0
  loop i in 0..m.keys.size {
    total = saturating_add(total, m.values[i])
  }
  total
}

fn main() <Console, Alloc> {
  mut counts: Map[str, Nat] = []
  update(mut counts, "a", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "a", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "a", 1, fn(c) { saturating_add(c, 1) })
  match counts["a"] {
    .some(n) { print("{n} {counts.size}") }
    .none { print("missing") }
  }
  update(mut counts, "b", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "c", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "d", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "e", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "f", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "g", 1, fn(c) { saturating_add(c, 1) })
  update(mut counts, "b", 1, fn(c) { saturating_add(c, 1) })
  print("{counts.size} {counts.keys} {counts.values} {sum_via_keys(counts)}")
}
"#;
    let program = lower(three_times.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        "3 1\n7 [\"a\", \"b\", \"c\", \"d\", \"e\", \"f\", \"g\"] [3, 2, 1, 1, 1, 1, 1] 10\n"
    );

    // 3. `update` works with non-Copy values (no `Copy[V]` bound needed).
    let non_copy = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, update)

struct Counter {
  n: Nat
}
without Copy for Counter

fn main() <Console, Alloc> {
  mut groups: Map[str, Counter] = []
  update(mut groups, "x", Counter(n: 1), fn(c) { Counter(n: saturating_add(c.n, 1)) })
  update(mut groups, "x", Counter(n: 9), fn(c) { Counter(n: saturating_add(c.n, 1)) })
  update(mut groups, "y", Counter(n: 5), fn(c) { Counter(n: saturating_add(c.n, 1)) })
  if groups.values.size == 2 {
    print("{groups.size} {groups.keys} {groups.values[0].n} {groups.values[1].n}")
  }
}
"#;
    let program = lower(non_copy.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        "2 [\"x\", \"y\"] 2 5\n"
    );

    // 4. Key without Eq or Hash is refused on `update`, naming the missing trait.
    let no_eq = "use std.map (Map, update)\n\nstruct Plain {\n  x: Byte\n}\nwithout Eq for Plain\n\nfn main() <Alloc> {\n  mut m: Map[Plain, Byte] = []\n  update(mut m, Plain(x: 1), 1, fn(v) { v })\n}\n";
    let errs = smith::check(no_eq.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Eq`")),
        "expected error naming Eq, got {errs:?}"
    );

    let no_hash = "use std.map (Map, update)\n\nstruct Tag {\n  x: Byte\n}\nwithout Hash for Tag\n\nfn main() <Alloc> {\n  mut m: Map[Tag, Byte] = []\n  update(mut m, Tag(x: 1), 1, fn(v) { v })\n}\n";
    let errs = smith::check(no_hash.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Hash`")),
        "expected error naming Hash, got {errs:?}"
    );

    // 5. `update` on a lent (non-mut) map is refused.
    let lent = "use std.map (Map, update)\n\nfn bump(m: Map[str, Byte]) <Alloc> {\n  update(mut m, \"a\", 1, fn(v) { v })\n}\n\nfn main() <Alloc> {\n  bump([])\n}\n";
    assert!(
        smith::check(lent.as_bytes()).is_err(),
        "update on a lent map should be refused"
    );
}

/// Inserts a 1-byte stdout write at the entry of every function whose name
/// matches `predicate`, so we can count exact call counts across a run.
fn instrument_function_entries(
    mut program: Program,
    predicate: impl Fn(&str) -> bool,
    marker: u8,
) -> (Program, usize) {
    let dot_index = program.data.len();
    program.data.push(Datum::from(vec![marker]));
    let mut matched = 0usize;
    for func in &mut program.functions {
        if !predicate(&func.name) {
            continue;
        }
        matched += 1;
        let at = func
            .blocks
            .first()
            .and_then(|b| b.instructions.first())
            .map(|i| i.at)
            .unwrap_or_default();
        let ptr = scalar::Value(func.types.len());
        func.types.push(Type::Address);
        let one = scalar::Value(func.types.len());
        func.types.push(Type::Int(scalar::Bits::B64));
        let prefix = vec![
            Instruction {
                results: vec![ptr],
                op: Op::Constant(Constant::Data(dot_index)),
                at,
            },
            Instruction {
                results: vec![one],
                op: Op::Constant(Constant::Int(1)),
                at,
            },
            Instruction {
                results: Vec::new(),
                op: Op::System {
                    call: System::Write(Stream::Stdout),
                    args: vec![ptr, one],
                },
                at,
            },
        ];
        if let Some(entry) = func.blocks.first_mut() {
            entry.instructions.splice(0..0, prefix);
        }
    }
    (program, matched)
}

fn update_matches_check_and_insert_with_one_lookup_per_call() {
    // 1. Property: for every sequence of keys (including growth past 6 keys),
    //    `update` produces the exact same `size`, `keys`, `values`, and `m[k]`
    //    as checking `m[k]` and calling `insert`, while probing `find_slot`
    //    once per `update` (instead of twice).
    generate::check(
        0x4d41_5004,
        6,
        |g| {
            let len = 1 + g.below(18);
            let keys: Vec<usize> = (0..len).map(|_| g.below(KEY_POOL.len())).collect();
            let asked: Vec<usize> = (0..4 + g.below(6))
                .map(|_| g.below(KEY_POOL.len()))
                .collect();
            (keys, asked)
        },
        |(keys, asked)| {
            let mut src = String::from(
                "use std.console (Console, print)\nuse std.int (saturating_add)\nuse std.map (Map, insert, update)\n\n\
                 fn show_nat(o: Option[Nat]) -> str <Alloc> {\n  match o {\n    .some(v) { \"{v}\" }\n    .none { \"-\" }\n  }\n}\n\n\
                 fn main() <Console, Alloc> {\n  mut via_update: Map[str, Nat] = []\n  print(\"U\")\n",
            );
            for &k in keys {
                src.push_str(&format!(
                    "  update(mut via_update, {:?}, 1, fn(c) {{ saturating_add(c, 1) }})\n",
                    KEY_POOL[k]
                ));
            }
            src.push_str("\n  print(\"\\nI\")\n  mut via_insert: Map[str, Nat] = []\n");
            for &k in keys {
                src.push_str(&format!(
                    "  match via_insert[{:?}] {{\n    .some(c) {{ insert(mut via_insert, {:?}, saturating_add(c, 1)) }}\n    .none {{ insert(mut via_insert, {:?}, 1) }}\n  }}\n",
                    KEY_POOL[k], KEY_POOL[k], KEY_POOL[k]
                ));
            }
            src.push_str("\n  print(\"\\nRESULT\")\n");
            src.push_str(
                "  print(\"{via_update.size} {via_update.keys} {via_update.values}\")\n\
                 print(\"{via_insert.size} {via_insert.keys} {via_insert.values}\")\n",
            );
            for &k in asked {
                src.push_str(&format!(
                    "  print(\"{{show_nat(via_update[{:?}])}} {{show_nat(via_insert[{:?}])}}\")\n",
                    KEY_POOL[k], KEY_POOL[k]
                ));
            }
            src.push_str("}\n");

            let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
            let (instrumented, matched) =
                instrument_function_entries(program, |name| name.contains("find_slot"), b'.');
            assert!(matched > 0, "expected find_slot in lowered program");
            let outcome = scalar::run(&scalar::passes(&instrumented));
            assert_eq!(outcome.status, 0, "status {}\n{src}", outcome.status);

            let stdout = String::from_utf8_lossy(&outcome.stdout);
            let mut lines = stdout.lines();
            assert_eq!(lines.next(), Some("U"), "stdout:\n{stdout}");
            let update_probes = lines.next().expect("update probes line");
            assert_eq!(lines.next(), Some("I"), "stdout:\n{stdout}");
            let insert_probes = lines.next().expect("insert probes line");
            assert_eq!(lines.next(), Some("RESULT"), "stdout:\n{stdout}");

            assert_eq!(
                update_probes.len(),
                keys.len(),
                "expected 1 find_slot probe per update ({}), got {}\n{stdout}",
                keys.len(),
                update_probes.len()
            );
            assert_eq!(
                insert_probes.len(),
                2 * keys.len(),
                "expected 2 find_slot probes per check+insert ({}), got {}\n{stdout}",
                2 * keys.len(),
                insert_probes.len()
            );

            let u_summary = lines.next().expect("via_update summary");
            let i_summary = lines.next().expect("via_insert summary");
            assert_eq!(
                u_summary, i_summary,
                "update vs check+insert mismatch:\n{u_summary}\n{i_summary}"
            );

            for _ in asked {
                let line = lines.next().expect("lookup line");
                let rest = line
                    .strip_prefix("..")
                    .unwrap_or_else(|| panic!("expected two lookup probes on line {line:?}\n{stdout}"));
                let mut parts = rest.split(' ');
                let u_val = parts.next().expect("u_val");
                let i_val = parts.next().expect("i_val");
                assert_eq!(u_val, i_val, "lookup mismatch on line {line:?}\n{stdout}");
            }
        },
    );

    // 2. `Hash.hash` is called exactly once per `update` (when no table growth occurs).
    let hash_once = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, update)

struct Key {
  id: u64
}

impl Hash[Key] {
  fn hash(value: Key) -> u64 {
    value.id
  }
}

fn main() <Console, Alloc> {
  mut m: Map[Key, Nat] = []
  update(mut m, Key(id: 1), 1, fn(c) { saturating_add(c, 1) })
  update(mut m, Key(id: 2), 1, fn(c) { saturating_add(c, 1) })
  print("H")
  update(mut m, Key(id: 1), 1, fn(c) { saturating_add(c, 1) })
  update(mut m, Key(id: 2), 1, fn(c) { saturating_add(c, 1) })
  update(mut m, Key(id: 3), 1, fn(c) { saturating_add(c, 1) })
  update(mut m, Key(id: 1), 1, fn(c) { saturating_add(c, 1) })
  print("\nDONE {m.size} {m.values}")
}
"#;
    let program = lower(hash_once.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let fn_names: Vec<String> = program.functions.iter().map(|f| f.name.clone()).collect();
    let (instrumented, matched) = instrument_function_entries(
        program,
        |name| name.contains(".hash[") || name.ends_with(".hash") || name == "hash",
        b'h',
    );
    assert!(
        matched > 0,
        "expected Key's Hash.hash in lowered program: {fn_names:?}"
    );
    let outcome = scalar::run(&scalar::passes(&instrumented));
    assert_eq!(outcome.status, 0);
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let after_h = stdout
        .split_once("H\n")
        .expect("H marker")
        .1;
    let mut lines = after_h.lines();
    let hashes = lines.next().expect("hashes line");
    assert_eq!(
        hashes, "hhhh",
        "expected exactly 4 Hash.hash calls for 4 updates without growth, got {hashes:?}\n{stdout}"
    );
    assert_eq!(lines.next(), Some("DONE 3 [3, 2, 1]"));
}

fn every_executable_agrees_with_the_evaluator_on_maps() {
    let example_outcome = scalar::Outcome {
        stdout: MAP_MD_SAID.as_bytes().to_vec(),
        status: 0,
    };
    let update_outcome = scalar::Outcome {
        stdout: UPDATE_MD_SAID.as_bytes().to_vec(),
        status: 0,
    };
    for target in runnable() {
        runs_as(MAP_MD_EXAMPLE.as_bytes(), target, &example_outcome);
        runs_as(UPDATE_MD_EXAMPLE.as_bytes(), target, &update_outcome);
    }
    generate::check(0x4d41_5002, 1, gen_case, |case| {
        let (src, expected) = case_program_and_expected(case);
        let case_outcome = scalar::Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        };
        for target in runnable() {
            runs_as(src.as_bytes(), target, &case_outcome);
        }
    });
    generate::check(0x4d41_5007, 1, gen_mixed_ops, |ops| {
        let (src, expected) = mixed_ops_program_and_expected(ops);
        let case_outcome = scalar::Outcome {
            stdout: expected.as_bytes().to_vec(),
            status: 0,
        };
        for target in runnable() {
            runs_as(src.as_bytes(), target, &case_outcome);
        }
    });
}

/// Instruments a lowered `scalar::Program` so that `at` (indexing `Map`) calls
/// a cloned copy of `find_slot` that writes a single `.` byte to stdout on
/// every call to `Key`'s `eq` function. Returns the modified program.
fn instrument_lookup_comparisons(mut program: Program) -> Program {
    // Find `at` (the `Index` impl function for `Map`), `find_slot`, and `eq`.
    let at_id = program
        .functions
        .iter()
        .position(|f| f.name.starts_with("std.map.at") || f.name == "at" || f.name.starts_with("at["))
        .unwrap_or_else(|| {
            let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
            panic!("Index::at function not found in {names:?}");
        });
    let find_slot_id = program.functions[at_id]
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .find_map(|inst| match inst.op {
            Op::Call { function, .. } => {
                let name = &program.functions[function].name;
                if name.contains("find_slot") {
                    Some(function)
                } else {
                    None
                }
            }
            _ => None,
        })
        .expect("find_slot called by Index::at");

    let mut counted = program.functions[find_slot_id].clone();
    counted.name = format!("{}_counted", counted.name);

    // Add a 1-byte static "." to program data so we can emit 1 byte per key comparison.
    let dot_index = program.data.len();
    program.data.push(Datum::from(vec![b'.']));

    // Find the `eq` call inside `counted` and insert a 1-byte write right before it.
    let mut instrumented_calls = 0usize;
    for block in &mut counted.blocks {
        let mut new_insts = Vec::with_capacity(block.instructions.len());
        for inst in block.instructions.drain(..) {
            let is_eq_call = matches!(
                inst.op,
                Op::Call { function, .. }
                    if program.functions[function].name == "eq"
                        || program.functions[function].name.ends_with(".eq")
                        || program.functions[function].name.contains("eq")
            );
            if is_eq_call {
                instrumented_calls += 1;
                let ptr = scalar::Value(counted.types.len());
                counted.types.push(Type::Address);
                new_insts.push(Instruction {
                    results: vec![ptr],
                    op: Op::Constant(Constant::Data(dot_index)),
                    at: inst.at,
                });

                let one = scalar::Value(counted.types.len());
                counted.types.push(Type::Int(scalar::Bits::B64));
                new_insts.push(Instruction {
                    results: vec![one],
                    op: Op::Constant(Constant::Int(1)),
                    at: inst.at,
                });

                new_insts.push(Instruction {
                    results: Vec::new(),
                    op: Op::System {
                        call: System::Write(Stream::Stdout),
                        args: vec![ptr, one],
                    },
                    at: inst.at,
                });
            }
            new_insts.push(inst);
        }
        block.instructions = new_insts;
    }
    assert!(
        instrumented_calls > 0,
        "expected find_slot to call eq for Key"
    );

    let counted_id = program.functions.len();
    program.functions.push(counted);

    // Point `at`'s call of `find_slot` to `counted_id`.
    for block in &mut program.functions[at_id].blocks {
        for inst in &mut block.instructions {
            if let Op::Call { function, .. } = &mut inst.op
                && *function == find_slot_id
            {
                *function = counted_id;
            }
        }
    }
    program
}

/// For maps of 10, 1,000, and 100,000 keys drawn from a generator, the mean
/// number of key comparisons in a lookup stays below 2.0.
fn lookup_key_comparisons_do_not_grow_with_map_size() {
    generate::check(
        0x4d41_5003,
        1,
        |g| 1 + (g.below(1_000_000) as u64),
        |&seed| {

    // Use a two-field struct key so `Eq` is a real function call in the
    // lowered scalar form (before inlining), letting us count every single
    // key comparison performed during lookups.
    let src = format!(
        r#"use std.bits (bit_xor)
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.map (Map, insert)

struct Key {{
  a: u64
  b: u64
}}

fn next_rng(s: u64) -> u64 {{
  wrapping_add(wrapping_mul(s, 6364136223846793005), 1442695040888963407)
}}

fn key_at(seed: u64, i: u64) -> Key {{
  x = next_rng(bit_xor(seed, i))
  y = next_rng(x)
  Key(a: x, b: y)
}}

fn measure(n: u64, seed: u64) <Console, Alloc>
  requires n > 0
{{
  mut m: Map[Key, u64] = []
  loop i in 0..n {{
    insert(mut m, key_at(seed, i), i)
  }}
  print("START")
  mut hits: u64 = 0
  mut misses: u64 = 0
  // 100 lookups of present keys spread across the map, and 100 absent keys.
  step_prime: u64 = 7919
  loop j in 0..100 {{
    j_u64: u64 = j
    idx: u64 = wrapping_mul(j_u64, step_prime) % n
    match m[key_at(seed, idx)] {{
      .some(v) {{ if v == idx {{ hits = wrapping_add(hits, 1) }} }}
      .none {{ }}
    }}
    match m[key_at(seed, wrapping_add(n, j_u64))] {{
      .some(_) {{ }}
      .none {{ misses = wrapping_add(misses, 1) }}
    }}
  }}
  print("\nEND {{m.size}} {{hits}} {{misses}}")
}}

fn main() <Console, Alloc> {{
  measure(10, {seed})
  measure(1000, {seed})
  measure(100000, {seed})
}}
"#
    );

    let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let instrumented = scalar::passes(&instrument_lookup_comparisons(program));
    let target = runnable()
        .into_iter()
        .next()
        .expect("at least one runnable target");
    let bytes = target.emit(&instrumented);
    record(target, &[&bytes]);
    if fingerprinting() {
        return;
    }
    let outcome = run(&bytes);
    assert_eq!(outcome.status, 0);

    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let expected_sizes = [10u64, 1000, 100000];
    let mut lines = stdout.lines();
    for expected_n in expected_sizes {
        let start = lines.next().expect("START line");
        assert_eq!(start, "START", "unexpected stdout:\n{stdout}");
        let dots = lines.next().expect("dots line");
        assert!(
            dots.bytes().all(|b| b == b'.'),
            "expected only comparison dots, got {dots:?}"
        );
        let end = lines.next().expect("END line");
        assert_eq!(
            end,
            format!("END {expected_n} 100 100"),
            "unexpected END line for n={expected_n}"
        );
        let comparisons = dots.len();
        let mean = comparisons as f64 / 200.0;
        assert!(
            mean < 2.0,
            "mean key comparisons for n={expected_n} was {mean:.3} ({comparisons} / 200), expected < 2.0"
        );
    }
        },
    );
}

fn map_iterate_yields_entries_in_insertion_order_and_supports_break_and_return() {
    // 1. Property: for every sequence of map insertions (including updates and
    //    table growth past 6 keys), `loop (k, v) in m` yields the exact
    //    `(m.keys[i], m.values[i])` pairs in insertion order.
    generate::check(0x4d41_5005, 6, gen_case, |c| {
        let mut src = String::from(
            "use std.console (Console, print)\nuse std.list (push)\nuse std.map (Map, insert)\n\n\
             fn main() <Console, Alloc> {\n  mut sm: Map[str, Byte] = []\n",
        );
        for &(k, v) in &c.str_ops {
            src.push_str(&format!("  insert(mut sm, {:?}, {v})\n", KEY_POOL[k]));
        }
        src.push_str(
            "  mut sk: List[str] = []\n  mut sv: List[Byte] = []\n  loop (k, v) in sm {\n    push(mut sk, k)\n    push(mut sv, v)\n  }\n  print(\"{sk == sm.keys} {sv == sm.values}\")\n",
        );
        src.push_str("  mut im: Map[u64, u64] = []\n");
        for &(k, v) in &c.int_ops {
            src.push_str(&format!("  insert(mut im, {k}, {v})\n"));
        }
        src.push_str(
            "  mut ik: List[u64] = []\n  mut iv: List[u64] = []\n  loop (k, v) in im {\n    push(mut ik, k)\n    push(mut iv, v)\n  }\n  print(\"{ik == im.keys} {iv == im.values}\")\n}\n",
        );

        let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0, "status {}\n{src}", outcome.status);
        assert_eq!(
            String::from_utf8_lossy(&outcome.stdout),
            "true true\ntrue true\n",
            "for {src}"
        );
    });

    // 2. `loop (k, v) in m`, `loop entry in m`, `break`, `return`, empty map,
    //    `Iterate.each`, and non-Copy values.
    let features = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, insert)

struct Counter {
  n: Nat
}
without Copy for Counter

fn sum_until(m: Map[str, Nat], stop: str) -> Nat {
  mut total: Nat = 0
  loop (k, v) in m {
    if k == stop { break }
    total = saturating_add(total, v)
  }
  total
}

fn find_key_for_value(m: Map[str, Nat], target: Nat) -> Option[str] {
  loop (k, v) in m {
    if v == target { return .some(k) }
  }
  .none
}

fn sum_entries(m: Map[str, Nat]) -> Nat {
  mut total: Nat = 0
  loop entry in m {
    (_, v) = entry
    total = saturating_add(total, v)
  }
  total
}

fn stopped_early(m: Map[str, Nat], stop: str) -> bool {
  match Iterate.each(m, fn(entry) {
    (k, _) = entry
    if k == stop { .stop } else { .go }
  }) {
    .stop { true }
    .go { false }
  }
}

fn sum_non_copy(m: Map[str, Counter]) -> Nat {
  mut total: Nat = 0
  loop (_, c) in m {
    total = saturating_add(total, c.n)
  }
  total
}

fn main() <Console, Alloc> {
  empty: Map[str, Nat] = []
  mut m: Map[str, Nat] = []
  insert(mut m, "a", 10)
  insert(mut m, "b", 20)
  insert(mut m, "c", 30)
  mut nc: Map[str, Counter] = []
  insert(mut nc, "x", Counter(n: 4))
  insert(mut nc, "y", Counter(n: 7))
  ok = sum_entries(empty) == 0 and
    sum_entries(m) == 60 and
    sum_until(m, "b") == 10 and
    sum_until(m, "c") == 30 and
    sum_until(m, "z") == 60 and
    find_key_for_value(m, 20) == .some("b") and
    find_key_for_value(m, 99) == .none and
    stopped_early(m, "b") and
    not stopped_early(m, "z") and
    sum_non_copy(nc) == 11
  if ok { print("ok") } else { print("fail") }
}
"#;
    let program = lower(features.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "ok\n");
}

fn map_iterate_carries_no_alloc_and_allocates_no_memory() {
    // 1. Iterating an empty map carries no `<Alloc>` and allocates 0 bytes.
    let empty_pure = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map)

fn sum(m: Map[str, Nat]) -> Nat {
  mut total: Nat = 0
  loop (_, v) in m {
    total = saturating_add(total, v)
  }
  total
}

fn main() <Console> {
  m: Map[str, Nat] = []
  if sum(m) == 0 { print("ok") } else { print("fail") }
}
"#;
    assert_eq!(smith::check(empty_pure.as_bytes()).err().unwrap_or_default(), Vec::new());
    let program = lower(empty_pure.as_bytes()).unwrap();
    let (outcome, taken) = scalar::run_taking(&scalar::passes(&program), usize::MAX);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "ok\n");
    assert!(
        taken.is_empty(),
        "iterating empty Map allocated memory: {taken:?}"
    );

    // 2. Iterating a populated map (full, with break, with return) allocates
    //    0 additional bytes compared to building the same map without iterating.
    let build_only = r#"use std.console (Console, print)
use std.map (Map, insert)

fn main() <Console, Alloc> {
  mut m: Map[str, Nat] = []
  insert(mut m, "a", 10)
  insert(mut m, "b", 20)
  insert(mut m, "c", 30)
  if m.size == 3 { print("ok") } else { print("fail") }
}
"#;
    let build_and_iterate = r#"use std.console (Console, print)
use std.int (saturating_add)
use std.map (Map, insert)

fn sum_all(m: Map[str, Nat]) -> Nat {
  mut total: Nat = 0
  loop (_, v) in m {
    total = saturating_add(total, v)
  }
  total
}

fn sum_until(m: Map[str, Nat], stop: str) -> Nat {
  mut total: Nat = 0
  loop (k, v) in m {
    if k == stop { break }
    total = saturating_add(total, v)
  }
  total
}

fn has_val(m: Map[str, Nat], target: Nat) -> bool {
  loop (_, v) in m {
    if v == target { return true }
  }
  false
}

fn main() <Console, Alloc> {
  mut m: Map[str, Nat] = []
  insert(mut m, "a", 10)
  insert(mut m, "b", 20)
  insert(mut m, "c", 30)
  ok = m.size == 3 and sum_all(m) == 60 and sum_until(m, "c") == 30 and has_val(m, 20)
  if ok { print("ok") } else { print("fail") }
}
"#;
    let p_build = lower(build_only.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let p_iter = lower(build_and_iterate.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (out_build, taken_build) = scalar::run_taking(&scalar::passes(&p_build), usize::MAX);
    let (out_iter, taken_iter) = scalar::run_taking(&scalar::passes(&p_iter), usize::MAX);
    assert_eq!(out_build.status, 0);
    assert_eq!(out_iter.status, 0);
    assert_eq!(String::from_utf8_lossy(&out_iter.stdout), "ok\n");
    assert_eq!(
        taken_iter, taken_build,
        "iterating Map allocated extra memory: build={taken_build:?}, iter={taken_iter:?}"
    );
}

fn map_probing_uses_proofs_with_fewer_branches_and_steps() {
    let bench = r#"use std.console (Console, print)
use std.int (saturating_add, wrapping_add, wrapping_mul)
use std.map (Map, update)

fn next_rng(s: u64) -> u64 {
  wrapping_add(wrapping_mul(s, 6364136223846793005), 1442695040888963407)
}

fn main() <Console, Alloc> {
  mut m: Map[u64, Nat] = []
  mut s: u64 = 42
  loop i in 0..96 {
    s = next_rng(s)
    k: u64 = s % 32
    update(mut m, k, 1, fn(c) { saturating_add(c, 1) })
  }
  mut hits: Nat = 0
  loop k in 0..64 {
    match m[k] {
      .some(v) { hits = saturating_add(hits, v) }
      .none { }
    }
  }
  print("{m.size} {hits}")
}
"#;
    let lowered = lower(bench.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let count_switches = |needle: &str| -> usize {
        lowered
            .functions
            .iter()
            .find(|f| f.name.contains(needle))
            .unwrap_or_else(|| panic!("expected function matching {needle}"))
            .blocks
            .iter()
            .filter(|b| matches!(b.end, scalar::End::Switch { .. }))
            .count()
    };
    let find_slot_switches = count_switches("find_slot");
    let find_empty_switches = count_switches("find_empty");
    assert!(
        find_slot_switches <= 9,
        "expected find_slot to have at most 9 branches (no table bounds checks), got {find_slot_switches}"
    );
    assert!(
        find_empty_switches <= 3,
        "expected find_empty to have at most 3 branches (no table bounds checks), got {find_empty_switches}"
    );
    let optimized = scalar::passes(&lowered);
    let (outcome, steps) = scalar::run_measured(&optimized);
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "32 96\n");
    assert!(
        steps < 30_500,
        "expected proof-checked map probing benchmark to run in < 30500 steps, got {steps}"
    );

    // Constructing `Map` with `ctrl`/`slots` whose size is not `cap` is refused.
    let bad_table = r#"use std.map (Map)

fn main() <Alloc> {
  _ = Map(size: 0, keys: [], values: [], ctrl: [0], slots: [], cap: 1)
}
"#;
    assert!(
        smith::check(bad_table.as_bytes()).is_err(),
        "constructing Map with ctrl.size != cap or slots.size != cap must be refused"
    );
}

#[derive(Debug, Clone, Copy)]
enum MixedOp {
    Insert(u64, u64),
    InsertIfAbsent(u64, u64),
    GetOrInsert(u64, u64),
    UpdateAdd(u64, u64, u64),
}

fn gen_mixed_ops(g: &mut Gen) -> Vec<MixedOp> {
    let n = 4 + g.below(18);
    (0..n)
        .map(|_| {
            let k = g.below(12) as u64;
            let v = g.below(500) as u64;
            match g.below(4) {
                0 => MixedOp::Insert(k, v),
                1 => MixedOp::InsertIfAbsent(k, v),
                2 => MixedOp::GetOrInsert(k, v),
                _ => MixedOp::UpdateAdd(k, v, 1 + g.below(10) as u64),
            }
        })
        .collect()
}

fn mixed_ops_program_and_expected(ops: &[MixedOp]) -> (String, String) {
    let mut src = String::from(
        "use std.console (Console, print)\n\
         use std.int (saturating_add)\n\
         use std.map (Map, get_or_insert, insert, insert_if_absent, update)\n\n\
         fn show_u64(o: Option[u64]) -> str <Alloc> {\n  match o {\n    .some(v) { \"{v}\" }\n    .none { \"-\" }\n  }\n}\n\n\
         fn main() <Console, Alloc> {\n  mut m: Map[u64, u64] = []\n",
    );
    let mut model: Vec<(u64, u64)> = Vec::new();
    let mut expected = String::new();
    for (i, op) in ops.iter().enumerate() {
        match *op {
            MixedOp::Insert(k, v) => {
                src.push_str(&format!("  insert(mut m, {k}, {v})\n"));
                if let Some(entry) = model.iter_mut().find(|(ek, _)| *ek == k) {
                    entry.1 = v;
                } else {
                    model.push((k, v));
                }
            }
            MixedOp::InsertIfAbsent(k, v) => {
                src.push_str(&format!("  b{i} = insert_if_absent(mut m, {k}, {v})\n  print(\"{{b{i}}}\")\n"));
                if model.iter().any(|(ek, _)| *ek == k) {
                    expected.push_str("false\n");
                } else {
                    model.push((k, v));
                    expected.push_str("true\n");
                }
            }
            MixedOp::GetOrInsert(k, v) => {
                src.push_str(&format!("  r{i} = get_or_insert(mut m, {k}, {v})\n  print(\"{{r{i}}}\")\n"));
                if let Some(&(_, cur)) = model.iter().find(|(ek, _)| *ek == k) {
                    expected.push_str(&format!("{cur}\n"));
                } else {
                    model.push((k, v));
                    expected.push_str(&format!("{v}\n"));
                }
            }
            MixedOp::UpdateAdd(k, init, delta) => {
                src.push_str(&format!(
                    "  update(mut m, {k}, {init}, fn(c) {{ saturating_add(c, {delta}) }})\n"
                ));
                if let Some(entry) = model.iter_mut().find(|(ek, _)| *ek == k) {
                    entry.1 = entry.1.saturating_add(delta);
                } else {
                    model.push((k, init));
                }
            }
        }
    }
    src.push_str("  print(\"{m.size} {m.keys} {m.values}\")\n");
    src.push_str("  loop (k, v) in m { print(\"{k}={v}\") }\n");
    for k in 0..13u64 {
        src.push_str(&format!("  print(show_u64(m[{k}]))\n"));
    }
    src.push_str("}\n");

    let keys: Vec<String> = model.iter().map(|(k, _)| k.to_string()).collect();
    let vals: Vec<String> = model.iter().map(|(_, v)| v.to_string()).collect();
    expected.push_str(&format!("{} [{}] [{}]\n", model.len(), keys.join(", "), vals.join(", ")));
    for &(k, v) in &model {
        expected.push_str(&format!("{k}={v}\n"));
    }
    for k in 0..13u64 {
        match model.iter().find(|&&(ek, _)| ek == k) {
            Some(&(_, v)) => expected.push_str(&format!("{v}\n")),
            None => expected.push_str("-\n"),
        }
    }
    (src, expected)
}

fn insert_if_absent_and_get_or_insert_match_model_with_one_lookup_per_call() {
    // 1. Property: mixed insert, insert_if_absent, get_or_insert, update,
    //    indexing, and iteration match the reference model.
    generate::check(0x4d41_5006, 5, gen_mixed_ops, |ops| {
        let (src, expected) = mixed_ops_program_and_expected(ops);
        let program = lower(src.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let outcome = scalar::run(&scalar::passes(&program));
        assert_eq!(outcome.status, 0, "status {}\n{src}", outcome.status);
        let got = String::from_utf8_lossy(&outcome.stdout);
        assert_eq!(got, expected, "expected:\n{expected}\ngot:\n{got}\n{src}");
    });

    // 2. Single hash per call for both insert_if_absent and get_or_insert
    //    (both hit and miss without growth).
    let hash_once = r#"use std.console (Console, print)
use std.map (Map, get_or_insert, insert_if_absent)

struct Key {
  id: u64
}

impl Hash[Key] {
  fn hash(value: Key) -> u64 {
    value.id
  }
}

fn main() <Console, Alloc> {
  mut m: Map[Key, u64] = []
  _ = insert_if_absent(mut m, Key(id: 1), 10)
  print("H")
  a = insert_if_absent(mut m, Key(id: 2), 20)
  b = insert_if_absent(mut m, Key(id: 2), 99)
  c = get_or_insert(mut m, Key(id: 3), 30)
  d = get_or_insert(mut m, Key(id: 3), 88)
  print("\nDONE {a} {b} {c} {d} {m.size} {m.values}")
}
"#;
    let program = lower(hash_once.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let (instrumented, matched) = instrument_function_entries(
        program,
        |name| name.contains(".hash[") || name.ends_with(".hash") || name == "hash",
        b'h',
    );
    assert!(matched > 0, "expected Key's Hash.hash in lowered program");
    let outcome = scalar::run(&scalar::passes(&instrumented));
    assert_eq!(outcome.status, 0);
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let after_h = stdout.split_once("H\n").expect("H marker").1;
    let mut lines = after_h.lines();
    assert_eq!(
        lines.next(),
        Some("hhhh"),
        "expected exactly 4 Hash.hash calls for 4 single-lookup calls\n{stdout}"
    );
    assert_eq!(lines.next(), Some("DONE true false 30 30 3 [10, 20, 30]"));

    // 3. insert_if_absent accepts non-Copy values; get_or_insert refuses them.
    let non_copy_ok = r#"use std.console (Console, print)
use std.map (Map, insert_if_absent)

struct Token {
  n: Byte
}
without Copy for Token

fn main() <Console, Alloc> {
  mut m: Map[str, Token] = []
  a = insert_if_absent(mut m, "k", Token(n: 1))
  b = insert_if_absent(mut m, "k", Token(n: 2))
  print("{a} {b} {m.size}")
}
"#;
    let program = lower(non_copy_ok.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), "true false 1\n");

    let non_copy_bad = r#"use std.map (Map, get_or_insert)

struct Token {
  n: Byte
}
without Copy for Token

fn main() <Alloc> {
  mut m: Map[str, Token] = []
  _ = get_or_insert(mut m, "k", Token(n: 1))
}
"#;
    let errs = smith::check(non_copy_bad.as_bytes()).unwrap_err();
    assert!(
        errs.iter().any(|e| e.message.contains("`Copy`")),
        "expected error naming Copy, got {errs:?}"
    );
}



