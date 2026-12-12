//! The 80 bit floats of the x87 unit, as far as OpenBLAS' `dnrm2` needs them.
//!
//! The x86-64 kernel of `dnrm2` (`kernel/x86_64/nrm2.S` of OpenBLAS 0.3.30) is x87 code:
//! it squares and adds with a mantissa of 64 bits and rounds only the root to a double.
//! This module computes exactly that for values that are not negative: squares, sums and
//! the root, each rounded to nearest even at 64 bits.

/// A value of the x87 unit that is not negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extended {
    /// Not a number.
    Nan,
    /// Positive infinity.
    Infinity,
    /// `mantissa * 2^exponent`. The mantissa is 0 for zero and has its top bit set
    /// otherwise. The exponent range of the x87 unit (15 bits) is not modelled: squares
    /// and sums of doubles stay far inside it.
    Finite {
        /// The 64 bits of the mantissa.
        mantissa: u64,
        /// The power of two of the lowest mantissa bit.
        exponent: i32,
    },
}

/// Zero.
pub(crate) const ZERO: Extended = Extended::Finite {
    mantissa: 0,
    exponent: 0,
};

/// Rounds `value * 2^exponent` to a mantissa of 64 bits, halves to even.
fn round(value: u128, exponent: i32) -> Extended {
    if value == 0 {
        return ZERO;
    }
    let bits = 128 - value.leading_zeros();
    if bits <= 64 {
        let shift = 64 - bits;
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        return Extended::Finite {
            mantissa: (value << shift) as u64,
            exponent: exponent - shift as i32,
        };
    }
    let shift = bits - 64;
    let mut kept = value >> shift;
    let rest = value & ((1_u128 << shift) - 1);
    let half = 1_u128 << (shift - 1);
    if rest > half || (rest == half && kept & 1 == 1) {
        kept += 1;
    }
    #[allow(clippy::cast_possible_wrap)]
    let mut exponent = exponent + shift as i32;
    if kept == 1_u128 << 64 {
        kept >>= 1;
        exponent += 1;
    }
    #[allow(clippy::cast_possible_truncation)]
    Extended::Finite {
        mantissa: kept as u64,
        exponent,
    }
}

impl Extended {
    /// Returns `x * x` as `fld` and `fmul %st(0)` compute it.
    pub(crate) fn square(x: f64) -> Self {
        if x.is_nan() {
            return Self::Nan;
        }
        if x.is_infinite() {
            return Self::Infinity;
        }
        let bits = x.to_bits() & 0x7fff_ffff_ffff_ffff;
        let fraction = bits & 0x000f_ffff_ffff_ffff;
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let biased = (bits >> 52) as i32;
        let (mantissa, exponent) = if biased == 0 {
            (fraction, -1074)
        } else {
            (fraction | (1 << 52), biased - 1075)
        };
        round(u128::from(mantissa) * u128::from(mantissa), 2 * exponent)
    }

    /// Returns `self + other` as `faddp` computes it.
    pub(crate) fn add(self, other: Self) -> Self {
        let (
            Self::Finite {
                mantissa: a,
                exponent: a_exponent,
            },
            Self::Finite {
                mantissa: b,
                exponent: b_exponent,
            },
        ) = (self, other)
        else {
            return if self == Self::Nan || other == Self::Nan {
                Self::Nan
            } else {
                Self::Infinity
            };
        };
        if a == 0 {
            return other;
        }
        if b == 0 {
            return self;
        }
        let ((high, high_exponent), (low, low_exponent)) = if a_exponent >= b_exponent {
            ((a, a_exponent), (b, b_exponent))
        } else {
            ((b, b_exponent), (a, a_exponent))
        };
        let distance = high_exponent - low_exponent;
        if distance > 64 {
            // The small value is below half a unit of the large one.
            return Self::Finite {
                mantissa: high,
                exponent: high_exponent,
            };
        }
        round(
            (u128::from(high) << distance) + u128::from(low),
            low_exponent,
        )
    }

