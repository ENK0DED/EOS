//! `scipy.linalg`: the matrix exponential [`expm`] and the singular value decomposition
//! [`svd`].
//!
//! [`svd`] is `scipy.linalg.svd(a, full_matrices=False)`, which `least_squares` calls in
//! every iteration: `dgesdd` of LAPACK, ported in `lapack.rs` of this crate.
//!
//! scipy 1.17.1 computes `expm` in `scipy/linalg/_matfuncs.py:expm` and in C in
//! `scipy/linalg/_matfuncs_expm.c` (`pick_pade_structure_d`, `pade_UV_calc_d`): scaling and
//! squaring with a Padé approximant of order 3, 5, 7, 9 or 13 after Al-Mohy and Higham
//! (2009). The C code multiplies, estimates norms and solves with OpenBLAS; this port calls
//! the routines of [`crate::openblas`], which give the bits of the Haswell kernels in one
//! thread. Golden cases: `scipy/linalg/*`.
//!
//! The reference calls `expm` in `thermal/thermallearning.py:rc2_transition` (4 x 4) and in
//! `thermal/thermaldistribution.py` (`build_distribution_dynamics`: 4 x 4 to 7 x 7,
//! `step_distribution`: 6 x 6 to 12 x 12).

use std::fmt;

use eos_numeric::{NdArray, PyException, py};

use crate::lapack;
use crate::openblas::{MAX_ORDER, dgemm_block, dgemv_n, dgetrf_at, dgetrs_transposed_block};

/// An error of [`expm`] and [`pick_pade_structure`]: a `numpy.linalg.LinAlgError` of
/// scipy, or what the port does not compute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinAlgError {
    /// `LinAlgError`: the array has one dimension (and more than one element) or none.
    TooFewDimensions,
    /// `LinAlgError`: the last two dimensions differ in length.
    NotSquare,
    /// Not an exception of scipy, which computes a result: a matrix of more than
    /// [`MAX_ORDER`] rows. [`expm`] returns it only for a matrix that is not diagonal (a
    /// diagonal one takes scipy's shortcut, `exp` of the diagonal),
    /// [`pick_pade_structure`] for every one (scipy's has no shortcut).
    TooLarge {
        /// The number of rows.
        rows: usize,
    },
    /// Not an exception of scipy: [`pick_pade_structure`] of anything but one square
    /// matrix of two rows or more. scipy's `expm` never asks for the structure there.
    NoPadeStructure,
}

impl fmt::Display for LinAlgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewDimensions => {
                f.write_str("The input array must be at least two-dimensional")
            }
            Self::NotSquare => f.write_str("Last 2 dimensions of the array must be square"),
            Self::TooLarge { rows } => write!(
                f,
                "Not ported: expm of a matrix of {rows} rows, more than {MAX_ORDER} (OpenBLAS \
                 computes it in blocks). scipy computes there."
            ),
            Self::NoPadeStructure => f.write_str(
                "Not ported: pick_pade_structure of anything but one square matrix of 2 rows \
                 or more. scipy's expm does not ask for it there.",
            ),
        }
    }
}

impl std::error::Error for LinAlgError {}

impl PyException for LinAlgError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::TooFewDimensions | Self::NotSquare => "LinAlgError",
            Self::TooLarge { .. } | Self::NoPadeStructure => "NotImplementedError",
        }
    }
}

/// The Padé approximant and the scaling [`expm`] uses for a matrix: the result of scipy's
/// `pick_pade_structure`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadeStructure {
    /// The order `m` of the approximant: 3, 5, 7, 9 or 13.
    pub order: usize,
    /// The number `s` of squarings: the matrix is divided by `2 ** s` first. Only order 13
    /// scales.
    pub squarings: usize,
}

/// The largest ratios of norms for which the approximant of order 3, 5, 7, 9 and 13 is
/// exact to the last bit (`theta` in `pick_pade_structure_d`).
const THETA: [f64; 5] = [
    1.495_585_217_958_292e-2,
    2.539_398_330_063_23e-1,
    9.504_178_996_162_932e-1,
    2.097_847_961_257_068,
    4.25,
];

