//! The BLAS and LAPACK routines of OpenBLAS that scipy's `expm` and `least_squares` reach,
//! with the bits of its Haswell kernels (AVX2 and FMA).
//!
//! `scipy.linalg.expm` multiplies with `dgemm`, estimates norms with `dgemv` and solves
//! with `dgetrf` and `dgetrs` (OpenBLAS 0.3.30 in `scipy.libs`); the singular value
//! decomposition adds `dnrm2`, `dgemv("T")`, `dger` and `drot`; numpy's `a @ a`, `np.dot`
//! and `np.linalg.norm` call the OpenBLAS of `numpy.libs` (0.3.31, the same kernels). A
//! kernel adds in an order of its own and fuses multiplications with additions, so a plain
//! loop gives other last bits. Each function here repeats the operations of the kernel one
//! by one.
//!
//! The kernels are those OpenBLAS selects for `Haswell` (also Zen and all later Intel
//! processors without AVX-512), **in one thread** (`OPENBLAS_NUM_THREADS=1`, as the
//! recorder pins it). Sources: `kernel/x86_64/`, `kernel/generic/`, `driver/level3/` and
//! `lapack/` of OpenBLAS 0.3.30, named at each function. Golden cases: `scipy/openblas/*`.
//!
//! Matrices are in column-major order like in LAPACK: element `(row, column)` of a matrix
//! with leading dimension `lda` is `a[row + lda * column]`.
//!
//! [`ddot`], [`dnrm2`] and [`dgemv_t`] also serve the Holt-Winters price forecast.

#![expect(
    clippy::needless_range_loop,
    reason = "the loops keep the indices of the C and Fortran sources"
)]

use crate::NotPorted;

/// The largest matrix [`dgemm`], [`dgetrf`] and [`dgetrs_transposed`] take: up to here
/// OpenBLAS runs one block of each routine, without its recursive factorization and without
/// its blocks of 256 columns (golden cases up to this size).
pub const MAX_ORDER: usize = 32;

/// The rows `dgemv` takes in one block (`NBMAX` of `dgemv_n_4.c` and `dgemv_t_4.c`).
pub const GEMV_BLOCK: usize = 2048;

/// Returns `a * b + c` rounded once, as the FMA instructions of the kernels compute it.
#[allow(clippy::disallowed_methods)] // the one place that must fuse, like the kernels
#[inline]
fn fma(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}

/// Returns the dot product of two vectors: `ddot`, also behind numpy's `a @ b` and
/// `np.dot` of two vectors and behind `np.linalg.norm` of a vector.
///
/// `kernel/x86_64/ddot.c` and `ddot_microk_haswell-2.c`: blocks of 16 elements go into four
/// vectors of four running sums each with fused multiply-adds, the rest is added one by one
/// without fusing.
///
/// In several threads OpenBLAS splits vectors of more than 10000 elements, which gives
/// other bits; this is the result of one thread.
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

/// Returns the dot product of a row of a matrix with a vector, as `ddot` computes it for a
/// vector with a stride.
///
/// `kernel/x86_64/ddot.c:dot_compute`, the branch for increments other than 1: products of
/// four elements at a time go into two running sums as `(p0 + p2)` and `(p1 + p3)`, the
/// rest into the first one, and nothing is fused. `strided(k)` is element `k` of the
/// strided vector.
fn ddot_strided(count: usize, strided: impl Fn(usize) -> f64, y: &[f64]) -> f64 {
    let mut first = 0.0;
    let mut second = 0.0;
    let blocked = count & !3;
    let mut index = 0;
    while index < blocked {
        let p0 = y[index] * strided(index);
        let p1 = y[index + 1] * strided(index + 1);
        let p2 = y[index + 2] * strided(index + 2);
        let p3 = y[index + 3] * strided(index + 3);
        first += p0 + p2;
        second += p1 + p3;
        index += 4;
    }
    while index < count {
        first += y[index] * strided(index);
        index += 1;
    }
    second + first
}

