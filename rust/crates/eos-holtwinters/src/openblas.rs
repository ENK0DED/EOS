//! The BLAS and LAPACK routines of OpenBLAS that the Holt-Winters fit reaches, with the
//! bits of its Haswell kernels (AVX2 and FMA).
//!
//! scipy's L-BFGS-B and numpy's `@` call OpenBLAS (0.3.30 in `scipy.libs`, 0.3.31 in
//! `numpy.libs`; the kernels used here are the same in both). A kernel adds in an order of
//! its own, with several running sums and with fused multiply-adds, so a plain loop gives
//! other last bits. The objective of the fit is differentiated with a step of 1e-8, which
//! turns a difference in the last bit of a sum into a different search direction. Each
//! function here therefore repeats the operations of the kernel one by one.
//!
//! The kernels are those OpenBLAS selects for `Haswell` (also Zen and all later Intel
//! processors without AVX-512) in one thread. Sources: `kernel/x86_64/` and `lapack/` of
//! OpenBLAS 0.3.30, named at each function. Golden cases: `holtwinters/openblas/*`.
//!
//! Matrices are in column-major order like in LAPACK: element `(row, column)` of a matrix
//! with leading dimension `lda` is `a[row + lda * column]`.
//!
//! What the routines take is what is checked against OpenBLAS, and each says where it
//! stops:
//!
//! - **Strides.** Vectors are slices, that is stride 1. OpenBLAS sums vectors with other
//!   strides in another order in `ddot` and `daxpy`; `dscal` and `dnrm2` compute the same
//!   for any stride, and `dgemv` the same for any stride of `y` (checked).
//! - **Threads.** One thread (`OPENBLAS_NUM_THREADS=1`). With more threads OpenBLAS splits
//!   `ddot` above 10000 elements, and the result depends on the number of threads; see
//!   [`ddot`].
//! - **Sizes.** The routines that OpenBLAS works in blocks for larger sizes panic above
//!   the sizes checked ([`MAX_ROWS_ONE_SIDE`], [`MAX_ROWS_MANY_SIDES`], [`MAX_ROWS_FACTOR`]).
//! - **Factors.** [`dgemv_transposed`] takes a [`Sign`], not a factor: other factors take
//!   paths of OpenBLAS that are not ported.
//! - **Values.** NaN and infinities are handled as OpenBLAS handles them (golden cases with
//!   both for every routine).

use crate::x87::{Extended, ZERO};

/// The largest triangular system [`dtrtrs_upper`] solves for one right hand side: up to
/// here OpenBLAS runs one block of its level 2 code (`DTB_ENTRIES`, 64 for Haswell; golden
/// cases up to 40 rows).
pub const MAX_ROWS_ONE_SIDE: usize = 40;

/// The largest triangular system [`dtrtrs_upper_transposed`] solves for several right hand
/// sides: the level 3 kernel of OpenBLAS is only repeated here for up to 10 rows, the
/// memory of L-BFGS-B.
pub const MAX_ROWS_MANY_SIDES: usize = 10;

/// The largest matrix [`dpotrf_upper`] factors and the most rows [`dgemv_transposed`]
/// multiplies: the sizes checked against OpenBLAS (golden cases up to 12 and 20 rows; the
/// unblocked code runs up to 32 rows, `dgemv` up to 2047 in one block).
pub const MAX_ROWS_FACTOR: usize = 20;

/// The factor of [`dgemv_transposed`]: 1 or -1, the only ones its port is proven for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// The factor 1.
    Plus,
    /// The factor -1.
    Minus,
}

impl Sign {
    /// Returns the factor.
    #[must_use]
    pub fn factor(self) -> f64 {
        match self {
            Self::Plus => 1.0,
            Self::Minus => -1.0,
        }
    }
}

/// Returns `a * b + c` rounded once, as the FMA instructions of the kernels compute it.
#[allow(clippy::disallowed_methods)] // the one place that must fuse, like the kernels
#[inline]
fn fma(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}