/// The constants of the backward error of each order (`coeff` in `pick_pade_structure_d`).
const COEFF: [f64; 5] = [
    1.119_104_808_822_157_8e-11,
    1.116_777_070_819_807_7e-6,
    4.982_612_431_049_347e-1,
    6.566_286_25e5,
    1.257_336_186_533_943_7e19,
];

/// Returns the matrix exponential of `a`, as `scipy.linalg.expm(a)` for an array of
/// float64.
///
/// `a` has the shape `(..., n, n)`: every `n x n` slice is one matrix. Like scipy:
///
/// - an array of one element with fewer than two dimensions gives `[[exp(a)]]`,
/// - an array without elements gives an array of the same shape,
/// - `1 x 1` matrices give `exp` of each element,
/// - a diagonal matrix gives the diagonal matrix of `exp` of its diagonal, where
///   "diagonal" is what scipy's `bandwidth` finds: every other element equal to zero
///   (`-0.0` counts as zero, NaN does not),
/// - a triangular matrix has exact zeros in the other triangle; if it is scaled, its
///   diagonal and first off-diagonal are recomputed after each squaring (code fragment 2.1
///   of Al-Mohy and Higham),
/// - a matrix with NaN or infinite elements gives no error but mostly NaN.
///
/// A singular Padé denominator gives no error either: scipy reads the `info` of `dgetrs`
/// only, which is 0 (`2**54 * [[1, 1], [-1, -1]]` has a second pivot of exactly zero and
/// gives `[[inf, inf], [-inf, -inf]]`).
///
/// The results are those of scipy with OpenBLAS **in one thread**. With several threads
/// scipy itself gives other last bits from 12 x 12 on (`dgetrs` solves the right hand
/// sides in other blocks then).
///
/// # Errors
///
/// [`LinAlgError`] if `a` has fewer than two dimensions (and not exactly one element) or
/// if its last two dimensions differ, like scipy.
///
/// [`LinAlgError::TooLarge`], which is not an exception of scipy, if a matrix that is not
/// diagonal has more than [`MAX_ORDER`] rows: OpenBLAS computes larger matrices in blocks
/// (and scipy estimates norms from 400 rows on), which is not ported.
pub fn expm(a: &NdArray<f64>) -> Result<NdArray<f64>, LinAlgError> {
    let shape = a.shape();
    if a.len() == 1 && shape.len() < 2 {
        return Ok(array(&[1, 1], vec![a.as_slice()[0].exp()]));
    }
    if shape.len() < 2 {
        return Err(LinAlgError::TooFewDimensions);
    }
    let n = shape[shape.len() - 1];
    if n != shape[shape.len() - 2] {
        return Err(LinAlgError::NotSquare);
    }
    if a.is_empty() {
        return Ok(a.clone());
    }
    if n == 1 {
        let values = a.as_slice().iter().map(|value| value.exp()).collect();
        return Ok(array(shape, values));
    }
    let diagonal = |matrix: &[f64]| off_diagonal_parts(matrix, n) == (false, false);
    if n > MAX_ORDER && !a.as_slice().chunks_exact(n * n).all(diagonal) {
        return Err(LinAlgError::TooLarge { rows: n });
    }
    let mut values = Vec::with_capacity(a.len());
    for matrix in a.as_slice().chunks_exact(n * n) {
        values.extend(expm_matrix(matrix, n));
    }
    Ok(array(shape, values))
}

/// Returns the order of the Padé approximant and the number of squarings [`expm`] uses for
/// a square matrix of at least two rows: scipy's
/// `scipy.linalg._matfuncs_expm.pick_pade_structure`.
///
/// [`expm`] does not ask for it if the matrix is diagonal.
///
/// # Errors
///
/// Neither is an exception of scipy: [`LinAlgError::NoPadeStructure`] if `a` is not one
/// square matrix of at least two rows, [`LinAlgError::TooLarge`] above [`MAX_ORDER`]
/// rows, also for a diagonal matrix (which [`expm`] computes without asking for it).
pub fn pick_pade_structure(a: &NdArray<f64>) -> Result<PadeStructure, LinAlgError> {
    let shape = a.shape();
    if shape.len() != 2 || shape[0] != shape[1] || shape[0] < 2 {
        return Err(LinAlgError::NoPadeStructure);
    }
    let n = shape[0];
    if n > MAX_ORDER {
        return Err(LinAlgError::TooLarge { rows: n });
    }
    let mut powers = Powers::new(a.as_slice(), n);
    Ok(powers.pick_pade_structure())
}