/// Adds `alpha * A x` to `y` for a matrix of `rows x columns`: the kernel of `dgemv("N")`.
///
/// `kernel/x86_64/dgemv_n_4.c` and `dgemv_n_microk_haswell-4.c`. The rows up to a multiple
/// of four take four columns at a time as `fma(a2, x2, a0 * x0) + fma(a3, x3, a1 * x1)`,
/// added to `y` with a fused multiplication by `alpha`; then two columns as
/// `a0 * x0 + a1 * x1`, fused with `alpha` likewise; then one column with SSE2 code that
/// multiplies `x` by `alpha` first and fuses nothing. The last one to three rows are summed
/// column after column without fusing and added as `alpha * sum`.
///
/// `dgemv` itself (`interface/gemv.c`) first multiplies `y` by `beta`; for `beta = 0` it
/// stores zeros whatever `y` held (also NaN and infinity). The caller does that. For
/// `alpha == 0` it then returns: `y` stays as it is, also where the matrix holds NaN or
/// an infinity.
///
/// The kernel works in blocks of [`GEMV_BLOCK`] rows, each straight into `y` and each
/// row on its own, so the blocks do not show in one thread (golden cases up to 4100
/// rows).
///
/// A matrix of one to three rows in all (`lda == rows % 4`) has a loop of its own for these
/// last rows: it adds the columns in pairs, `sum += a0 * x0 + a1 * x1`, and for one row in
/// fours.
///
/// `strided` says that the caller passes `x` with an increment other than one (`x` here
/// holds its values next to each other all the same). The kernel then has no code for two
/// columns and none for a matrix of one to three rows: after the columns in fours each
/// column is taken alone. LAPACK applies a reflector from the right that way (`dlarf` with
/// a row of a matrix as the vector).
///
/// # Panics
///
/// If a slice is too short.
#[expect(
    clippy::too_many_arguments,
    reason = "the argument list of the BLAS routine"
)]
pub fn dgemv_n(
    rows: usize,
    columns: usize,
    alpha: f64,
    a: &[f64],
    lda: usize,
    x: &[f64],
    strided: bool,
    y: &mut [f64],
) {
    if rows == 0 || columns == 0 || alpha == 0.0 {
        return;
    }
    let rest = rows & 3;
    let blocked = rows - rest;
    let element = |row: usize, column: usize| a[row + lda * column];
    if blocked > 0 {
        let mut column = 0;
        for _ in 0..columns >> 2 {
            for (row, target) in y[..blocked].iter_mut().enumerate() {
                let even = fma(
                    element(row, column + 2),
                    x[column + 2],
                    element(row, column) * x[column],
                );
                let odd = fma(
                    element(row, column + 3),
                    x[column + 3],
                    element(row, column + 1) * x[column + 1],
                );
                *target = fma(alpha, even + odd, *target);
            }
            column += 4;
        }
        if columns & 2 != 0 && !strided {
            for (row, target) in y[..blocked].iter_mut().enumerate() {
                let sum =
                    element(row, column) * x[column] + element(row, column + 1) * x[column + 1];
                *target = fma(alpha, sum, *target);
            }
            column += 2;
        }
        for column in column..columns {
            let scaled = x[column] * alpha;
            for (row, target) in y[..blocked].iter_mut().enumerate() {
                *target += element(row, column) * scaled;
            }
        }
    }
    // The last one to three rows. A matrix of exactly that many rows (`lda == rest`) has a
    // loop of its own that adds the columns in pairs (in fours for one row).
    let paired = if lda == rest && !strided {
        columns & !3
    } else {
        0
    };
    for row in blocked..rows {
        let product = |column: usize| element(row, column) * x[column];
        let mut sum = 0.0;
        for column in (0..paired).step_by(4) {
            if rest == 1 {
                sum += ((product(column) + product(column + 1)) + product(column + 2))
                    + product(column + 3);
            } else {
                sum += product(column) + product(column + 1);
                sum += product(column + 2) + product(column + 3);
            }
        }
        for column in paired..columns {
            sum += product(column);
        }
        y[row] += alpha * sum;
    }
}

/// Returns the sum of products `a(k) * b(k)` over `k` as the `dgemm` kernel adds it for
/// one element of the result.
///
/// `kernel/x86_64/dgemm_kernel_4x8_haswell.S`: one running sum with a fused multiply-add
/// per `k`, from 0. Only the block of four rows by one column (`KERNEL4x1`, the last
/// column of an odd number of columns) keeps four running sums: the products of whole
/// blocks of eight `k` go into them by `k % 4`, the remaining ones into the first, and
/// they are added as `(s0 + s1) + (s2 + s3)`.
fn gemm_sum(
    four_sums: bool,
    count: usize,
    a: impl Fn(usize) -> f64,
    b: impl Fn(usize) -> f64,
) -> f64 {
    if four_sums {
        let mut sums = [0.0_f64; 4];
        let blocked = count & !7;
        for k in 0..blocked {
            sums[k & 3] = fma(a(k), b(k), sums[k & 3]);
        }
        for k in blocked..count {
            sums[0] = fma(a(k), b(k), sums[0]);
        }
        (sums[0] + sums[1]) + (sums[2] + sums[3])
    } else {
        let mut sum = 0.0;
        for k in 0..count {
            sum = fma(a(k), b(k), sum);
        }
        sum
    }
}

/// Computes `C = alpha * A B + beta * C` for `A` of `m x k`, `B` of `k x n` and `C` of
/// `m x n`: `dgemm("N", "N")`.
///
/// `interface/gemm.c`, `driver/level3/level3.c`, `kernel/x86_64/dgemm_beta_skylakex.c` and
/// `dgemm_kernel_4x8_haswell.S`. `C` is first multiplied by `beta` (zeros are stored for
/// `beta = 0`, also over NaN). Then each element gets `alpha * sum + c`, not fused, with
/// the sum of [`gemm_sum`]: the last column of an odd `n` has four running sums in the rows
/// up to a multiple of four, every other element one.
///
/// numpy's `x @ y` of C ordered matrices is this routine on the transposed matrices
/// (`C^T = Y^T X^T`): pass `y` as `a` and `x` as `b`, with the row-major data as it is.
///
/// # Errors
///
/// [`NotPorted`] if `k` or `n` is above [`MAX_ORDER`]: OpenBLAS then adds in blocks of
/// 256 columns of `A`, and uses threads from 65 on. `m` has no limit: the golden cases go
/// up to 1030 rows.
///
/// # Panics
///
/// If a slice is too short.
#[expect(
    clippy::too_many_arguments,
    reason = "the argument list of the BLAS routine"
)]
pub fn dgemm(
    m: usize,
    n: usize,
    k: usize,
    alpha: f64,
    a: &[f64],
    lda: usize,
    b: &[f64],
    ldb: usize,
    beta: f64,
    c: &mut [f64],
    ldc: usize,
) -> Result<(), NotPorted> {
    if n > MAX_ORDER || k > MAX_ORDER {
        return Err(NotPorted::new(format!(
            "dgemm of {m} x {k} times {k} x {n}, more than {MAX_ORDER} columns (OpenBLAS \
             adds in blocks)"
        )));
    }
    dgemm_block(m, n, k, alpha, a, lda, b, ldb, beta, c, ldc);
    Ok(())
}