/// Returns the dot product of two vectors: `ddot`, also behind numpy's `a @ b`.
///
/// `kernel/x86_64/ddot.c` and `ddot_microk_haswell-2.c`: blocks of 16 elements go into four
/// vectors of four running sums each with fused multiply-adds, the rest is added one by one
/// without fusing.
///
/// This is the result of one thread (`OPENBLAS_NUM_THREADS=1`), for any length. With more
/// threads, OpenBLAS splits vectors of more than 10000 elements into one piece per thread
/// and adds the partial sums, so the result depends on the number of cores: 10001 ones
/// with the first two replaced by `1e16` and `-1e16`, dotted with ones, give 8749 here and
/// 9945 with the 22 threads of the machine of the golden cases.
///
/// Slices have stride 1; for other strides OpenBLAS sums in pairs into two running sums
/// without fusing, which this function does not do.
///
/// # Panics
///
/// If the vectors differ in length.
#[must_use]
pub fn ddot(x: &[f64], y: &[f64]) -> f64 {
    assert!(
        x.len() == y.len(),
        "ddot of {} and {} elements",
        x.len(),
        y.len()
    );
    let blocked = x.len() & !15;
    let mut dot = 0.0;
    if blocked > 0 {
        let mut sums = [[0.0_f64; 4]; 4];
        let (x_blocks, _) = x[..blocked].as_chunks::<16>();
        let (y_blocks, _) = y[..blocked].as_chunks::<16>();
        for (x_block, y_block) in x_blocks.iter().zip(y_blocks) {
            for (register, sum) in sums.iter_mut().enumerate() {
                for (lane, value) in sum.iter_mut().enumerate() {
                    let index = 4 * register + lane;
                    *value = fma(x_block[index], y_block[index], *value);
                }
            }
        }
        // vextractf128, vaddpd per register, then the registers in pairs, then vhaddpd.
        let halves = sums.map(|sum| [sum[0] + sum[2], sum[1] + sum[3]]);
        let first = [halves[0][0] + halves[1][0], halves[0][1] + halves[1][1]];
        let second = [halves[2][0] + halves[3][0], halves[2][1] + halves[3][1]];
        let total = [first[0] + second[0], first[1] + second[1]];
        dot = total[0] + total[1];
    }
    for (x_value, y_value) in x[blocked..].iter().zip(&y[blocked..]) {
        dot += y_value * x_value;
    }
    dot
}

/// Adds `alpha * x` to `y` like the kernel of `daxpy`, which the level 2 code calls.
///
/// `kernel/x86_64/daxpy.c` and `daxpy_microk_haswell-2.c`: fused for the blocks of 16
/// elements, not fused for the rest.
fn axpy_kernel(alpha: f64, x: &[f64], y: &mut [f64]) {
    let blocked = x.len() & !15;
    for (y_value, x_value) in y[..blocked].iter_mut().zip(&x[..blocked]) {
        *y_value = fma(alpha, *x_value, *y_value);
    }
    for (y_value, x_value) in y[blocked..].iter_mut().zip(&x[blocked..]) {
        *y_value += alpha * x_value;
    }
}

/// Adds `alpha * x` to `y`: `daxpy`.
///
/// `interface/axpy.c` returns at once for a factor of 0, so `y` keeps a negative zero and
/// stays finite where `x` is not. Any factor, NaN included.
///
/// Slices have stride 1; for other strides the kernel of OpenBLAS fuses none of the
/// elements, which this function does not do.
///
/// # Panics
///
/// If the vectors differ in length.
pub fn daxpy(alpha: f64, x: &[f64], y: &mut [f64]) {
    assert!(
        x.len() == y.len(),
        "daxpy of {} and {} elements",
        x.len(),
        y.len()
    );
    if alpha == 0.0 {
        return;
    }
    axpy_kernel(alpha, x, y);
}

/// Multiplies `x` by `alpha`: `dscal`, the public routine.
///
/// `interface/scal.c` returns at once for a factor of 1; a factor of 0 multiplies like
/// any other (`kernel/x86_64/dscal.c` with `dummy2 == 1`), so an infinity or a NaN in `x`
/// becomes NaN. Any factor and any stride give the same as here.
pub fn dscal(alpha: f64, x: &mut [f64]) {
    #[allow(clippy::float_cmp)]
    if alpha == 1.0 {
        return;
    }
    for value in x {
        *value *= alpha;
    }
}

