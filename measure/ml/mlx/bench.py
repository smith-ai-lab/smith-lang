#!/usr/bin/env python3
"""Optional MLX benchmarks matching measure/ml/ shapes and workloads.
Runs automatically from measure/ml/run.sh on Apple Silicon when `mlx` is installed.
"""
import math
import sys
import time
import mlx.core as mx


GEMM_F32_SPECS = {
    "gemm_f32_64": (64, 200),
    "gemm_f32_256": (256, 20),
    "gemm_f32_1024": (1024, 3),
    "gemm_f32_2048": (2048, 1),
}


def bench_gemm_f32(name: str, n: int, steps: int) -> None:
    idx = mx.arange(n)
    a = (((idx[:, None] * 17 + idx[None, :] * 31) % 97).astype(mx.float32) - 48.0) * 0.01
    b = (((idx[:, None] * 23 + idx[None, :] * 13) % 89).astype(mx.float32) - 44.0) * 0.01
    c = a @ b
    mx.eval(c)
    acc = float(c[0, 0].item())

    t0 = time.perf_counter()
    for _ in range(steps):
        c = a @ b
        mx.eval(c)
        acc += float(c[0, 0].item())
    t1 = time.perf_counter()
    flops_per_step = 2 * n * n * n
    print(
        f"RESULT benchmark={name} backend=mlx steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step={flops_per_step} checksum={acc:.6f}"
    )


def bench_gemm_f16() -> None:
    n = 128
    idx = mx.arange(n)
    a = ((((idx[:, None] * 17 + idx[None, :] * 31) % 97).astype(mx.float32) - 48.0) * 0.01).astype(mx.float16)
    b = ((((idx[:, None] * 23 + idx[None, :] * 13) % 89).astype(mx.float32) - 44.0) * 0.01).astype(mx.float16)
    c = (a.astype(mx.float32) @ b.astype(mx.float32)).astype(mx.float16)
    mx.eval(c)
    acc = float(c[0, 0].item())

    steps = 200
    t0 = time.perf_counter()
    for _ in range(steps):
        c = (a.astype(mx.float32) @ b.astype(mx.float32)).astype(mx.float16)
        mx.eval(c)
        acc += float(c[0, 0].item())
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=gemm_f16 backend=mlx steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=4194304 checksum={acc:.6f}"
    )


