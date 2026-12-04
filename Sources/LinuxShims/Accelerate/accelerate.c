// Linux implementations of the vDSP and vForce functions declared in include/Accelerate.h.
// Each follows Apple's documented definition, scaling and argument order.
#include "Accelerate.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

// MARK: FFT

struct OpaqueFFTSetup {
    vDSP_Length log2max;
    /// cos/sin(2π·j/Nmax) for j < Nmax/2, Nmax = 2^log2max.
    float *cosT;
    float *sinT;
};

FFTSetup vDSP_create_fftsetup(vDSP_Length log2n, FFTRadix radix) {
    if (radix != kFFTRadix2 || log2n > 30) return NULL;
    struct OpaqueFFTSetup *s = malloc(sizeof *s);
    if (!s) return NULL;
    size_t half = log2n == 0 ? 1 : ((size_t)1 << log2n) / 2;
    s->log2max = log2n;
    s->cosT = malloc(half * sizeof(float));
    s->sinT = malloc(half * sizeof(float));
    if (!s->cosT || !s->sinT) { free(s->cosT); free(s->sinT); free(s); return NULL; }
    double nmax = (double)((size_t)1 << log2n);
    for (size_t j = 0; j < half; j++) {
        double a = 2.0 * M_PI * (double)j / nmax;
        s->cosT[j] = (float)cos(a);
        s->sinT[j] = (float)sin(a);
    }
    return s;
}

void vDSP_destroy_fftsetup(FFTSetup setup) {
    if (!setup) return;
    free(setup->cosT);
    free(setup->sinT);
    free(setup);
}

/// In-place iterative radix-2 FFT on contiguous split arrays. sign −1 forward, +1 inverse.
static void fft_core(const struct OpaqueFFTSetup *s, float *re, float *im, vDSP_Length log2n, int sign) {
    size_t n = (size_t)1 << log2n;
    if (n < 2) return;
    // Bit-reverse permutation.
    for (size_t i = 1, j = 0; i < n; i++) {
        size_t bit = n >> 1;
        for (; j & bit; bit >>= 1) j ^= bit;
        j ^= bit;
        if (i < j) {
            float t = re[i]; re[i] = re[j]; re[j] = t;
            t = im[i]; im[i] = im[j]; im[j] = t;
        }
    }
    size_t stepShift = s->log2max;   // twiddle stride = Nmax / len
    for (size_t len = 2, lg = 1; len <= n; len <<= 1, lg++) {
        size_t halfLen = len >> 1;
        size_t stride = (size_t)1 << (stepShift - lg);
        for (size_t k = 0; k < halfLen; k++) {
            float wr = s->cosT[k * stride];
            float wi = (float)sign * s->sinT[k * stride];
            for (size_t i = k; i < n; i += len) {
                size_t j = i + halfLen;
                float tr = re[j] * wr - im[j] * wi;
                float ti = re[j] * wi + im[j] * wr;
                re[j] = re[i] - tr; im[j] = im[i] - ti;
                re[i] += tr; im[i] += ti;
            }
        }
    }
}

/// Runs `fft_core` on a strided split vector, through a scratch copy when the stride is not 1.
static void fft_strided(const struct OpaqueFFTSetup *s, const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length log2n, int sign) {
    size_t n = (size_t)1 << log2n;
    if (ic == 1) { fft_core(s, c->realp, c->imagp, log2n, sign); return; }
    float *re = malloc(n * sizeof(float)), *im = malloc(n * sizeof(float));
    if (!re || !im) { free(re); free(im); return; }
    for (size_t i = 0; i < n; i++) { re[i] = c->realp[i * ic]; im[i] = c->imagp[i * ic]; }
    fft_core(s, re, im, log2n, sign);
    for (size_t i = 0; i < n; i++) { c->realp[i * ic] = re[i]; c->imagp[i * ic] = im[i]; }
    free(re); free(im);
}