    /// Returns the square root as `fsqrt` computes it.
    pub(crate) fn sqrt(self) -> Self {
        let Self::Finite { mantissa, exponent } = self else {
            return self;
        };
        if mantissa == 0 {
            return self;
        }
        // An even exponent and a radicand of 127 or 128 bits: the root has 64 bits.
        let shift = if (exponent - 64) % 2 == 0 { 64 } else { 63 };
        let radicand = u128::from(mantissa) << shift;
        let mut root = radicand.isqrt();
        // The root is irrational or an integer, so it is never half way between two.
        if radicand - root * root > root {
            root += 1;
        }
        let mut exponent = (exponent - shift) / 2;
        if root == 1_u128 << 64 {
            root >>= 1;
            exponent += 1;
        }
        #[allow(clippy::cast_possible_truncation)]
        Self::Finite {
            mantissa: root as u64,
            exponent,
        }
    }

    /// Returns the double that `fstpl` stores: rounded to nearest, halves to even.
    pub(crate) fn to_f64(self) -> f64 {
        let (mantissa, exponent) = match self {
            Self::Nan => return f64::NAN,
            Self::Infinity => return f64::INFINITY,
            Self::Finite { mantissa: 0, .. } => return 0.0,
            Self::Finite { mantissa, exponent } => (mantissa, exponent),
        };
        // The power of two of the top mantissa bit.
        let top = exponent + 63;
        if top < -1022 {
            // A subnormal double: a multiple of 2^-1074.
            let (mut kept, rest, half) = match u32::try_from(-(exponent + 1074)) {
                Ok(shift @ 1..=63) => (
                    mantissa >> shift,
                    mantissa & ((1 << shift) - 1),
                    1_u64 << (shift - 1),
                ),
                Ok(64) => (0, mantissa, 1 << 63),
                _ => return 0.0,
            };
            if rest > half || (rest == half && kept & 1 == 1) {
                kept += 1;
            }
            return f64::from_bits(kept);
        }
        let mut kept = mantissa >> 11;
        let rest = mantissa & 0x7ff;
        if rest > 0x400 || (rest == 0x400 && kept & 1 == 1) {
            kept += 1;
        }
        let mut top = top;
        if kept == 1 << 53 {
            kept >>= 1;
            top += 1;
        }
        if top > 1023 {
            return f64::INFINITY;
        }
        #[allow(clippy::cast_sign_loss)]
        let biased = (top + 1023) as u64;
        f64::from_bits((biased << 52) | (kept & 0x000f_ffff_ffff_ffff))
    }
}

#[cfg(test)]
mod tests {
    use super::Extended;

    #[test]
    fn doubles_survive_the_round_trip() {
        for x in [1.0, 3.0, 0.1, 1e-160, 1.7e150, 5e-324_f64.sqrt(), 2.5e-162] {
            let squared = Extended::square(x);
            assert_eq!(squared.sqrt().to_f64().to_bits(), x.to_bits(), "{x}");
        }
    }

    #[test]
    fn sums_round_to_64_bits() {
        // 1 + 2^-64 is a tie at 64 bits and rounds to the even mantissa: 1.
        let one = Extended::square(1.0);
        let tiny = Extended::square(1.0 / 4_294_967_296.0);
        assert_eq!(one.add(tiny), one);
        // 1 + 2^-63 is exact.
        let small = Extended::Finite {
            mantissa: 1 << 63,
            exponent: -126,
        };
        assert_eq!(
            one.add(small),
            Extended::Finite {
                mantissa: (1 << 63) | 1,
                exponent: -63
            }
        );
    }

    #[test]
    fn special_values() {
        assert!(Extended::square(f64::NAN).sqrt().to_f64().is_nan());
        assert_eq!(
            Extended::square(f64::NEG_INFINITY).sqrt().to_f64(),
            f64::INFINITY
        );
        assert!(Extended::Infinity.add(Extended::Nan).to_f64().is_nan());
        assert_eq!(
            Extended::square(0.0)
                .add(Extended::square(-0.0))
                .sqrt()
                .to_f64(),
            0.0
        );
        // Values that overflow a double fit the 80 bit format until the root is stored.
        let huge = Extended::square(1.5e308).add(Extended::square(1.5e308));
        assert_eq!(huge.sqrt().to_f64(), f64::INFINITY);
        assert_eq!(Extended::square(5e-324).sqrt().to_f64(), 5e-324);
    }
}
