/* Baseline C11 implementation of the measure/ml/ benchmarks.
 * Compile one binary per benchmark for apples-to-apples binary size:
 *   cc -O3 -DBENCH_GEMM_F32_64 bench.c -lm -o bench_gemm_f32_64
 *   cc -O3 -DBENCH_GEMM_F32_256 bench.c -lm -o bench_gemm_f32_256
 *   cc -O3 -DBENCH_GEMM_F32_1024 bench.c -lm -o bench_gemm_f32_1024
 *   cc -O3 -DBENCH_GEMM_F32_2048 bench.c -lm -o bench_gemm_f32_2048
 *   cc -O3 -DBENCH_GEMM_F16 bench.c -lm -o bench_gemm_f16
 *   cc -O3 -DBENCH_TRANSFORMER_TITANS bench.c -lm -o bench_transformer_titans
 *   cc -O3 -DBENCH_PC_SETTLE bench.c -lm -o bench_pc_settle
 */
#define _POSIX_C_SOURCE 200809L
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

/* ========================================================================= */
/* Benchmark 1a: f32 GEMM [N, N] @ [N, N] across 64, 256, 1024, 2048         */
/* ========================================================================= */
#if defined(BENCH_GEMM_F32_64)
#define BENCH_GEMM_F32
#define GEMM_N 64
#define GEMM_STEPS 200
#define GEMM_NAME "gemm_f32_64"
#elif defined(BENCH_GEMM_F32_256)
#define BENCH_GEMM_F32
#define GEMM_N 256
#define GEMM_STEPS 20
#define GEMM_NAME "gemm_f32_256"
#elif defined(BENCH_GEMM_F32_1024)
#define BENCH_GEMM_F32
#define GEMM_N 1024
#define GEMM_STEPS 3
#define GEMM_NAME "gemm_f32_1024"
#elif defined(BENCH_GEMM_F32_2048)
#define BENCH_GEMM_F32
#define GEMM_N 2048
#define GEMM_STEPS 1
#define GEMM_NAME "gemm_f32_2048"
#endif

#ifdef BENCH_GEMM_F32
static void gemm_f32(const float a[GEMM_N][GEMM_N], const float b[GEMM_N][GEMM_N],
                     float c[GEMM_N][GEMM_N]) {
  for (int i = 0; i < GEMM_N; i++) {
    for (int j = 0; j < GEMM_N; j++) c[i][j] = 0.0f;
    for (int k = 0; k < GEMM_N; k++) {
      float aik = a[i][k];
      for (int j = 0; j < GEMM_N; j++) {
        c[i][j] += aik * b[k][j];
      }
    }
  }
}

int main(void) {
  static float a[GEMM_N][GEMM_N], b[GEMM_N][GEMM_N], c[GEMM_N][GEMM_N];
  for (int i = 0; i < GEMM_N; i++) {
    for (int j = 0; j < GEMM_N; j++) {
      a[i][j] = ((float)((i * 17 + j * 31) % 97) - 48.0f) * 0.01f;
      b[i][j] = ((float)((i * 23 + j * 13) % 89) - 44.0f) * 0.01f;
    }
  }

  gemm_f32(a, b, c);
  volatile float sink = c[0][0];

  const int steps = GEMM_STEPS;
  volatile float zero = 0.0f;
  double t0 = now_ms();
  for (int s = 0; s < steps; s++) {
    a[0][0] += zero;
    gemm_f32(a, b, c);
    sink = c[0][0];
  }
  double t1 = now_ms();
  float last = sink;

  long long flops_per_step = 2LL * GEMM_N * GEMM_N * GEMM_N;
  printf("RESULT benchmark=%s backend=c_o3 steps=%d elapsed_ms=%.3f flops_per_step=%lld checksum=%.6f\n",
         GEMM_NAME, steps, t1 - t0, flops_per_step, (double)last);
  return 0;
}
#endif

/* ========================================================================= */
/* Benchmark 1b: f16 storage GEMM [128, 128] @ [128, 128] (f32 accumulation) */
/* ========================================================================= */
#ifdef BENCH_GEMM_F16
#define N 128