void vDSP_fft_zip(FFTSetup setup, const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length log2n, FFTDirection direction) {
    if (log2n > setup->log2max) return;
    fft_strided(setup, c, ic, log2n, direction == kFFTDirection_Forward ? -1 : 1);
}

void vDSP_fft_zrip(FFTSetup setup, const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length log2n, FFTDirection direction) {
    if (log2n < 1 || log2n > setup->log2max) return;
    size_t m = (size_t)1 << (log2n - 1);      // complex points
    size_t twStride = (size_t)1 << (setup->log2max - log2n);   // W_N^k = table[k·twStride]
    float *re = c->realp, *im = c->imagp;
    float *sre = NULL, *sim = NULL;
    if (ic != 1) {
        sre = malloc(m * sizeof(float)); sim = malloc(m * sizeof(float));
        if (!sre || !sim) { free(sre); free(sim); return; }
        for (size_t i = 0; i < m; i++) { sre[i] = re[i * ic]; sim[i] = im[i * ic]; }
        re = sre; im = sim;
    }
    if (direction == kFFTDirection_Forward) {
        fft_core(setup, re, im, log2n - 1, -1);
        // Z = FFT_M(even + i·odd); 2X[k] = (Z[k] + Z*[M−k]) − i·(Z[k] − Z*[M−k])·W^k.
        float z0r = re[0], z0i = im[0];
        re[0] = 2.0f * (z0r + z0i);   // 2·X[0]
        im[0] = 2.0f * (z0r - z0i);   // 2·X[M]
        for (size_t k = 1; k <= m / 2; k++) {
            size_t q = m - k;
            float ar = re[k], ai = im[k], br = re[q], bi = im[q];
            float wr = setup->cosT[k * twStride], wi = -setup->sinT[k * twStride];   // e^{−2πik/N}
            // k: S = Z[k] + conj(Z[q]), D = Z[k] − conj(Z[q]).
            float sr = ar + br, si = ai - bi, dr = ar - br, di = ai + bi;
            // −i·D·W
            float dwr = dr * wr - di * wi, dwi = dr * wi + di * wr;
            float xr = sr + dwi, xi = si - dwr;
            // q: S' = Z[q] + conj(Z[k]), D' = Z[q] − conj(Z[k]), W^q = −conj(W^k).
            float sr2 = br + ar, si2 = bi - ai, dr2 = br - ar, di2 = bi + ai;
            float w2r = -wr, w2i = wi;
            float dw2r = dr2 * w2r - di2 * w2i, dw2i = dr2 * w2i + di2 * w2r;
            float yr = sr2 + dw2i, yi = si2 - dw2r;
            re[k] = xr; im[k] = xi;
            if (q != k) { re[q] = yr; im[q] = yi; }
        }
    } else {
        // Z'[k] = (Y[k] + Y*[M−k]) + i·(Y[k] − Y*[M−k])·conj(W^k); x = unscaled IFFT_M(Z').
        float y0 = re[0], ym = im[0];
        re[0] = y0 + ym;
        im[0] = y0 - ym;
        for (size_t k = 1; k <= m / 2; k++) {
            size_t q = m - k;
            float ar = re[k], ai = im[k], br = re[q], bi = im[q];
            float wr = setup->cosT[k * twStride], wi = setup->sinT[k * twStride];   // conj(W^k) = e^{+2πik/N}
            float sr = ar + br, si = ai - bi, dr = ar - br, di = ai + bi;
            float dwr = dr * wr - di * wi, dwi = dr * wi + di * wr;
            float xr = sr - dwi, xi = si + dwr;   // + i·(D·cW)
            // conj(W^q) = −W^k
            float sr2 = br + ar, si2 = bi - ai, dr2 = br - ar, di2 = bi + ai;
            float w2r = -wr, w2i = wi;
            float dw2r = dr2 * w2r - di2 * w2i, dw2i = dr2 * w2i + di2 * w2r;
            float yr = sr2 - dw2i, yi = si2 + dw2r;
            re[k] = xr; im[k] = xi;
            if (q != k) { re[q] = yr; im[q] = yi; }
        }
        fft_core(setup, re, im, log2n - 1, 1);
    }
    if (sre) {
        for (size_t i = 0; i < m; i++) { c->realp[i * ic] = sre[i]; c->imagp[i * ic] = sim[i]; }
        free(sre); free(sim);
    }
}