/// [`dgemm`] for at most [`MAX_ORDER`] columns in `A` and `B`, which the caller has
/// checked.
#[expect(
    clippy::too_many_arguments,
    reason = "the argument list of the BLAS routine"
)]
pub(crate) fn dgemm_block(
    m: usize,
    n: usize,
    k: usize,
    alpha: f64,
    a: &[f64],
    lda: usize,
    b: &[f64],
    ldb: usize,
    beta: f64,
    c: &mut [f64],
    ldc: usize,
) {
    assert!(
        n <= MAX_ORDER && k <= MAX_ORDER,
        "dgemm of {m} x {k} times {k} x {n} is not ported"
    );
    if m == 0 || n == 0 {
        return;
    }
    #[allow(clippy::float_cmp)] // the kernel compares beta with 1 and 0
    if beta != 1.0 {
        for column in 0..n {
            for value in &mut c[ldc * column..ldc * column + m] {
                *value = if beta == 0.0 { 0.0 } else { *value * beta };
            }
        }
    }
    if k == 0 || alpha == 0.0 {
        return;
    }
    let blocked = m & !3;
    for column in 0..n {
        let last_of_odd = n & 1 != 0 && column == n - 1;
        for row in 0..m {
            let sum = gemm_sum(
                last_of_odd && row < blocked,
                k,
                |index| a[row + lda * index],
                |index| b[index + ldb * column],
            );
            let target = &mut c[row + ldc * column];
            *target += alpha * sum;
        }
    }
}

/// Returns the position of the element of largest absolute value, the first one of equal
/// values: `idamax` (from 0), for at least one element.
///
/// `kernel/x86_64/iamax_sse2.S`. The kernel first takes the maximum and then looks for the
/// first element that is equal to it. For numbers that is all. **With NaN** the result
/// follows from the instructions:
///
/// - The maximum is kept in four pairs, which all start as the first element. Each next
///   element goes into one of them with `maxpd`, which returns the new element unless the
///   kept one is larger: a NaN that comes in replaces the kept value, and the next element
///   of that half of the pair replaces the NaN. The pairs are merged the same way.
/// - The elements after the first are read in pairs. From nine elements on the kernel
///   reads aligned pairs: `aligned` says that the first element is on a multiple of 16
///   bytes, and then the second element is taken alone before the pairs.
/// - The search compares eight elements at once with `cmpeqpd`, which a NaN never
///   satisfies, and then one by one with `comisd`, whose "equal" also holds if either
///   side is NaN. The last element of a group of eight and the element after the last
///   comparison are taken without a comparison; a position after the end is the last
///   element (`interface/imax.c`, and `getf2` likewise).
fn idamax(values: &[f64], aligned: bool) -> usize {
    let count = values.len();
    let magnitude = |index: usize| values[index].abs();
    // `maxpd` and `maxsd`: the kept value if it is larger, else the new one.
    let larger = |kept: f64, new: f64| if kept > new { kept } else { new };
    let mut pairs = [[magnitude(0); 2]; 4];
    let mut position = 1;
    let mut rest = count - 1;
    let by_alignment = rest > 7;
    if by_alignment && aligned {
        let single = magnitude(position);
        pairs[3] = [larger(pairs[3][0], single), larger(pairs[3][1], single)];
        position += 1;
        rest -= 1;
    }
    let mut pair_into = |target: usize, position: &mut usize| {
        let (low, high) = (magnitude(*position), magnitude(*position + 1));
        pairs[target] = [
            larger(pairs[target][0], low),
            larger(pairs[target][1], high),
        ];
        *position += 2;
    };
    for _ in 0..rest >> 4 {
        for target in [0, 1, 2, 3, 0, 1, 2, 3] {
            pair_into(target, &mut position);
        }
    }
    if rest & 8 != 0 {
        for target in 0..4 {
            pair_into(target, &mut position);
        }
    }
    if rest & 4 != 0 {
        pair_into(0, &mut position);
        pair_into(1, &mut position);
    }
    if rest & 2 != 0 {
        pair_into(2, &mut position);
    }
    if rest & 1 != 0 {
        let single = magnitude(position);
        pairs[3] = [larger(pairs[3][0], single), larger(pairs[3][1], single)];
    }
    let merge = |kept: [f64; 2], new: [f64; 2]| [larger(kept[0], new[0]), larger(kept[1], new[1])];
    let [low, high] = merge(merge(pairs[0], pairs[1]), merge(pairs[2], pairs[3]));
    let largest = larger(high, low);

    // `comisd` with `je`: equal, or one of the two is NaN.
    #[allow(clippy::float_cmp)] // the kernel compares for equality
    let same = |index: usize| {
        let value = magnitude(index);
        value == largest || value.is_nan() || largest.is_nan()
    };
    let mut position = 0;
    let mut rest = count;
    if by_alignment && !aligned {
        if same(0) {
            return 0;
        }
        position = 1;
        rest -= 1;
    }
    for _ in 0..rest >> 3 {
        #[allow(clippy::float_cmp)] // `cmpeqpd`
        if (0..8).any(|index| magnitude(position + index) == largest) {
            return (0..7)
                .find(|&index| same(position + index))
                .map_or(position + 7, |index| position + index);
        }
        position += 8;
    }
    for _ in 0..(rest & 6) {
        if same(position) {
            return position;
        }
        position += 1;
    }
    position.min(count - 1)
}