static uint16_t f32_to_f16(float x) {
  uint32_t bits;
  memcpy(&bits, &x, sizeof(bits));
  uint32_t sign = (bits >> 16) & 0x8000u;
  uint32_t exp = (bits >> 23) & 0xFFu;
  uint32_t mant = bits & 0x7FFFFFu;
  if (exp == 255u) {
    return (uint16_t)(sign | 0x7C00u | (mant ? ((mant >> 13) | 0x0200u) : 0u));
  }
  if (exp > 142u) return (uint16_t)(sign | 0x7C00u);
  if (exp < 113u) {
    if (exp < 102u) return (uint16_t)sign;
    uint32_t full = mant | 0x800000u;
    uint32_t sh = 126u - exp;
    uint32_t h = full >> sh;
    uint32_t half_bit = 1u << (sh - 1u);
    uint32_t rem = full & ((half_bit << 1u) - 1u);
    if ((rem > half_bit || (rem == half_bit && (h & 1u))) && h < 0x7C00u) h++;
    return (uint16_t)(sign | (h & 0x7FFFu));
  }
  uint32_t h_exp = exp - 112u;
  uint32_t h_mant = mant >> 13;
  uint32_t rem = mant & 0x1FFFu;
  uint32_t base = (h_exp << 10) | h_mant;
  if ((rem > 0x1000u || (rem == 0x1000u && (h_mant & 1u))) && base < 0x7C00u) base++;
  return (uint16_t)(sign | (base & 0x7FFFu));
}

static float f16_to_f32(uint16_t bits) {
  uint32_t sign = ((uint32_t)bits & 0x8000u) << 16;
  uint32_t exp = ((uint32_t)bits >> 10) & 0x1Fu;
  uint32_t mant = (uint32_t)bits & 0x3FFu;
  uint32_t fbits;
  if (exp == 0u) {
    if (mant == 0u) {
      fbits = sign;
    } else {
      uint32_t m = mant, e = 113u;
      while ((m & 0x400u) == 0u) { m <<= 1; e--; }
      fbits = sign | (e << 23) | ((m & 0x3FFu) << 13);
    }
  } else if (exp == 31u) {
    fbits = sign | 0x7F800000u | (mant << 13);
  } else {
    fbits = sign | ((exp + 112u) << 23) | (mant << 13);
  }
  float out;
  memcpy(&out, &fbits, sizeof(out));
  return out;
}

static void gemm_f16_step(const uint16_t a_h[N * N], const float b[N][N],
                          uint16_t out_h[N * N], float *c0_out) {
  static float a[N][N], c[N][N];
  for (int i = 0; i < N; i++) {
    for (int j = 0; j < N; j++) {
      a[i][j] = f16_to_f32(a_h[i * N + j]);
      c[i][j] = 0.0f;
    }
  }
  for (int i = 0; i < N; i++) {
    for (int k = 0; k < N; k++) {
      float aik = a[i][k];
      for (int j = 0; j < N; j++) {
        c[i][j] += aik * b[k][j];
      }
    }
  }
  for (int i = 0; i < N; i++) {
    for (int j = 0; j < N; j++) {
      out_h[i * N + j] = f32_to_f16(c[i][j]);
    }
  }
  *c0_out = c[0][0];
}

int main(void) {
  static uint16_t a_h[N * N], out_h[N * N];
  static float b[N][N];
  for (int i = 0; i < N; i++) {
    for (int j = 0; j < N; j++) {
      float av = ((float)((i * 17 + j * 31) % 97) - 48.0f) * 0.01f;
      float bv = ((float)((i * 23 + j * 13) % 89) - 44.0f) * 0.01f;
      a_h[i * N + j] = f32_to_f16(av);
      b[i][j] = f16_to_f32(f32_to_f16(bv));
    }
  }

  float c0 = 0.0f;
  gemm_f16_step(a_h, b, out_h, &c0);
  float acc = c0;

  const int steps = 200;
  double t0 = now_ms();
  for (int s = 0; s < steps; s++) {
    gemm_f16_step(a_h, b, out_h, &c0);
    acc += c0;
  }
  double t1 = now_ms();

  printf("RESULT benchmark=gemm_f16 backend=c_o3 steps=%d elapsed_ms=%.3f flops_per_step=4194304 checksum=%.6f\n",
         steps, t1 - t0, (double)acc);
  return 0;
}
#endif

/* ========================================================================= */
/* Benchmark 2: Transformer (RMSNorm + Causal RoPE Attn + SwiGLU) + Titans   */
/* + reverse-mode autodiff + Muon (3 NS steps)                               */
/* Shapes: T=4, D=8, H=2 (dh=4), FFN=16, Titans[8, 8].                       */
/* ========================================================================= */
#ifdef BENCH_TRANSFORMER_TITANS
#define T_SEQ 4
#define D_MOD 8
#define H_NUM 2
#define DH (D_MOD / H_NUM)
#define FFN_H 16

static uint32_t rng_state = 42u;
static float rand_normal(float scale) {
  rng_state = rng_state * 1664525u + 1013904223u;
  float u1 = ((float)((rng_state >> 8) + 1u)) / 16777216.0f;
  rng_state = rng_state * 1664525u + 1013904223u;
  float u2 = ((float)(rng_state >> 8)) / 16777216.0f;
  return sqrtf(-2.0f * logf(u1)) * cosf(6.2831855f * u2) * scale;
}

