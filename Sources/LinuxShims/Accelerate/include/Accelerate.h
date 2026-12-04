// Linux stand-in for the parts of Apple's Accelerate framework SubFloor uses (vDSP and vForce).
//
// Built only on Linux (see Package.swift): there this C module is named `Accelerate`, so the shared
// sources keep their `import Accelerate` and call the same C functions with the same signatures and the
// same conventions (scaling, packing, argument order) as Apple's. The implementations are plain C, and
// the compiler vectorises the loops; the FFTs are radix-2.
#ifndef SUBFLOOR_LINUX_ACCELERATE_H
#define SUBFLOOR_LINUX_ACCELERATE_H

#include <stddef.h>
#include <stdint.h>
// Apple's Accelerate brings the C maths library in with it; so does this one.
#include <math.h>

#pragma clang assume_nonnull begin

typedef unsigned long vDSP_Length;
typedef long vDSP_Stride;

typedef struct DSPComplex { float real; float imag; } DSPComplex;
typedef struct DSPSplitComplex { float *realp; float *imagp; } DSPSplitComplex;
typedef struct DSPDoubleComplex { double real; double imag; } DSPDoubleComplex;
typedef struct DSPDoubleSplitComplex { double *realp; double *imagp; } DSPDoubleSplitComplex;

typedef int FFTDirection;
typedef int FFTRadix;
#define kFFTDirection_Forward 1
#define kFFTDirection_Inverse (-1)
#define FFT_FORWARD kFFTDirection_Forward
#define FFT_INVERSE kFFTDirection_Inverse
#define kFFTRadix2 0
#define kFFTRadix3 1
#define kFFTRadix5 2
#define FFT_RADIX2 kFFTRadix2

typedef struct OpaqueFFTSetup *FFTSetup;
typedef struct vDSP_DFT_SetupStruct *vDSP_DFT_Setup;

typedef enum __attribute__((enum_extensibility(open))) vDSP_DFT_Direction : int {
    vDSP_DFT_FORWARD = 1,
    vDSP_DFT_INVERSE = -1
} vDSP_DFT_Direction;

// MARK: FFT

FFTSetup _Nullable vDSP_create_fftsetup(vDSP_Length log2n, FFTRadix radix);
void vDSP_destroy_fftsetup(FFTSetup _Nullable setup);
/// In-place complex FFT of 2^log2n points; unscaled in both directions.
void vDSP_fft_zip(FFTSetup setup, const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length log2n, FFTDirection direction);
/// In-place real FFT of 2^log2n points packed even/odd (see vDSP_ctoz). Forward: 2·X[k], with X[0]
/// in realp[0] and X[N/2] in imagp[0]. Inverse: the unscaled inverse of that packing (a round trip is 2N).
void vDSP_fft_zrip(FFTSetup setup, const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length log2n, FFTDirection direction);

vDSP_DFT_Setup _Nullable vDSP_DFT_zop_CreateSetup(vDSP_DFT_Setup _Nullable previous, vDSP_Length length, vDSP_DFT_Direction direction);
void vDSP_DFT_Execute(const struct vDSP_DFT_SetupStruct *setup, const float *ir, const float *ii, float *or_, float *oi);
void vDSP_DFT_DestroySetup(vDSP_DFT_Setup _Nullable setup);

// MARK: Complex layout

void vDSP_ctoz(const DSPComplex *c, vDSP_Stride ic, const DSPSplitComplex *z, vDSP_Stride iz, vDSP_Length n);
void vDSP_ztoc(const DSPSplitComplex *z, vDSP_Stride iz, DSPComplex *c, vDSP_Stride ic, vDSP_Length n);

// MARK: Complex vectors