/// Returns the array of a shape that is known to fit the values.
fn array(shape: &[usize], values: Vec<f64>) -> NdArray<f64> {
    NdArray::from_vec(shape, values).expect("the shape has as many elements as the values")
}

/// Returns `2 ** exponent` (`pow` of the C library, which is exact for powers of two).
fn power_of_two(exponent: f64) -> f64 {
    py::pow(2.0, exponent)
}

/// Returns `(int)x` as C code compiled for x86-64 computes it (`cvttsd2si`): the integer
/// part, and the smallest int for NaN and for values outside the range of an int. (Rust's
/// `as` gives 0 for NaN and the nearest end of the range.)
///
/// The callers pass `ceil(log2(...))` of doubles: NaN, an infinity or a value of at most
/// about 2100 in size, so the two ends of the range are never met exactly. At the lower
/// end `<` would also give the same: `as` saturates -2147483649 to `i32::MIN` too.
fn c_int(x: f64) -> i32 {
    if x.is_nan() || x >= 2_147_483_648.0 || x <= -2_147_483_649.0 {
        i32::MIN
    } else {
        // The range was checked; `as` truncates toward zero like the C cast.
        x as i32
    }
}

/// Returns `fmax(a, b)` of C: the larger value, and the other one if one is NaN. The
/// arguments are norms and their roots, so equal ones are the same number (no `-0.0`).
fn fmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b > a { b } else { a }
}

/// Returns `fmin(a, b)` of C: the smaller value, and the other one if one is NaN. Equal
/// arguments are the same number, as for [`fmax`].
fn fmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b < a { b } else { a }
}

/// Returns the largest value above zero, or zero (the loop `if (x > temp) temp = x`).
///
/// `>=` would give the same: the callers pass absolute values, sums of them and products
/// of them with numbers that are not negative, never `-0.0`, so equal values are the same
/// number; NaN fails both comparisons.
fn largest(values: &[f64]) -> f64 {
    let mut largest = 0.0;
    for &value in values {
        if value > largest {
            largest = value;
        }
    }
    largest
}

/// Returns the 1-norm of the transposed matrix as `dnorm1` computes it: the sums of the
/// absolute values along the first index, added in order, and the largest of them.
fn norm1(matrix: &[f64], n: usize) -> f64 {
    let mut sums: Vec<f64> = matrix[..n].iter().map(|value| value.abs()).collect();
    for row in matrix[n..].chunks_exact(n) {
        for (sum, value) in sums.iter_mut().zip(row) {
            *sum += value.abs();
        }
    }
    largest(&sums)
}

/// Returns whether a matrix has elements other than zero below and above the diagonal:
/// whether the lower and the upper bandwidth of scipy's `bandwidth` are above zero.
fn off_diagonal_parts(matrix: &[f64], n: usize) -> (bool, bool) {
    let mut lower = false;
    let mut upper = false;
    for row in 0..n {
        for column in 0..n {
            if matrix[row * n + column] != 0.0 {
                lower |= column < row;
                upper |= column > row;
            }
        }
    }
    (lower, upper)
}

/// Returns the transposed square matrix (`swap_cf_d`).
fn transposed(matrix: &[f64], n: usize) -> Vec<f64> {
    let mut result = vec![0.0; n * n];
    for row in 0..n {
        for column in 0..n {
            result[row * n + column] = matrix[column * n + row];
        }
    }
    result
}

/// Returns `x @ x` of numpy for a C ordered matrix: `cblas_dgemm` in row-major order, which
/// OpenBLAS computes as `dgemm` of the transposed matrices.
fn matmul_square(x: &[f64], n: usize) -> Vec<f64> {
    let mut result = vec![0.0; n * n];
    dgemm_block(n, n, n, 1.0, x, n, x, n, 0.0, &mut result, n);
    result
}