/// Multiplies `x` by `alpha` like the kernel of `dscal` when OpenBLAS calls it from inside
/// (`dummy2 == 0`, as `lapack/potf2/potf2_U.c` does): a factor of 0 writes zeros, also over
/// an infinity or a NaN.
fn scal_kernel_inside(alpha: f64, x: &mut [f64]) {
    if alpha == 0.0 {
        x.fill(0.0);
    } else {
        for value in x {
            *value *= alpha;
        }
    }
}

/// Returns the Euclidean norm of `x`: `dnrm2`.
///
/// `kernel/x86_64/nrm2.S` is x87 code, the same loop for every stride: four running sums
/// of squares with 64 bit mantissas
/// (elements `8k`, `8k + 4` in the first, the next ones in the second, third and fourth,
/// the last `n % 8` elements in the first), added as `fourth + ((third + first) + second)`;
/// the root is taken at 64 bits and then rounded to a double. So it does not overflow for
/// large elements, and it rounds twice. `interface/nrm2.c` returns the absolute value of a
/// single element.
#[must_use]
pub fn dnrm2(x: &[f64]) -> f64 {
    match x {
        [] => return 0.0,
        [value] => return value.abs(),
        _ => {}
    }
    let blocked = x.len() / 8 * 8;
    let mut sums = [ZERO; 4];
    for (index, &value) in x[..blocked].iter().enumerate() {
        sums[index % 4] = sums[index % 4].add(Extended::square(value));
    }
    for &value in &x[blocked..] {
        sums[0] = sums[0].add(Extended::square(value));
    }
    let [first, second, third, fourth] = sums;
    fourth.add(third.add(first).add(second)).sqrt().to_f64()
}

/// Adds `alpha * A^T x` to `y` for a matrix of `rows x columns`: `dgemv("T")`.
///
/// `kernel/x86_64/dgemv_t_4.c` and `dgemv_t_microk_haswell-4.c`. The rows up to a multiple
/// of four are summed per column: four columns at a time with fused multiply-adds into four
/// running sums by row (`(s0 + s2) + (s1 + s3)`), then two columns with SSE2 code that does
/// not fuse (two running sums), then one column (also two). The last one to three rows are
/// added afterwards; the compiler fused that C code into `fma(a0, x0, a1 * x1)` and
/// `fma(a2, x2, ..)`, or into `fma(a0, x0, y)` for one row.
///
/// numpy's `matrix @ vector` of a C ordered matrix is this routine on the transposed
/// matrix: `rows` is then the number of numpy columns.
///
/// Only the factors 1 and -1 are ported, as a [`Sign`]: for them the factor changes no
/// bit of a product. With another factor OpenBLAS gives other bits: the compiler fused
/// `y += sum * alpha` after the blocked rows into one rounding (rows `[1.1, 0, 0, 0]`,
/// x ones, y `-1.21` and the factor 1.1 give `2.3092638912203257e-16`, not the
/// `2.220446049250313e-16` of a separate product). And `interface/gemv.c` returns before
/// the kernel for a factor of 0, after scaling `y` by beta (zeros for a beta of 0): an
/// infinity in the matrix then does not reach `y`. `y` here is added to (beta 1); numpy's
/// `@` passes beta 0 on a `y` of zeros, which is the same. The stride of `y` does not
/// change the bits (golden cases with stride 1 and 3).
///
/// # Panics
///
/// If `rows` is above [`MAX_ROWS_FACTOR`] (larger sizes are not checked against OpenBLAS,
/// which also splits them in blocks), or if a slice is too short.
pub fn dgemv_transposed(
    rows: usize,
    columns: usize,
    sign: Sign,
    a: &[f64],
    lda: usize,
    x: &[f64],
    y: &mut [f64],
) {
    assert!(
        rows <= MAX_ROWS_FACTOR,
        "dgemv with {rows} rows is not ported"
    );
    let alpha = sign.factor();
    let column = |index: usize| &a[lda * index..lda * index + rows];
    let rest = rows & 3;
    let blocked = rows - rest;
    if blocked > 0 {
        let mut index = 0;
        for _ in 0..columns >> 2 {
            let mut products = [0.0_f64; 4];
            for (offset, product) in products.iter_mut().enumerate() {
                let values = column(index + offset);
                let mut sums = [0.0_f64; 4];
                for row in 0..blocked {
                    sums[row & 3] = fma(values[row], x[row], sums[row & 3]);
                }
                *product = (sums[0] + sums[2]) + (sums[1] + sums[3]);
            }
            for (offset, product) in products.iter().enumerate() {
                y[index + offset] += product * alpha;
            }
            index += 4;
        }
        if columns & 2 != 0 {
            for offset in 0..2 {
                let values = column(index + offset);
                let mut sums = [0.0_f64; 2];
                for row in 0..blocked {
                    sums[row & 1] += values[row] * x[row];
                }
                y[index + offset] += (sums[0] + sums[1]) * alpha;
            }
            index += 2;
        }
        if columns & 1 != 0 {
            let values = column(index);
            let mut even = [0.0_f64; 2];
            let mut odd = [0.0_f64; 2];
            for row in (0..blocked).step_by(4) {
                even[0] += values[row] * x[row];
                even[1] += values[row + 1] * x[row + 1];
                odd[0] += values[row + 2] * x[row + 2];
                odd[1] += values[row + 3] * x[row + 3];
            }
            let sums = [even[0] + odd[0], even[1] + odd[1]];
            y[index] += (sums[0] + sums[1]) * alpha;
        }
    }
    if rest == 0 {
        return;
    }
    let scaled: Vec<f64> = x[blocked..rows].iter().map(|value| value * alpha).collect();
    for (index, target) in y[..columns].iter_mut().enumerate() {
        let values = &column(index)[blocked..];
        if rest == 1 {
            *target = fma(values[0], scaled[0], *target);
        } else {
            let mut sum = fma(values[0], scaled[0], values[1] * scaled[1]);
            if rest == 3 {
                sum = fma(values[2], scaled[2], sum);
            }
            *target += sum;
        }
    }
}