/// Factors a square matrix as `P L U` in place with partial pivoting: `dgetrf`.
///
/// Returns `info`: 0, or the number (from 1) of the first column whose pivot is exactly
/// zero. `ipiv[j]` is the row (from 1) that was exchanged with row `j`.
///
/// `interface/lapack/getrf.c` and `lapack/getf2/getf2_k.c`, the code OpenBLAS runs up to 33
/// columns (not the reference LAPACK: left-looking, column by column). The port stops at
/// [`MAX_ORDER`], 32, the limit of its other kernels: with that limit lifted, this code
/// gave the bits of scipy for 60 matrices of 33 rows (standard normal, some with a NaN or
/// a column of about 1e-300), so 33 columns are a limit of the port only. Per column: the row
/// exchanges of the earlier columns, the part above the diagonal by [`ddot_strided`] of
/// the rows of `L`, the rest by [`dgemv_n`] with `alpha = -1`, the pivot by `idamax`,
/// then the row exchange and a multiplication by the **reciprocal** of the pivot. A pivot
/// that is not zero but below the smallest normal number (2.2e-308) is neither exchanged
/// nor divided by, and neither is a pivot that is NaN. Below an infinite pivot the column
/// becomes zero.
///
/// **NaN.** `idamax` of OpenBLAS keeps or drops a NaN by its place, by the number of
/// elements and, from nine elements on, by whether the column starts on a multiple of 16
/// bytes (see the private `idamax`). This function gives the pivots of a matrix whose
/// first element is on such an address, as numpy allocates its arrays and
/// `scipy.linalg.lapack.dgetrf` passes them: `[[1, 0, 0], [NaN, 1, 0], [3, 0, 1]]` has the
/// pivot rows 1, 1, 2 (from 0).
///
/// **Alignment.** The pivots are those of such a matrix wherever `a` lies in memory; the
/// function has no parameter for another start. scipy's `dgetrf` copies its argument into
/// a new array, which numpy aligns, and every caller in EOS passes such a copy. A view
/// that starts 8 bytes after a multiple of 16, as `overwrite_a=True` passes
/// `np.zeros(82)[1:].reshape((9, 9), order='F')`, gives other pivots in OpenBLAS where a
/// column of nine rows or more holds NaN: the identity of 9 rows with the first column
/// `[2, 3, 2, 4, 4, 2, 4, NaN, 2]` has the pivot rows (from 0) `[3, 1, 2, 4, 6, 5, 6, 7, 8]`
/// on an aligned start, as here, and `[0, 1, 2, 3, 4, 5, 6, 7, 8]` on that view.
///
/// # Errors
///
/// [`NotPorted`] if `n` is above [`MAX_ORDER`]. OpenBLAS factors recursively from 34
/// columns on; 33 is a limit of the port (see above).
///
/// # Panics
///
/// If a slice is too short.
pub fn dgetrf(n: usize, a: &mut [f64], lda: usize, ipiv: &mut [usize]) -> Result<usize, NotPorted> {
    if n > MAX_ORDER {
        return Err(NotPorted::new(format!(
            "dgetrf of {n} columns, more than {MAX_ORDER} (OpenBLAS factors recursively from \
             34 columns on)"
        )));
    }
    Ok(dgetrf_at(n, a, lda, ipiv, 0))
}

/// [`dgetrf`] for at most [`MAX_ORDER`] columns, which the caller has checked, of a matrix
/// that starts `offset` doubles after a multiple of 16 bytes: `expm` factors the second
/// of the matrices of one array.
pub(crate) fn dgetrf_at(
    n: usize,
    a: &mut [f64],
    lda: usize,
    ipiv: &mut [usize],
    offset: usize,
) -> usize {
    assert!(n <= MAX_ORDER, "dgetrf of {n} columns is not ported");
    let mut info = 0;
    for j in 0..n {
        let column = lda * j;
        for i in 0..j {
            let exchanged = ipiv[i] - 1;
            if exchanged != i {
                a.swap(column + i, column + exchanged);
            }
        }
        for i in 1..j {
            let above = a[column..column + i].to_vec();
            let dot = ddot_strided(i, |k| a[i + lda * k], &above);
            a[column + i] -= dot;
        }
        let above = a[column..column + j].to_vec();
        let mut below = a[column + j..column + n].to_vec();
        dgemv_n(n - j, j, -1.0, &a[j..], lda, &above, false, &mut below);
        a[column + j..column + n].copy_from_slice(&below);

        let aligned = (offset + column + j).is_multiple_of(2);
        let pivot_row = j + idamax(&below, aligned);
        ipiv[j] = pivot_row + 1;
        let pivot = a[column + pivot_row];
        if pivot != 0.0 {
            if pivot.abs() >= f64::MIN_POSITIVE {
                let reciprocal = 1.0 / pivot;
                if pivot_row != j {
                    for earlier in 0..=j {
                        a.swap(j + lda * earlier, pivot_row + lda * earlier);
                    }
                }
                // `dscal` as LAPACK code calls it stores zeros for a factor of zero (the
                // reciprocal of an infinite pivot), also over NaN and infinity.
                for value in &mut a[column + j + 1..column + n] {
                    *value = if reciprocal == 0.0 {
                        0.0
                    } else {
                        *value * reciprocal
                    };
                }
            }
        } else if info == 0 {
            info = j + 1;
        }
    }
    info
}

/// Returns the blocks of rows the triangular kernels work in: fours from the first row,
/// then two, then one. Each block is `(first row, rows)`.
fn row_blocks(n: usize) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    let mut start = 0;
    for size in
        std::iter::repeat_n(4, n >> 2).chain([2, 1].into_iter().filter(|size| n & size != 0))
    {
        blocks.push((start, size));
        start += size;
    }
    blocks
}