struct vDSP_DFT_SetupStruct {
    vDSP_Length n;
    int sign;
    /// Power-of-two lengths run on an FFT setup; others on a table of e^{±2πij/n}.
    FFTSetup fft;
    vDSP_Length log2n;
    float *cosT, *sinT;
};

vDSP_DFT_Setup vDSP_DFT_zop_CreateSetup(vDSP_DFT_Setup previous, vDSP_Length length, vDSP_DFT_Direction direction) {
    (void)previous;
    if (length == 0) return NULL;
    struct vDSP_DFT_SetupStruct *s = calloc(1, sizeof *s);
    if (!s) return NULL;
    s->n = length;
    s->sign = direction == vDSP_DFT_FORWARD ? -1 : 1;
    if ((length & (length - 1)) == 0) {
        vDSP_Length lg = 0;
        while (((vDSP_Length)1 << lg) < length) lg++;
        s->log2n = lg;
        s->fft = vDSP_create_fftsetup(lg, kFFTRadix2);
        if (!s->fft) { free(s); return NULL; }
    } else {
        s->cosT = malloc(length * sizeof(float));
        s->sinT = malloc(length * sizeof(float));
        if (!s->cosT || !s->sinT) { free(s->cosT); free(s->sinT); free(s); return NULL; }
        for (vDSP_Length j = 0; j < length; j++) {
            double a = 2.0 * M_PI * (double)j / (double)length;
            s->cosT[j] = (float)cos(a);
            s->sinT[j] = (float)sin(a);
        }
    }
    return s;
}

void vDSP_DFT_Execute(const struct vDSP_DFT_SetupStruct *s, const float *ir, const float *ii, float *or_, float *oi) {
    vDSP_Length n = s->n;
    if (s->fft) {
        if (or_ != ir) memmove(or_, ir, n * sizeof(float));
        if (oi != ii) memmove(oi, ii, n * sizeof(float));
        fft_core(s->fft, or_, oi, s->log2n, s->sign);
        return;
    }
    float *tr = malloc(n * sizeof(float)), *ti = malloc(n * sizeof(float));
    if (!tr || !ti) { free(tr); free(ti); return; }
    for (vDSP_Length k = 0; k < n; k++) {
        double accR = 0, accI = 0;
        vDSP_Length idx = 0;
        for (vDSP_Length j = 0; j < n; j++) {
            float c = s->cosT[idx], sn = (float)s->sign * s->sinT[idx];
            accR += (double)(ir[j] * c - ii[j] * sn);
            accI += (double)(ir[j] * sn + ii[j] * c);
            idx += k; if (idx >= n) idx -= n;
        }
        tr[k] = (float)accR; ti[k] = (float)accI;
    }
    memcpy(or_, tr, n * sizeof(float));
    memcpy(oi, ti, n * sizeof(float));
    free(tr); free(ti);
}

void vDSP_DFT_DestroySetup(vDSP_DFT_Setup setup) {
    if (!setup) return;
    vDSP_destroy_fftsetup(setup->fft);
    free(setup->cosT);
    free(setup->sinT);
    free(setup);
}

// MARK: Complex layout

void vDSP_ctoz(const DSPComplex *c, vDSP_Stride ic, const DSPSplitComplex *z, vDSP_Stride iz, vDSP_Length n) {
    const float *f = (const float *)c;
    for (vDSP_Length i = 0; i < n; i++) {
        z->realp[i * iz] = f[i * ic];
        z->imagp[i * iz] = f[i * ic + 1];
    }
}

