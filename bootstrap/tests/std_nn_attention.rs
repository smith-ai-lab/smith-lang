//! Tests for `std.nn.attention`: rotary positional embeddings (`rope`),
//! scaled dot-product attention (`sdpa`), and multi-head / grouped-query
//! self-attention (`Attention`, `attention_init`, `apply`) — covering exact
//! reference math (`1e-5`), L2 norm preservation, exact causal invariance,
//! `std.autodiff.grad` vs central finite differences (`1e-3`), `with device(gpu)`
//! execution, `std.safetensors` round-trip, and compile-time shape rejection.

use smith::lower;
use smith::scalar::{self, Outcome};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "nn_attention_rope_exact_and_norm_preserving",
        nn_attention_rope_exact_and_norm_preserving,
    ),
    (
        "nn_attention_sdpa_exact_and_causal_invariance",
        nn_attention_sdpa_exact_and_causal_invariance,
    ),
    (
        "nn_attention_mha_and_gqa_reference_and_safetensors",
        nn_attention_mha_and_gqa_reference_and_safetensors,
    ),
    (
        "nn_attention_autodiff_grad_rope_and_sdpa",
        nn_attention_autodiff_grad_rope_and_sdpa,
    ),
    (
        "nn_attention_autodiff_grad_apply_mha",
        nn_attention_autodiff_grad_apply_mha,
    ),
    (
        "nn_attention_autodiff_grad_apply_gqa",
        nn_attention_autodiff_grad_apply_gqa,
    ),
    (
        "nn_attention_gpu_device_scope",
        nn_attention_gpu_device_scope,
    ),
    (
        "nn_attention_rejects_invalid_shapes",
        nn_attention_rejects_invalid_shapes,
    ),
];

fn eval_output(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|errs| {
        panic!(
            "expected program to compile, got errors:\n{}\n--- source ---\n{}",
            errs.iter()
                .map(|e| format!("{}:{}: {}", e.pos.line, e.pos.col, e.message))
                .collect::<Vec<_>>()
                .join("\n"),
            source
        )
    });
    let Outcome { stdout, status } = scalar::run(&program);
    assert_eq!(status, 0, "expected exit status 0");
    String::from_utf8(stdout).expect("utf8 output")
}

fn parse_floats(output: &str) -> Vec<f64> {
    output
        .lines()
        .map(|l| {
            l.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("expected float line, got `{l}`: {e}"))
        })
        .collect()
}

fn assert_close(actual: f64, expected: f64, tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol,
        "{label}: actual={actual}, expected={expected}, diff={diff} > tol={tol}"
    );
}

fn ref_rope_vec(v: &[f64], pos: usize, base: f64) -> Vec<f64> {
    let dh = v.len();
    let mut out = vec![0.0; dh];
    for k in 0..(dh / 2) {
        let theta = (pos as f64) / base.powf((2 * k) as f64 / (dh as f64));
        let cs = theta.cos();
        let sn = theta.sin();
        out[2 * k] = v[2 * k] * cs - v[2 * k + 1] * sn;
        out[2 * k + 1] = v[2 * k] * sn + v[2 * k + 1] * cs;
    }
    out
}

fn ref_sdpa(q: &[Vec<f64>], k: &[Vec<f64>], v: &[Vec<f64>], causal: bool) -> Vec<Vec<f64>> {
    let tq = q.len();
    let tk = k.len();
    let dh = q[0].len();
    let dv = v[0].len();
    let scale = 1.0 / (dh as f64).sqrt();
    let mut out = vec![vec![0.0; dv]; tq];
    for i in 0..tq {
        let mut scores = vec![f64::NEG_INFINITY; tk];
        let mut top = f64::NEG_INFINITY;
        for j in 0..tk {
            if causal && j > i {
                continue;
            }
            let dot: f64 = q[i].iter().zip(&k[j]).map(|(a, b)| a * b).sum();
            let s = dot * scale;
            scores[j] = s;
            if s > top {
                top = s;
            }
        }
        let mut exps = vec![0.0; tk];
        let mut z = 0.0;
        for j in 0..tk {
            if causal && j > i {
                exps[j] = 0.0;
            } else {
                exps[j] = (scores[j] - top).exp();
                z += exps[j];
            }
        }
        for d in 0..dv {
            let mut acc = 0.0;
            for j in 0..tk {
                acc += (exps[j] / z) * v[j][d];
            }
            out[i][d] = acc;
        }
    }
    out
}

