//! `std.sha2`: `sha256` gives the 32 bytes that FIPS 180-4 gives for any bytes,
//! `hmac_sha256` signs bytes with a `Secret` key per RFC 2104 / RFC 4231, and
//! both ask for no memory and carry no effect.

use std::collections::HashSet;

use smith::scalar::{self, End, Op, Program, System, Value, passes};
use smith::target::Target;
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Kind, Machine};
use crate::numbers::with_header;
use crate::sha256;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "sha256_gives_the_digests_of_fips_180_4_for_its_messages",
        sha256_gives_the_digests_of_fips_180_4_for_its_messages,
    ),
    (
        "sha256_gives_what_a_reference_gives_for_the_lengths_around_a_block",
        sha256_gives_what_a_reference_gives_for_the_lengths_around_a_block,
    ),
    (
        "sha256_gives_what_a_reference_gives_for_any_bytes",
        sha256_gives_what_a_reference_gives_for_any_bytes,
    ),
    (
        "sha256_carries_no_effect_and_its_program_never_calls_the_allocator",
        sha256_carries_no_effect_and_its_program_never_calls_the_allocator,
    ),
    (
        "hmac_sha256_passes_the_seven_rfc_4231_test_cases",
        hmac_sha256_passes_the_seven_rfc_4231_test_cases,
    ),
    (
        "hmac_sha256_matches_reference_across_key_and_message_sizes",
        hmac_sha256_matches_reference_across_key_and_message_sizes,
    ),
    (
        "hmac_sha256_has_no_secret_dependent_branches_or_memory_addresses",
        hmac_sha256_has_no_secret_dependent_branches_or_memory_addresses,
    ),
    (
        "hmac_sha256_carries_no_effect_and_its_program_never_calls_the_allocator",
        hmac_sha256_carries_no_effect_and_its_program_never_calls_the_allocator,
    ),
];

/// The lengths where the padding of a message changes: those that leave room
/// for the length in the last block, and those that do not.
const BOUNDARIES: [usize; 5] = [55, 56, 63, 64, 65];

pub const MACHINE: &[Test] = &[(
    "every_executable_gives_the_digests_the_reference_gives",
    every_executable_gives_the_digests_the_reference_gives,
)];

/// The bytes the program hashes, written out as a `Slice`, and what it prints:
/// each byte of the digest, a line each.
fn hashing(bytes: &[u8]) -> String {
    let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
    let bytes = if bytes.is_empty() {
        "\"\".bytes".to_string()
    } else {
        format!("[{}]", items.join(", "))
    };
    with_header(format!(
        "use std.sha2 (sha256)\n\nfn main() <Console, Alloc> {{\n  bytes: Slice[Byte] = {bytes}\n  digest = sha256(bytes)\n  loop x in digest {{ print(\"{{x}}\") }}\n}}\n"
    ))
}

fn digest_of(bytes: &[u8]) -> Vec<u8> {
    let source = hashing(bytes);
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect()
}

/// The digest of each message, from one program that hashes all of them, as
/// `hashing_all` writes it, which is lowered and run once.
fn digests_of(messages: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let (source, _) = hashing_all(messages);
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    let bytes: Vec<u8> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect();
    assert_eq!(bytes.len(), 32 * messages.len(), "for\n{source}");
    bytes.chunks(32).map(<[u8]>::to_vec).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Pure-Rust reference HMAC-SHA-256 (RFC 2104) built directly on `crate::sha256`.
fn reference_hmac_sha256(key: &[u8], data: &[u8]) -> String {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = unhex(&sha256::hex(key));
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for &b in &key_block {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = unhex(&sha256::hex(&inner));

    let mut outer = Vec::with_capacity(96);
    for &b in &key_block {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    sha256::hex(&outer)
}

fn byte_slice_literal(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "\"\".bytes".to_string()
    } else {
        let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(", "))
    }
}

/// Runs `hmac_sha256` on every `(key, message)` pair in one compiled program
/// and returns each 32-byte signature as lowercase hex.
fn hmac_digests_of(cases: &[(Vec<u8>, Vec<u8>)]) -> Vec<String> {
    let mut body = String::new();
    for (k, (key, msg)) in cases.iter().enumerate() {
        let key_lit = byte_slice_literal(key);
        let msg_lit = byte_slice_literal(msg);
        body += &format!(
            "  k{k}: Slice[Byte] = {key_lit}\n\
             \x20 m{k}: Slice[Byte] = {msg_lit}\n\
             \x20 d{k} = hmac_sha256(secret(k{k}), m{k})\n\
             \x20 loop i in 0..32 {{ print(\"{{reveal(d{k}[i])}}\") }}\n"
        );
    }
    let source = with_header(format!(
        "use std.secret (reveal, secret)\nuse std.sha2 (hmac_sha256)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
    ));
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    let bytes: Vec<u8> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.parse().unwrap())
        .collect();
    assert_eq!(bytes.len(), 32 * cases.len(), "for\n{source}");
    bytes.chunks(32).map(hex).collect()
}

