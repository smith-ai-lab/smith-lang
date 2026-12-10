//! The pool of pieces that tasks take their memory from, as the functions that
//! a program that starts a task has: the pool is a block of memory that its
//! address stands for, passed as a value and never kept anywhere else, so a
//! program has the pool of the code that runs it and no other. It holds a piece
//! at a time for each size, in classes that start at 64 bytes and double up to 2 MB,
//! carved from chunks of 256 KB that the system gives, so that a task that holds
//! little holds a few bytes, and a task that holds more holds at most twice what it
//! uses and a header of 16 bytes. A piece that is given back is the next that
//! is taken of its class. A request that no class holds is asked of the system
//! as it is, with its size in its header, and when it is given back it goes on a
//! list of its own, from which the next request that no class holds takes the
//! first piece of at least its size and at most twice it, so that a task that
//! ends gives its large memory to the next and a program that starts tasks one
//! after another does not ask the system for more each time.
//!
//! The pool is a block of words: where the chunk being carved is, how many bytes
//! of it are left, and the first free piece of each class. A piece has a header
//! of two words, its class and, while it is free, the next free piece of its
//! class, and the memory a task is given follows it.

use super::{Binary, Bits, Builder, Compare, Function, Type, runtime};

const NEXT: Type = Type::Address;
const LEFT: Type = Type::Int(Bits::B64);

/// How many classes of pieces there are.
pub const CLASSES: u64 = 16;
/// How many bytes a piece of the first class has, header included.
pub const FIRST: u64 = 64;
/// The bytes a piece spends on its header.
pub const HEADER: u64 = 16;
/// How many bytes the system is asked for at a time, at least.
pub const CHUNK: u64 = 64 * 1024;
/// The bytes of the block that is the pool.
pub const BLOCK: u64 = 16 + 8 * CLASSES;

/// The function that makes a pool: it takes nothing and gives the address of the
/// pool, which has no piece.
pub fn new() -> Function {
    let mut f = Builder::new();
    let bytes = runtime::int(&mut f, BLOCK);
    let pool = f.allocate(bytes);
    let zero = runtime::int(&mut f, 0);
    let eight = runtime::int(&mut f, 8);
    let mut at = pool;
    for _ in 0..BLOCK / 8 {
        f.store(at, zero);
        at = f.binary(Binary::Add, at, eight);
    }
    f.ret(vec![pool]);
    f.finish(&[NEXT])
}