fn ref_linear_rows(w: &[Vec<f64>], b: &[f64], x: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let t = x.len();
    let o = w.len();
    let mut out = vec![vec![0.0; o]; t];
    for ti in 0..t {
        for r in 0..o {
            let dot: f64 = w[r].iter().zip(&x[ti]).map(|(a, b)| a * b).sum();
            out[ti][r] = dot + b[r];
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn ref_attention(
    wq_w: &[Vec<f64>],
    wq_b: &[f64],
    wk_w: &[Vec<f64>],
    wk_b: &[f64],
    wv_w: &[Vec<f64>],
    wv_b: &[f64],
    wo_w: &[Vec<f64>],
    wo_b: &[f64],
    x: &[Vec<f64>],
    h: usize,
    kvh: usize,
    causal: bool,
    rope_base: f64,
) -> Vec<Vec<f64>> {
    let t = x.len();
    let d = x[0].len();
    let dh = d / h;
    let group = h / kvh;

    let q_flat = ref_linear_rows(wq_w, wq_b, x);
    let k_flat = ref_linear_rows(wk_w, wk_b, x);
    let v_flat = ref_linear_rows(wv_w, wv_b, x);

    let mut q_heads = vec![vec![vec![0.0; dh]; t]; h];
    let mut k_heads = vec![vec![vec![0.0; dh]; t]; kvh];
    let mut v_heads = vec![vec![vec![0.0; dh]; t]; kvh];

    for ti in 0..t {
        for hi in 0..h {
            let slice = &q_flat[ti][hi * dh..(hi + 1) * dh];
            q_heads[hi][ti] = if dh.is_multiple_of(2) {
                ref_rope_vec(slice, ti, rope_base)
            } else {
                slice.to_vec()
            };
        }
        for hi in 0..kvh {
            let kslice = &k_flat[ti][hi * dh..(hi + 1) * dh];
            k_heads[hi][ti] = if dh.is_multiple_of(2) {
                ref_rope_vec(kslice, ti, rope_base)
            } else {
                kslice.to_vec()
            };
            v_heads[hi][ti] = v_flat[ti][hi * dh..(hi + 1) * dh].to_vec();
        }
    }

    let mut concat = vec![vec![0.0; d]; t];
    for hi in 0..h {
        let kv_hi = hi / group;
        let head_out = ref_sdpa(&q_heads[hi], &k_heads[kv_hi], &v_heads[kv_hi], causal);
        for ti in 0..t {
            for ci in 0..dh {
                concat[ti][hi * dh + ci] = head_out[ti][ci];
            }
        }
    }

    ref_linear_rows(wo_w, wo_b, &concat)
}

fn nn_attention_rope_exact_and_norm_preserving() {
    let source = r#"use std.console (Console, print)
use std.nn.attention

fn main() <Console, Alloc> {
  x2: [3, 4]f32 = [
    [1.0, -2.0, 0.5, 1.5],
    [-0.75, 1.25, 2.0, -0.5],
    [0.3, 0.9, -1.1, 0.7],
  ]
  y2 = attention.rope(x2)
  loop t in 0..3 {
    loop c in 0..4 {
      print("{y2[t, c]}")
    }
  }

  x3: [2, 2, 4]f32 = [
    [
      [1.0, 0.5, -0.5, 2.0],
      [-1.0, 1.5, 0.25, -0.75],
    ],
    [
      [0.4, -0.8, 1.2, 0.6],
      [2.0, -1.0, 0.5, 0.5],
    ],
  ]
  y3 = attention.rope(x3, 500.0)
  loop t in 0..2 {
    loop h in 0..2 {
      loop c in 0..4 {
        print("{y3[t, h, c]}")
      }
    }
  }
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 12 + 16);

    let x2 = [
        [1.0, -2.0, 0.5, 1.5],
        [-0.75, 1.25, 2.0, -0.5],
        [0.3, 0.9, -1.1, 0.7],
    ];
    for (t, row) in x2.iter().enumerate() {
        let expected = ref_rope_vec(row, t, 10000.0);
        let in_norm: f64 = row.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut out_sq = 0.0;
        for c in 0..4 {
            let actual = vals[t * 4 + c];
            assert_close(actual, expected[c], 1e-5, &format!("rope2d[{t},{c}]"));
            out_sq += actual * actual;
        }
        assert_close(out_sq.sqrt(), in_norm, 1e-5, &format!("rope2d norm t={t}"));
    }

    let x3 = [
        [[1.0, 0.5, -0.5, 2.0], [-1.0, 1.5, 0.25, -0.75]],
        [[0.4, -0.8, 1.2, 0.6], [2.0, -1.0, 0.5, 0.5]],
    ];
    let mut idx = 12;
    for (t, heads) in x3.iter().enumerate() {
        for (h, row) in heads.iter().enumerate() {
            let expected = ref_rope_vec(row, t, 500.0);
            let in_norm: f64 = row.iter().map(|v| v * v).sum::<f64>().sqrt();
            let mut out_sq = 0.0;
            for (c, &exp_val) in expected.iter().enumerate() {
                let actual = vals[idx];
                idx += 1;
                assert_close(actual, exp_val, 1e-5, &format!("rope3d[{t},{h},{c}]"));
                out_sq += actual * actual;
            }
            assert_close(
                out_sq.sqrt(),
                in_norm,
                1e-5,
                &format!("rope3d norm t={t} h={h}"),
            );
        }
    }
}

fn nn_attention_sdpa_exact_and_causal_invariance() {
    let source = r#"use std.console (Console, print)
use std.nn.attention

fn main() <Console, Alloc> {
  q: [3, 2]f32 = [
    [1.0, -0.5],
    [0.25, 0.75],
    [-0.5, 1.0],
  ]
  k: [3, 2]f32 = [
    [0.5, 1.0],
    [-1.0, 0.25],
    [0.75, -0.5],
  ]
  v: [3, 3]f32 = [
    [1.0, 2.0, -1.0],
    [0.5, -0.5, 1.5],
    [-2.0, 0.25, 0.75],
  ]

  // Bidirectional SDPA
  y_bi = attention.sdpa(q, k, v)
  loop i in 0..3 {
    loop d in 0..3 {
      print("{y_bi[i, d]}")
    }
  }

  // Causal SDPA
  y_c1 = attention.sdpa(q, k, v, causal: true)
  loop i in 0..3 {
    loop d in 0..3 {
      print("{y_c1[i, d]}")
    }
  }

  // Perturb future token j=2 heavily: outputs for i=0 and i=1 must change by exact 0.0
  k_pert: [3, 2]f32 = [
    [0.5, 1.0],
    [-1.0, 0.25],
    [123.0, -99.0],
  ]
  v_pert: [3, 3]f32 = [
    [1.0, 2.0, -1.0],
    [0.5, -0.5, 1.5],
    [500.0, -300.0, 250.0],
  ]
  y_c2 = attention.sdpa(q, k_pert, v_pert, true)
  loop i in 0..2 {
    loop d in 0..3 {
      print("{y_c2[i, d] - y_c1[i, d]}")
    }
  }

  // Also perturb j=1 and j=2: output for i=0 must change by exact 0.0
  k_pert2: [3, 2]f32 = [
    [0.5, 1.0],
    [42.0, -77.0],
    [123.0, -99.0],
  ]
  v_pert2: [3, 3]f32 = [
    [1.0, 2.0, -1.0],
    [-90.0, 80.0, 70.0],
    [500.0, -300.0, 250.0],
  ]
  y_c3 = attention.sdpa(q, k_pert2, v_pert2, causal: true)
  loop d in 0..3 {
    print("{y_c3[0, d] - y_c1[0, d]}")
  }
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 9 + 9 + 6 + 3);

    let q = vec![vec![1.0, -0.5], vec![0.25, 0.75], vec![-0.5, 1.0]];
    let k = vec![vec![0.5, 1.0], vec![-1.0, 0.25], vec![0.75, -0.5]];
    let v = vec![
        vec![1.0, 2.0, -1.0],
        vec![0.5, -0.5, 1.5],
        vec![-2.0, 0.25, 0.75],
    ];

    let ref_bi = ref_sdpa(&q, &k, &v, false);
    for i in 0..3 {
        for d in 0..3 {
            assert_close(vals[i * 3 + d], ref_bi[i][d], 1e-5, &format!("bi[{i},{d}]"));
        }
    }

    let ref_c = ref_sdpa(&q, &k, &v, true);
    for i in 0..3 {
        for d in 0..3 {
            assert_close(
                vals[9 + i * 3 + d],
                ref_c[i][d],
                1e-5,
                &format!("causal[{i},{d}]"),
            );
        }
    }

    // Exact 0.0 change for i=0,1 when j=2 is perturbed
    for (offset, &diff) in vals[18..24].iter().enumerate() {
        assert_eq!(
            diff,
            0.0,
            "causal invariance failed for j=2 perturbation at {}: {diff}",
            18 + offset
        );
    }
    // Exact 0.0 change for i=0 when j=1,2 are perturbed
    for (offset, &diff) in vals[24..27].iter().enumerate() {
        assert_eq!(
            diff,
            0.0,
            "causal invariance failed for j=1,2 perturbation at {}: {diff}",
            24 + offset
        );
    }
}

fn nn_attention_mha_and_gqa_reference_and_safetensors() {
    let source = r#"use std.console (Console, print)
use std.fs (memory)
use std.nn.linear (Linear)
use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)
use std.safetensors

fn main() <Console, Alloc> {
  // Deterministic init and zero biases
  mha_a: Attention[4, 2, 2] = attention_init(seeded(11))
  mha_b: Attention[4, 2, 2] = attention_init(seeded(11))
  print("{mha_a.wq.weight[0, 1] - mha_b.wq.weight[0, 1]}")
  print("{mha_a.wk.bias[0]}")
  print("{mha_a.wo.bias[3]}")

  // Explicit MHA: D=4, H=2, KVH=2, KVD=4
  mha: Attention[4, 2, 2] = Attention(
    wq: Linear(
      weight: [
        [0.4, -0.2, 0.1, 0.3],
        [-0.1, 0.5, -0.3, 0.2],
        [0.2, 0.1, 0.6, -0.4],
        [-0.3, 0.2, 0.1, 0.5],
      ],
      bias: [0.05, -0.05, 0.1, 0.0],
    ),
    wk: Linear(
      weight: [
        [0.3, 0.1, -0.2, 0.4],
        [0.2, -0.4, 0.3, 0.1],
        [-0.5, 0.2, 0.4, -0.1],
        [0.1, 0.3, -0.2, 0.6],
      ],
      bias: [0.0, 0.1, -0.05, 0.05],
    ),
    wv: Linear(
      weight: [
        [0.5, -0.1, 0.2, 0.0],
        [0.0, 0.4, -0.2, 0.3],
        [0.1, 0.2, 0.5, -0.1],
        [-0.2, 0.3, 0.1, 0.4],
      ],
      bias: [0.1, 0.0, -0.1, 0.05],
    ),
    wo: Linear(
      weight: [
        [0.6, -0.2, 0.1, 0.3],
        [0.2, 0.5, -0.1, -0.2],
        [-0.1, 0.3, 0.4, 0.2],
        [0.3, -0.1, 0.2, 0.5],
      ],
      bias: [-0.05, 0.05, 0.0, 0.1],
    ),
  )

  x: [3, 4]f32 = [
    [1.0, -0.5, 0.25, 0.75],
    [-0.4, 0.8, -0.6, 0.2],
    [0.5, 0.3, 0.9, -1.0],
  ]

  y_mha = attention.apply(mha, x, causal: true)
  loop t in 0..3 {
    loop c in 0..4 {
      print("{y_mha[t, c]}")
    }
  }

  // Explicit GQA: D=4, H=2, KVH=1, KVD=2
  gqa: Attention[4, 2, 1] = Attention(
    wq: mha.wq,
    wk: Linear(
      weight: [
        [0.3, 0.1, -0.2, 0.4],
        [0.2, -0.4, 0.3, 0.1],
      ],
      bias: [0.0, 0.1],
    ),
    wv: Linear(
      weight: [
        [0.5, -0.1, 0.2, 0.0],
        [0.0, 0.4, -0.2, 0.3],
      ],
      bias: [0.1, 0.0],
    ),
    wo: mha.wo,
  )

  y_gqa = attention.apply(gqa, x, causal: false)
  loop t in 0..3 {
    loop c in 0..4 {
      print("{y_gqa[t, c]}")
    }
  }

  // Safetensors round-trip on GQA layer
  (d0, d1) = memory([]) {
    match safetensors.save("gqa.safetensors", gqa) {
      .ok(_) {
        match safetensors.load[Attention[4, 2, 1]]("gqa.safetensors") {
          .ok(loaded) {
            y_rt = attention.apply(loaded, x, causal: false)
            (y_rt[0, 0] - y_gqa[0, 0], y_rt[2, 3] - y_gqa[2, 3])
          }
          .err(_) { (999.0, 999.0) }
        }
      }
      .err(_) { (999.0, 999.0) }
    }
  }
  print("{d0}")
  print("{d1}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 3 + 12 + 12 + 2);
    assert_close(vals[0], 0.0, 0.0, "attention_init determinism");
    assert_close(vals[1], 0.0, 0.0, "attention_init wk zero bias");
    assert_close(vals[2], 0.0, 0.0, "attention_init wo zero bias");

    let wq_w = vec![
        vec![0.4, -0.2, 0.1, 0.3],
        vec![-0.1, 0.5, -0.3, 0.2],
        vec![0.2, 0.1, 0.6, -0.4],
        vec![-0.3, 0.2, 0.1, 0.5],
    ];
    let wq_b = vec![0.05, -0.05, 0.1, 0.0];
    let wk_w = vec![
        vec![0.3, 0.1, -0.2, 0.4],
        vec![0.2, -0.4, 0.3, 0.1],
        vec![-0.5, 0.2, 0.4, -0.1],
        vec![0.1, 0.3, -0.2, 0.6],
    ];
    let wk_b = vec![0.0, 0.1, -0.05, 0.05];
    let wv_w = vec![
        vec![0.5, -0.1, 0.2, 0.0],
        vec![0.0, 0.4, -0.2, 0.3],
        vec![0.1, 0.2, 0.5, -0.1],
        vec![-0.2, 0.3, 0.1, 0.4],
    ];
    let wv_b = vec![0.1, 0.0, -0.1, 0.05];
    let wo_w = vec![
        vec![0.6, -0.2, 0.1, 0.3],
        vec![0.2, 0.5, -0.1, -0.2],
        vec![-0.1, 0.3, 0.4, 0.2],
        vec![0.3, -0.1, 0.2, 0.5],
    ];
    let wo_b = vec![-0.05, 0.05, 0.0, 0.1];
    let x = vec![
        vec![1.0, -0.5, 0.25, 0.75],
        vec![-0.4, 0.8, -0.6, 0.2],
        vec![0.5, 0.3, 0.9, -1.0],
    ];

    let ref_mha = ref_attention(
        &wq_w, &wq_b, &wk_w, &wk_b, &wv_w, &wv_b, &wo_w, &wo_b, &x, 2, 2, true, 10000.0,
    );
    for t in 0..3 {
        for c in 0..4 {
            assert_close(
                vals[3 + t * 4 + c],
                ref_mha[t][c],
                1e-5,
                &format!("mha[{t},{c}]"),
            );
        }
    }

    let ref_gqa = ref_attention(
        &wq_w,
        &wq_b,
        &wk_w[0..2],
        &wk_b[0..2],
        &wv_w[0..2],
        &wv_b[0..2],
        &wo_w,
        &wo_b,
        &x,
        2,
        1,
        false,
        10000.0,
    );
    for t in 0..3 {
        for c in 0..4 {
            assert_close(
                vals[15 + t * 4 + c],
                ref_gqa[t][c],
                1e-5,
                &format!("gqa[{t},{c}]"),
            );
        }
    }

    // Safetensors round-trip exact match
    assert_close(vals[27], 0.0, 1e-6, "safetensors roundtrip [0,0]");
    assert_close(vals[28], 0.0, 1e-6, "safetensors roundtrip [2,3]");
}

fn nn_attention_autodiff_grad_rope_and_sdpa() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.attention

fn rope_loss(x: [2, 4]f32, w: [2, 4]f32) -> f32 {
  y = attention.rope(x)
  sum(for t { sum(for c { y[t, c] * w[t, c] }) })
}

struct QKV {
  q: [2, 2]f32
  k: [2, 2]f32
  v: [2, 2]f32
}

fn sdpa_loss_causal(p: QKV, w: [2, 2]f32) -> f32 {
  y = attention.sdpa(p.q, p.k, p.v, causal: true)
  sum(for t { sum(for c { y[t, c] * w[t, c] }) })
}

fn main() <Console, Alloc> {
  eps: f32 = 0.001

  // RoPE grad vs central finite differences
  x: [2, 4]f32 = [
    [0.8, -0.5, 0.3, 1.1],
    [-0.6, 0.9, -0.4, 0.7],
  ]
  wr: [2, 4]f32 = [
    [0.5, -0.3, 0.7, 0.2],
    [-0.4, 0.6, -0.2, 0.9],
  ]
  gx = grad(rope_loss)(x, wr)
  loop t in 0..2 {
    loop c in 0..4 {
      xp: [2, 4]f32 = for i, j { if i == t and j == c { x[i, j] + eps } else { x[i, j] } }
      xm: [2, 4]f32 = for i, j { if i == t and j == c { x[i, j] - eps } else { x[i, j] } }
      fd = (rope_loss(xp, wr) - rope_loss(xm, wr)) / (2.0 * eps)
      print("{gx[t, c]}")
      print("{fd}")
    }
  }

  // Causal SDPA grad vs central finite differences
  p = QKV(
    q: [[0.5, -0.4], [0.3, 0.7]],
    k: [[0.6, 0.2], [-0.5, 0.8]],
    v: [[1.0, -0.3], [0.4, 0.9]],
  )
  ws: [2, 2]f32 = [
    [0.6, -0.4],
    [0.3, 0.8],
  ]
  gp = grad(sdpa_loss_causal)(p, ws)
  loop t in 0..2 {
    loop c in 0..2 {
      qp: [2, 2]f32 = for i, j { if i == t and j == c { p.q[i, j] + eps } else { p.q[i, j] } }
      qm: [2, 2]f32 = for i, j { if i == t and j == c { p.q[i, j] - eps } else { p.q[i, j] } }
      fd_q = (sdpa_loss_causal(QKV(q: qp, k: p.k, v: p.v), ws) - sdpa_loss_causal(QKV(q: qm, k: p.k, v: p.v), ws)) / (2.0 * eps)
      print("{gp.q[t, c]}")
      print("{fd_q}")

      kp: [2, 2]f32 = for i, j { if i == t and j == c { p.k[i, j] + eps } else { p.k[i, j] } }
      km: [2, 2]f32 = for i, j { if i == t and j == c { p.k[i, j] - eps } else { p.k[i, j] } }
      fd_k = (sdpa_loss_causal(QKV(q: p.q, k: kp, v: p.v), ws) - sdpa_loss_causal(QKV(q: p.q, k: km, v: p.v), ws)) / (2.0 * eps)
      print("{gp.k[t, c]}")
      print("{fd_k}")

      vp: [2, 2]f32 = for i, j { if i == t and j == c { p.v[i, j] + eps } else { p.v[i, j] } }
      vm: [2, 2]f32 = for i, j { if i == t and j == c { p.v[i, j] - eps } else { p.v[i, j] } }
      fd_v = (sdpa_loss_causal(QKV(q: p.q, k: p.k, v: vp), ws) - sdpa_loss_causal(QKV(q: p.q, k: p.k, v: vm), ws)) / (2.0 * eps)
      print("{gp.v[t, c]}")
      print("{fd_v}")
    }
  }
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 16 + 24);
    for k in 0..(vals.len() / 2) {
        assert_close(
            vals[2 * k],
            vals[2 * k + 1],
            1e-3,
            &format!("rope/sdpa grad pair {k}"),
        );
    }
}

fn nn_attention_autodiff_grad_apply_mha() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)

fn mha_loss_x(x: [2, 2]f32, layer: Attention[2, 1, 1], w: [2, 2]f32) -> f32 {
  y = attention.apply(layer, x, causal: true)
  sum(for t { sum(for c { y[t, c] * w[t, c] }) })
}

fn main() <Console, Alloc> {
  eps: f32 = 0.001
  x: [2, 2]f32 = [
    [0.6, -0.3],
    [-0.4, 0.7],
  ]
  wm: [2, 2]f32 = [
    [0.5, -0.3],
    [-0.2, 0.6],
  ]

  mha: Attention[2, 1, 1] = attention_init(seeded(19))
  gx = grad(mha_loss_x)(x, mha, wm)
  loop t in 0..2 {
    loop c in 0..2 {
      xp: [2, 2]f32 = for i, j { if i == t and j == c { x[i, j] + eps } else { x[i, j] } }
      xm: [2, 2]f32 = for i, j { if i == t and j == c { x[i, j] - eps } else { x[i, j] } }
      fd = (mha_loss_x(xp, mha, wm) - mha_loss_x(xm, mha, wm)) / (2.0 * eps)
      print("{gx[t, c]}")
      print("{fd}")
    }
  }
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    for k in 0..(vals.len() / 2) {
        assert_close(
            vals[2 * k],
            vals[2 * k + 1],
            1e-3,
            &format!("mha apply grad pair {k}"),
        );
    }
}

fn nn_attention_autodiff_grad_apply_gqa() {
    let source = r#"use std.autodiff (grad)
use std.console (Console, print)
use std.nn.linear (Linear)
use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)

fn gqa_loss_layer(layer: Attention[2, 2, 1], x: [2, 2]f32, w: [2, 2]f32) -> f32 {
  y = attention.apply(layer, x, causal: true)
  sum(for t { sum(for c { y[t, c] * w[t, c] }) })
}

fn bump_2x2(m: [2, 2]f32, r: 0..2, c: 0..2, delta: f32) -> [2, 2]f32 {
  for i, j { if i == r and j == c { m[i, j] + delta } else { m[i, j] } }
}

fn bump_1x2(m: [1, 2]f32, c: 0..2, delta: f32) -> [1, 2]f32 {
  for i, j { if j == c { m[i, j] + delta } else { m[i, j] } }
}

fn main() <Console, Alloc> {
  eps: f32 = 0.001
  x: [2, 2]f32 = [
    [0.6, -0.3],
    [-0.4, 0.7],
  ]
  wg: [2, 2]f32 = [
    [0.4, 0.2],
    [-0.1, 0.7],
  ]

  gqa: Attention[2, 2, 1] = attention_init(seeded(23))
  gl = grad(gqa_loss_layer)(gqa, x, wg)

  // wq.weight[0, 1]
  gqa_qp: Attention[2, 2, 1] = Attention(
    wq: Linear(weight: bump_2x2(gqa.wq.weight, 0, 1, eps), bias: gqa.wq.bias),
    wk: gqa.wk,
    wv: gqa.wv,
    wo: gqa.wo,
  )
  gqa_qm: Attention[2, 2, 1] = Attention(
    wq: Linear(weight: bump_2x2(gqa.wq.weight, 0, 1, -eps), bias: gqa.wq.bias),
    wk: gqa.wk,
    wv: gqa.wv,
    wo: gqa.wo,
  )
  print("{gl.wq.weight[0, 1]}")
  print("{(gqa_loss_layer(gqa_qp, x, wg) - gqa_loss_layer(gqa_qm, x, wg)) / (2.0 * eps)}")

  // wk.weight[0, 1]
  gqa_kp: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: Linear(weight: bump_1x2(gqa.wk.weight, 1, eps), bias: gqa.wk.bias),
    wv: gqa.wv,
    wo: gqa.wo,
  )
  gqa_km: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: Linear(weight: bump_1x2(gqa.wk.weight, 1, -eps), bias: gqa.wk.bias),
    wv: gqa.wv,
    wo: gqa.wo,
  )
  print("{gl.wk.weight[0, 1]}")
  print("{(gqa_loss_layer(gqa_kp, x, wg) - gqa_loss_layer(gqa_km, x, wg)) / (2.0 * eps)}")

  // wv.weight[0, 0]
  gqa_vp: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: gqa.wk,
    wv: Linear(weight: bump_1x2(gqa.wv.weight, 0, eps), bias: gqa.wv.bias),
    wo: gqa.wo,
  )
  gqa_vm: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: gqa.wk,
    wv: Linear(weight: bump_1x2(gqa.wv.weight, 0, -eps), bias: gqa.wv.bias),
    wo: gqa.wo,
  )
  print("{gl.wv.weight[0, 0]}")
  print("{(gqa_loss_layer(gqa_vp, x, wg) - gqa_loss_layer(gqa_vm, x, wg)) / (2.0 * eps)}")

  // wo.weight[1, 0]
  gqa_op: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: gqa.wk,
    wv: gqa.wv,
    wo: Linear(weight: bump_2x2(gqa.wo.weight, 1, 0, eps), bias: gqa.wo.bias),
  )
  gqa_om: Attention[2, 2, 1] = Attention(
    wq: gqa.wq,
    wk: gqa.wk,
    wv: gqa.wv,
    wo: Linear(weight: bump_2x2(gqa.wo.weight, 1, 0, -eps), bias: gqa.wo.bias),
  )
  print("{gl.wo.weight[1, 0]}")
  print("{(gqa_loss_layer(gqa_op, x, wg) - gqa_loss_layer(gqa_om, x, wg)) / (2.0 * eps)}")
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    for k in 0..(vals.len() / 2) {
        assert_close(
            vals[2 * k],
            vals[2 * k + 1],
            1e-3,
            &format!("gqa apply grad pair {k}"),
        );
    }
}