typedef struct {
  float norm1[D_MOD];
  float wq[D_MOD][D_MOD], bq[D_MOD];
  float wk[D_MOD][D_MOD], bk[D_MOD];
  float wv[D_MOD][D_MOD], bv[D_MOD];
  float wo[D_MOD][D_MOD], bo[D_MOD];
  float norm2[D_MOD];
  float w_gate[FFN_H][D_MOD], b_gate[FFN_H];
  float w_up[FFN_H][D_MOD], b_up[FFN_H];
  float w_down[D_MOD][FFN_H], b_down[D_MOD];
} Block;

typedef struct {
  float w1[D_MOD][D_MOD], b1[D_MOD];
  float w2[D_MOD][D_MOD], b2[D_MOD];
  float s_w1[D_MOD][D_MOD], s_b1[D_MOD];
  float s_w2[D_MOD][D_MOD], s_b2[D_MOD];
} Titans;

static void rms_norm_fwd(const float w[D_MOD], const float x[T_SEQ][D_MOD],
                         float out[T_SEQ][D_MOD], float inv[T_SEQ]) {
  for (int t = 0; t < T_SEQ; t++) {
    float ms = 0.0f;
    for (int c = 0; c < D_MOD; c++) ms += x[t][c] * x[t][c];
    ms /= (float)D_MOD;
    float ir = 1.0f / sqrtf(ms + 1e-5f);
    inv[t] = ir;
    for (int c = 0; c < D_MOD; c++) out[t][c] = w[c] * x[t][c] * ir;
  }
}

static void rms_norm_bwd(const float w[D_MOD], const float x[T_SEQ][D_MOD],
                         const float inv[T_SEQ], const float dout[T_SEQ][D_MOD],
                         float dw[D_MOD], float dx[T_SEQ][D_MOD]) {
  for (int t = 0; t < T_SEQ; t++) {
    float ir = inv[t];
    float dot = 0.0f;
    for (int c = 0; c < D_MOD; c++) {
      dw[c] += dout[t][c] * x[t][c] * ir;
      dot += dout[t][c] * w[c] * x[t][c];
    }
    float coeff = dot * (ir * ir * ir) / (float)D_MOD;
    for (int c = 0; c < D_MOD; c++) {
      dx[t][c] += dout[t][c] * w[c] * ir - x[t][c] * coeff;
    }
  }
}

static void rope_apply(const float x[T_SEQ][D_MOD], float y[T_SEQ][D_MOD], int sign) {
  for (int pos = 0; pos < T_SEQ; pos++) {
    for (int c = 0; c < D_MOD; c += 2) {
      int pair = (c % DH) / 2;
      float theta = (float)pos * expf(-(2.0f * (float)pair / (float)DH) * logf(10000.0f));
      float cs = cosf(theta), sn = (float)sign * sinf(theta);
      float xe = x[pos][c], xo = x[pos][c + 1];
      y[pos][c] = xe * cs - xo * sn;
      y[pos][c + 1] = xe * sn + xo * cs;
    }
  }
}

static void linear_2d_fwd(int in_d, int out_d, const float *w, const float *b,
                          const float *x, float *y) {
  for (int t = 0; t < T_SEQ; t++) {
    for (int o = 0; o < out_d; o++) {
      float acc = b[o];
      for (int i = 0; i < in_d; i++) acc += w[o * in_d + i] * x[t * in_d + i];
      y[t * out_d + o] = acc;
    }
  }
}

static void linear_2d_bwd(int in_d, int out_d, const float *w, const float *x,
                          const float *dy, float *dw, float *db, float *dx) {
  for (int t = 0; t < T_SEQ; t++) {
    for (int o = 0; o < out_d; o++) {
      float d = dy[t * out_d + o];
      db[o] += d;
      for (int i = 0; i < in_d; i++) {
        dw[o * in_d + i] += d * x[t * in_d + i];
        dx[t * in_d + i] += d * w[o * in_d + i];
      }
    }
  }
}

