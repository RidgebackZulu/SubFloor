import Accelerate
import Foundation
import Testing

/// The Linux stand-in for Accelerate must match vDSP's conventions exactly (scaling, packing and
/// argument order), because the DSP code was written against vDSP.
struct AccelerateShimTests {
    /// A plain O(N²) DFT: X[k] = Σ x[n]·e^(∓2πikn/N).
    static func dft(_ re: [Double], _ im: [Double], inverse: Bool = false) -> ([Double], [Double]) {
        let n = re.count
        var outR = [Double](repeating: 0, count: n), outI = outR
        let sign = inverse ? 1.0 : -1.0
        for k in 0..<n {
            for j in 0..<n {
                let a = sign * 2 * Double.pi * Double(k * j % n) / Double(n)
                outR[k] += re[j] * cos(a) - im[j] * sin(a)
                outI[k] += re[j] * sin(a) + im[j] * cos(a)
            }
        }
        return (outR, outI)
    }

    static func signal(_ n: Int, seed: UInt64) -> [Float] {
        var state = seed
        return (0..<n).map { _ in
            state = state &* 6364136223846793005 &+ 1442695040888963407
            return Float(Int64(bitPattern: state >> 11) % 2000) / 1000 - 1
        }
    }

    @Test(arguments: [3, 6, 10])
    func complexFFTMatchesTheDFT(log2n: Int) throws {
        let n = 1 << log2n
        var re = Self.signal(n, seed: 1), im = Self.signal(n, seed: 2)
        let (er, ei) = Self.dft(re.map(Double.init), im.map(Double.init))
        let setup = try #require(vDSP_create_fftsetup(vDSP_Length(log2n), FFTRadix(kFFTRadix2)))
        defer { vDSP_destroy_fftsetup(setup) }
        re.withUnsafeMutableBufferPointer { r in
            im.withUnsafeMutableBufferPointer { i in
                var split = DSPSplitComplex(realp: r.baseAddress!, imagp: i.baseAddress!)
                vDSP_fft_zip(setup, &split, 1, vDSP_Length(log2n), FFTDirection(kFFTDirection_Forward))
            }
        }
        for k in 0..<n {
            #expect(abs(Double(re[k]) - er[k]) < 1e-3 * Double(n))
            #expect(abs(Double(im[k]) - ei[k]) < 1e-3 * Double(n))
        }
    }