/// Returns for each right hand side whether the `dgemm` kernel sees it as a single column.
///
/// `driver/level3/trsm_L.c` hands the kernel 24 columns at a time while at least 24 are
/// left, then 8 while more than 8 are left, then the rest; the kernel
/// (`kernel/generic/trsm_kernel_LT.c`, `_LN.c`) splits what it gets into eights, then four,
/// two and one. So the last of an odd number of right hand sides is a column of its own.
fn single_columns(nrhs: usize) -> Vec<bool> {
    let mut single = vec![false; nrhs];
    if nrhs & 1 != 0 {
        single[nrhs - 1] = true;
    }
    single
}

/// Solves `A^T X = B` with the factors of [`dgetrf`], in place: `dgetrs("T")` for more
/// than one right hand side. `b` holds the right hand sides as columns with leading
/// dimension `ldb`.
///
/// `lapack/getrs/getrs_single.c` and `driver/level3/trsm_L.c` with the Haswell kernels:
/// first `U^T Y = B` from the first row down, then `L^T X = Y` from the last row up, then
/// the row exchanges in reverse. The rows are solved in the blocks of [`row_blocks`].
/// Before a block the rows already solved are taken off with the sum of the `dgemm` kernel
/// ([`gemm_sum`], four running sums for a block of four rows in a single column); inside a
/// block each row is multiplied by the reciprocal of the diagonal element (by 1 for `L`)
/// and taken off the other rows without fusing (`kernel/generic/trsm_kernel_LT.c`,
/// `_LN.c`).
///
/// OpenBLAS runs this code only in one thread. With more threads it gives each thread
/// some of the right hand sides (`getrs_parallel.c`), each of which may then be a single
/// column: from 12 rows on, the results of several threads differ from these.
///
/// # Errors
///
/// [`NotPorted`] if `n` is above [`MAX_ORDER`] (OpenBLAS then solves in blocks), or if
/// `nrhs` is 1 (OpenBLAS solves one right hand side with other code, `dtrsv`). Without a
/// right hand side nothing is done.
///
/// # Panics
///
/// If a slice is too short.
pub fn dgetrs_transposed(
    n: usize,
    nrhs: usize,
    a: &[f64],
    lda: usize,
    ipiv: &[usize],
    b: &mut [f64],
    ldb: usize,
) -> Result<(), NotPorted> {
    if n > MAX_ORDER {
        return Err(NotPorted::new(format!(
            "dgetrs of {n} rows, more than {MAX_ORDER} (OpenBLAS solves in blocks)"
        )));
    }
    if nrhs == 1 {
        return Err(NotPorted::new(
            "dgetrs of one right hand side (OpenBLAS solves it with dtrsv)",
        ));
    }
    dgetrs_transposed_block(n, nrhs, a, lda, ipiv, b, ldb);
    Ok(())
}