void vDSP_ztoc(const DSPSplitComplex *z, vDSP_Stride iz, DSPComplex *c, vDSP_Stride ic, vDSP_Length n) {
    float *f = (float *)c;
    for (vDSP_Length i = 0; i < n; i++) {
        f[i * ic] = z->realp[i * iz];
        f[i * ic + 1] = z->imagp[i * iz];
    }
}

// MARK: Complex vectors

void vDSP_zvmags(const DSPSplitComplex *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) {
        float r = a->realp[i * ia], m = a->imagp[i * ia];
        c[i * ic] = r * r + m * m;
    }
}

void vDSP_zvabs(const DSPSplitComplex *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = hypotf(a->realp[i * ia], a->imagp[i * ia]);
}

void vDSP_zvmul(const DSPSplitComplex *a, vDSP_Stride ia, const DSPSplitComplex *b, vDSP_Stride ib,
                const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length n, int conjugate) {
    float s = conjugate == -1 ? -1.0f : 1.0f;
    for (vDSP_Length i = 0; i < n; i++) {
        float ar = a->realp[i * ia], ai = s * a->imagp[i * ia];
        float br = b->realp[i * ib], bi = b->imagp[i * ib];
        c->realp[i * ic] = ar * br - ai * bi;
        c->imagp[i * ic] = ar * bi + ai * br;
    }
}

void vDSP_zvzsml(const DSPSplitComplex *a, vDSP_Stride ia, const DSPSplitComplex *b,
                 const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length n) {
    float br = b->realp[0], bi = b->imagp[0];
    for (vDSP_Length i = 0; i < n; i++) {
        float ar = a->realp[i * ia], ai = a->imagp[i * ia];
        c->realp[i * ic] = ar * br - ai * bi;
        c->imagp[i * ic] = ar * bi + ai * br;
    }
}

// MARK: Filters

void vDSP_conv(const float *a, vDSP_Stride ia, const float *f, vDSP_Stride ifs, float *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p) {
    for (vDSP_Length i = 0; i < n; i++) {
        float acc = 0;
        const float *x = a + (vDSP_Stride)i * ia;
        for (vDSP_Length k = 0; k < p; k++) acc += x[(vDSP_Stride)k * ia] * f[(vDSP_Stride)k * ifs];
        c[(vDSP_Stride)i * ic] = acc;
    }
}

void vDSP_convD(const double *a, vDSP_Stride ia, const double *f, vDSP_Stride ifs, double *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p) {
    for (vDSP_Length i = 0; i < n; i++) {
        double acc = 0;
        const double *x = a + (vDSP_Stride)i * ia;
        for (vDSP_Length k = 0; k < p; k++) acc += x[(vDSP_Stride)k * ia] * f[(vDSP_Stride)k * ifs];
        c[(vDSP_Stride)i * ic] = acc;
    }
}

void vDSP_desamp(const float *a, vDSP_Stride df, const float *f, float *c, vDSP_Length n, vDSP_Length p) {
    for (vDSP_Length i = 0; i < n; i++) {
        const float *x = a + (vDSP_Stride)i * df;
        float acc = 0;
        for (vDSP_Length k = 0; k < p; k++) acc += x[k] * f[k];
        c[i] = acc;
    }
}

// MARK: Reductions

void vDSP_sve(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    float s = 0;
    for (vDSP_Length i = 0; i < n; i++) s += a[i * ia];
    *c = s;
}

void vDSP_sveD(const double *a, vDSP_Stride ia, double *c, vDSP_Length n) {
    double s = 0;
    for (vDSP_Length i = 0; i < n; i++) s += a[i * ia];
    *c = s;
}

void vDSP_svesq(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    float s = 0;
    for (vDSP_Length i = 0; i < n; i++) s += a[i * ia] * a[i * ia];
    *c = s;
}

void vDSP_meanv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    if (n == 0) { *c = NAN; return; }
    float s; vDSP_sve(a, ia, &s, n);
    *c = s / (float)n;
}

void vDSP_measqv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    if (n == 0) { *c = NAN; return; }
    float s; vDSP_svesq(a, ia, &s, n);
    *c = s / (float)n;
}