    /// vDSP's real FFT returns 2·X[k], with X[0] in realp[0] and X[N/2] in imagp[0], and its inverse
    /// is unscaled, so a round trip multiplies by 2N.
    @Test func realFFTPackingAndScaling() throws {
        let log2n = 6, n = 1 << log2n
        let x = Self.signal(n, seed: 3)
        let (er, ei) = Self.dft(x.map(Double.init), [Double](repeating: 0, count: n))
        let setup = try #require(vDSP_create_fftsetup(vDSP_Length(log2n), FFTRadix(kFFTRadix2)))
        defer { vDSP_destroy_fftsetup(setup) }
        var re = [Float](repeating: 0, count: n / 2), im = re
        var back = [Float](repeating: 0, count: n)
        re.withUnsafeMutableBufferPointer { r in
            im.withUnsafeMutableBufferPointer { i in
                var split = DSPSplitComplex(realp: r.baseAddress!, imagp: i.baseAddress!)
                x.withUnsafeBufferPointer { xp in
                    xp.baseAddress!.withMemoryRebound(to: DSPComplex.self, capacity: n / 2) {
                        vDSP_ctoz($0, 2, &split, 1, vDSP_Length(n / 2))
                    }
                }
                vDSP_fft_zrip(setup, &split, 1, vDSP_Length(log2n), FFTDirection(kFFTDirection_Forward))
                #expect(abs(Double(r[0]) - 2 * er[0]) < 1e-3)
                #expect(abs(Double(i[0]) - 2 * er[n / 2]) < 1e-3)
                for k in 1..<n / 2 {
                    #expect(abs(Double(r[k]) - 2 * er[k]) < 1e-3)
                    #expect(abs(Double(i[k]) - 2 * ei[k]) < 1e-3)
                }
                vDSP_fft_zrip(setup, &split, 1, vDSP_Length(log2n), FFTDirection(kFFTDirection_Inverse))
                back.withUnsafeMutableBufferPointer { bp in
                    bp.baseAddress!.withMemoryRebound(to: DSPComplex.self, capacity: n / 2) {
                        vDSP_ztoc(&split, 1, $0, 2, vDSP_Length(n / 2))
                    }
                }
            }
        }
        for j in 0..<n { #expect(abs(back[j] - x[j] * Float(2 * n)) < 1e-2) }
    }

    /// The DFT setup works for lengths that are not powers of two (the FFT for those that are).
    @Test(arguments: [12, 64, 100])
    func dftMatches(n: Int) throws {
        let re = Self.signal(n, seed: 4), im = Self.signal(n, seed: 5)
        let (er, ei) = Self.dft(re.map(Double.init), im.map(Double.init))
        let setup = try #require(vDSP_DFT_zop_CreateSetup(nil, vDSP_Length(n), .FORWARD))
        defer { vDSP_DFT_DestroySetup(setup) }
        var outR = [Float](repeating: 0, count: n), outI = outR
        vDSP_DFT_Execute(setup, re, im, &outR, &outI)
        for k in 0..<n {
            #expect(abs(Double(outR[k]) - er[k]) < 1e-3 * Double(n))
            #expect(abs(Double(outI[k]) - ei[k]) < 1e-3 * Double(n))
        }
    }

    @Test func argumentOrderFollowsVDSP() {
        let a: [Float] = [10, 20, 30], b: [Float] = [1, 2, 3]
        var c = [Float](repeating: 0, count: 3)
        vDSP_vsub(b, 1, a, 1, &c, 1, 3)   // a − b
        #expect(c == [9, 18, 27])
        vDSP_vdiv(b, 1, a, 1, &c, 1, 3)   // a / b
        #expect(c == [10, 10, 10])
        var n: Int32 = 3
        let base: [Float] = [2, 3, 4], exponent: [Float] = [3, 2, 0.5]
        vvpowf(&c, exponent, base, &n)    // base ^ exponent
        #expect(c.enumerated().allSatisfy { abs($0.element - [8, 9, 2][$0.offset]) < 1e-5 })
        let indices: [vDSP_Length] = [3, 1]   // 1-based
        var g = [Float](repeating: 0, count: 2)
        vDSP_vgathr(a, indices, 1, &g, 1, 2)
        #expect(g == [30, 10])
    }

    @Test func conjugatingMultiply() {
        var ar: [Float] = [1], ai: [Float] = [2], br: [Float] = [3], bi: [Float] = [4]
        var cr: [Float] = [0], ci: [Float] = [0]
        ar.withUnsafeMutableBufferPointer { arp in ai.withUnsafeMutableBufferPointer { aip in
        br.withUnsafeMutableBufferPointer { brp in bi.withUnsafeMutableBufferPointer { bip in
        cr.withUnsafeMutableBufferPointer { crp in ci.withUnsafeMutableBufferPointer { cip in
            var a = DSPSplitComplex(realp: arp.baseAddress!, imagp: aip.baseAddress!)
            var b = DSPSplitComplex(realp: brp.baseAddress!, imagp: bip.baseAddress!)
            var c = DSPSplitComplex(realp: crp.baseAddress!, imagp: cip.baseAddress!)
            vDSP_zvmul(&a, 1, &b, 1, &c, 1, 1, -1)   // conj(1+2i)·(3+4i) = 11 − 2i
        }}}}}}
        #expect(cr == [11] && ci == [-2])
    }
}