fn nn_attention_gpu_device_scope() {
    let source = r#"use std.console (Console, print)
use std.gpu
use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)

fn run_cpu(layer: Attention[4, 2, 1], x: [2, 4]f32) -> [2, 4]f32 {
  rx = attention.rope(x)
  attention.apply(layer, rx, causal: true)
}

fn run_gpu(layer: Attention[4, 2, 1], x: [2, 4]f32) -> [2, 4]f32 <Gpu> {
  with device(gpu)
  rx = attention.rope(x)
  attention.apply(layer, rx, causal: true)
}

fn main() <Console, Alloc> {
  with gpu.cpu()
  layer: Attention[4, 2, 1] = attention_init(seeded(31))
  x: [2, 4]f32 = [
    [0.5, -0.25, 0.75, 0.1],
    [-0.6, 0.4, -0.2, 0.9],
  ]
  yc = run_cpu(layer, x)
  yg = run_gpu(layer, x)
  loop t in 0..2 {
    loop c in 0..4 {
      print("{yg[t, c] - yc[t, c]}")
    }
  }
}
"#;
    let vals = parse_floats(&eval_output(source));
    assert_eq!(vals.len(), 8);
    for (i, v) in vals.iter().enumerate() {
        assert_close(*v, 0.0, 1e-5, &format!("gpu vs cpu diff [{i}]"));
    }
}