def apply_rope(x: mx.array, dh: int, base: float = 10000.0) -> mx.array:
    t, d = x.shape
    h = d // dh
    xh = x.reshape(t, h, dh)
    pairs = mx.arange(dh // 2, dtype=mx.float32)
    pos = mx.arange(t, dtype=mx.float32)
    freqs = pos[:, None] * mx.exp(-(2.0 * pairs[None, :] / dh) * math.log(base))
    cs = mx.cos(freqs)[:, None, :]
    sn = mx.sin(freqs)[:, None, :]
    xe = xh[..., 0::2]
    xo = xh[..., 1::2]
    out = mx.stack([xe * cs - xo * sn, xe * sn + xo * cs], axis=-1)
    return out.reshape(t, d)


def muon_orth(g: mx.array, ns_steps: int = 3) -> mx.array:
    x = g / (mx.sqrt(mx.sum(g * g)) + 1e-7)
    ca, cb, cc = 3.4445, -4.7750, 2.0315
    for _ in range(ns_steps):
        a = x @ x.T
        b = cb * a + cc * (a @ a)
        x = ca * x + b @ x
    return x * math.sqrt(g.shape[0] / g.shape[1])


def bench_transformer_titans() -> None:
    mx.random.seed(42)
    t_seq, d_mod, h_num, ffn_h = 2, 2, 1, 2
    dh = d_mod // h_num
    sx = math.sqrt(2.0 / (2 * d_mod))
    sk = math.sqrt(2.0 / d_mod)
    sh = math.sqrt(2.0 / ffn_h)

    params = {
        "norm1": mx.ones((d_mod,)),
        "norm2": mx.ones((d_mod,)),
        "wq": mx.random.normal((d_mod, d_mod)) * sx,
        "bq": mx.zeros((d_mod,)),
        "wk": mx.random.normal((d_mod, d_mod)) * sx,
        "bk": mx.zeros((d_mod,)),
        "wv": mx.random.normal((d_mod, d_mod)) * sx,
        "bv": mx.zeros((d_mod,)),
        "wo": mx.random.normal((d_mod, d_mod)) * sx,
        "bo": mx.zeros((d_mod,)),
        "w_gate": mx.random.normal((ffn_h, d_mod)) * sk,
        "b_gate": mx.zeros((ffn_h,)),
        "w_up": mx.random.normal((ffn_h, d_mod)) * sk,
        "b_up": mx.zeros((ffn_h,)),
        "w_down": mx.random.normal((d_mod, ffn_h)) * sh,
        "b_down": mx.zeros((d_mod,)),
    }
    m_state = {k: mx.zeros_like(v) for k, v in params.items()}
    v_state = {k: mx.zeros_like(v) for k, v in params.items()}
    mem = {
        "w1": mx.random.normal((d_mod, d_mod)) * sx,
        "b1": mx.zeros((d_mod,)),
        "w2": mx.random.normal((d_mod, d_mod)) * sx,
        "b2": mx.zeros((d_mod,)),
        "s_w1": mx.zeros((d_mod, d_mod)),
        "s_b1": mx.zeros((d_mod,)),
        "s_w2": mx.zeros((d_mod, d_mod)),
        "s_b2": mx.zeros((d_mod,)),
    }

    ti = mx.arange(t_seq)[:, None]
    ci = mx.arange(d_mod)[None, :]
    x = (((ti * 19 + ci * 7) % 31).astype(mx.float32) - 15.0) * 0.05
    target = (((ti * 11 + ci * 13) % 29).astype(mx.float32) - 14.0) * 0.05
    mask = mx.where(mx.arange(t_seq)[None, :] > mx.arange(t_seq)[:, None], -1e9, 0.0)

    def loss_fn(p: dict) -> mx.array:
        h1 = x * p["norm1"] * mx.rsqrt(mx.mean(x * x, axis=-1, keepdims=True) + 1e-5)
        q = apply_rope(h1 @ p["wq"].T + p["bq"], dh).reshape(t_seq, h_num, dh).transpose(1, 0, 2)
        k = apply_rope(h1 @ p["wk"].T + p["bk"], dh).reshape(t_seq, h_num, dh).transpose(1, 0, 2)
        v = (h1 @ p["wv"].T + p["bv"]).reshape(t_seq, h_num, dh).transpose(1, 0, 2)
        scores = (q @ k.transpose(0, 2, 1)) / math.sqrt(dh) + mask
        probs = mx.softmax(scores, axis=-1)
        concat = (probs @ v).transpose(1, 0, 2).reshape(t_seq, d_mod)
        res1 = x + (concat @ p["wo"].T + p["bo"])
        h2 = res1 * p["norm2"] * mx.rsqrt(mx.mean(res1 * res1, axis=-1, keepdims=True) + 1e-5)
        gp = h2 @ p["w_gate"].T + p["b_gate"]
        up = h2 @ p["w_up"].T + p["b_up"]
        ffn = ((gp * mx.sigmoid(gp)) * up) @ p["w_down"].T + p["b_down"]
        out = res1 + ffn
        return mx.mean((out - target) ** 2)

    val_and_grad = mx.value_and_grad(loss_fn)
    b1p, b2p = 1.0, 1.0

    def step() -> float:
        nonlocal b1p, b2p
        loss, grads = val_and_grad(params)
        b1p *= 0.9
        b2p *= 0.999
        bc1, bc2 = 1.0 - b1p, 1.0 - b2p
        for k_name, g in grads.items():
            if g.ndim == 2:
                m_state[k_name] = 0.95 * m_state[k_name] + g
                u = g + 0.95 * m_state[k_name]
                params[k_name] = params[k_name] - 0.01 * muon_orth(u, ns_steps=3)
            else:
                m_state[k_name] = 0.9 * m_state[k_name] + 0.1 * g
                v_state[k_name] = 0.999 * v_state[k_name] + 0.001 * g * g
                params[k_name] = params[k_name] - 0.001 * (m_state[k_name] / bc1) / (
                    mx.sqrt(v_state[k_name] / bc2) + 1e-8
                )
        k_vec = mx.mean(x, axis=0)
        v_vec = mx.mean(target, axis=0)
        h = mx.tanh(mem["w1"] @ k_vec + mem["b1"])
        d_pred = (mem["w2"] @ h + mem["b2"]) - v_vec
        d_z1 = (mem["w2"].T @ d_pred) * (1.0 - h * h)
        mem["s_w1"] = 0.9 * mem["s_w1"] - 0.05 * (d_z1[:, None] * k_vec[None, :])
        mem["s_b1"] = 0.9 * mem["s_b1"] - 0.05 * d_z1
        mem["s_w2"] = 0.9 * mem["s_w2"] - 0.05 * (d_pred[:, None] * h[None, :])
        mem["s_b2"] = 0.9 * mem["s_b2"] - 0.05 * d_pred
        mem["w1"] = 0.99 * mem["w1"] + mem["s_w1"]
        mem["b1"] = 0.99 * mem["b1"] + mem["s_b1"]
        mem["w2"] = 0.99 * mem["w2"] + mem["s_w2"]
        mem["b2"] = 0.99 * mem["b2"] + mem["s_b2"]
        mem_out = mem["w2"] @ mx.tanh(mem["w1"] @ k_vec + mem["b1"]) + mem["b2"]
        mx.eval(loss, mem_out, params, m_state, v_state, mem)
        return float(loss.item() + mem_out[0].item())

    acc = step()
    steps = 50
    t0 = time.perf_counter()
    for _ in range(steps):
        acc += step()
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=transformer_titans backend=mlx steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=0 checksum={acc:.6f}"
    )