/// Returns scipy's `_exp_sinch(x)`: the divided differences of `exp` between neighbours,
/// and `exp(x[k])` where two neighbours are equal.
fn exp_sinch(x: &[f64]) -> Vec<f64> {
    x.windows(2)
        .map(|pair| {
            let difference = pair[1] - pair[0];
            if difference == 0.0 {
                pair[0].exp()
            } else {
                (pair[1].exp() - pair[0].exp()) / difference
            }
        })
        .collect()
}

/// The working memory `Am` of scipy's `expm`: five `n x n` matrices that first hold the
/// matrix and its even powers and then the numerator and denominator of the approximant.
///
/// scipy copies the C ordered matrix into `Am[0]` and passes it to Fortran routines, which
/// read it in column-major order. So every BLAS call here works on the transposed
/// matrices, and the port does the same on the same flat data.
struct Powers {
    n: usize,
    am: [Vec<f64>; 5],
}

impl Powers {
    /// Returns the working memory with the matrix in `Am[0]`.
    fn new(matrix: &[f64], n: usize) -> Self {
        assert!(
            n <= MAX_ORDER,
            "expm of a matrix of {n} rows is not ported (at most {MAX_ORDER})"
        );
        let empty = || vec![0.0; n * n];
        Self {
            n,
            am: [matrix.to_vec(), empty(), empty(), empty(), empty()],
        }
    }

    /// Computes `Am[c] = Am[a] Am[b] + beta * Am[c]` with `dgemm`.
    fn multiply(&mut self, a: usize, b: usize, beta: f64, c: usize) {
        let n = self.n;
        let mut target = std::mem::take(&mut self.am[c]);
        dgemm_block(
            n,
            n,
            n,
            1.0,
            &self.am[a],
            n,
            &self.am[b],
            n,
            beta,
            &mut target,
            n,
        );
        self.am[c] = target;
    }

