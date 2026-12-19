//! Scalar field of the linear systems.
//!
//! The two channels instantiate the assembly and solve code over two scalar
//! types: `f64` for the DC channel and [`Complex64`] for the AC channel. The
//! abstraction is a single [`Scalar`] trait; it never leaks into the interface
//! or output-column layers, which only ever see real scalars.
//!
//! # The two channels
//!
//! The DC channel is the AC channel with $\omega = 0$ and complex numbers
//! restricted to the reals. The two are not a partition of the elements: every
//! element plans both channels, and the plans must have the same rows, `K`/`C`
//! positions and voltage-definition edges. Only coefficients, source values and
//! `E`/`B` column assignment may differ. A row without a source column on its
//! channel keeps the same law with a zero right-hand side, so a voltage source
//! is a short and a current source an open on that channel.
//!
//! Consequences used by the rest of the crate:
//!
//! * the `K` non-zero pattern is channel independent, so each cluster has one
//!   symbolic factorisation shared by both channels; numeric LU is per channel;
//! * the structural check runs once: the potential-connectivity graph and the
//!   zero-impedance/ideal-source loops are those of the shared edges;
//! * complex quantities cross the boundary as adjacent real slots (real part
//!   first), and `H_y` uses 2x2 real blocks.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use core::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

/// Complex number with the layout `#[repr(C)] { re, im }`.
///
/// Only `Complex<f64>` is instantiated in practice; the generic parameter is
/// kept so that the operator impls can follow `doc/rust.md`.
#[repr(C)]
#[derive(Copy, Clone, Default, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Complex<T> {
    /// Real part.
    pub re: T,
    /// Imaginary part.
    pub im: T,
}

/// The only complex scalar used by the core.
pub type Complex64 = Complex<f64>;

impl<T> Complex<T> {
    /// Builds a complex number from its parts.
    #[inline]
    pub const fn new(re: T, im: T) -> Self {
        Complex { re, im }
    }
}

impl Complex64 {
    /// `0 + 0i`.
    pub const ZERO: Complex64 = Complex64 { re: 0.0, im: 0.0 };
    /// `1 + 0i`.
    pub const ONE: Complex64 = Complex64 { re: 1.0, im: 0.0 };
    /// `0 + 1i`.
    pub const I: Complex64 = Complex64 { re: 0.0, im: 1.0 };

    /// Complex exponential of the imaginary part only: $e^{i\theta}$.
    #[inline]
    pub fn exp_i(theta: f64) -> Complex64 {
        Complex64::new(theta.cos(), theta.sin())
    }

    /// Builds $r e^{i\theta}$.
    #[inline]
    pub fn from_polar(r: f64, theta: f64) -> Complex64 {
        Complex64::new(r * theta.cos(), r * theta.sin())
    }

    /// Magnitude, computed with `hypot` to avoid overflow/underflow.
    #[inline]
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Squared magnitude.
    #[inline]
    pub fn norm_sqr(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    /// Argument in `(-π, π]`.
    #[inline]
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    /// Complex conjugate.
    #[inline]
    pub fn conj(self) -> Complex64 {
        Complex64::new(self.re, -self.im)
    }

    /// Complex exponential.
    #[inline]
    pub fn exp(self) -> Complex64 {
        let m = self.re.exp();
        Complex64::new(m * self.im.cos(), m * self.im.sin())
    }

    /// Both parts finite.
    #[inline]
    pub fn is_finite(self) -> bool {
        self.re.is_finite() && self.im.is_finite()
    }

    /// Multiplies both parts by a real scalar.
    #[inline]
    pub fn scale(self, s: f64) -> Complex64 {
        Complex64::new(self.re * s, self.im * s)
    }

    /// Reciprocal, using the Smith algorithm.
    pub fn inv(self) -> Complex64 {
        if self.re == 0.0 && self.im == 0.0 {
            return Complex64::new(f64::INFINITY, f64::INFINITY);
        }
        if self.re.abs() >= self.im.abs() {
            let r = self.im / self.re;
            let denom = self.re + self.im * r;
            Complex64::new(1.0 / denom, -r / denom)
        } else {
            let r = self.re / self.im;
            let denom = self.re * r + self.im;
            Complex64::new(r / denom, -1.0 / denom)
        }
    }
}

impl<T: Copy + Add<Output = T>> Add for Complex<T> {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Complex::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl<T: Copy + Sub<Output = T>> Sub for Complex<T> {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Complex::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl<T> Mul for Complex<T>
where
    T: Copy + Mul<Output = T> + Add<Output = T> + Sub<Output = T>,
{
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Complex::new(
            self.re * rhs.re - self.im * rhs.im,
            self.re * rhs.im + self.im * rhs.re,
        )
    }
}

impl<T: Copy + Neg<Output = T>> Neg for Complex<T> {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Complex::new(-self.re, -self.im)
    }
}

impl<T: Copy + AddAssign> AddAssign for Complex<T> {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.re += rhs.re;
        self.im += rhs.im;
    }
}