def bench_pc_settle() -> None:
    mx.random.seed(7)
    pc_i, pc_h, pc_o = 64, 64, 32
    w1 = mx.random.normal((pc_h, pc_i)) * math.sqrt(2.0 / pc_i)
    b1 = mx.zeros((pc_h,))
    w2 = mx.random.normal((pc_o, pc_h)) * math.sqrt(2.0 / pc_h)
    b2 = mx.zeros((pc_o,))
    idx_i = mx.arange(pc_i)
    idx_o = mx.arange(pc_o)

    def step(step_idx: int) -> tuple[float, int]:
        nonlocal w1, b1, w2, b2
        s_in = step_idx % 41
        s_tgt = step_idx % 29
        inp = (((idx_i * 17 + s_in * 7 + 5) % 41).astype(mx.float32) - 20.0) * 0.04
        tgt = (((idx_o * 13 + s_tgt * 11 + 3) % 29).astype(mx.float32) - 14.0) * 0.05
        mu1 = w1 @ inp + b1
        hidden = mu1
        pred = w2 @ mx.tanh(hidden) + b2
        cur_e = float((0.5 * mx.sum((tgt - pred) ** 2)).item())
        iters = 0
        for k in range(20):
            if cur_e <= 0.0001:
                break
            iters = k + 1
            e1 = hidden - mu1
            h_act = mx.tanh(hidden)
            e2 = tgt - pred
            back = w2.T @ e2
            hidden = hidden - 0.1 * (e1 - (1.0 - h_act * h_act) * back)
            h_next = mx.tanh(hidden)
            pred = w2 @ h_next + b2
            cur_e = float((0.5 * mx.sum((hidden - mu1) ** 2) + 0.5 * mx.sum((tgt - pred) ** 2)).item())
        e1 = hidden - mu1
        h_act = mx.tanh(hidden)
        e2 = tgt - pred
        w1 = w1 + 0.01 * (e1[:, None] * inp[None, :])
        b1 = b1 + 0.01 * e1
        w2 = w2 + 0.01 * (e2[:, None] * h_act[None, :])
        b2 = b2 + 0.01 * e2
        mx.eval(w1, b1, w2, b2)
        return cur_e, iters

    acc, _ = step(0)
    steps = 100
    total_settle_iters = 0
    t0 = time.perf_counter()
    for s in range(steps):
        e, iters = step(s + 1)
        acc += e
        total_settle_iters += iters
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=pc_settle backend=mlx steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=0 settle_iters={total_settle_iters} checksum={acc:.6f}"
    )


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit(
            "usage: bench.py <gemm_f32_64|gemm_f32_256|gemm_f32_1024|gemm_f32_2048|"
            "gemm_f16|transformer_titans|pc_settle>"
        )
    bench = sys.argv[1]
    if bench in GEMM_F32_SPECS:
        n, steps = GEMM_F32_SPECS[bench]
        bench_gemm_f32(bench, n, steps)
        return
    fns = {
        "gemm_f16": bench_gemm_f16,
        "transformer_titans": bench_transformer_titans,
        "pc_settle": bench_pc_settle,
    }
    fns[bench]()


if __name__ == "__main__":
    main()