/// [`dgetrs_transposed`] for at most [`MAX_ORDER`] rows and not exactly one right hand
/// side, which the caller has checked.
pub(crate) fn dgetrs_transposed_block(
    n: usize,
    nrhs: usize,
    a: &[f64],
    lda: usize,
    ipiv: &[usize],
    b: &mut [f64],
    ldb: usize,
) {
    assert!(n <= MAX_ORDER, "dgetrs of {n} rows is not ported");
    assert!(nrhs != 1, "dgetrs of one right hand side is not ported");
    if n == 0 || nrhs == 0 {
        return;
    }
    let blocks = row_blocks(n);
    let single = single_columns(nrhs);
    let reciprocals: Vec<f64> = (0..n).map(|index| 1.0 / a[index + lda * index]).collect();
    for (side, &single_column) in single.iter().enumerate() {
        let column = &mut b[ldb * side..ldb * side + n];
        // U^T Y = B
        for &(start, size) in &blocks {
            if start > 0 {
                for row in start..start + size {
                    let sum = gemm_sum(
                        single_column && size == 4,
                        start,
                        |solved| a[solved + lda * row],
                        |solved| column[solved],
                    );
                    column[row] -= sum;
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
        // L^T X = Y, with ones on the diagonal of L
        for &(start, size) in blocks.iter().rev() {
            let end = start + size;
            if end < n {
                for row in start..end {
                    let sum = gemm_sum(
                        single_column && size == 4,
                        n - end,
                        |solved| a[end + solved + lda * row],
                        |solved| column[end + solved],
                    );
                    column[row] -= sum;
                }
            }
            for row in (start..end).rev() {
                let value = column[row];
                for above in start..row {
                    column[above] -= value * a[row + lda * above];
                }
            }
        }
    }
    for row in (0..n).rev() {
        let exchanged = ipiv[row] - 1;
        if exchanged != row {
            for side in 0..nrhs {
                b.swap(row + ldb * side, exchanged + ldb * side);
            }
        }
    }
}

/// A non-negative number of the x87 unit: `mantissa * 2^exponent` with 64 bits of mantissa,
/// the top bit set (or a mantissa of zero for the number zero).
///
/// `dnrm2` of OpenBLAS runs on the x87 unit, whose registers hold 64 bits of mantissa and
/// round every result to that. A sum of squares in `f64` gives other bits, so the three
/// operations the kernel needs are done here on integers. The exponent of the x87 unit
/// has 15 bits: no square of a double overflows or underflows it.
#[derive(Clone, Copy)]
pub(crate) struct Extended {
    mantissa: u64,
    exponent: i32,
}

impl Extended {
    const ZERO: Self = Self {
        mantissa: 0,
        exponent: 0,
    };

    /// Returns `mantissa * 2^exponent` for a mantissa whose highest bit is set (or zero).
    pub(crate) fn from_parts(mantissa: u64, exponent: i32) -> Self {
        Self { mantissa, exponent }
    }

    /// Loads the magnitude of a finite double, which is exact.
    fn from_magnitude(value: f64) -> Self {
        let bits = value.to_bits() & (u64::MAX >> 1);
        let biased = i32::try_from(bits >> 52).unwrap_or(0);
        let fraction = bits & ((1 << 52) - 1);
        let (mantissa, exponent) = if biased == 0 {
            (fraction, -1074)
        } else {
            (fraction | (1 << 52), biased - 1075)
        };
        if mantissa == 0 {
            return Self::ZERO;
        }
        let shift = mantissa.leading_zeros();
        Self {
            mantissa: mantissa << shift,
            exponent: exponent - i32::try_from(shift).unwrap_or(0),
        }
    }

    /// Rounds `value * 2^exponent` to 64 bits of mantissa, to nearest and ties to even.
    /// `sticky` says that bits below the last bit of `value` were dropped before.
    fn rounded(value: u128, exponent: i32, sticky: bool) -> Self {
        if value == 0 {
            return Self::ZERO;
        }
        let bits = 128 - value.leading_zeros();
        if bits <= 64 {
            let shift = 64 - bits;
            return Self {
                mantissa: u64::try_from(value << shift).unwrap_or(u64::MAX),
                exponent: exponent - i32::try_from(shift).unwrap_or(0),
            };
        }
        let shift = bits - 64;
        let mut mantissa = u64::try_from(value >> shift).unwrap_or(u64::MAX);
        let rest = value & ((1_u128 << shift) - 1);
        let half = 1_u128 << (shift - 1);
        let mut exponent = exponent + i32::try_from(shift).unwrap_or(0);
        if rest > half || (rest == half && (sticky || mantissa & 1 == 1)) {
            mantissa = mantissa.wrapping_add(1);
            if mantissa == 0 {
                mantissa = 1 << 63;
                exponent += 1;
            }
        }
        Self { mantissa, exponent }
    }

    /// `fmul %st(0), %st`: the square, rounded.
    fn square(self) -> Self {
        let mantissa = u128::from(self.mantissa);
        Self::rounded(mantissa * mantissa, 2 * self.exponent, false)
    }

    /// `faddp`: the sum, rounded.
    fn add(self, other: Self) -> Self {
        if self.mantissa == 0 {
            return other;
        }
        if other.mantissa == 0 {
            return self;
        }
        let (high, low) = if self.exponent >= other.exponent {
            (self, other)
        } else {
            (other, self)
        };
        let distance = u32::try_from(high.exponent - low.exponent).unwrap_or(u32::MAX);
        let wide = u128::from(low.mantissa) << 63;
        let (shifted, sticky) = if distance >= 127 {
            (0, true)
        } else {
            (wide >> distance, wide & ((1_u128 << distance) - 1) != 0)
        };
        Self::rounded(
            (u128::from(high.mantissa) << 63) + shifted,
            high.exponent - 63,
            sticky,
        )
    }

    /// `fsqrt`: the square root, rounded.
    fn sqrt(self) -> Self {
        if self.mantissa == 0 {
            return self;
        }
        // An even exponent is left after the shift, so the root of the integer is the
        // mantissa of the result: 64 bits, exact below the last one.
        let shift: i32 = if self.exponent & 1 == 0 { 64 } else { 63 };
        let radicand = u128::from(self.mantissa) << shift;
        let mut root = radicand.isqrt();
        let exponent = (self.exponent - shift) / 2;
        // Above `root + 1/2` exactly if the rest is above `root`: a tie cannot occur.
        if radicand - root * root > root {
            root += 1;
        }
        Self::rounded(root, exponent, false)
    }

    /// `fst` to a double: rounded once more, to 53 bits (or fewer for a subnormal).
    pub(crate) fn to_f64(self) -> f64 {
        if self.mantissa == 0 {
            return 0.0;
        }
        let exponent = self.exponent + 63;
        if exponent > 1023 {
            return f64::INFINITY;
        }
        let shift = 11 + u32::try_from((-1022 - exponent).max(0)).unwrap_or(u32::MAX);
        if shift > 64 {
            return 0.0;
        }
        let mantissa = u128::from(self.mantissa);
        let mut kept = mantissa >> shift;
        let rest = mantissa & ((1_u128 << shift) - 1);
        let half = 1_u128 << (shift - 1);
        if rest > half || (rest == half && kept & 1 == 1) {
            kept += 1;
        }
        // A normal number keeps its leading bit in `kept`: adding the biased exponent less
        // one carries it into the exponent, also when rounding reached the next power of two.
        let biased = u128::try_from((exponent + 1022).max(0)).unwrap_or(0);
        let bits = (biased << 52) + kept;
        f64::from_bits(u64::try_from(bits).unwrap_or(u64::MAX))
    }
}

/// Returns the Euclidean norm of `x`: `dnrm2`.
///
/// `interface/nrm2.c` and `kernel/x86_64/nrm2.S`, the kernel of every x86-64 processor.
/// One value gives its magnitude. Else the kernel squares and adds on the x87 unit with
/// 64 bits of mantissa: the values of the blocks of eight go to four sums in turn, the
/// rest to the first sum, the end is `((s2 + s0) + s1) + s3`, its square root, and only
/// then the rounding to a double. So the result is rounded twice and no square overflows:
/// `dnrm2([1e200, 1e200])` is finite. It is the same for a strided vector.
#[must_use]
pub fn dnrm2(x: &[f64]) -> f64 {
    match x {
        [] => return 0.0,
        [value] => return value.abs(),
        _ => {}
    }
    if x.iter().any(|value| value.is_nan()) {
        return f64::NAN;
    }
    if x.iter().any(|value| value.is_infinite()) {
        return f64::INFINITY;
    }
    let blocked = x.len() & !7;
    let mut sums = [Extended::ZERO; 4];
    for (index, &value) in x.iter().enumerate() {
        let lane = if index < blocked { index & 3 } else { 0 };
        sums[lane] = sums[lane].add(Extended::from_magnitude(value).square());
    }
    sums[2]
        .add(sums[0])
        .add(sums[1])
        .add(sums[3])
        .sqrt()
        .to_f64()
}

/// Adds `alpha * A^T x` to `y` for a matrix of `rows x columns`: the kernel of
/// `dgemv("T")`.
///
/// `kernel/x86_64/dgemv_t_4.c` and `dgemv_t_microk_haswell-4.c`. The rows up to a multiple
/// of four, in blocks of [`GEMV_BLOCK`] rows: the columns up to a multiple of four keep
/// four fused sums, one per row modulo four, and give `(s0 + s2) + (s1 + s3)`, added as
/// `y + sum * alpha`; of the last columns, a pair is summed by SSE2 code without fusing
/// (two sums, even and odd rows), a single column likewise with four sums, and both are
/// added as `fma(alpha, sum, y)`. The last one to three rows follow with `x * alpha`:
/// three rows add `fma(a2, x2, fma(a0, x0, a1 * x1))`, two rows `fma(a0, x0, a1 * x1)`,
/// one row is fused into `y` itself, `fma(a0, x0, y)` (the compiler fused these loops).
///
/// `dgemv` itself first multiplies `y` by `beta` and returns for `alpha == 0`, see
/// [`dgemv_n`]. numpy's `a.dot(x)` of an array in C order is this routine on the
/// transposed memory.
///
/// # Panics
///
/// If a slice is too short.
pub fn dgemv_t(
    rows: usize,
    columns: usize,
    alpha: f64,
    a: &[f64],
    lda: usize,
    x: &[f64],
    y: &mut [f64],
) {
    if rows == 0 || columns == 0 || alpha == 0.0 {
        return;
    }
    let element = |row: usize, column: usize| a[row + lda * column];
    let rest = rows & 3;
    let blocked = rows - rest;
    let wide = columns & !3;
    let mut first = 0;
    while first < blocked {
        let last = (first + GEMV_BLOCK).min(blocked);
        for (column, target) in y[..wide].iter_mut().enumerate() {
            let mut sums = [0.0_f64; 4];
            for row in first..last {
                let lane = (row - first) & 3;
                sums[lane] = fma(element(row, column), x[row], sums[lane]);
            }
            *target += ((sums[0] + sums[2]) + (sums[1] + sums[3])) * alpha;
        }
        let mut column = wide;
        if columns & 2 != 0 {
            for target in &mut y[column..column + 2] {
                let mut sums = [0.0_f64; 2];
                for row in first..last {
                    sums[(row - first) & 1] += element(row, column) * x[row];
                }
                *target = fma(alpha, sums[0] + sums[1], *target);
                column += 1;
            }
        }
        if columns & 1 != 0 {
            let mut sums = [0.0_f64; 4];
            for row in first..last {
                sums[(row - first) & 3] += element(row, column) * x[row];
            }
            y[column] = fma(alpha, (sums[0] + sums[2]) + (sums[1] + sums[3]), y[column]);
        }
        first = last;
    }
    let scaled = |offset: usize| x[blocked + offset] * alpha;
    for (column, target) in y[..columns].iter_mut().enumerate() {
        let value = |offset: usize| element(blocked + offset, column);
        match rest {
            3 => {
                *target += fma(
                    value(2),
                    scaled(2),
                    fma(value(0), scaled(0), value(1) * scaled(1)),
                );
            }
            2 => *target += fma(value(0), scaled(0), value(1) * scaled(1)),
            1 => *target = fma(value(0), scaled(0), *target),
            _ => {}
        }
    }
}

/// Adds `alpha * x y^T` to the matrix `a` of `rows x columns`: `dger`.
///
/// `interface/ger.c`, `kernel/generic/ger.c` and the `daxpy` kernel
/// (`kernel/x86_64/daxpy.c`, `daxpy_microk_haswell-2.c`): each column adds
/// `(alpha * y[column]) * x`, fused for the rows up to a multiple of 16 and not fused for
/// the rest. Nothing happens for `alpha == 0`.
///
/// # Panics
///
/// If a slice is too short.
pub fn dger(
    rows: usize,
    columns: usize,
    alpha: f64,
    x: &[f64],
    y: &[f64],
    a: &mut [f64],
    lda: usize,
) {
    if rows == 0 || columns == 0 || alpha == 0.0 {
        return;
    }
    let fused = rows & !15;
    for (column, &y_value) in y[..columns].iter().enumerate() {
        let factor = alpha * y_value;
        let target = &mut a[lda * column..lda * column + rows];
        for (row, (value, &x_value)) in target.iter_mut().zip(x).enumerate() {
            *value = if row < fused {
                fma(factor, x_value, *value)
            } else {
                factor * x_value + *value
            };
        }
    }
}

/// Returns one pair of a plane rotation, `(c * x + s * y, c * y - s * x)`: `drot`.
///
/// `kernel/x86_64/drot.c`: its vector code, its loop for the last values and its loop for
/// strided vectors all compute `fma(c, x, s * y)` and `fma(c, y, -(s * x))`.
#[must_use]
pub fn drot(x: f64, y: f64, c: f64, s: f64) -> (f64, f64) {
    (fma(c, x, s * y), fma(c, y, -(s * x)))
}

/// Adds `alpha * x` to `y`: `daxpy`.
///
/// `interface/axpy.c`, `kernel/x86_64/daxpy.c` and `daxpy_microk_haswell-2.c`: nothing
/// happens for `alpha == 0` (also not for NaN or infinity in `x`); else the elements up to
/// a multiple of 16 are fused, `fma(alpha, x, y)`, and the rest is not, `y + alpha * x`.
/// In several threads OpenBLAS splits vectors of more than 10000 elements, which gives
/// the same sums.
///
/// # Panics
///
/// If `y` is shorter than `x`.
pub fn daxpy(alpha: f64, x: &[f64], y: &mut [f64]) {
    if alpha == 0.0 {
        return;
    }
    let fused = x.len() & !15;
    for (index, (target, &value)) in y[..x.len()].iter_mut().zip(x).enumerate() {
        *target = if index < fused {
            fma(alpha, value, *target)
        } else {
            *target + alpha * value
        };
    }
}

/// Returns numpy's `x.dot(y)` of two vectors of one length, also `np.dot(x, y)`.
///
/// numpy (`cblas_matrixproduct`) takes a vector of one element for a scalar: two of them
/// give the plain product, so `-0.0 * 1.0` stays `-0.0`. Longer vectors give [`ddot`],
/// which starts its sum at `+0.0`.
///
/// # Panics
///
/// If the vectors differ in length.
#[must_use]
pub fn vector_dot_vector(x: &[f64], y: &[f64]) -> f64 {
    match (x, y) {
        ([x], [y]) => y * x,
        _ => ddot(x, y),
    }
}

/// Returns numpy's product of a matrix whose memory holds `long` vectors of `short`
/// elements next to each other with a vector of `short` elements: the cases of
/// `cblas_matrixproduct` that both [`matrix_dot_vector`] and [`transposed_dot_vector`]
/// share. `None` for the matrices that go to `dgemv`.
///
/// A vector of one element is a scalar to numpy: the product with one element is plain,
/// and the product with a longer column is [`daxpy`] into zeros (so `-0.0` becomes `+0.0`,
/// and a multiplier of 0 gives zeros also for NaN and infinity). A matrix that is one
/// vector gives [`ddot`]. Without elements the result is zeros.
fn dot_without_gemv(a: &[f64], long: usize, short: usize, x: &[f64]) -> Option<Vec<f64>> {
    if long == 0 {
        return Some(Vec::new());
    }
    if short == 0 {
        return Some(vec![0.0; long]);
    }
    if short == 1 {
        if long == 1 {
            return Some(vec![x[0] * a[0]]);
        }
        let mut product = vec![0.0; long];
        daxpy(x[0], &a[..long], &mut product);
        return Some(product);
    }
    (long == 1).then(|| vec![ddot(&a[..short], &x[..short])])
}

/// Returns numpy's `a.dot(x)` of a matrix `a` of `rows x columns` in C order and a vector.
///
/// numpy (`cblas_matrixproduct`) calls `dgemv` on the memory of the array, which is the
/// transposed matrix in column-major order, so this is [`dgemv_t`]. A matrix of one row is
/// a vector to numpy and gives [`ddot`]; a vector of one element is a scalar: it is
/// multiplied with a matrix of one element, and added to zeros by [`daxpy`] for a matrix
/// of one column.
///
/// # Panics
///
/// If a slice is too short.
#[must_use]
pub fn matrix_dot_vector(a: &[f64], rows: usize, columns: usize, x: &[f64]) -> Vec<f64> {
    if let Some(product) = dot_without_gemv(a, rows, columns, x) {
        return product;
    }
    let mut product = vec![0.0; rows];
    dgemv_t(columns, rows, 1.0, a, columns, x, &mut product);
    product
}

/// Returns numpy's `a.T.dot(y)` of a matrix `a` of `rows x columns` in C order and a
/// vector.
///
/// The transposed array is in Fortran order, so numpy calls `dgemv("N")` on the same
/// memory: [`dgemv_n`]. A matrix of one column is a vector to numpy and gives [`ddot`]; a
/// vector of one element is a scalar: it is multiplied with a matrix of one element, and
/// added to zeros by [`daxpy`] for a matrix of one row.
///
/// # Panics
///
/// If a slice is too short.
#[must_use]
pub fn transposed_dot_vector(a: &[f64], rows: usize, columns: usize, y: &[f64]) -> Vec<f64> {
    if let Some(product) = dot_without_gemv(a, columns, rows, y) {
        return product;
    }
    let mut product = vec![0.0; columns];
    dgemv_n(columns, rows, 1.0, a, columns, y, false, &mut product);
    product
}

#[cfg(test)]
mod norm_tests {
    use super::{Extended, dnrm2};

    #[test]
    fn squares_and_roots_keep_subnormals_and_large_values() {
        for x in [5e-324_f64, 1e-160, 0.1, 3.0, 1e200, f64::MAX] {
            assert_eq!(dnrm2(&[x, 0.0]).to_bits(), x.to_bits());
        }
        assert_eq!(dnrm2(&[-0.0, 0.0]).to_bits(), 0);
        assert_eq!(dnrm2(&[1.5e308, 1.5e308]), f64::INFINITY);
        assert_eq!(dnrm2(&[f64::NEG_INFINITY, 1.0]), f64::INFINITY);
        assert!(dnrm2(&[f64::INFINITY, f64::NAN]).is_nan());
    }

    #[test]
    fn sums_round_to_the_even_64_bit_mantissa() {
        let one = Extended::from_magnitude(1.0);
        let half = Extended::from_parts(1 << 63, -127);
        assert_eq!(one.add(half).mantissa, 1 << 63);
        assert_eq!(one.add(half.add(half)).mantissa, (1 << 63) + 1);
    }
}
