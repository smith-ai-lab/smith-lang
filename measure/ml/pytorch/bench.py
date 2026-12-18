#!/usr/bin/env python3
"""Optional PyTorch benchmarks matching measure/ml/ shapes and workloads.
Runs automatically from measure/ml/run.sh when `torch` is installed.
"""
import math
import sys
import time
import torch
import torch.nn.functional as F


def sync(device: torch.device) -> None:
    if device.type == "cuda":
        torch.cuda.synchronize()
    elif device.type == "mps":
        torch.mps.synchronize()


def pick_device(requested: str) -> torch.device:
    if requested == "cpu":
        return torch.device("cpu")
    if requested == "auto":
        if torch.backends.mps.is_available():
            return torch.device("mps")
        if torch.cuda.is_available():
            return torch.device("cuda")
        return torch.device("cpu")
    return torch.device(requested)


GEMM_F32_SPECS = {
    # (N, cpu_steps, gpu_steps)
    "gemm_f32_64": (64, 200, 200),
    "gemm_f32_256": (256, 20, 20),
    "gemm_f32_1024": (1024, 3, 10),
    "gemm_f32_2048": (2048, 1, 5),
}


def bench_gemm_f32(name: str, n: int, steps: int, device: torch.device, backend: str) -> None:
    idx = torch.arange(n, device=device)
    a = (((idx[:, None] * 17 + idx[None, :] * 31) % 97).float() - 48.0) * 0.01
    b = (((idx[:, None] * 23 + idx[None, :] * 13) % 89).float() - 44.0) * 0.01
    c = a @ b
    sync(device)

    t0 = time.perf_counter()
    for _ in range(steps):
        c = a @ b
    sync(device)
    t1 = time.perf_counter()
    checksum = float(c[0, 0].item())
    flops_per_step = 2 * n * n * n
    print(
        f"RESULT benchmark={name} backend={backend} steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step={flops_per_step} checksum={checksum:.6f}"
    )


def bench_gemm_f16(device: torch.device, backend: str) -> None:
    n = 128
    idx = torch.arange(n, device=device)
    a = ((((idx[:, None] * 17 + idx[None, :] * 31) % 97).float() - 48.0) * 0.01).half()
    b = ((((idx[:, None] * 23 + idx[None, :] * 13) % 89).float() - 44.0) * 0.01).half()
    c = (a.float() @ b.float()).half()
    sync(device)
    acc = float(c[0, 0].item())

    steps = 200
    t0 = time.perf_counter()
    for _ in range(steps):
        c = (a.float() @ b.float()).half()
        acc += float(c[0, 0].item())
    sync(device)
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=gemm_f16 backend={backend} steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=4194304 checksum={acc:.6f}"
    )