/// The empty message, `abc`, and the two messages of FIPS 180-4 that fill one
/// block and two.
fn sha256_gives_the_digests_of_fips_180_4_for_its_messages() {
    let messages = [
        (
            "",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ),
    ];
    let digests = digests_of(&messages.iter().map(|(m, _)| m.as_bytes().to_vec()).collect::<Vec<_>>());
    for ((message, digest), got) in messages.iter().zip(&digests) {
        assert_eq!(hex(got), *digest, "for {message:?}");
    }
}

/// The lengths around a block, which are where the padding changes, give what
/// the reference gives.
fn sha256_gives_what_a_reference_gives_for_the_lengths_around_a_block() {
    let messages: Vec<Vec<u8>> = BOUNDARIES
        .iter()
        .map(|&length| (0..length).map(|i| (i * 7 + 3) as u8).collect())
        .collect();
    for (bytes, got) in messages.iter().zip(digests_of(&messages)) {
        assert_eq!(hex(&got), sha256::hex(bytes), "for {} bytes", bytes.len());
    }
}

/// Any bytes of up to a thousand give what the reference gives.
fn sha256_gives_what_a_reference_gives_for_any_bytes() {
    generate::check(
        4201,
        2,
        |g: &mut Gen| {
            let length = g.below(1000);
            (0..length).map(|_| g.below(256) as u8).collect::<Vec<u8>>()
        },
        |bytes| {
            assert_eq!(hex(&digest_of(bytes)), sha256::hex(bytes), "for {} bytes", bytes.len());
        },
    );
}

/// The program that prints the digest of each message, a byte a line, and what it
/// prints, worked out by the reference.
fn hashing_all(messages: &[Vec<u8>]) -> (String, Vec<u8>) {
    let mut body = String::new();
    let mut said = String::new();
    for (k, bytes) in messages.iter().enumerate() {
        let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
        let written = if bytes.is_empty() {
            "\"\".bytes".to_string()
        } else {
            format!("[{}]", items.join(", "))
        };
        body += &format!(
            "  m{k}: Slice[Byte] = {written}\n  d{k} = sha256(m{k})\n  loop x in d{k} {{ print(\"{{x}}\") }}\n"
        );
        let reference = sha256::hex(bytes);
        for at in (0..64).step_by(2) {
            said += &format!("{}\n", u8::from_str_radix(&reference[at..at + 2], 16).unwrap());
        }
    }
    let source = with_header(format!(
        "use std.sha2 (sha256)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
    ));
    (source, said.into_bytes())
}

/// Every executable that this machine runs gives the digests that the
/// reference gives, for the lengths around a block, the longest of them a few
/// thousand bytes, and for every length from 0 to 130.
fn every_executable_gives_the_digests_the_reference_gives() {
    let mut messages: Vec<Vec<u8>> = (0..=130)
        .map(|length| (0..length).map(|i| (i * 7 + 3) as u8).collect())
        .collect();
    for length in [1000, 2999, 3000, 4097] {
        messages.push((0..length).map(|i| (i * 31 + i / 7) as u8).collect());
    }
    let (source, said) = hashing_all(&messages);
    let said = scalar::Outcome {
        status: 0,
        stdout: said,
    };
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &said);
    }
}