void vDSP_dotpr(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Length n) {
    float s = 0;
    for (vDSP_Length i = 0; i < n; i++) s += a[i * ia] * b[i * ib];
    *c = s;
}

void vDSP_maxv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    float m = -INFINITY;
    for (vDSP_Length i = 0; i < n; i++) if (a[i * ia] > m) m = a[i * ia];
    *c = m;
}

void vDSP_minv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    float m = INFINITY;
    for (vDSP_Length i = 0; i < n; i++) if (a[i * ia] < m) m = a[i * ia];
    *c = m;
}

void vDSP_maxmgv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n) {
    float m = 0;
    for (vDSP_Length i = 0; i < n; i++) { float v = fabsf(a[i * ia]); if (v > m) m = v; }
    *c = m;
}

void vDSP_maxvi(const float *a, vDSP_Stride ia, float *c, vDSP_Length *idx, vDSP_Length n) {
    float m = -INFINITY;
    vDSP_Length at = 0;
    for (vDSP_Length i = 0; i < n; i++) if (a[i * ia] > m) { m = a[i * ia]; at = i * (vDSP_Length)ia; }
    *c = m;
    *idx = at;
}

// MARK: Element-wise

void vDSP_vclr(float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = 0;
}

void vDSP_vadd(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] + b[i * ib];
}

void vDSP_vsub(const float *b, vDSP_Stride ib, const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] - b[i * ib];
}

void vDSP_vmul(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] * b[i * ib];
}

void vDSP_vmulD(const double *a, vDSP_Stride ia, const double *b, vDSP_Stride ib, double *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] * b[i * ib];
}

void vDSP_vdiv(const float *b, vDSP_Stride ib, const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] / b[i * ib];
}

void vDSP_vdivD(const double *b, vDSP_Stride ib, const double *a, vDSP_Stride ia, double *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] / b[i * ib];
}

void vDSP_vsadd(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n) {
    float s = *b;
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] + s;
}

void vDSP_vsmul(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n) {
    float s = *b;
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] * s;
}

void vDSP_vsmulD(const double *a, vDSP_Stride ia, const double *b, double *c, vDSP_Stride ic, vDSP_Length n) {
    double s = *b;
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] * s;
}

void vDSP_vsdiv(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n) {
    float s = *b;
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] / s;
}

void vDSP_vma(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, float *d, vDSP_Stride id, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) d[i * id] = a[i * ia] * b[i * ib] + c[i * ic];
}

void vDSP_vsma(const float *a, vDSP_Stride ia, const float *b, const float *c, vDSP_Stride ic, float *d, vDSP_Stride id, vDSP_Length n) {
    float s = *b;
    for (vDSP_Length i = 0; i < n; i++) d[i * id] = a[i * ia] * s + c[i * ic];
}

void vDSP_vsmsma(const float *a, vDSP_Stride ia, const float *b, const float *c, vDSP_Stride ic, const float *d, float *e, vDSP_Stride ie, vDSP_Length n) {
    float sb = *b, sd = *d;
    for (vDSP_Length i = 0; i < n; i++) e[i * ie] = a[i * ia] * sb + c[i * ic] * sd;
}

void vDSP_vmma(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, const float *d, vDSP_Stride id, float *e, vDSP_Stride ie, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) e[i * ie] = a[i * ia] * b[i * ib] + c[i * ic] * d[i * id];
}

void vDSP_vmmsb(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, const float *d, vDSP_Stride id, float *e, vDSP_Stride ie, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) e[i * ie] = a[i * ia] * b[i * ib] - c[i * ic] * d[i * id];
}

void vDSP_vsq(const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[i * ia] * a[i * ia];
}

void vDSP_vneg(const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = -a[i * ia];
}

void vDSP_vmax(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) { float x = a[i * ia], y = b[i * ib]; c[i * ic] = x > y ? x : y; }
}

void vDSP_vmin(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) { float x = a[i * ia], y = b[i * ib]; c[i * ic] = x < y ? x : y; }
}