def apply_rope(x: torch.Tensor, dh: int, base: float = 10000.0) -> torch.Tensor:
    t, d = x.shape
    h = d // dh
    xh = x.view(t, h, dh)
    pairs = torch.arange(dh // 2, device=x.device, dtype=torch.float32)
    pos = torch.arange(t, device=x.device, dtype=torch.float32)
    freqs = pos[:, None] * torch.exp(-(2.0 * pairs[None, :] / dh) * math.log(base))
    cs = torch.cos(freqs)[:, None, :]
    sn = torch.sin(freqs)[:, None, :]
    xe = xh[..., 0::2]
    xo = xh[..., 1::2]
    out = torch.stack((xe * cs - xo * sn, xe * sn + xo * cs), dim=-1)
    return out.reshape(t, d)


def muon_orth(g: torch.Tensor, ns_steps: int = 3) -> torch.Tensor:
    x = g / (g.norm() + 1e-7)
    ca, cb, cc = 3.4445, -4.7750, 2.0315
    for _ in range(ns_steps):
        a = x @ x.T
        b = cb * a + cc * (a @ a)
        x = ca * x + b @ x
    return x * math.sqrt(g.shape[0] / g.shape[1])


def bench_transformer_titans(device: torch.device, backend: str) -> None:
    torch.manual_seed(42)
    t_seq, d_mod, h_num, ffn_h = 2, 2, 1, 2
    dh = d_mod // h_num

    norm1 = torch.ones(d_mod, device=device, requires_grad=True)
    norm2 = torch.ones(d_mod, device=device, requires_grad=True)
    wq = (torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))).requires_grad_(True)
    bq = torch.zeros(d_mod, device=device, requires_grad=True)
    wk = (torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))).requires_grad_(True)
    bk = torch.zeros(d_mod, device=device, requires_grad=True)
    wv = (torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))).requires_grad_(True)
    bv = torch.zeros(d_mod, device=device, requires_grad=True)
    wo = (torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))).requires_grad_(True)
    bo = torch.zeros(d_mod, device=device, requires_grad=True)
    w_gate = (torch.randn(ffn_h, d_mod, device=device) * math.sqrt(2.0 / d_mod)).requires_grad_(True)
    b_gate = torch.zeros(ffn_h, device=device, requires_grad=True)
    w_up = (torch.randn(ffn_h, d_mod, device=device) * math.sqrt(2.0 / d_mod)).requires_grad_(True)
    b_up = torch.zeros(ffn_h, device=device, requires_grad=True)
    w_down = (torch.randn(d_mod, ffn_h, device=device) * math.sqrt(2.0 / ffn_h)).requires_grad_(True)
    b_down = torch.zeros(d_mod, device=device, requires_grad=True)

    params_2d = [wq, wk, wv, wo, w_gate, w_up, w_down]
    params_1d = [norm1, norm2, bq, bk, bv, bo, b_gate, b_up, b_down]
    m_2d = [torch.zeros_like(p) for p in params_2d]
    adam = torch.optim.AdamW(params_1d, lr=1e-3, weight_decay=0.0)

    mem_w1 = torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))
    mem_b1 = torch.zeros(d_mod, device=device)
    mem_w2 = torch.randn(d_mod, d_mod, device=device) * math.sqrt(2.0 / (2 * d_mod))
    mem_b2 = torch.zeros(d_mod, device=device)
    s_w1 = torch.zeros_like(mem_w1)
    s_b1 = torch.zeros_like(mem_b1)
    s_w2 = torch.zeros_like(mem_w2)
    s_b2 = torch.zeros_like(mem_b2)

    ti = torch.arange(t_seq, device=device)[:, None]
    ci = torch.arange(d_mod, device=device)[None, :]
    x = (((ti * 19 + ci * 7) % 31).float() - 15.0) * 0.05
    target = (((ti * 11 + ci * 13) % 29).float() - 14.0) * 0.05
    mask = torch.triu(torch.full((t_seq, t_seq), -1e9, device=device), diagonal=1)

    def step() -> float:
        nonlocal mem_w1, mem_b1, mem_w2, mem_b2, s_w1, s_b1, s_w2, s_b2
        for p in params_2d + params_1d:
            p.grad = None
        h1 = x * norm1 * torch.rsqrt((x * x).mean(dim=-1, keepdim=True) + 1e-5)
        q = apply_rope(F.linear(h1, wq, bq), dh).view(t_seq, h_num, dh).transpose(0, 1)
        k = apply_rope(F.linear(h1, wk, bk), dh).view(t_seq, h_num, dh).transpose(0, 1)
        v = F.linear(h1, wv, bv).view(t_seq, h_num, dh).transpose(0, 1)
        scores = (q @ k.transpose(-2, -1)) / math.sqrt(dh) + mask
        probs = torch.softmax(scores, dim=-1)
        concat = (probs @ v).transpose(0, 1).reshape(t_seq, d_mod)
        res1 = x + F.linear(concat, wo, bo)
        h2 = res1 * norm2 * torch.rsqrt((res1 * res1).mean(dim=-1, keepdim=True) + 1e-5)
        ffn = F.linear(F.silu(F.linear(h2, w_gate, b_gate)) * F.linear(h2, w_up, b_up), w_down, b_down)
        out = res1 + ffn
        loss = ((out - target) ** 2).mean()
        loss.backward()

        with torch.no_grad():
            for i, p in enumerate(params_2d):
                m_2d[i].mul_(0.95).add_(p.grad)
                u = p.grad + 0.95 * m_2d[i]
                p.sub_(0.01 * muon_orth(u, ns_steps=3))
            adam.step()
            k_vec = x.mean(dim=0)
            v_vec = target.mean(dim=0)
            z1 = mem_w1 @ k_vec + mem_b1
            h = torch.tanh(z1)
            pred = mem_w2 @ h + mem_b2
            d_pred = pred - v_vec
            d_z1 = (mem_w2.T @ d_pred) * (1.0 - h * h)
            s_w1 = 0.9 * s_w1 - 0.05 * torch.outer(d_z1, k_vec)
            s_b1 = 0.9 * s_b1 - 0.05 * d_z1
            s_w2 = 0.9 * s_w2 - 0.05 * torch.outer(d_pred, h)
            s_b2 = 0.9 * s_b2 - 0.05 * d_pred
            mem_w1 = 0.99 * mem_w1 + s_w1
            mem_b1 = 0.99 * mem_b1 + s_b1
            mem_w2 = 0.99 * mem_w2 + s_w2
            mem_b2 = 0.99 * mem_b2 + s_b2
            mem_out = mem_w2 @ torch.tanh(mem_w1 @ k_vec + mem_b1) + mem_b2
            return float(loss.item() + mem_out[0].item())

    acc = step()
    sync(device)
    steps = 50
    t0 = time.perf_counter()
    for _ in range(steps):
        acc += step()
    sync(device)
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=transformer_titans backend={backend} steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=0 checksum={acc:.6f}"
    )