/// The function that takes a pool and a number of bytes and gives the address of
/// that many bytes, and how many the piece holds, which is not less, which are in a piece of the smallest class that holds them
/// and their header, from the pieces that were given back when there is one,
/// and from the chunk being carved when there is not.
pub fn take_sized() -> Function {
    let mut f = Builder::new();
    let p = f.params(&[NEXT, LEFT]);
    let (pool, bytes) = (p[0], p[1]);
    let (small, _) = f.block(&[]);
    let (search, s) = f.block(&[LEFT, LEFT]);
    let (found, c) = f.block(&[LEFT, LEFT]);
    let (more, m) = f.block(&[LEFT, LEFT]);
    let (reuse, r) = f.block(&[NEXT, NEXT, LEFT]);
    let (carve, k) = f.block(&[LEFT, LEFT]);
    let (refill, i) = f.block(&[LEFT, LEFT]);
    let (have, h) = f.block(&[LEFT, LEFT]);
    let (large, _) = f.block(&[]);
    let zero = runtime::int(&mut f, 0);
    let one = runtime::int(&mut f, 1);
    let three = runtime::int(&mut f, 3);
    let eight = runtime::int(&mut f, 8);
    let header = runtime::int(&mut f, HEADER);
    let total = f.binary(Binary::Add, bytes, header);
    // Small-object fast path: requests whose piece fits in the first four
    // size classes (64, 128, 256, 512 bytes — covering all payloads <= 496
    // bytes, including every <= 256-byte allocation) compute their class and
    // size branchlessly in O(1) without entering the search loop.
    let small_max = runtime::int(&mut f, FIRST << 3);
    let is_big = f.compare(Compare::LessU, small_max, total);
    let big_start_class = runtime::int(&mut f, 4);
    let big_start_size = runtime::int(&mut f, FIRST << 4);
    f.switch(
        is_big,
        vec![
            (small, vec![]),
            (search, vec![big_start_class, big_start_size]),
        ],
    );
    f.at(small);
    let c64 = runtime::int(&mut f, FIRST);
    let c128 = runtime::int(&mut f, FIRST << 1);
    let c256 = runtime::int(&mut f, FIRST << 2);
    let gt64 = f.compare(Compare::LessU, c64, total);
    let gt128 = f.compare(Compare::LessU, c128, total);
    let gt256 = f.compare(Compare::LessU, c256, total);
    let w0 = f.widen(false, gt64, Bits::B64);
    let w1 = f.widen(false, gt128, Bits::B64);
    let w2 = f.widen(false, gt256, Bits::B64);
    let c01 = f.binary(Binary::Add, w0, w1);
    let small_class = f.binary(Binary::Add, c01, w2);
    let small_size = f.binary(Binary::ShiftLeft, c64, small_class);
    f.jump(found, vec![small_class, small_size]);
    // The smallest class whose piece holds the request and its header.
    f.at(search);
    let (class, size) = (s[0], s[1]);
    let short = f.compare(Compare::LessU, size, total);
    f.switch(
        short,
        vec![(found, vec![class, size]), (more, vec![class, size])],
    );
    f.at(more);
    let last = runtime::int(&mut f, CLASSES - 1);
    let none_left = f.compare(Compare::Equal, m[0], last);
    let next_class = f.binary(Binary::Add, m[0], one);
    let doubled = f.binary(Binary::Add, m[1], m[1]);
    f.switch(
        none_left,
        vec![(search, vec![next_class, doubled]), (large, vec![])],
    );
    // A class that has a piece given back gives it.
    f.at(found);
    let (class, size) = (c[0], c[1]);
    let sixteen = runtime::int(&mut f, 16);
    let by = f.binary(Binary::ShiftLeft, class, three);
    let skip = f.binary(Binary::Add, by, sixteen);
    let slot = f.binary(Binary::Add, pool, skip);
    let head = f.load(NEXT, slot);
    let head_word = f.load(LEFT, slot);
    let empty = f.compare(Compare::Equal, head_word, zero);
    f.switch(
        empty,
        vec![(reuse, vec![head, slot, size]), (carve, vec![class, size])],
    );
    f.at(reuse);
    let (piece, slot, size) = (r[0], r[1], r[2]);
    let after_at = f.binary(Binary::Add, piece, eight);
    let after = f.load(NEXT, after_at);
    f.store(slot, after);
    let given = f.binary(Binary::Add, piece, header);
    let capacity = f.binary(Binary::Sub, size, header);
    f.ret(vec![given, capacity]);
    // The chunk being carved gives the piece when it has the room, and a new
    // chunk is asked of the system when it has not, with room for the piece.
    f.at(carve);
    let (class, size) = (k[0], k[1]);
    let left_at = f.binary(Binary::Add, pool, eight);
    let left = f.load(LEFT, left_at);
    let lacks = f.compare(Compare::LessU, left, size);
    f.switch(
        lacks,
        vec![(have, vec![class, size]), (refill, vec![class, size])],
    );
    f.at(refill);
    let (class, size) = (i[0], i[1]);
    let chunk_size = runtime::int(&mut f, CHUNK);
    let big = f.compare(Compare::LessU, chunk_size, size);
    let ask = f.choose(big, size, chunk_size);
    let chunk = f.allocate(ask);
    let left_at = f.binary(Binary::Add, pool, eight);
    f.store(pool, chunk);
    f.store(left_at, ask);
    f.jump(have, vec![class, size]);
    f.at(have);
    let (class, size) = (h[0], h[1]);
    let left_at = f.binary(Binary::Add, pool, eight);
    let piece = f.load(NEXT, pool);
    let left = f.load(LEFT, left_at);
    let past = f.binary(Binary::Add, piece, size);
    let rest = f.binary(Binary::Sub, left, size);
    f.store(pool, past);
    f.store(left_at, rest);
    f.store(piece, class);
    let given = f.binary(Binary::Add, piece, header);
    let capacity = f.binary(Binary::Sub, size, header);
    f.ret(vec![given, capacity]);
    // A request no size class holds (> 2 MB) is requested directly from the
    // system as a run of its own, and returned directly via `Deallocate`.
    f.at(large);
    let piece = f.allocate(total);
    let marker = runtime::int(&mut f, CLASSES);
    f.store(piece, marker);
    let size_at = f.binary(Binary::Add, piece, eight);
    f.store(size_at, total);
    let given = f.binary(Binary::Add, piece, header);
    f.ret(vec![given, bytes]);
    f.finish(&[NEXT, LEFT])
}