    /// Chooses the order and the scaling, computes the even powers the order needs into
    /// `Am[1..]` and scales them: `pick_pade_structure_d`.
    fn pick_pade_structure(&mut self) -> PadeStructure {
        let n = self.n;
        // `work_arr`: two vectors that the products with |A| alternate between.
        let mut first = vec![1.0; n];
        let mut second = vec![0.0; n];
        let mut abs_a: Vec<f64> = self.am[0].iter().map(|value| value.abs()).collect();
        // `dgemv` with beta = 0 stores zeros in the target first.
        let apply = |abs_a: &[f64], x: &[f64], y: &mut [f64]| {
            y.fill(0.0);
            dgemv_n(n, n, 1.0, abs_a, n, x, false, y);
        };
        let spin = |abs_a: &[f64], first: &mut [f64], second: &mut [f64], times: usize| {
            for _ in 0..times {
                apply(abs_a, second, first);
                apply(abs_a, first, second);
            }
        };
        // The number of squarings that the backward error of an order asks for.
        let squarings_for = |norm: f64, norm_a: f64, coeff: f64, divisor: f64| {
            let lm = c_int(((norm / norm_a / coeff).log2() / divisor).ceil());
            // `<=` would give the same: it replaces 0 by 0.
            if lm < 0 { 0 } else { lm }
        };

        apply(&abs_a, &first, &mut second);
        let mut norm_a = largest(&second);

        self.multiply(0, 0, 0.0, 1);
        self.multiply(1, 1, 0.0, 2);
        self.multiply(2, 1, 0.0, 3);
        let d4 = py::pow(norm1(&self.am[2], n), 0.25);
        let d6 = py::pow(norm1(&self.am[3], n), 1.0 / 6.0);
        let eta0 = fmax(d4, d6);
        let eta1 = eta0;

        spin(&abs_a, &mut first, &mut second, 3);
        if eta0 < THETA[0] && squarings_for(largest(&second), norm_a, COEFF[0], 6.0) == 0 {
            return PadeStructure {
                order: 3,
                squarings: 0,
            };
        }

        spin(&abs_a, &mut first, &mut second, 2);
        if eta1 < THETA[1] && squarings_for(largest(&second), norm_a, COEFF[1], 10.0) == 0 {
            return PadeStructure {
                order: 5,
                squarings: 0,
            };
        }

        self.multiply(2, 2, 0.0, 4);
        let d8 = py::pow(norm1(&self.am[4], n), 0.125);
        let eta2 = fmax(d6, d8);
        spin(&abs_a, &mut first, &mut second, 2);
        if eta2 < THETA[2] && squarings_for(largest(&second), norm_a, COEFF[2], 14.0) == 0 {
            return PadeStructure {
                order: 7,
                squarings: 0,
            };
        }

        spin(&abs_a, &mut first, &mut second, 2);
        if eta2 < THETA[3] && squarings_for(largest(&second), norm_a, COEFF[3], 18.0) == 0 {
            return PadeStructure {
                order: 9,
                squarings: 0,
            };
        }

        self.multiply(3, 2, 0.0, 4);
        let d10 = py::pow(norm1(&self.am[4], n), 0.1);
        let eta3 = fmax(d8, d10);
        let eta4 = fmin(eta2, eta3);
        let mut s = c_int((eta4 / THETA[4]).log2().ceil());
        // `<=` would give the same.
        if s < 0 {
            s = 0;
        }
        if s != 0 {
            let scale = power_of_two(-f64::from(s));
            for value in &mut abs_a {
                *value *= scale;
            }
            // The vector went through 19 products with |A| already.
            let scale_19 = power_of_two(-19.0 * f64::from(s));
            for value in &mut second {
                *value *= scale_19;
            }
            norm_a *= power_of_two(-f64::from(s));
        }
        spin(&abs_a, &mut first, &mut second, 4);
        s += squarings_for(largest(&second), norm_a, COEFF[4], 26.0);

        if s != 0 {
            let exponent = -f64::from(s);
            let scales = [
                py::pow(2.0, exponent),
                py::pow(4.0, exponent),
                py::pow(16.0, exponent),
                py::pow(64.0, exponent),
            ];
            for (matrix, scale) in self.am.iter_mut().zip(scales) {
                for value in matrix {
                    *value *= scale;
                }
            }
        }
        PadeStructure {
            order: 13,
            squarings: usize::try_from(s).expect("the number of squarings is not negative"),
        }
    }

