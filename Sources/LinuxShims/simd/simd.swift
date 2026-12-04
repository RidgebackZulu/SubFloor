// Linux stand-in for the few functions of Apple's `simd` module that SubFloor uses. The vector types
// (SIMD2<Float>, ...) are the standard library's; only the free functions are missing on Linux.

#if canImport(Glibc)
/// Apple's simd brings the C maths library in with it; so does this one.
@_exported import Glibc
#endif

@inlinable public func simd_length_squared<V: SIMD>(_ v: V) -> V.Scalar where V.Scalar: FloatingPoint {
    (v * v).sum()
}

@inlinable public func simd_length<V: SIMD>(_ v: V) -> V.Scalar where V.Scalar: FloatingPoint {
    simd_length_squared(v).squareRoot()
}

@inlinable public func simd_dot<V: SIMD>(_ a: V, _ b: V) -> V.Scalar where V.Scalar: FloatingPoint {
    (a * b).sum()
}

@inlinable public func simd_normalize<V: SIMD>(_ v: V) -> V where V.Scalar: FloatingPoint {
    v / simd_length(v)
}

@inlinable public func simd_clamp<T: Comparable>(_ x: T, _ low: T, _ high: T) -> T {
    min(max(x, low), high)
}

@inlinable public func simd_clamp<V: SIMD>(_ x: V, _ low: V, _ high: V) -> V where V.Scalar: Comparable {
    x.clamped(lowerBound: low, upperBound: high)
}

@inlinable public func simd_mix<V: SIMD>(_ a: V, _ b: V, _ t: V) -> V where V.Scalar: FloatingPoint {
    a + t * (b - a)
}