fn nn_attention_rejects_invalid_shapes() {
    // Odd head dim in rope must be rejected at compile time
    let bad_rope = r#"use std.nn.attention

fn main() {
  x: [2, 3]f32 = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]
  _ = attention.rope(x)
}
"#;
    assert!(
        lower(bad_rope.as_bytes()).is_err(),
        "expected rope with odd dh to fail at compile time"
    );

    // Non-divisible H / KVH in attention.apply must be rejected at compile time
    let bad_gqa = r#"use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)

fn main() {
  layer: Attention[6, 3, 2] = attention_init(seeded(1))
  x: [2, 6]f32 = for _t, _c { 0.0 }
  _ = attention.apply(layer, x)
}
"#;
    assert!(
        lower(bad_gqa.as_bytes()).is_err(),
        "expected GQA with H % KVH != 0 to fail at compile time"
    );

    // Non-divisible D / H in attention.apply must be rejected at compile time
    let bad_dh = r#"use std.nn.attention (Attention, init as attention_init)
use std.nn.attention
use std.random (seeded)

fn main() {
  layer: Attention[5, 2, 1] = attention_init(seeded(1))
  x: [2, 5]f32 = for _t, _c { 0.0 }
  _ = attention.apply(layer, x)
}
"#;
    assert!(
        lower(bad_dh.as_bytes()).is_err(),
        "expected Attention with D % H != 0 to fail at compile time"
    );

    // Division by zero in derived field dimension `kvh * (d / h)` must be rejected at compile time
    let bad_div_zero = r#"use std.nn.attention (Attention)

fn f(layer: Attention[4, 0, 1]) -> Attention[4, 0, 1] { layer }

fn main() {}
"#;
    let err = lower(bad_div_zero.as_bytes()).expect_err("expected Attention[4, 0, 1] to fail");
    assert!(
        err.iter().any(|e| e.message.contains("division by zero")),
        "expected division by zero diagnostic, got: {err:?}"
    );
}