void vDSP_vthr(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n) {
    float t = *b;
    for (vDSP_Length i = 0; i < n; i++) { float x = a[i * ia]; c[i * ic] = x < t ? t : x; }
}

void vDSP_vthrD(const double *a, vDSP_Stride ia, const double *b, double *c, vDSP_Stride ic, vDSP_Length n) {
    double t = *b;
    for (vDSP_Length i = 0; i < n; i++) { double x = a[i * ia]; c[i * ic] = x < t ? t : x; }
}

void vDSP_vclip(const float *a, vDSP_Stride ia, const float *low, const float *high, float *d, vDSP_Stride id, vDSP_Length n) {
    float lo = *low, hi = *high;
    for (vDSP_Length i = 0; i < n; i++) {
        float x = a[i * ia];
        d[i * id] = x < lo ? lo : (x > hi ? hi : x);
    }
}

void vDSP_vintb(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, float *d, vDSP_Stride id, vDSP_Length n) {
    float t = *c;
    for (vDSP_Length i = 0; i < n; i++) { float x = a[i * ia]; d[i * id] = x + t * (b[i * ib] - x); }
}

void vDSP_vpoly(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p) {
    for (vDSP_Length i = 0; i < n; i++) {
        float x = b[i * ib], acc = a[0];
        for (vDSP_Length k = 1; k <= p; k++) acc = acc * x + a[k * ia];
        c[i * ic] = acc;
    }
}

void vDSP_vdbcon(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n, unsigned int f) {
    float ref = *b, scale = f ? 20.0f : 10.0f;
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = scale * log10f(a[i * ia] / ref);
}

void vDSP_vgathr(const float *a, const vDSP_Length *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = a[b[i * ib] - 1];
}

static int cmp_up(const void *x, const void *y) {
    float a = *(const float *)x, b = *(const float *)y;
    return (a > b) - (a < b);
}
static int cmp_down(const void *x, const void *y) { return cmp_up(y, x); }

void vDSP_vsort(float *c, vDSP_Length n, int order) {
    qsort(c, n, sizeof(float), order < 0 ? cmp_down : cmp_up);
}

// MARK: Conversions

void vDSP_vflt16(const int16_t *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = (float)a[i * ia];
}

void vDSP_vfixr16(const float *a, vDSP_Stride ia, int16_t *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) {
        float x = rintf(a[i * ia]);
        c[i * ic] = (int16_t)(x > 32767.0f ? 32767.0f : (x < -32768.0f ? -32768.0f : x));
    }
}

void vDSP_vfixr32(const float *a, vDSP_Stride ia, int32_t *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) {
        double x = rint((double)a[i * ia]);
        c[i * ic] = (int32_t)(x > 2147483647.0 ? 2147483647.0 : (x < -2147483648.0 ? -2147483648.0 : x));
    }
}

void vDSP_vdpsp(const double *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n) {
    for (vDSP_Length i = 0; i < n; i++) c[i * ic] = (float)a[i * ia];
}

// MARK: vForce

void vvtanhf(float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) y[i] = tanhf(x[i]); }
void vvexpf(float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) y[i] = expf(x[i]); }
void vvlogf(float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) y[i] = logf(x[i]); }
void vvsqrtf(float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) y[i] = sqrtf(x[i]); }
void vvpowf(float *z, const float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) z[i] = powf(x[i], y[i]); }
void vvatan2f(float *z, const float *y, const float *x, const int *n) { for (int i = 0; i < *n; i++) z[i] = atan2f(y[i], x[i]); }
void vvsincosf(float *s, float *c, const float *x, const int *n) {
    for (int i = 0; i < *n; i++) { s[i] = sinf(x[i]); c[i] = cosf(x[i]); }
}
void vvsincos(double *s, double *c, const double *x, const int *n) {
    for (int i = 0; i < *n; i++) { s[i] = sin(x[i]); c[i] = cos(x[i]); }
}