/// The function that takes a pool and an address that `take` gave, and puts the
/// piece it is in among the free pieces of its class, so that the next request
/// of the class is given it. A block larger than the largest size class is
/// returned directly to the system via `Deallocate`.
pub fn give() -> Function {
    give_with(false)
}

/// Like `give`, but fills every payload byte of a freed block with `0xDE`
/// before returning it to the freelist or the system, so any use-after-free
/// reads poisoned bytes.
pub fn give_poisoned() -> Function {
    give_with(true)
}

fn give_with(poison: bool) -> Function {
    let mut f = Builder::new();
    let p = f.params(&[NEXT, NEXT]);
    let (pool, given) = (p[0], p[1]);
    let (keep, _) = f.block(&[]);
    let (large, _) = f.block(&[]);
    let zero = runtime::int(&mut f, 0);
    let eight = runtime::int(&mut f, 8);
    let header = runtime::int(&mut f, HEADER);
    let back = f.binary(Binary::Sub, zero, header);
    let piece = f.binary(Binary::Add, given, back);
    let class = f.load(LEFT, piece);
    let marker = runtime::int(&mut f, CLASSES);
    let is_large = f.compare(Compare::Equal, class, marker);
    f.switch(is_large, vec![(keep, vec![]), (large, vec![])]);
    f.at(keep);
    if poison {
        let first = runtime::int(&mut f, FIRST);
        let size = f.binary(Binary::ShiftLeft, first, class);
        let payload = f.binary(Binary::Sub, size, header);
        poison_bytes(&mut f, given, payload);
    }
    let sixteen = runtime::int(&mut f, 16);
    let three = runtime::int(&mut f, 3);
    let by = f.binary(Binary::ShiftLeft, class, three);
    let skip = f.binary(Binary::Add, by, sixteen);
    let slot = f.binary(Binary::Add, pool, skip);
    let head = f.load(NEXT, slot);
    let next_at = f.binary(Binary::Add, piece, eight);
    f.store(next_at, head);
    f.store(slot, piece);
    f.ret(Vec::new());
    // An oversized run goes directly back to the system.
    f.at(large);
    let size_at = f.binary(Binary::Add, piece, eight);
    let size = f.load(LEFT, size_at);
    if poison {
        let payload = f.binary(Binary::Sub, size, header);
        poison_bytes(&mut f, given, payload);
    }
    f.deallocate(piece, size);
    f.ret(Vec::new());
    f.finish(&[])
}

/// Fills `count` bytes starting at `start` with `0xDE`, 8 bytes at a time and
/// then any remaining tail bytes one at a time.
fn poison_bytes(f: &mut Builder, start: super::Value, count: super::Value) {
    let zero = runtime::int(f, 0);
    let one = runtime::int(f, 1);
    let eight = runtime::int(f, 8);
    let word_fill = runtime::int(f, 0xDEDE_DEDE_DEDE_DEDE);
    let byte_fill = f.int(Bits::B8, 0xDE);
    let mask = runtime::int(f, !7);
    let wide = f.binary(Binary::And, count, mask);
    let (word_head, wh) = f.block(&[LEFT]);
    let (word_body, _) = f.block(&[]);
    let (byte_head, bh) = f.block(&[LEFT]);
    let (byte_body, _) = f.block(&[]);
    let (done, _) = f.block(&[]);
    f.jump(word_head, vec![zero]);
    f.at(word_head);
    let i = wh[0];
    let more_w = f.compare(Compare::LessU, i, wide);
    f.switch(more_w, vec![(byte_head, vec![i]), (word_body, vec![])]);
    f.at(word_body);
    let at = f.binary(Binary::Add, start, i);
    f.store(at, word_fill);
    let next = f.binary(Binary::Add, i, eight);
    f.jump(word_head, vec![next]);
    f.at(byte_head);
    let j = bh[0];
    let more_b = f.compare(Compare::LessU, j, count);
    f.switch(more_b, vec![(done, vec![]), (byte_body, vec![])]);
    f.at(byte_body);
    let at = f.binary(Binary::Add, start, j);
    f.store(at, byte_fill);
    let next = f.binary(Binary::Add, j, one);
    f.jump(byte_head, vec![next]);
    f.at(done);
}