    /// Computes the approximant into `Am[0]`: `pade_UV_calc_d`.
    ///
    /// The numerator `U` goes to `Am[3]` and the denominator part `V` to `Am[1]`, then
    /// `(V - U) X = U` is solved with `dgetrf` and `dgetrs` and the result is `I + 2 X`.
    /// Sums are added from left to right as the C code writes them.
    fn pade_uv_calc(&mut self, order: usize) {
        let n = self.n;
        let diagonal = |matrix: &mut [f64], addend: f64| {
            for index in 0..n {
                matrix[index * n + index] += addend;
            }
        };
        match order {
            3 => {
                let b = [120.0, 60.0, 12.0];
                // U = A2 A + 60 A: `dgemm` with beta = 60 on a copy of A.
                self.am[3] = self.am[0].clone();
                self.multiply(1, 0, b[1], 3);
                // V = 12 A2 + 120 I (`dscal`).
                for value in &mut self.am[1] {
                    *value *= b[2];
                }
                diagonal(&mut self.am[1], b[0]);
            }
            5 => {
                let b = [30240.0, 15120.0, 3360.0, 420.0, 30.0];
                for index in 0..n * n {
                    self.am[4][index] = self.am[2][index] + b[3] * self.am[1][index];
                }
                diagonal(&mut self.am[4], b[1]);
                self.multiply(4, 0, 0.0, 3);
                for index in 0..n * n {
                    self.am[1][index] = b[4] * self.am[2][index] + b[2] * self.am[1][index];
                }
                diagonal(&mut self.am[1], b[0]);
            }
            7 => {
                let b = [
                    17_297_280.0,
                    8_648_640.0,
                    1_995_840.0,
                    277_200.0,
                    25200.0,
                    1512.0,
                    56.0,
                ];
                for index in 0..n * n {
                    self.am[4][index] =
                        self.am[3][index] + b[5] * self.am[2][index] + b[3] * self.am[1][index];
                }
                diagonal(&mut self.am[4], b[1]);
                for index in 0..n * n {
                    self.am[1][index] = b[6] * self.am[3][index]
                        + b[4] * self.am[2][index]
                        + b[2] * self.am[1][index];
                }
                diagonal(&mut self.am[1], b[0]);
                self.multiply(4, 0, 0.0, 3);
            }
            9 => {
                let b = [
                    17_643_225_600.0,
                    8_821_612_800.0,
                    2_075_673_600.0,
                    302_702_400.0,
                    30_270_240.0,
                    2_162_160.0,
                    110_880.0,
                    3960.0,
                    90.0,
                ];
                for index in 0..n * n {
                    let a8 = self.am[4][index];
                    let a2 = self.am[1][index];
                    self.am[4][index] =
                        a8 + b[7] * self.am[3][index] + b[5] * self.am[2][index] + b[3] * a2;
                    self.am[1][index] =
                        b[8] * a8 + b[6] * self.am[3][index] + b[4] * self.am[2][index] + b[2] * a2;
                }
                diagonal(&mut self.am[4], b[1]);
                diagonal(&mut self.am[1], b[0]);
                self.multiply(4, 0, 0.0, 3);
            }
            13 => {
                let b = [
                    64_764_752_532_480_000.0,
                    32_382_376_266_240_000.0,
                    7_771_770_303_897_600.0,
                    1_187_353_796_428_800.0,
                    129_060_195_264_000.0,
                    10_559_470_521_600.0,
                    670_442_572_800.0,
                    33_522_128_640.0,
                    1_323_241_920.0,
                    40_840_800.0,
                    960_960.0,
                    16380.0,
                    182.0,
                ];
                let mut work = vec![0.0; n * n];
                #[expect(clippy::needless_range_loop, reason = "one index into five matrices")]
                for index in 0..n * n {
                    let a2 = self.am[1][index];
                    let a4 = self.am[2][index];
                    let a6 = self.am[3][index];
                    self.am[2][index] = b[7] * a6 + b[5] * a4 + b[3] * a2;
                    self.am[4][index] = b[12] * a6 + b[10] * a4 + b[8] * a2;
                    self.am[1][index] = b[6] * a6 + b[4] * a4 + b[2] * a2;
                    work[index] = a6 + b[11] * a4 + b[9] * a2;
                }
                diagonal(&mut self.am[2], b[1]);
                diagonal(&mut self.am[1], b[0]);
                // V = A6 (182 A6 + 960960 A4 + 1323241920 A2) + ...
                self.multiply(4, 3, 1.0, 1);
                // U = A (A6 (A6 + 16380 A4 + 40840800 A2) + ...)
                let mut inner = std::mem::take(&mut self.am[2]);
                dgemm_block(n, n, n, 1.0, &work, n, &self.am[3], n, 1.0, &mut inner, n);
                self.am[2] = inner;
                // scipy passes beta = 1 here, so `A6` (still in `Am[3]`) is added to `U`.
                self.multiply(2, 0, 1.0, 3);
            }
            _ => unreachable!("pick_pade_structure returns 3, 5, 7, 9 or 13"),
        }

        // V - U: `daxpy` with alpha = -1, whose fused multiply-add is an exact subtraction.
        for index in 0..n * n {
            self.am[1][index] -= self.am[3][index];
        }
        // The data is the transposed matrix for LAPACK, so solve with the transposed
        // factors on the transposed right hand side and transpose back.
        self.am[2] = transposed(&self.am[3], n);
        let mut ipiv = vec![0; n];
        // scipy overwrites the `info` of `dgetrf` (a zero pivot) with that of `dgetrs`.
        // The denominator is the second of the five matrices of scipy's array `Am`, so
        // it starts `n * n` doubles after the aligned start of that array: the pivot
        // search of a column with NaN depends on it. No result of `expm` shows it: with
        // a NaN in the factors every element of the result is NaN (measured on 4000
        // matrices of 9 to 32 rows with one NaN or infinity), but the zeros that the mask
        // at the end of `expm_matrix` writes into the other triangle of a triangular
        // matrix (the identity of 9 rows with NaN at [0, 1]: 81 NaN in the factors, 36
        // zeros below the diagonal of the result).
        let _singular_column = dgetrf_at(n, &mut self.am[1], n, &mut ipiv, n * n);
        let mut solution = std::mem::take(&mut self.am[2]);
        dgetrs_transposed_block(n, n, &self.am[1], n, &ipiv, &mut solution, n);
        for value in &mut solution {
            *value *= 2.0;
        }
        diagonal(&mut solution, 1.0);
        self.am[0] = transposed(&solution, n);
        self.am[2] = solution;
    }
}