/// Factors a symmetric positive definite matrix as `U^T U` in place: `dpotrf("U")`.
///
/// Only the upper triangle of the `n x n` matrix is read and written. Returns `info`: 0, or
/// the number (from 1) of the column where the matrix stops being positive definite; the
/// columns before it are factored then.
///
/// `lapack/potf2/potf2_U.c`, the code OpenBLAS runs up to 32 rows: per column the diagonal
/// element minus [`ddot`] of the column above it, its root, then the rest of the row by
/// [`dgemv_transposed`] times the reciprocal of the root. A NaN on the diagonal is not a
/// failure: the factor is NaN from there on and `info` is 0. An infinite diagonal element
/// has the reciprocal 0, and the kernel of `dscal` that `potf2_U.c` calls writes zeros for
/// a factor of 0: the rest of the row becomes 0, even where it is infinite or NaN.
///
/// # Panics
///
/// If `n` is above [`MAX_ROWS_FACTOR`] or `a` is too short.
pub fn dpotrf_upper(n: usize, a: &mut [f64], lda: usize) -> usize {
    assert!(n <= MAX_ROWS_FACTOR, "dpotrf of {n} rows is not ported");
    for j in 0..n {
        let above = a[lda * j..lda * j + j].to_vec();
        let mut diagonal = a[j + lda * j] - ddot(&above, &above);
        if diagonal <= 0.0 {
            a[j + lda * j] = diagonal;
            return j + 1;
        }
        diagonal = diagonal.sqrt();
        a[j + lda * j] = diagonal;
        let later = n - j - 1;
        if later > 0 {
            let mut row: Vec<f64> = (0..later).map(|k| a[j + lda * (j + 1 + k)]).collect();
            if j > 0 {
                dgemv_transposed(
                    j,
                    later,
                    Sign::Minus,
                    &a[lda * (j + 1)..],
                    lda,
                    &above,
                    &mut row,
                );
            }
            scal_kernel_inside(1.0 / diagonal, &mut row);
            for (k, value) in row.iter().enumerate() {
                a[j + lda * (j + 1 + k)] = *value;
            }
        }
    }
    0
}

/// Returns the smaller of two values like `minpd`: the second one unless the first is
/// less, so a NaN in the second place wins and one in the first place loses.
fn sse_min(first: f64, second: f64) -> f64 {
    if first < second { first } else { second }
}