def bench_pc_settle(device: torch.device, backend: str) -> None:
    torch.manual_seed(7)
    pc_i, pc_h, pc_o = 64, 64, 32
    w1 = torch.randn(pc_h, pc_i, device=device) * math.sqrt(2.0 / pc_i)
    b1 = torch.zeros(pc_h, device=device)
    w2 = torch.randn(pc_o, pc_h, device=device) * math.sqrt(2.0 / pc_h)
    b2 = torch.zeros(pc_o, device=device)
    idx_i = torch.arange(pc_i, device=device)
    idx_o = torch.arange(pc_o, device=device)

    def step(step_idx: int) -> tuple[float, int]:
        nonlocal w1, b1, w2, b2
        s_in = step_idx % 41
        s_tgt = step_idx % 29
        inp = (((idx_i * 17 + s_in * 7 + 5) % 41).float() - 20.0) * 0.04
        tgt = (((idx_o * 13 + s_tgt * 11 + 3) % 29).float() - 14.0) * 0.05
        mu1 = w1 @ inp + b1
        hidden = mu1.clone()
        pred = w2 @ torch.tanh(hidden) + b2
        cur_e = float((0.5 * ((tgt - pred) ** 2).sum()).item())
        iters = 0
        for k in range(20):
            if cur_e <= 0.0001:
                break
            iters = k + 1
            e1 = hidden - mu1
            h_act = torch.tanh(hidden)
            e2 = tgt - pred
            back = w2.T @ e2
            hidden = hidden - 0.1 * (e1 - (1.0 - h_act * h_act) * back)
            h_next = torch.tanh(hidden)
            pred = w2 @ h_next + b2
            cur_e = float((0.5 * ((hidden - mu1) ** 2).sum() + 0.5 * ((tgt - pred) ** 2).sum()).item())
        e1 = hidden - mu1
        h_act = torch.tanh(hidden)
        e2 = tgt - pred
        w1 = w1 + 0.01 * torch.outer(e1, inp)
        b1 = b1 + 0.01 * e1
        w2 = w2 + 0.01 * torch.outer(e2, h_act)
        b2 = b2 + 0.01 * e2
        return cur_e, iters

    acc, _ = step(0)
    sync(device)
    steps = 100
    total_settle_iters = 0
    t0 = time.perf_counter()
    for s in range(steps):
        e, iters = step(s + 1)
        acc += e
        total_settle_iters += iters
    sync(device)
    t1 = time.perf_counter()
    print(
        f"RESULT benchmark=pc_settle backend={backend} steps={steps} "
        f"elapsed_ms={(t1 - t0) * 1000.0:.3f} flops_per_step=0 settle_iters={total_settle_iters} checksum={acc:.6f}"
    )


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit(
            "usage: bench.py <gemm_f32_64|gemm_f32_256|gemm_f32_1024|gemm_f32_2048|"
            "gemm_f16|transformer_titans|pc_settle> [cpu|auto]"
        )
    bench = sys.argv[1]
    req = sys.argv[2] if len(sys.argv) > 2 else "auto"
    device = pick_device(req)
    backend = f"pytorch_{device.type}"
    if bench in GEMM_F32_SPECS:
        n, cpu_steps, gpu_steps = GEMM_F32_SPECS[bench]
        steps = cpu_steps if device.type == "cpu" else gpu_steps
        bench_gemm_f32(bench, n, steps, device, backend)
        return
    fns = {
        "gemm_f16": bench_gemm_f16,
        "transformer_titans": bench_transformer_titans,
        "pc_settle": bench_pc_settle,
    }
    fns[bench](device, backend)


if __name__ == "__main__":
    main()