impl<T: Copy + SubAssign> SubAssign for Complex<T> {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.re -= rhs.re;
        self.im -= rhs.im;
    }
}

impl MulAssign<f64> for Complex64 {
    #[inline]
    fn mul_assign(&mut self, rhs: f64) {
        self.re *= rhs;
        self.im *= rhs;
    }
}

impl Div for Complex64 {
    type Output = Self;
    /// Smith division: normalise by the larger component to stay stable.
    #[inline]
    #[allow(clippy::suspicious_arithmetic_impl)]
    fn div(self, rhs: Self) -> Self {
        self * rhs.inv()
    }
}

/// Scalar of one channel's linear system.
///
/// Implemented by `f64` (DC channel) and [`Complex64`] (AC channel). The trait
/// carries exactly the operations the assembly and the sparse LU need, so the
/// solve code can be monomorphised once per channel without a dynamic
/// dispatch layer.
pub trait Scalar:
    Copy
    + Default
    + PartialEq
    + core::fmt::Debug
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + AddAssign
    + SubAssign
    + MulAssign<f64>
{
    /// Whether this scalar type is complex.
    const IS_COMPLEX: bool;

    /// Additive identity.
    fn zero() -> Self;
    /// Multiplicative identity.
    fn one() -> Self;
    /// Embeds a real scalar.
    fn from_f64(value: f64) -> Self;
    /// Real part.
    fn real(self) -> f64;
    /// Imaginary part (`0` for reals).
    fn imag(self) -> f64;
    /// Magnitude ($|x|$ for reals, $\operatorname{hypot}(\text{re}, \text{im})$ for complexes).
    fn magnitude(self) -> f64;
    /// Complex conjugate (`x` for reals).
    fn conjugate(self) -> Self;
    /// Both parts finite.
    fn is_scalar_finite(self) -> bool;
    /// Whether both parts are exactly zero.
    fn is_zero(self) -> bool {
        self == Self::zero()
    }
}

impl Scalar for f64 {
    const IS_COMPLEX: bool = false;

    #[inline]
    fn zero() -> Self {
        0.0
    }

    #[inline]
    fn one() -> Self {
        1.0
    }

    #[inline]
    fn from_f64(value: f64) -> Self {
        value
    }

    #[inline]
    fn real(self) -> f64 {
        self
    }

    #[inline]
    fn imag(self) -> f64 {
        0.0
    }

    #[inline]
    fn magnitude(self) -> f64 {
        self.abs()
    }

    #[inline]
    fn conjugate(self) -> Self {
        self
    }

    #[inline]
    fn is_scalar_finite(self) -> bool {
        self.is_finite()
    }
}

impl Scalar for Complex64 {
    const IS_COMPLEX: bool = true;

    #[inline]
    fn zero() -> Self {
        Complex64::ZERO
    }

    #[inline]
    fn one() -> Self {
        Complex64::ONE
    }

    #[inline]
    fn from_f64(value: f64) -> Self {
        Complex64::new(value, 0.0)
    }

    #[inline]
    fn real(self) -> f64 {
        self.re
    }

    #[inline]
    fn imag(self) -> f64 {
        self.im
    }

    #[inline]
    fn magnitude(self) -> f64 {
        self.abs()
    }

    #[inline]
    fn conjugate(self) -> Self {
        Complex64::conj(self)
    }

    #[inline]
    fn is_scalar_finite(self) -> bool {
        Complex64::is_finite(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{Complex64, Scalar};

    #[test]
    fn complex_arithmetic() {
        let a = Complex64::new(3.0, 4.0);
        let b = Complex64::new(1.0, -2.0);
        assert_eq!(a + b, Complex64::new(4.0, 2.0));
        assert_eq!(a - b, Complex64::new(2.0, 6.0));
        assert_eq!(a * b, Complex64::new(11.0, -2.0));
        assert_eq!(a.abs(), 5.0);
        assert_eq!(Complex64::from_polar(2.0, 0.0), Complex64::new(2.0, 0.0));
        let q = a / b;
        let back = q * b;
        assert!((back.re - a.re).abs() < 1e-12);
        assert!((back.im - a.im).abs() < 1e-12);
    }

    #[test]
    fn complex_division_extremes() {
        let big = Complex64::new(1e300, 1e300);
        let q = Complex64::ONE / big;
        assert!(q.is_finite());
        let tiny = Complex64::new(1e-300, -1e-300);
        let q = Complex64::ONE / tiny;
        assert!(q.is_finite());
    }

    #[test]
    fn scalar_embedding() {
        let z: Complex64 = Scalar::from_f64(2.5);
        assert_eq!(z, Complex64::new(2.5, 0.0));
        assert_eq!(<f64 as Scalar>::from_f64(2.5), 2.5);
        let complex_is_complex: bool = <Complex64 as Scalar>::IS_COMPLEX;
        let real_is_complex: bool = <f64 as Scalar>::IS_COMPLEX;
        assert!(complex_is_complex);
        assert!(!real_is_complex);
    }
}