/// Returns `expm` of one matrix of at least two rows, in C order.
fn expm_matrix(aw: &[f64], n: usize) -> Vec<f64> {
    let (lower, upper) = off_diagonal_parts(aw, n);
    if !lower && !upper {
        let mut result = vec![0.0; n * n];
        for index in 0..n {
            result[index * n + index] = aw[index * n + index].exp();
        }
        return result;
    }

    let mut powers = Powers::new(aw, n);
    let structure = powers.pick_pade_structure();
    powers.pade_uv_calc(structure.order);
    let mut result = std::mem::take(&mut powers.am[0]);

    let s = structure.squarings;
    if s != 0 {
        if lower && upper {
            for _ in 0..s {
                result = matmul_square(&result, n);
            }
        } else {
            // Triangular: code fragment 2.1 of Al-Mohy and Higham (2009).
            let diagonal: Vec<f64> = (0..n).map(|index| aw[index * n + index]).collect();
            // The first off-diagonal: below the diagonal for a lower triangular matrix.
            let (row_step, column_step) = if upper { (0, 1) } else { (1, 0) };
            let off_diagonal: Vec<f64> = (0..n - 1)
                .map(|index| aw[(index + row_step) * n + index + column_step])
                .collect();
            let scale = power_of_two(-count(s));
            for index in 0..n {
                result[index * n + index] = (diagonal[index] * scale).exp();
            }
            for squaring in (0..s).rev() {
                result = matmul_square(&result, n);
                let scale = power_of_two(-count(squaring));
                let scaled: Vec<f64> = diagonal.iter().map(|value| value * scale).collect();
                for index in 0..n {
                    result[index * n + index] = scaled[index].exp();
                }
                for (index, sinch) in exp_sinch(&scaled).into_iter().enumerate() {
                    result[(index + row_step) * n + index + column_step] =
                        sinch * (off_diagonal[index] * scale);
                }
            }
        }
    }

    // `np.triu` and `np.tril`: zeros in the other triangle of a triangular matrix.
    if !lower || !upper {
        for row in 0..n {
            for column in 0..n {
                if (!lower && column < row) || (lower && column > row) {
                    result[row * n + column] = 0.0;
                }
            }
        }
    }
    result
}

/// Returns a count as a float.
fn count(value: usize) -> f64 {
    f64::from(u32::try_from(value).expect("a number of squarings fits 32 bits"))
}

/// An exception of [`svd`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvdError {
    /// `ValueError`: the array does not have two dimensions.
    NotAMatrix,
    /// `ValueError` of scipy's `_apply_over_batch`: the array has more than two
    /// dimensions and one of the dimensions before the last two has the length 0.
    ZeroSizeBatch,
    /// `ValueError`: the matrix holds NaN or an infinity.
    NotFinite,
    /// `LinAlgError`: the QR iteration of LAPACK did not converge.
    NotConverged,
    /// Not an exception of scipy, which computes a result: the matrix has fewer rows
    /// than columns or more than 25 columns (LAPACK takes other paths there).
    ShapeNotPorted {
        /// The number of rows.
        rows: usize,
        /// The number of columns.
        columns: usize,
    },
    /// Not an exception of scipy, which decomposes each matrix: the array has more than
    /// two dimensions and holds at least one matrix.
    StackNotPorted,
}