/// Folds the absolute values after the first one into the four two-lane minima of the
/// kernels `amax_sse2.S` and `iamax_sse2.S` (strided path), up to the last odd element.
fn minima_of_pairs(first: f64, rest: &[f64]) -> [[f64; 2]; 4] {
    let mut minima = [[first; 2]; 4];
    let mut fold = |register: usize, pair: &[f64]| {
        minima[register] = [
            sse_min(minima[register][0], pair[0]),
            sse_min(minima[register][1], pair[1]),
        ];
    };
    let (blocks, mut tail) = rest.as_chunks::<16>();
    for block in blocks {
        for (index, pair) in block.as_chunks::<2>().0.iter().enumerate() {
            fold(index % 4, pair);
        }
    }
    if tail.len() & 8 != 0 {
        for (index, pair) in tail[..8].as_chunks::<2>().0.iter().enumerate() {
            fold(index, pair);
        }
        tail = &tail[8..];
    }
    if tail.len() & 4 != 0 {
        fold(0, &tail[..2]);
        fold(1, &tail[2..4]);
        tail = &tail[4..];
    }
    if tail.len() & 2 != 0 {
        fold(2, &tail[..2]);
        tail = &tail[2..];
    }
    if let [last] = tail {
        fold(3, &[*last, *last]);
    }
    minima
}

/// Reduces the four minima to one value like the end of both kernels. Returns the value
/// and the registers as the code leaves them (`iamax_sse2.S` reduces twice for an odd
/// count).
fn reduce_minima(minima: [[f64; 2]; 4]) -> (f64, [[f64; 2]; 4]) {
    let [mut first, second, mut third, fourth] = minima;
    first = [sse_min(first[0], second[0]), sse_min(first[1], second[1])];
    third = [sse_min(third[0], fourth[0]), sse_min(third[1], fourth[1])];
    first = [sse_min(first[0], third[0]), sse_min(first[1], third[1])];
    let value = sse_min(first[1], first[0]);
    (value, [[value, first[1]], first, third, fourth])
}

/// Returns the smallest absolute value like `damin` with a stride (`amax_sse2.S`).
///
/// Without NaN this is the minimum. A NaN is kept or dropped by its position.
fn strided_amin(values: &[f64]) -> f64 {
    reduce_minima(minima_of_pairs(values[0], &values[1..])).0
}

/// Returns the position (from 1) of the smallest absolute value like `idamin` with a
/// stride (`iamax_sse2.S`).
///
/// Without NaN this is the first position of the minimum. With a NaN it can be the
/// position of the NaN, or one past the end.
fn strided_iamin(values: &[f64]) -> usize {
    let count = values.len();
    let mut minima = minima_of_pairs(values[0], &values[1..]);
    if (count - 1) & 1 != 0 {
        minima = reduce_minima(minima).1;
    }
    let minimum = reduce_minima(minima).0;
    // comisd and je: equal or not ordered.
    let stops = |value: f64| value == minimum || value.is_nan() || minimum.is_nan();
    let mut position = 0;
    let (blocks, tail) = values.as_chunks::<8>();
    for block in blocks {
        if block.contains(&minimum) {
            return position
                + 1
                + block[..7]
                    .iter()
                    .position(|&value| stops(value))
                    .unwrap_or(7);
        }
        position += 8;
    }
    let searched = tail.len() & !1;
    if let Some(found) = tail[..searched].iter().position(|&value| stops(value)) {
        return position + found + 1;
    }
    position + searched + 1
}

/// Returns `info` of `dtrtrs` for the diagonal of a triangular matrix: 0, or the position
/// (from 1) of an exact zero.
///
/// `interface/lapack/trtrs.c` asks `damin` for the smallest absolute value and, if that is
/// 0, `idamin` for its place. Both walk the diagonal with SSE2 minima, in which a NaN
/// counts or not by its position: a matrix with a NaN and a zero on the diagonal may pass
/// as regular or report the place of the NaN.
fn singular_diagonal(n: usize, a: &[f64], lda: usize) -> usize {
    let diagonal: Vec<f64> = (0..n).map(|index| a[index + lda * index].abs()).collect();
    if strided_amin(&diagonal) == 0.0 {
        strided_iamin(&diagonal)
    } else {
        0
    }
}