static void muon_2d_update(int rows, int cols, float *p, const float *g, float *m,
                           float lr, float mom, int ns_steps) {
  /* Momentum + Nesterov + Newton-Schulz orthogonalization (rows <= 32, cols <= 32). */
  float u[32 * 32], x[32 * 32], a[32 * 32], b[32 * 32], nx[32 * 32];
  int n = rows * cols;
  float norm_sq = 0.0f;
  for (int i = 0; i < n; i++) {
    m[i] = mom * m[i] + g[i];
    u[i] = g[i] + mom * m[i];
    norm_sq += u[i] * u[i];
  }
  float inv_n = 1.0f / (sqrtf(norm_sq) + 1e-7f);
  for (int i = 0; i < n; i++) x[i] = u[i] * inv_n;

  /* Polar Express / Muon 5th-order NS iteration on X (rows x cols): A = X X^T */
  const float ca = 3.4445f, cb = -4.7750f, cc = 2.0315f;
  for (int s = 0; s < ns_steps; s++) {
    for (int i = 0; i < rows; i++) {
      for (int j = 0; j < rows; j++) {
        float acc = 0.0f;
        for (int k = 0; k < cols; k++) acc += x[i * cols + k] * x[j * cols + k];
        a[i * rows + j] = acc;
      }
    }
    for (int i = 0; i < rows; i++) {
      for (int j = 0; j < rows; j++) {
        float a2 = 0.0f;
        for (int k = 0; k < rows; k++) a2 += a[i * rows + k] * a[k * rows + j];
        b[i * rows + j] = cb * a[i * rows + j] + cc * a2;
      }
    }
    for (int i = 0; i < rows; i++) {
      for (int j = 0; j < cols; j++) {
        float bx = 0.0f;
        for (int k = 0; k < rows; k++) bx += b[i * rows + k] * x[k * cols + j];
        nx[i * cols + j] = ca * x[i * cols + j] + bx;
      }
    }
    memcpy(x, nx, (size_t)n * sizeof(float));
  }
  float scale = sqrtf((float)rows / (float)cols);
  for (int i = 0; i < n; i++) p[i] -= lr * scale * x[i];
}

static void adam_1d_update(int n, float *p, const float *g, float *m, float *v,
                           float lr, float bc1, float bc2) {
  for (int i = 0; i < n; i++) {
    m[i] = 0.9f * m[i] + 0.1f * g[i];
    v[i] = 0.999f * v[i] + 0.001f * g[i] * g[i];
    float mh = m[i] / bc1;
    float vh = v[i] / bc2;
    p[i] -= lr * mh / (sqrtf(vh) + 1e-8f);
  }
}

static float titans_step_c(Titans *mem, const float key[D_MOD],
                           const float val[D_MOD], const float query[D_MOD]) {
  float z1[D_MOD], h[D_MOD], pred[D_MOD], d_pred[D_MOD], d_h[D_MOD], d_z1[D_MOD];
  for (int r = 0; r < D_MOD; r++) {
    float s = mem->b1[r];
    for (int c = 0; c < D_MOD; c++) s += mem->w1[r][c] * key[c];
    z1[r] = s;
    h[r] = tanhf(s);
  }
  for (int r = 0; r < D_MOD; r++) {
    float s = mem->b2[r];
    for (int c = 0; c < D_MOD; c++) s += mem->w2[r][c] * h[c];
    pred[r] = s;
    d_pred[r] = s - val[r];
  }
  for (int c = 0; c < D_MOD; c++) {
    float s = 0.0f;
    for (int r = 0; r < D_MOD; r++) s += mem->w2[r][c] * d_pred[r];
    d_h[c] = s;
    d_z1[c] = s * (1.0f - h[c] * h[c]);
  }
  const float lr = 0.05f, mom = 0.9f, retain = 0.99f;
  for (int r = 0; r < D_MOD; r++) {
    mem->s_b1[r] = mom * mem->s_b1[r] - lr * d_z1[r];
    mem->b1[r] = retain * mem->b1[r] + mem->s_b1[r];
    mem->s_b2[r] = mom * mem->s_b2[r] - lr * d_pred[r];
    mem->b2[r] = retain * mem->b2[r] + mem->s_b2[r];
    for (int c = 0; c < D_MOD; c++) {
      mem->s_w1[r][c] = mom * mem->s_w1[r][c] - lr * d_z1[r] * key[c];
      mem->w1[r][c] = retain * mem->w1[r][c] + mem->s_w1[r][c];
      mem->s_w2[r][c] = mom * mem->s_w2[r][c] - lr * d_pred[r] * h[c];
      mem->w2[r][c] = retain * mem->w2[r][c] + mem->s_w2[r][c];
    }
  }
  /* Query */
  for (int r = 0; r < D_MOD; r++) {
    float s = mem->b1[r];
    for (int c = 0; c < D_MOD; c++) s += mem->w1[r][c] * query[c];
    h[r] = tanhf(s);
  }
  float out0 = mem->b2[0];
  for (int c = 0; c < D_MOD; c++) out0 += mem->w2[0][c] * h[c];
  return out0;
}