/// `sha256` is a function with no effect, so a function that calls it and
/// declares none compiles, and the program that holds it never asks the system
/// for memory.
fn sha256_carries_no_effect_and_its_program_never_calls_the_allocator() {
    let source = with_header(
        "use std.sha2 (sha256)\n\nfn pure(bytes: Slice[Byte]) -> [32]Byte { sha256(bytes) }\n\nfn main() <Console> {\n  bytes: Slice[Byte] = [1, 2, 3]\n  d = pure(bytes)\n  print(\"done\")\n}\n".to_string(),
    );
    assert!(check(source.as_bytes()).is_ok(), "for\n{source}");
    let program = lower(source.as_bytes()).unwrap();
    let allocates = program.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::System { call: System::Allocate, .. }))
    });
    assert!(!allocates, "for\n{source}");
}

/// All seven official test cases of RFC 4231 for HMAC-SHA-256, including
/// test cases 6 and 7 whose keys are 131 bytes (longer than a 64-byte block).
fn hmac_sha256_passes_the_seven_rfc_4231_test_cases() {
    let vectors: Vec<(Vec<u8>, Vec<u8>, &str, bool)> = vec![
        // Test Case 1
        (
            vec![0x0b; 20],
            b"Hi There".to_vec(),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            false,
        ),
        // Test Case 2
        (
            b"Jefe".to_vec(),
            b"what do ya want for nothing?".to_vec(),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            false,
        ),
        // Test Case 3
        (
            vec![0xaa; 20],
            vec![0xdd; 50],
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            false,
        ),
        // Test Case 4
        (
            (1u8..=25).collect(),
            vec![0xcd; 50],
            "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            false,
        ),
        // Test Case 5 (RFC 4231 specifies the 128-bit truncated prefix; full
        // 256-bit digest is also checked against the reference below)
        (
            vec![0x0c; 20],
            b"Test With Truncation".to_vec(),
            "a3b6167473100ee06e0c796c2955552b",
            true,
        ),
        // Test Case 6 (131-byte key > 64-byte block)
        (
            vec![0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            false,
        ),
        // Test Case 7 (131-byte key > 64-byte block and 152-byte message > block)
        (
            vec![0xaa; 131],
            b"This is a test using a larger than block-size key and a larger than block-size data. The key needs to be hashed before being used by the HMAC algorithm.".to_vec(),
            "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2",
            false,
        ),
    ];

    let pairs: Vec<(Vec<u8>, Vec<u8>)> = vectors
        .iter()
        .map(|(k, m, _, _)| (k.clone(), m.clone()))
        .collect();
    let got = hmac_digests_of(&pairs);

    for (idx, ((key, msg, expected, is_prefix), digest)) in vectors.iter().zip(&got).enumerate() {
        let ref_hex = reference_hmac_sha256(key, msg);
        assert_eq!(
            digest, &ref_hex,
            "RFC 4231 test case {} disagreed with reference",
            idx + 1
        );
        if *is_prefix {
            assert!(
                digest.starts_with(expected),
                "RFC 4231 test case {} expected prefix {expected}, got {digest}",
                idx + 1
            );
        } else {
            assert_eq!(
                digest, expected,
                "RFC 4231 test case {} mismatch",
                idx + 1
            );
        }
    }
}

/// `hmac_sha256` matches the pure-Rust reference across key-size boundaries
/// (0, 1, 16, 32, 63, 64, 65, 131 bytes), message-size boundaries (0, 1, 55,
/// 56, 63, 64, 128, 200 bytes), and randomized `(key, message)` pairs.
fn hmac_sha256_matches_reference_across_key_and_message_sizes() {
    let key_sizes = [0usize, 1, 16, 32, 63, 64, 65, 131];
    let msg_sizes = [0usize, 1, 55, 56, 63, 64, 128, 200];
    let mut boundary_cases = Vec::new();
    for (i, &ks) in key_sizes.iter().enumerate() {
        let ms = msg_sizes[i];
        let key: Vec<u8> = (0..ks).map(|j| ((j * 13 + i * 5 + 1) & 0xff) as u8).collect();
        let msg: Vec<u8> = (0..ms).map(|j| ((j * 29 + i * 7 + 3) & 0xff) as u8).collect();
        boundary_cases.push((key, msg));
    }
    let got = hmac_digests_of(&boundary_cases);
    for ((key, msg), digest) in boundary_cases.iter().zip(&got) {
        assert_eq!(
            digest,
            &reference_hmac_sha256(key, msg),
            "boundary mismatch for key={} bytes, msg={} bytes",
            key.len(),
            msg.len()
        );
    }

    generate::check(
        4231,
        2,
        |g: &mut Gen| {
            let ks = key_sizes[g.below(key_sizes.len())];
            let ms = msg_sizes[g.below(msg_sizes.len())];
            let key: Vec<u8> = (0..ks).map(|_| g.below(256) as u8).collect();
            let msg: Vec<u8> = (0..ms).map(|_| g.below(256) as u8).collect();
            (key, msg)
        },
        |(key, msg)| {
            let got = hmac_digests_of(&[(key.clone(), msg.clone())]);
            assert_eq!(
                got[0],
                reference_hmac_sha256(key, msg),
                "random mismatch for key={} bytes, msg={} bytes",
                key.len(),
                msg.len()
            );
        },
    );
}

/// Checks via forward dataflow over the optimized scalar IR that no `End::Switch`
/// condition and no `Op::Load`/`Op::Store` address depends on any `secret: true`
/// instruction.
fn assert_no_secret_dependent_branches_or_addresses(label: &str, program: &Program) {
    let mut secret_ops = 0usize;
    let mut tainted_funcs: HashSet<usize> = HashSet::new();

    // Fixed point across functions: mark values derived from any `secret: true` op.
    for _ in 0..=program.functions.len() {
        let mut changed = false;
        for (fi, func) in program.functions.iter().enumerate() {
            let mut tainted: HashSet<Value> = HashSet::new();
            let mut tainted_frames: HashSet<Value> = HashSet::new();
            let mut func_changed = true;
            while func_changed {
                func_changed = false;
                for block in &func.blocks {
                    for insn in &block.instructions {
                        let is_tainted = insn.op.is_secret()
                            || match &insn.op {
                                Op::Binary { a, b, .. } | Op::Compare { a, b, .. } => {
                                    tainted.contains(a) || tainted.contains(b)
                                }
                                Op::Widen { value, .. } | Op::Narrow(value) => {
                                    tainted.contains(value)
                                }
                                Op::Choose {
                                    on,
                                    then,
                                    otherwise,
                                    ..
                                } => {
                                    tainted.contains(on)
                                        || tainted.contains(then)
                                        || tainted.contains(otherwise)
                                }
                                Op::Call { function, args } => {
                                    tainted_funcs.contains(function)
                                        || args.iter().any(|a| tainted.contains(a))
                                }
                                Op::Load { address, .. } => {
                                    assert!(
                                        !tainted.contains(address),
                                        "`{label}`: Op::Load address depends on a secret value in fn {fi}"
                                    );
                                    tainted_frames.contains(address)
                                }
                                Op::Store { address, value, .. } => {
                                    assert!(
                                        !tainted.contains(address),
                                        "`{label}`: Op::Store address depends on a secret value in fn {fi}"
                                    );
                                    if tainted.contains(value) && tainted_frames.insert(*address) {
                                        func_changed = true;
                                    }
                                    false
                                }
                                _ => false,
                            };
                        if is_tainted {
                            for &r in &insn.results {
                                if tainted.insert(r) {
                                    func_changed = true;
                                }
                            }
                        }
                    }
                    match &block.end {
                        End::Switch { on, jumps } => {
                            assert!(
                                !tainted.contains(on),
                                "`{label}`: End::Switch condition depends on a secret value in fn {fi}"
                            );
                            for jump in jumps {
                                for (arg, param) in
                                    jump.args.iter().zip(&func.blocks[jump.block].params)
                                {
                                    if tainted.contains(arg) && tainted.insert(*param) {
                                        func_changed = true;
                                    }
                                }
                            }
                        }
                        End::Jump(jump) => {
                            for (arg, param) in jump.args.iter().zip(&func.blocks[jump.block].params) {
                                if tainted.contains(arg) && tainted.insert(*param) {
                                    func_changed = true;
                                }
                            }
                        }
                        End::Return(vals) => {
                            if vals.iter().any(|v| tainted.contains(v)) && tainted_funcs.insert(fi)
                            {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    for func in &program.functions {
        for block in &func.blocks {
            for insn in &block.instructions {
                if insn.op.is_secret() {
                    secret_ops += 1;
                }
            }
        }
    }
    assert!(
        secret_ops > 0,
        "`{label}` lost its secret IR instructions during optimization"
    );
}

/// No jump and no memory address in the compiled `hmac_sha256` executable
/// depends on the key or signature across key sizes shorter than, equal to,
/// and longer than a 64-byte block, on both x86-64 and arm64.
fn hmac_sha256_has_no_secret_dependent_branches_or_memory_addresses() {
    let key_sizes = [0usize, 16, 64, 131];
    let msg_lit = byte_slice_literal(b"constant-time hmac message");

    for &ks in &key_sizes {
        let mut branch_counts_per_target: Option<Vec<(Target, usize)>> = None;
        for (variant, fill) in [(0u8, 0x00u8), (1u8, 0xaau8)] {
            if ks == 0 && variant == 1 {
                continue;
            }
            let key: Vec<u8> = (0..ks).map(|i| fill ^ (i as u8)).collect();
            let key_lit = byte_slice_literal(&key);
            let source = format!(
                "use std.bits (bit_or, bit_xor)\n\
                 use std.console (Console)\n\
                 use std.secret (Secret, is_zero, reveal, secret)\n\
                 use std.sha2 (hmac_sha256)\n\
                 struct Code {{ v: Byte }}\n\
                 impl Exit[Code] {{\n\
                   fn exit(value: Code) -> u8 <Console, Alloc> {{ value.v }}\n\
                 }}\n\
                 fn check_tag(key: Secret[Slice[Byte]], msg: Slice[Byte], expected: Secret[[32]Byte]) -> Byte {{\n\
                   tag = hmac_sha256(key, msg)\n\
                   mut diff: Secret[Byte] = secret(0)\n\
                   loop i in 0..32 {{ diff = bit_or(diff, bit_xor(tag[i], expected[i])) }}\n\
                   reveal(diff)\n\
                 }}\n\
                 fn main() -> Code {{\n\
                   k: Slice[Byte] = {key_lit}\n\
                   m: Slice[Byte] = {msg_lit}\n\
                   z: [32]Byte = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]\n\
                   Code(v: check_tag(secret(k), m, secret(z)))\n\
                 }}\n"
            );
            let label = format!("hmac_sha256 key_size={ks} variant={variant}");
            let program = passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
                panic!("failed to compile `{label}`:\n{e:#?}\n\n{source}")
            }));
            assert_no_secret_dependent_branches_or_addresses(&label, &program);

            let mut current_counts = Vec::new();
            for &target in Target::ALL {
                let (elf, parts) = target.emit_parts(&program);
                let Some((machine, insns)) = machine_code::instructions(&elf) else {
                    continue;
                };
                assert!(matches!(machine, Machine::X86_64 | Machine::Arm64));
                // Restrict instruction inspection to the emitted code region,
                // excluding trailing static data (e.g. literal key bytes) that
                // arm64 fixed-width decoding would otherwise scan as words.
                let entry = u64::from_le_bytes(elf[0x18..0x20].try_into().unwrap());
                let headers = u64::from_le_bytes(elf[0x20..0x28].try_into().unwrap()) as usize;
                let seg_offset =
                    u64::from_le_bytes(elf[headers + 8..headers + 16].try_into().unwrap());
                let seg_vaddr =
                    u64::from_le_bytes(elf[headers + 16..headers + 24].try_into().unwrap());
                let code_end = parts
                    .iter()
                    .map(|p| (p.address + p.size - seg_vaddr + seg_offset) as usize)
                    .max()
                    .unwrap_or((entry - seg_vaddr + seg_offset) as usize);
                let code_insns: Vec<_> = insns.into_iter().filter(|i| i.at < code_end).collect();
                assert!(
                    !code_insns.is_empty(),
                    "`{label}` on {target:?} produced no decoded code instructions"
                );
                let indirects = code_insns
                    .iter()
                    .filter(|i| matches!(i.kind, Kind::Indirect))
                    .count();
                assert_eq!(
                    indirects, 0,
                    "`{label}` on {target:?} emitted an indirect jump"
                );
                let branches = code_insns
                    .iter()
                    .filter(|i| matches!(i.kind, Kind::Branch(_)))
                    .count();
                current_counts.push((target, branches));
            }
            assert!(
                current_counts.len() >= 2,
                "expected both x86-64 and arm64 ELF targets in Target::ALL"
            );
            if let Some(ref prev) = branch_counts_per_target {
                assert_eq!(
                    &current_counts, prev,
                    "`{label}` branch count varied with key bytes"
                );
            } else {
                branch_counts_per_target = Some(current_counts);
            }
        }
    }
}

/// `hmac_sha256` asks for no memory and carries no effect, and its `Secret`
/// result cannot be compared with `==` or indexed by a `Secret`.
fn hmac_sha256_carries_no_effect_and_its_program_never_calls_the_allocator() {
    let source = with_header(
        "use std.secret (Secret, secret)\n\
         use std.sha2 (hmac_sha256)\n\n\
         fn pure(key: Secret[Slice[Byte]], bytes: Slice[Byte]) -> Secret[[32]Byte] {\n\
           hmac_sha256(key, bytes)\n\
         }\n\n\
         fn main() <Console> {\n\
           key: Slice[Byte] = [1, 2, 3, 4]\n\
           bytes: Slice[Byte] = [5, 6, 7]\n\
           _ = pure(secret(key), bytes)\n\
           print(\"done\")\n\
         }\n"
        .to_string(),
    );
    assert!(check(source.as_bytes()).is_ok(), "for\n{source}");
    let program = lower(source.as_bytes()).unwrap();
    let allocates = program.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::System { call: System::Allocate, .. }))
    });
    assert!(!allocates, "for\n{source}");

    // Signature is a `Secret`, so `==` is refused.
    let bad_eq = "use std.secret (Secret, secret)\n\
                  use std.sha2 (hmac_sha256)\n\
                  fn f(k: Secret[Slice[Byte]], m: Slice[Byte]) -> bool {\n\
                    hmac_sha256(k, m) == hmac_sha256(k, m)\n\
                  }\n\
                  fn main() {\n\
                    k: Slice[Byte] = [1]\n\
                    m: Slice[Byte] = [2]\n\
                    _ = f(secret(k), m)\n\
                  }\n";
    assert!(
        check(bad_eq.as_bytes()).is_err(),
        "expected `hmac_sha256` `==` comparison to be refused"
    );

    // Indexing `Secret[Slice[Byte]]` by a `Secret` index is refused.
    let bad_index = "use std.secret (Secret, secret)\n\
                     fn f(k: Secret[Slice[Byte]], i: Secret[Byte]) -> Secret[Byte] { k[i] }\n\
                     fn main() {\n\
                       k: Slice[Byte] = [1, 2]\n\
                       _ = f(secret(k), secret(0))\n\
                     }\n";
    assert!(
        check(bad_index.as_bytes()).is_err(),
        "expected indexing `Secret[Slice[Byte]]` by a `Secret` to be refused"
    );
}
