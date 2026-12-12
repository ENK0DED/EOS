//! numpy's distributions on a bit generator.
//!
//! Port of `numpy/random/src/distributions/distributions.c` (numpy 2.4.6), the functions
//! the ported `Generator` methods call.

use crate::pcg64::Pcg64;
use crate::ziggurat::{FI_DOUBLE, KI_DOUBLE, WI_DOUBLE, ZIGGURAT_NOR_INV_R, ZIGGURAT_NOR_R};

/// Returns one draw of the standard normal distribution (`random_standard_normal`).
///
/// numpy's ziggurat of 256 boxes: one 64-bit output gives the box (low 8 bits), the sign
/// (next bit) and a 52-bit mantissa. Most draws are accepted at once. Otherwise box 0 draws
/// from the tail beyond [`ZIGGURAT_NOR_R`] with `log1p` of two doubles per try, and the
/// other boxes accept the draw with one more double if it lies under the density (`exp`).
/// A rejected draw starts again with a new output. `log1p` and `exp` are those of the C
/// library, like numpy's (`npy_log1p` is `log1p`).
pub fn random_standard_normal(bitgen: &mut Pcg64) -> f64 {
    loop {
        // r = e3n52sb8
        let mut r = bitgen.next_u64();
        let idx = (r & 0xff) as usize;
        r >>= 8;
        let sign = r & 0x1;
        let rabs = (r >> 1) & 0x000f_ffff_ffff_ffff;
        let mut x = rabs as f64 * WI_DOUBLE[idx];
        if sign & 0x1 != 0 {
            x = -x;
        }
        if rabs < KI_DOUBLE[idx] {
            return x; // about 98.5 % of the draws (numpy's comment says 99.3 %)
        }
        if idx == 0 {
            loop {
                // 1.0 - U as numpy does, to avoid log(0.0) (numpy GH 13361)
                let xx = -ZIGGURAT_NOR_INV_R * (-bitgen.next_double()).ln_1p();
                let yy = -(-bitgen.next_double()).ln_1p();
                if yy + yy > xx * xx {
                    return if (rabs >> 8) & 0x1 != 0 {
                        -(ZIGGURAT_NOR_R + xx)
                    } else {
                        ZIGGURAT_NOR_R + xx
                    };
                }
            }
        } else if (FI_DOUBLE[idx - 1] - FI_DOUBLE[idx]) * bitgen.next_double() + FI_DOUBLE[idx]
            < (-0.5 * x * x).exp()
        {
            return x;
        }
    }
}

/// Fills `out` with draws of the standard normal distribution, in order
/// (`random_standard_normal_fill`).
pub fn random_standard_normal_fill(bitgen: &mut Pcg64, out: &mut [f64]) {
    for value in out.iter_mut() {
        *value = random_standard_normal(bitgen);
    }
}