impl fmt::Display for SvdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAMatrix => "expected matrix",
            Self::ZeroSizeBatch => "`svd` does not support zero-size batches.",
            Self::NotFinite => "array must not contain infs or NaNs",
            Self::NotConverged => "SVD did not converge",
            Self::ShapeNotPorted { rows, columns } => {
                let limit = if columns > rows {
                    "more columns than rows"
                } else {
                    "more than 25 columns (divide and conquer)"
                };
                return write!(
                    f,
                    "Not ported: svd of {rows} rows and {columns} columns, {limit}. scipy \
                     computes there."
                );
            }
            Self::StackNotPorted => "Not ported: svd of a stack of matrices. scipy computes there.",
        })
    }
}

impl std::error::Error for SvdError {}

impl PyException for SvdError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::NotAMatrix | Self::ZeroSizeBatch | Self::NotFinite => "ValueError",
            Self::NotConverged => "LinAlgError",
            Self::ShapeNotPorted { .. } | Self::StackNotPorted => "NotImplementedError",
        }
    }
}

/// The three results of [`svd`]: `a = u @ diag(s) @ vh`.
#[derive(Debug, Clone, PartialEq)]
pub struct Svd {
    /// The left singular vectors as columns, of the shape of `a`.
    pub u: NdArray<f64>,
    /// The singular values, largest first.
    pub s: Vec<f64>,
    /// The right singular vectors as rows, a square matrix.
    pub vh: NdArray<f64>,
}

/// Returns `scipy.linalg.svd(a, full_matrices=False)` of a matrix with at least as many
/// rows as columns, with the bits of scipy (`dgesdd` of OpenBLAS 0.3.30 in one thread).
///
/// The signs of the singular vectors and the vectors of equal singular values are those
/// of LAPACK. An empty matrix gives empty results.
///
/// # Errors
///
/// [`SvdError`] like scipy: for an array that is no matrix, for a stack without
/// matrices, for NaN or an infinity, and if LAPACK does not converge.
///
/// Two errors are not exceptions of scipy, which computes there:
/// [`SvdError::ShapeNotPorted`] if the matrix has fewer rows than columns or more than 25
/// columns (LAPACK takes other paths), and [`SvdError::StackNotPorted`] if the array has
/// more than two dimensions and holds matrices (scipy decomposes the matrices of such a
/// stack one by one).
pub fn svd(a: &NdArray<f64>) -> Result<Svd, SvdError> {
    if a.as_slice().iter().any(|value| !value.is_finite()) {
        return Err(SvdError::NotFinite);
    }
    let (rows, columns) = match *a.shape() {
        [rows, columns] => (rows, columns),
        [] | [_] => return Err(SvdError::NotAMatrix),
        // scipy loops over the matrices of a stack and has none to loop over here.
        [ref batch @ .., _, _] if batch.contains(&0) => return Err(SvdError::ZeroSizeBatch),
        _ => return Err(SvdError::StackNotPorted),
    };
    if rows == 0 || columns == 0 {
        return Ok(Svd {
            u: NdArray::filled(&[rows, 0], 0.0),
            s: Vec::new(),
            vh: NdArray::filled(&[0, columns], 0.0),
        });
    }
    if columns > rows || columns > lapack::MAX_COLUMNS {
        return Err(SvdError::ShapeNotPorted { rows, columns });
    }
    let mut work = transposed_layout(a.as_slice(), columns, rows);
    let factors = lapack::dgesdd(rows, columns, &mut work).map_err(|_| SvdError::NotConverged)?;
    let from_columns = |data: &[f64], rows: usize, columns: usize| {
        NdArray::from_vec(&[rows, columns], transposed_layout(data, rows, columns))
            .expect("the shape of the factors of dgesdd")
    };
    Ok(Svd {
        u: from_columns(&factors.u, rows, columns),
        s: factors.s,
        vh: from_columns(&factors.vt, columns, columns),
    })
}

/// Returns the data of a matrix stored with a leading dimension of `leading` (and `other`
/// along the second dimension) in the other order: C order to column-major and back.
fn transposed_layout(data: &[f64], leading: usize, other: usize) -> Vec<f64> {
    let mut result = Vec::with_capacity(data.len());
    for outer in 0..leading {
        for inner in 0..other {
            result.push(data[outer + leading * inner]);
        }
    }
    result
}