/// Solves `U x = b` or `U^T x = b` with an upper triangular matrix for one right hand side,
/// in place: `dtrtrs("U", trans, "N")` with `nrhs = 1`.
///
/// Returns `info`: 0, or the position (from 1) of a zero on the diagonal, see
/// [`MAX_ROWS_ONE_SIDE`]; `b` is then unchanged.
///
/// `driver/level2/trsv_U.c`: the transposed system is solved from the first row down with
/// [`ddot`] of the column above the diagonal and a division; the plain system from the
/// last row up with a division and the `daxpy` kernel on the column above.
///
/// # Panics
///
/// If `n` is above [`MAX_ROWS_ONE_SIDE`] (OpenBLAS then works in blocks, which is not
/// ported) or a slice is too short.
pub fn dtrtrs_upper(transposed: bool, n: usize, a: &[f64], lda: usize, b: &mut [f64]) -> usize {
    assert!(n <= MAX_ROWS_ONE_SIDE, "dtrtrs of {n} rows is not ported");
    if n == 0 {
        return 0;
    }
    let info = singular_diagonal(n, a, lda);
    if info != 0 {
        return info;
    }
    if transposed {
        for row in 0..n {
            let column = &a[lda * row..lda * row + row];
            if row > 0 {
                b[row] -= ddot(column, &b[..row]);
            }
            b[row] /= a[row + lda * row];
        }
    } else {
        for row in (0..n).rev() {
            b[row] /= a[row + lda * row];
            if row > 0 {
                let (above, value) = b.split_at_mut(row);
                axpy_kernel(-value[0], &a[lda * row..lda * row + row], above);
            }
        }
    }
    0
}

/// Solves `U^T X = B` with an upper triangular matrix for `nrhs > 1` right hand sides, in
/// place: `dtrtrs("U", "T", "N")`. `b` holds the right hand sides as columns with leading
/// dimension `ldb`.
///
/// Returns `info` like [`dtrtrs_upper`].
///
/// `driver/level3/trsm_L.c` with the Haswell kernels: the rows are solved in blocks of
/// four, then two, then one. Before a block the part already solved is taken off with a
/// sum of fused multiply-adds from 0 (the `dgemm` kernel); inside a block each row is
/// multiplied by the reciprocal of the diagonal element and taken off the rows below it
/// without fusing (`kernel/generic/trsm_kernel_LT.c`).
///
/// # Panics
///
/// If `n` is above [`MAX_ROWS_MANY_SIDES`] (from 12 rows on OpenBLAS uses another kernel
/// for the last right hand side), if `nrhs < 2`, or if a slice is too short.
pub fn dtrtrs_upper_transposed(
    n: usize,
    nrhs: usize,
    a: &[f64],
    lda: usize,
    b: &mut [f64],
    ldb: usize,
) -> usize {
    assert!(
        n <= MAX_ROWS_MANY_SIDES,
        "dtrtrs of {n} rows and several sides is not ported"
    );
    assert!(nrhs >= 2, "one right hand side is solved by dtrtrs_upper");
    if n == 0 {
        return 0;
    }
    let info = singular_diagonal(n, a, lda);
    if info != 0 {
        return info;
    }
    let reciprocals: Vec<f64> = (0..n).map(|index| 1.0 / a[index + lda * index]).collect();
    let mut blocks = Vec::new();
    let mut start = 0;
    for size in
        std::iter::repeat_n(4, n >> 2).chain([2, 1].into_iter().filter(|size| n & size != 0))
    {
        blocks.push((start, size));
        start += size;
    }
    for side in 0..nrhs {
        let column = &mut b[ldb * side..ldb * side + n];
        for &(start, size) in &blocks {
            if start > 0 {
                for row in start..start + size {
                    let mut sum = 0.0;
                    for (solved, value) in column[..start].iter().enumerate() {
                        sum = fma(a[solved + lda * row], *value, sum);
                    }
                    column[row] += -sum;
                }
            }
            for row in start..start + size {
                let value = column[row] * reciprocals[row];
                column[row] = value;
                for below in row + 1..start + size {
                    column[below] -= value * a[row + lda * below];
                }
            }
        }
    }
    0
}