void vDSP_zvmags(const DSPSplitComplex *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_zvabs(const DSPSplitComplex *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
/// conjugate == -1: conj(A)·B; otherwise A·B.
void vDSP_zvmul(const DSPSplitComplex *a, vDSP_Stride ia, const DSPSplitComplex *b, vDSP_Stride ib,
                const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length n, int conjugate);
void vDSP_zvzsml(const DSPSplitComplex *a, vDSP_Stride ia, const DSPSplitComplex *b,
                 const DSPSplitComplex *c, vDSP_Stride ic, vDSP_Length n);

// MARK: Filters

/// C[n] = Σp A[(n+p)·IA]·F[p·IF] (a negative IF with F at the last tap convolves).
void vDSP_conv(const float *a, vDSP_Stride ia, const float *f, vDSP_Stride ifs, float *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p);
void vDSP_convD(const double *a, vDSP_Stride ia, const double *f, vDSP_Stride ifs, double *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p);
/// C[n] = Σp A[n·DF + p]·F[p].
void vDSP_desamp(const float *a, vDSP_Stride df, const float *f, float *c, vDSP_Length n, vDSP_Length p);

// MARK: Reductions

void vDSP_sve(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_sveD(const double *a, vDSP_Stride ia, double *c, vDSP_Length n);
void vDSP_svesq(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_meanv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_measqv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_dotpr(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Length n);
void vDSP_maxv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_minv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_maxmgv(const float *a, vDSP_Stride ia, float *c, vDSP_Length n);
void vDSP_maxvi(const float *a, vDSP_Stride ia, float *c, vDSP_Length *i, vDSP_Length n);

// MARK: Element-wise

void vDSP_vclr(float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vadd(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n);
/// C = A − B (note the argument order: B first).
void vDSP_vsub(const float *b, vDSP_Stride ib, const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vmul(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vmulD(const double *a, vDSP_Stride ia, const double *b, vDSP_Stride ib, double *c, vDSP_Stride ic, vDSP_Length n);
/// C = A / B (note the argument order: B first).
void vDSP_vdiv(const float *b, vDSP_Stride ib, const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vdivD(const double *b, vDSP_Stride ib, const double *a, vDSP_Stride ia, double *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vsadd(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vsmul(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vsmulD(const double *a, vDSP_Stride ia, const double *b, double *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vsdiv(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n);
/// D = A·B + C
void vDSP_vma(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, float *d, vDSP_Stride id, vDSP_Length n);
/// D = A·b + C
void vDSP_vsma(const float *a, vDSP_Stride ia, const float *b, const float *c, vDSP_Stride ic, float *d, vDSP_Stride id, vDSP_Length n);
/// E = A·b + C·d
void vDSP_vsmsma(const float *a, vDSP_Stride ia, const float *b, const float *c, vDSP_Stride ic, const float *d, float *e, vDSP_Stride ie, vDSP_Length n);
/// E = A·B + C·D
void vDSP_vmma(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, const float *d, vDSP_Stride id, float *e, vDSP_Stride ie, vDSP_Length n);
/// E = A·B − C·D
void vDSP_vmmsb(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, vDSP_Stride ic, const float *d, vDSP_Stride id, float *e, vDSP_Stride ie, vDSP_Length n);
void vDSP_vsq(const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vneg(const float *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vmax(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vmin(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n);
/// C = A < b ? b : A
void vDSP_vthr(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vthrD(const double *a, vDSP_Stride ia, const double *b, double *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vclip(const float *a, vDSP_Stride ia, const float *low, const float *high, float *d, vDSP_Stride id, vDSP_Length n);
/// D = A + c·(B − A)
void vDSP_vintb(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, const float *c, float *d, vDSP_Stride id, vDSP_Length n);
/// C[n] = Σp A[p]·B[n]^(P−p): coefficients highest power first, P the degree.
void vDSP_vpoly(const float *a, vDSP_Stride ia, const float *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n, vDSP_Length p);
/// F == 0: 10·log10(A/b); F == 1: 20·log10(A/b).
void vDSP_vdbcon(const float *a, vDSP_Stride ia, const float *b, float *c, vDSP_Stride ic, vDSP_Length n, unsigned int f);
/// C[n] = A[B[n] − 1] (one-based indices).
void vDSP_vgathr(const float *a, const vDSP_Length *b, vDSP_Stride ib, float *c, vDSP_Stride ic, vDSP_Length n);
/// order 1 ascending, −1 descending.
void vDSP_vsort(float *c, vDSP_Length n, int order);

// MARK: Conversions

void vDSP_vflt16(const int16_t *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vfixr16(const float *a, vDSP_Stride ia, int16_t *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vfixr32(const float *a, vDSP_Stride ia, int32_t *c, vDSP_Stride ic, vDSP_Length n);
void vDSP_vdpsp(const double *a, vDSP_Stride ia, float *c, vDSP_Stride ic, vDSP_Length n);

// MARK: vForce

void vvtanhf(float *y, const float *x, const int *n);
void vvexpf(float *y, const float *x, const int *n);
void vvlogf(float *y, const float *x, const int *n);
void vvsqrtf(float *y, const float *x, const int *n);
/// z = x^y (vForce order: result, exponents, bases).
void vvpowf(float *z, const float *y, const float *x, const int *n);
void vvatan2f(float *z, const float *y, const float *x, const int *n);
void vvsincosf(float *s, float *c, const float *x, const int *n);
void vvsincos(double *s, double *c, const double *x, const int *n);

#pragma clang assume_nonnull end

#endif