static float train_step_c(Block *b, Block *m, Block *v, float *b1p, float *b2p,
                          Titans *mem, const float x[T_SEQ][D_MOD],
                          const float target[T_SEQ][D_MOD]) {
  float h1[T_SEQ][D_MOD], inv1[T_SEQ];
  rms_norm_fwd(b->norm1, x, h1, inv1);

  float q_raw[T_SEQ][D_MOD], k_raw[T_SEQ][D_MOD], v_mat[T_SEQ][D_MOD];
  linear_2d_fwd(D_MOD, D_MOD, &b->wq[0][0], b->bq, &h1[0][0], &q_raw[0][0]);
  linear_2d_fwd(D_MOD, D_MOD, &b->wk[0][0], b->bk, &h1[0][0], &k_raw[0][0]);
  linear_2d_fwd(D_MOD, D_MOD, &b->wv[0][0], b->bv, &h1[0][0], &v_mat[0][0]);

  float q_rot[T_SEQ][D_MOD], k_rot[T_SEQ][D_MOD];
  rope_apply(q_raw, q_rot, +1);
  rope_apply(k_raw, k_rot, +1);

  float probs[H_NUM][T_SEQ][T_SEQ];
  float concat[T_SEQ][D_MOD];
  float scale = 1.0f / sqrtf((float)DH);
  for (int hi = 0; hi < H_NUM; hi++) {
    int base = hi * DH;
    for (int qi = 0; qi < T_SEQ; qi++) {
      float top = -1e9f;
      float sc[T_SEQ];
      for (int ki = 0; ki <= qi; ki++) {
        float dot = 0.0f;
        for (int c = 0; c < DH; c++) dot += q_rot[qi][base + c] * k_rot[ki][base + c];
        sc[ki] = dot * scale;
        if (sc[ki] > top) top = sc[ki];
      }
      float z = 0.0f;
      for (int ki = 0; ki < T_SEQ; ki++) {
        probs[hi][qi][ki] = (ki <= qi) ? expf(sc[ki] - top) : 0.0f;
        z += probs[hi][qi][ki];
      }
      for (int ki = 0; ki < T_SEQ; ki++) probs[hi][qi][ki] /= z;
      for (int c = 0; c < DH; c++) {
        float acc = 0.0f;
        for (int ki = 0; ki <= qi; ki++) acc += probs[hi][qi][ki] * v_mat[ki][base + c];
        concat[qi][base + c] = acc;
      }
    }
  }

  float attn_out[T_SEQ][D_MOD], res1[T_SEQ][D_MOD];
  linear_2d_fwd(D_MOD, D_MOD, &b->wo[0][0], b->bo, &concat[0][0], &attn_out[0][0]);
  for (int t = 0; t < T_SEQ; t++)
    for (int c = 0; c < D_MOD; c++) res1[t][c] = x[t][c] + attn_out[t][c];

  float h2[T_SEQ][D_MOD], inv2[T_SEQ];
  rms_norm_fwd(b->norm2, res1, h2, inv2);

  float g_pre[T_SEQ][FFN_H], u_pre[T_SEQ][FFN_H], f_mid[T_SEQ][FFN_H], f_out[T_SEQ][D_MOD];
  linear_2d_fwd(D_MOD, FFN_H, &b->w_gate[0][0], b->b_gate, &h2[0][0], &g_pre[0][0]);
  linear_2d_fwd(D_MOD, FFN_H, &b->w_up[0][0], b->b_up, &h2[0][0], &u_pre[0][0]);
  for (int t = 0; t < T_SEQ; t++) {
    for (int j = 0; j < FFN_H; j++) {
      float sig = 1.0f / (1.0f + expf(-g_pre[t][j]));
      f_mid[t][j] = (g_pre[t][j] * sig) * u_pre[t][j];
    }
  }
  linear_2d_fwd(FFN_H, D_MOD, &b->w_down[0][0], b->b_down, &f_mid[0][0], &f_out[0][0]);

  float loss = 0.0f;
  float dout[T_SEQ][D_MOD];
  for (int t = 0; t < T_SEQ; t++) {
    for (int c = 0; c < D_MOD; c++) {
      float diff = (res1[t][c] + f_out[t][c]) - target[t][c];
      loss += diff * diff;
      dout[t][c] = 2.0f * diff / (float)(T_SEQ * D_MOD);
    }
  }
  loss /= (float)(T_SEQ * D_MOD);

  /* Backward pass */
  Block g;
  memset(&g, 0, sizeof(g));
  float df_mid[T_SEQ][FFN_H] = {{0}}, dg_pre[T_SEQ][FFN_H] = {{0}}, du_pre[T_SEQ][FFN_H] = {{0}};
  float dh2[T_SEQ][D_MOD] = {{0}}, dres1[T_SEQ][D_MOD];
  memcpy(dres1, dout, sizeof(dres1));
  linear_2d_bwd(FFN_H, D_MOD, &b->w_down[0][0], &f_mid[0][0], &dout[0][0],
                &g.w_down[0][0], g.b_down, &df_mid[0][0]);
  for (int t = 0; t < T_SEQ; t++) {
    for (int j = 0; j < FFN_H; j++) {
      float gp = g_pre[t][j];
      float sig = 1.0f / (1.0f + expf(-gp));
      float silu = gp * sig;
      float dsilu = sig * (1.0f + gp * (1.0f - sig));
      dg_pre[t][j] = df_mid[t][j] * u_pre[t][j] * dsilu;
      du_pre[t][j] = df_mid[t][j] * silu;
    }
  }
  linear_2d_bwd(D_MOD, FFN_H, &b->w_gate[0][0], &h2[0][0], &dg_pre[0][0],
                &g.w_gate[0][0], g.b_gate, &dh2[0][0]);
  linear_2d_bwd(D_MOD, FFN_H, &b->w_up[0][0], &h2[0][0], &du_pre[0][0],
                &g.w_up[0][0], g.b_up, &dh2[0][0]);
  rms_norm_bwd(b->norm2, res1, inv2, dh2, g.norm2, dres1);

  float dconcat[T_SEQ][D_MOD] = {{0}};
  linear_2d_bwd(D_MOD, D_MOD, &b->wo[0][0], &concat[0][0], &dres1[0][0],
                &g.wo[0][0], g.bo, &dconcat[0][0]);

  float dq_rot[T_SEQ][D_MOD] = {{0}}, dk_rot[T_SEQ][D_MOD] = {{0}}, dv_mat[T_SEQ][D_MOD] = {{0}};
  for (int hi = 0; hi < H_NUM; hi++) {
    int base = hi * DH;
    for (int qi = 0; qi < T_SEQ; qi++) {
      float dp[T_SEQ] = {0};
      float dot_dp_p = 0.0f;
      for (int ki = 0; ki <= qi; ki++) {
        float acc = 0.0f;
        for (int c = 0; c < DH; c++) {
          acc += dconcat[qi][base + c] * v_mat[ki][base + c];
          dv_mat[ki][base + c] += probs[hi][qi][ki] * dconcat[qi][base + c];
        }
        dp[ki] = acc;
        dot_dp_p += acc * probs[hi][qi][ki];
      }
      for (int ki = 0; ki <= qi; ki++) {
        float ds = probs[hi][qi][ki] * (dp[ki] - dot_dp_p) * scale;
        for (int c = 0; c < DH; c++) {
          dq_rot[qi][base + c] += ds * k_rot[ki][base + c];
          dk_rot[ki][base + c] += ds * q_rot[qi][base + c];
        }
      }
    }
  }
  float dq_raw[T_SEQ][D_MOD], dk_raw[T_SEQ][D_MOD];
  rope_apply(dq_rot, dq_raw, -1);
  rope_apply(dk_rot, dk_raw, -1);

  float dh1[T_SEQ][D_MOD] = {{0}}, dx_unused[T_SEQ][D_MOD] = {{0}};
  linear_2d_bwd(D_MOD, D_MOD, &b->wq[0][0], &h1[0][0], &dq_raw[0][0], &g.wq[0][0], g.bq, &dh1[0][0]);
  linear_2d_bwd(D_MOD, D_MOD, &b->wk[0][0], &h1[0][0], &dk_raw[0][0], &g.wk[0][0], g.bk, &dh1[0][0]);
  linear_2d_bwd(D_MOD, D_MOD, &b->wv[0][0], &h1[0][0], &dv_mat[0][0], &g.wv[0][0], g.bv, &dh1[0][0]);
  rms_norm_bwd(b->norm1, x, inv1, dh1, g.norm1, dx_unused);

  /* Muon optimizer step (3 NS steps for 2D weights, AdamW for 1D biases/norms) */
  *b1p *= 0.9f;
  *b2p *= 0.999f;
  float bc1 = 1.0f - *b1p, bc2 = 1.0f - *b2p;
  muon_2d_update(D_MOD, D_MOD, &b->wq[0][0], &g.wq[0][0], &m->wq[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(D_MOD, D_MOD, &b->wk[0][0], &g.wk[0][0], &m->wk[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(D_MOD, D_MOD, &b->wv[0][0], &g.wv[0][0], &m->wv[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(D_MOD, D_MOD, &b->wo[0][0], &g.wo[0][0], &m->wo[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(FFN_H, D_MOD, &b->w_gate[0][0], &g.w_gate[0][0], &m->w_gate[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(FFN_H, D_MOD, &b->w_up[0][0], &g.w_up[0][0], &m->w_up[0][0], 0.01f, 0.95f, 3);
  muon_2d_update(D_MOD, FFN_H, &b->w_down[0][0], &g.w_down[0][0], &m->w_down[0][0], 0.01f, 0.95f, 3);
  adam_1d_update(D_MOD, b->norm1, g.norm1, m->norm1, v->norm1, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->norm2, g.norm2, m->norm2, v->norm2, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->bq, g.bq, m->bq, v->bq, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->bk, g.bk, m->bk, v->bk, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->bv, g.bv, m->bv, v->bv, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->bo, g.bo, m->bo, v->bo, 0.001f, bc1, bc2);
  adam_1d_update(FFN_H, b->b_gate, g.b_gate, m->b_gate, v->b_gate, 0.001f, bc1, bc2);
  adam_1d_update(FFN_H, b->b_up, g.b_up, m->b_up, v->b_up, 0.001f, bc1, bc2);
  adam_1d_update(D_MOD, b->b_down, g.b_down, m->b_down, v->b_down, 0.001f, bc1, bc2);

  /* Titans online fast-weight memory step */
  float k_vec[D_MOD] = {0}, v_vec[D_MOD] = {0};
  for (int c = 0; c < D_MOD; c++) {
    for (int t = 0; t < T_SEQ; t++) {
      k_vec[c] += x[t][c];
      v_vec[c] += target[t][c];
    }
    k_vec[c] /= (float)T_SEQ;
    v_vec[c] /= (float)T_SEQ;
  }
  float mem0 = titans_step_c(mem, k_vec, v_vec, k_vec);
  return loss + mem0;
}

int main(void) {
  static Block b, m, v;
  static Titans mem;
  memset(&b, 0, sizeof(b));
  memset(&m, 0, sizeof(m));
  memset(&v, 0, sizeof(v));
  memset(&mem, 0, sizeof(mem));
  for (int c = 0; c < D_MOD; c++) { b.norm1[c] = 1.0f; b.norm2[c] = 1.0f; }
  float sx = sqrtf(2.0f / (float)(D_MOD + D_MOD));
  float sk = sqrtf(2.0f / (float)D_MOD);
  float sh = sqrtf(2.0f / (float)FFN_H);
  for (int r = 0; r < D_MOD; r++) {
    for (int c = 0; c < D_MOD; c++) {
      b.wq[r][c] = rand_normal(sx);
      b.wk[r][c] = rand_normal(sx);
      b.wv[r][c] = rand_normal(sx);
      b.wo[r][c] = rand_normal(sx);
      mem.w1[r][c] = rand_normal(sx);
      mem.w2[r][c] = rand_normal(sx);
    }
  }
  for (int r = 0; r < FFN_H; r++)
    for (int c = 0; c < D_MOD; c++) {
      b.w_gate[r][c] = rand_normal(sk);
      b.w_up[r][c] = rand_normal(sk);
    }
  for (int r = 0; r < D_MOD; r++)
    for (int c = 0; c < FFN_H; c++) b.w_down[r][c] = rand_normal(sh);

  float x[T_SEQ][D_MOD], target[T_SEQ][D_MOD];
  for (int t = 0; t < T_SEQ; t++) {
    for (int c = 0; c < D_MOD; c++) {
      x[t][c] = ((float)((t * 19 + c * 7) % 31) - 15.0f) * 0.05f;
      target[t][c] = ((float)((t * 11 + c * 13) % 29) - 14.0f) * 0.05f;
    }
  }

  float b1p = 1.0f, b2p = 1.0f;
  float acc = train_step_c(&b, &m, &v, &b1p, &b2p, &mem, x, target);

  const int steps = 5000;
  double t0 = now_ms();
  for (int s = 0; s < steps; s++) {
    acc += train_step_c(&b, &m, &v, &b1p, &b2p, &mem, x, target);
  }
  double t1 = now_ms();

  printf("RESULT benchmark=transformer_titans backend=c_o3 steps=%d elapsed_ms=%.3f flops_per_step=0 checksum=%.6f\n",
         steps, t1 - t0, (double)acc);
  return 0;
}
#endif

/* ========================================================================= */
/* Benchmark 3: Predictive Coding settle_until + local weight update step    */
/* Hierarchy: PcNet[64, 64, 32], max_steps=20, tol=0.0001.                   */
/* ========================================================================= */
#ifdef BENCH_PC_SETTLE
#define PC_I 64
#define PC_H 64
#define PC_O 32

static uint32_t rng_state = 7u;
static float rand_normal(float scale) {
  rng_state = rng_state * 1664525u + 1013904223u;
  float u1 = ((float)((rng_state >> 8) + 1u)) / 16777216.0f;
  rng_state = rng_state * 1664525u + 1013904223u;
  float u2 = ((float)(rng_state >> 8)) / 16777216.0f;
  return sqrtf(-2.0f * logf(u1)) * cosf(6.2831855f * u2) * scale;
}

typedef struct {
  float w1[PC_H][PC_I], b1[PC_H];
  float w2[PC_O][PC_H], b2[PC_O];
} PcNet;

static float pc_step_c(PcNet *m, const float input[PC_I], const float target[PC_O],
                       long *settle_iters_out) {
  float mu1[PC_H], hidden[PC_H], h_act[PC_H], pred[PC_O], e1[PC_H], e2[PC_O];
  for (int r = 0; r < PC_H; r++) {
    float s = m->b1[r];
    for (int c = 0; c < PC_I; c++) s += m->w1[r][c] * input[c];
    mu1[r] = s;
    hidden[r] = s;
    h_act[r] = tanhf(s);
  }
  float cur_energy = 0.0f;
  for (int r = 0; r < PC_O; r++) {
    float s = m->b2[r];
    for (int c = 0; c < PC_H; c++) s += m->w2[r][c] * h_act[c];
    pred[r] = s;
    float d = target[r] - s;
    cur_energy += 0.5f * d * d;
  }

  long iters = 0;
  for (int k = 0; k < 20; k++) {
    if (cur_energy <= 0.0001f) break;
    iters = k + 1;
    for (int j = 0; j < PC_H; j++) {
      e1[j] = hidden[j] - mu1[j];
      h_act[j] = tanhf(hidden[j]);
    }
    for (int r = 0; r < PC_O; r++) e2[r] = target[r] - pred[r];
    for (int j = 0; j < PC_H; j++) {
      float back = 0.0f;
      for (int r = 0; r < PC_O; r++) back += m->w2[r][j] * e2[r];
      hidden[j] -= 0.1f * (e1[j] - (1.0f - h_act[j] * h_act[j]) * back);
    }
    cur_energy = 0.0f;
    for (int j = 0; j < PC_H; j++) {
      float d = hidden[j] - mu1[j];
      cur_energy += 0.5f * d * d;
      h_act[j] = tanhf(hidden[j]);
    }
    for (int r = 0; r < PC_O; r++) {
      float s = m->b2[r];
      for (int c = 0; c < PC_H; c++) s += m->w2[r][c] * h_act[c];
      pred[r] = s;
      float d = target[r] - s;
      cur_energy += 0.5f * d * d;
    }
  }
  *settle_iters_out += iters;

  /* Local weight update: w -= lr * (-err * pre^T) = w + lr * err * pre^T */
  for (int j = 0; j < PC_H; j++) {
    e1[j] = hidden[j] - mu1[j];
    h_act[j] = tanhf(hidden[j]);
  }
  for (int r = 0; r < PC_O; r++) e2[r] = target[r] - pred[r];
  const float lr = 0.01f;
  for (int r = 0; r < PC_H; r++) {
    m->b1[r] += lr * e1[r];
    for (int c = 0; c < PC_I; c++) m->w1[r][c] += lr * e1[r] * input[c];
  }
  for (int r = 0; r < PC_O; r++) {
    m->b2[r] += lr * e2[r];
    for (int c = 0; c < PC_H; c++) m->w2[r][c] += lr * e2[r] * h_act[c];
  }
  return cur_energy;
}

static void make_pc_sample(int step_idx, float input[PC_I], float target[PC_O]) {
  int s_in = step_idx % 41;
  int s_tgt = step_idx % 29;
  for (int i = 0; i < PC_I; i++) {
    input[i] = ((float)((i * 17 + s_in * 7 + 5) % 41) - 20.0f) * 0.04f;
  }
  for (int i = 0; i < PC_O; i++) {
    target[i] = ((float)((i * 13 + s_tgt * 11 + 3) % 29) - 14.0f) * 0.05f;
  }
}

int main(void) {
  static PcNet m;
  memset(&m, 0, sizeof(m));
  float s1 = sqrtf(2.0f / (float)PC_I);
  float s2 = sqrtf(2.0f / (float)PC_H);
  for (int r = 0; r < PC_H; r++)
    for (int c = 0; c < PC_I; c++) m.w1[r][c] = rand_normal(s1);
  for (int r = 0; r < PC_O; r++)
    for (int c = 0; c < PC_H; c++) m.w2[r][c] = rand_normal(s2);

  float input[PC_I], target[PC_O];
  long warmup_iters = 0;
  make_pc_sample(0, input, target);
  float acc = pc_step_c(&m, input, target, &warmup_iters);

  const int steps = 2000;
  long total_settle_iters = 0;
  double t0 = now_ms();
  for (int s = 0; s < steps; s++) {
    make_pc_sample(s + 1, input, target);
    acc += pc_step_c(&m, input, target, &total_settle_iters);
  }
  double t1 = now_ms();

  printf("RESULT benchmark=pc_settle backend=c_o3 steps=%d elapsed_ms=%.3f flops_per_step=0 settle_iters=%ld checksum=%.6f\n",
         steps, t1 - t0, total_settle_iters, (double)acc);
  return 0;
}
#endif
