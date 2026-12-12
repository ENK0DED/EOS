//! The LAPACK routines behind `scipy.linalg.svd`, line by line.
//!
//! `scipy.linalg.svd` calls `dgesdd` of the OpenBLAS in `scipy.libs`. Apart from a few
//! routines (`dgetrf`, `dgetrs`, see [`crate::openblas`]) OpenBLAS ships the reference
//! LAPACK unchanged, compiled without fused multiplications, so the routines here follow
//! the Fortran of `lapack-netlib/SRC` (LAPACK 3.11 in OpenBLAS 0.3.30) statement by
//! statement and call the kernels of [`crate::openblas`] where the Fortran calls BLAS.
//! That gives the bits of `dgesdd`, which the trust region steps of `least_squares` need:
//! see `rust/PORTING.md`.
//!
//! Ported is the one path the callers reach: at least as many rows as columns, at most
//! [`MAX_COLUMNS`] columns, singular vectors of the size of the smaller dimension
//! (`jobz = "S"`). For so few columns LAPACK takes its unblocked routines everywhere and
//! the plain QR iteration (`dbdsqr`) instead of divide and conquer.
//!
//! Matrices are in column-major order with a leading dimension, like in LAPACK. The
//! comments name the routine and the variables of the Fortran. Golden cases:
//! `scipy/linalg/svd_*` and `scipy/openblas/*`.

#![expect(
    clippy::needless_range_loop,
    reason = "the loops keep the indices of the C and Fortran sources"
)]

use eos_numeric::py::pow;

use crate::openblas::{dgemm_block, dgemv_n, dgemv_t, dger, dnrm2, drot};

/// The most columns [`dgesdd`] takes: above it `dbdsdc` divides and conquers (`SMLSIZ`).
pub(crate) const MAX_COLUMNS: usize = 25;

/// `DLAMCH('E')`: half the distance from 1 to the next double.
const EPSILON: f64 = f64::EPSILON / 2.0;
/// `DLAMCH('S')`: the smallest normal double.
const SAFE_MINIMUM: f64 = f64::MIN_POSITIVE;

/// The factors of the singular value decomposition `a = u * diag(s) * vt`.
pub(crate) struct Factors {
    /// The left singular vectors in column-major order, `rows x columns`.
    pub(crate) u: Vec<f64>,
    /// The singular values, largest first.
    pub(crate) s: Vec<f64>,
    /// The transposed right singular vectors in column-major order, `columns x columns`.
    pub(crate) vt: Vec<f64>,
}

/// `dbdsqr` gave up: `scipy.linalg.svd` raises `LinAlgError("SVD did not converge")`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotConverged;

/// `SIGN(a, b)` of Fortran: the magnitude of `a` with the sign bit of `b`.
fn sign(a: f64, b: f64) -> f64 {
    a.copysign(b)
}

/// `MAX(a, b)` and `MIN(a, b)` of Fortran for numbers that are not NaN.
fn larger(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

fn smaller(a: f64, b: f64) -> f64 {
    if a > b { b } else { a }
}

/// `dscal` as LAPACK reaches it (`interface/scal.c`): every value times `alpha`, also for
/// `alpha == 0`; nothing for `alpha == 1`.
fn dscal(alpha: f64, x: &mut [f64]) {
    if alpha != 1.0 {
        for value in x {
            *value *= alpha;
        }
    }
}

/// `DLAPY2`: `sqrt(x^2 + y^2)` without needless overflow.
fn dlapy2(x: f64, y: f64) -> f64 {
    if y.is_nan() {
        return y;
    }
    if x.is_nan() {
        return x;
    }
    let w = larger(x.abs(), y.abs());
    let z = smaller(x.abs(), y.abs());
    if z == 0.0 || w > f64::MAX {
        w
    } else {
        let ratio = z / w;
        w * (1.0 + ratio * ratio).sqrt()
    }
}

/// `DLARFG`: the Householder reflector that maps `(alpha, x)` to `(beta, 0)`. Leaves
/// `beta` in `alpha` and the vector of the reflector in `x`, returns `tau`.
fn dlarfg(alpha: &mut f64, x: &mut [f64]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    let mut xnorm = dnrm2(x);
    if xnorm == 0.0 {
        return 0.0;
    }
    let mut beta = -sign(dlapy2(*alpha, xnorm), *alpha);
    let safmin = SAFE_MINIMUM / EPSILON;
    let mut knt = 0;
    if beta.abs() < safmin {
        let rsafmn = 1.0 / safmin;
        loop {
            knt += 1;
            dscal(rsafmn, x);
            beta *= rsafmn;
            *alpha *= rsafmn;
            if !(beta.abs() < safmin && knt < 20) {
                break;
            }
        }
        xnorm = dnrm2(x);
        beta = -sign(dlapy2(*alpha, xnorm), *alpha);
    }
    let tau = (beta - *alpha) / beta;
    dscal(1.0 / (*alpha - beta), x);
    for _ in 0..knt {
        beta *= safmin;
    }
    *alpha = beta;
    tau
}

/// The side a reflector is applied from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// `DLARF`: applies the reflector `H = I - tau * v * v^T` to the `m x n` matrix `c`, from
/// the left (`H * C`, `v` of `m` values) or from the right (`C * H`, `v` of `n` values).
fn dlarf(side: Side, m: usize, n: usize, v: &[f64], tau: f64, c: &mut [f64], ldc: usize) {
    if tau == 0.0 {
        return;
    }
    let mut lastv = if side == Side::Left { m } else { n };
    while lastv > 0 && v[lastv - 1] == 0.0 {
        lastv -= 1;
    }
    if lastv == 0 {
        return;
    }
    let element = |row: usize, column: usize| c[row + ldc * column];
    if side == Side::Left {
        // ILADLC: the last column of C(1:lastv, :) that is not zero.
        let lastc = (0..n)
            .rev()
            .find(|&column| (0..lastv).any(|row| element(row, column) != 0.0))
            .map_or(0, |column| column + 1);
        if lastc == 0 {
            return;
        }
        let mut work = vec![0.0; lastc];
        dgemv_t(lastv, lastc, 1.0, c, ldc, v, &mut work);
        dger(lastv, lastc, -tau, v, &work, c, ldc);
    } else {
        // ILADLR: the last row of C(:, 1:lastv) that is not zero.
        let lastc = (0..m)
            .rev()
            .find(|&row| (0..lastv).any(|column| element(row, column) != 0.0))
            .map_or(0, |row| row + 1);
        if lastc == 0 {
            return;
        }
        let mut work = vec![0.0; lastc];
        // The vector of a reflector applied from the right is a row of a matrix: strided.
        dgemv_n(lastc, lastv, 1.0, c, ldc, v, true, &mut work);
        dger(lastc, lastv, -tau, &work, v, c, ldc);
    }
}

/// Returns column `column` of `a` from row `first` to row `last` (exclusive).
fn column_part(a: &[f64], lda: usize, column: usize, first: usize, last: usize) -> Vec<f64> {
    a[first + lda * column..last + lda * column].to_vec()
}

/// Returns row `row` of `a` from column `first` to column `last` (exclusive).
fn row_part(a: &[f64], lda: usize, row: usize, first: usize, last: usize) -> Vec<f64> {
    (first..last).map(|column| a[row + lda * column]).collect()
}

/// Stores `values` in row `row` of `a` from column `first` on.
fn set_row_part(a: &mut [f64], lda: usize, row: usize, first: usize, values: &[f64]) {
    for (offset, &value) in values.iter().enumerate() {
        a[row + lda * (first + offset)] = value;
    }
}

/// `DLARFG` on a column: `alpha` is `a(row, column)`, `x` the rows below it up to `m`.
fn column_reflector(a: &mut [f64], lda: usize, m: usize, row: usize, column: usize) -> f64 {
    let start = row + lda * column;
    let (head, tail) = a[start..m + lda * column].split_at_mut(1);
    dlarfg(&mut head[0], tail)
}

/// `DGEQR2`: the QR factorization of the `m x n` matrix `a` (`m >= n`). Returns `tau`.
fn dgeqr2(m: usize, n: usize, a: &mut [f64], lda: usize) -> Vec<f64> {
    let mut tau = vec![0.0; n];
    for i in 0..n {
        tau[i] = column_reflector(a, lda, m, i, i);
        if i + 1 < n {
            let aii = a[i + lda * i];
            a[i + lda * i] = 1.0;
            let v = column_part(a, lda, i, i, m);
            dlarf(
                Side::Left,
                m - i,
                n - i - 1,
                &v,
                tau[i],
                &mut a[i + lda * (i + 1)..],
                lda,
            );
            a[i + lda * i] = aii;
        }
    }
    tau
}

/// `DORG2R` with `k = n`: overwrites the reflectors of [`dgeqr2`] by the `m x n` matrix
/// `Q`.
fn dorg2r(m: usize, n: usize, a: &mut [f64], lda: usize, tau: &[f64]) {
    for i in (0..n).rev() {
        if i + 1 < n {
            a[i + lda * i] = 1.0;
            let v = column_part(a, lda, i, i, m);
            dlarf(
                Side::Left,
                m - i,
                n - i - 1,
                &v,
                tau[i],
                &mut a[i + lda * (i + 1)..],
                lda,
            );
        }
        if i + 1 < m {
            dscal(-tau[i], &mut a[i + 1 + lda * i..m + lda * i]);
        }
        a[i + lda * i] = 1.0 - tau[i];
        for value in &mut a[lda * i..i + lda * i] {
            *value = 0.0;
        }
    }
}

/// The result of [`dgebd2`]: the bidiagonal matrix and the factors of its reflectors.
struct Bidiagonal {
    d: Vec<f64>,
    e: Vec<f64>,
    tauq: Vec<f64>,
    taup: Vec<f64>,
}

/// `DGEBD2`: reduces the `m x n` matrix `a` (`m >= n`) to upper bidiagonal form, the
/// reflectors stay in `a`.
fn dgebd2(m: usize, n: usize, a: &mut [f64], lda: usize) -> Bidiagonal {
    let mut result = Bidiagonal {
        d: vec![0.0; n],
        e: vec![0.0; n.saturating_sub(1)],
        tauq: vec![0.0; n],
        taup: vec![0.0; n],
    };
    for i in 0..n {
        result.tauq[i] = column_reflector(a, lda, m, i, i);
        result.d[i] = a[i + lda * i];
        if i + 1 < n {
            a[i + lda * i] = 1.0;
            let v = column_part(a, lda, i, i, m);
            dlarf(
                Side::Left,
                m - i,
                n - i - 1,
                &v,
                result.tauq[i],
                &mut a[i + lda * (i + 1)..],
                lda,
            );
            a[i + lda * i] = result.d[i];
            // The reflector of the row to the right of the superdiagonal.
            let mut row = row_part(a, lda, i, i + 1, n);
            let (head, tail) = row.split_at_mut(1);
            result.taup[i] = dlarfg(&mut head[0], tail);
            result.e[i] = row[0];
            row[0] = 1.0;
            set_row_part(a, lda, i, i + 1, &row);
            dlarf(
                Side::Right,
                m - i - 1,
                n - i - 1,
                &row,
                result.taup[i],
                &mut a[i + 1 + lda * (i + 1)..],
                lda,
            );
            a[i + lda * (i + 1)] = result.e[i];
        }
    }
    result
}

/// `DORMBR('Q', 'L', 'N')`, which is `DORM2R` here: multiplies the `m x n` matrix `c` from
/// the left by the `Q` of [`dgebd2`], whose reflectors are the columns of `a`.
fn apply_q(m: usize, n: usize, a: &[f64], lda: usize, tauq: &[f64], c: &mut [f64], ldc: usize) {
    for i in (0..n).rev() {
        let mut v = column_part(a, lda, i, i, m);
        v[0] = 1.0;
        dlarf(Side::Left, m - i, n, &v, tauq[i], &mut c[i..], ldc);
    }
}

/// `DORMBR('P', 'R', 'T')`, which is `DORML2` on the rows of `a` right of the diagonal:
/// multiplies the `n x n` matrix `c` from the right by the `P^T` of [`dgebd2`].
fn apply_pt(n: usize, a: &[f64], lda: usize, taup: &[f64], c: &mut [f64], ldc: usize) {
    for i in (0..n.saturating_sub(1)).rev() {
        let mut v = row_part(a, lda, i, i + 1, n);
        v[0] = 1.0;
        dlarf(
            Side::Right,
            n,
            n - i - 1,
            &v,
            taup[i],
            &mut c[ldc * (i + 1)..],
            ldc,
        );
    }
}

/// `DLARTG` (the Fortran 90 version of LAPACK 3.10): the plane rotation with
/// `c * f + s * g = r` and `-s * f + c * g = 0`. Returns `(c, s, r)`.
fn dlartg(f: f64, g: f64) -> (f64, f64, f64) {
    let safmin = SAFE_MINIMUM;
    let safmax = 1.0 / safmin;
    let rtmin = safmin.sqrt();
    let rtmax = (safmax / 2.0).sqrt();
    let f1 = f.abs();
    let g1 = g.abs();
    if g == 0.0 {
        (1.0, 0.0, f)
    } else if f == 0.0 {
        (0.0, sign(1.0, g), g1)
    } else if f1 > rtmin && f1 < rtmax && g1 > rtmin && g1 < rtmax {
        let d = (f * f + g * g).sqrt();
        let r = sign(d, f);
        (f1 / d, g / r, r)
    } else {
        let u = smaller(safmax, larger(safmin, larger(f1, g1)));
        let fs = f / u;
        let gs = g / u;
        let d = (fs * fs + gs * gs).sqrt();
        let r = sign(d, f);
        (fs.abs() / d, gs / r, r * u)
    }
}

/// `DLAS2`: the singular values of the triangle `[[f, g], [0, h]]`, `(ssmin, ssmax)`.
fn dlas2(f: f64, g: f64, h: f64) -> (f64, f64) {
    let fa = f.abs();
    let ga = g.abs();
    let ha = h.abs();
    let fhmn = smaller(fa, ha);
    let fhmx = larger(fa, ha);
    if fhmn == 0.0 {
        if fhmx == 0.0 {
            return (0.0, ga);
        }
        let ratio = smaller(fhmx, ga) / larger(fhmx, ga);
        return (0.0, larger(fhmx, ga) * (1.0 + ratio * ratio).sqrt());
    }
    if ga < fhmx {
        let as_ = 1.0 + fhmn / fhmx;
        let at = (fhmx - fhmn) / fhmx;
        let ratio = ga / fhmx;
        let au = ratio * ratio;
        let c = 2.0 / ((as_ * as_ + au).sqrt() + (at * at + au).sqrt());
        (fhmn * c, fhmx / c)
    } else {
        let au = fhmx / ga;
        if au == 0.0 {
            ((fhmn * fhmx) / ga, ga)
        } else {
            let as_ = 1.0 + fhmn / fhmx;
            let at = (fhmx - fhmn) / fhmx;
            let first = as_ * au;
            let second = at * au;
            let c = 1.0 / ((1.0 + first * first).sqrt() + (1.0 + second * second).sqrt());
            let ssmin = (fhmn * c) * au;
            (ssmin + ssmin, ga / (c + c))
        }
    }
}

/// The result of [`dlasv2`].
struct TwoByTwo {
    ssmin: f64,
    ssmax: f64,
    snr: f64,
    csr: f64,
    snl: f64,
    csl: f64,
}

/// `DLASV2`: the singular value decomposition of the triangle `[[f, g], [0, h]]`.
#[allow(clippy::many_single_char_names)] // the names of the Fortran
fn dlasv2(f: f64, g: f64, h: f64) -> TwoByTwo {
    let mut ft = f;
    let mut fa = ft.abs();
    let mut ht = h;
    let mut ha = h.abs();
    let mut pmax = 1;
    let swap = ha > fa;
    if swap {
        pmax = 3;
        std::mem::swap(&mut ft, &mut ht);
        std::mem::swap(&mut fa, &mut ha);
    }
    let gt = g;
    let ga = gt.abs();
    let (ssmin, ssmax, clt, crt, slt, srt);
    if ga == 0.0 {
        ssmin = ha;
        ssmax = fa;
        clt = 1.0;
        crt = 1.0;
        slt = 0.0;
        srt = 0.0;
    } else if ga > fa && (fa / ga) < EPSILON {
        pmax = 2;
        ssmax = ga;
        ssmin = if ha > 1.0 {
            fa / (ga / ha)
        } else {
            (fa / ga) * ha
        };
        clt = 1.0;
        slt = ht / gt;
        srt = 1.0;
        crt = ft / gt;
    } else {
        if ga > fa {
            pmax = 2;
        }
        let d = fa - ha;
        let mut l = if d == fa { 1.0 } else { d / fa };
        let m = gt / ft;
        let mut t = 2.0 - l;
        let mm = m * m;
        let tt = t * t;
        let s = (tt + mm).sqrt();
        let r = if l == 0.0 {
            m.abs()
        } else {
            (l * l + mm).sqrt()
        };
        let a = 0.5 * (s + r);
        ssmin = ha / a;
        ssmax = fa * a;
        if mm == 0.0 {
            t = if l == 0.0 {
                sign(2.0, ft) * sign(1.0, gt)
            } else {
                gt / sign(d, ft) + m / t
            };
        } else {
            t = (m / (s + t) + m / (r + l)) * (1.0 + a);
        }
        l = (t * t + 4.0).sqrt();
        crt = 2.0 / l;
        srt = t / l;
        clt = (crt + srt * m) / a;
        slt = (ht / ft) * srt / a;
    }
    let (csl, snl, csr, snr) = if swap {
        (srt, crt, slt, clt)
    } else {
        (clt, slt, crt, srt)
    };
    let tsign = match pmax {
        1 => sign(1.0, csr) * sign(1.0, csl) * sign(1.0, f),
        2 => sign(1.0, snr) * sign(1.0, csl) * sign(1.0, g),
        _ => sign(1.0, snr) * sign(1.0, snl) * sign(1.0, h),
    };
    TwoByTwo {
        ssmin: sign(ssmin, tsign * sign(1.0, f) * sign(1.0, h)),
        ssmax: sign(ssmax, tsign),
        snr,
        csr,
        snl,
        csl,
    }
}

/// The two matrices of singular vectors [`dbdsqr`] rotates, both of `n` columns.
struct Vectors<'a> {
    n: usize,
    vt: &'a mut [f64],
    ldvt: usize,
    u: &'a mut [f64],
    ldu: usize,
}

impl Vectors<'_> {
    /// `DLASR('L', 'V', direction)` on the rows of `vt` from `first`: the rotations
    /// `(c[j], s[j])` of the planes `(j, j + 1)`, forward or backward.
    fn rotate_rows(&mut self, first: usize, c: &[f64], s: &[f64], forward: bool) {
        let rotate = |vt: &mut [f64], j: usize| {
            let (ctemp, stemp) = (c[j], s[j]);
            if ctemp == 1.0 && stemp == 0.0 {
                return;
            }
            for column in 0..self.n {
                let upper = first + j + self.ldvt * column;
                let temp = vt[upper + 1];
                vt[upper + 1] = ctemp * temp - stemp * vt[upper];
                vt[upper] = stemp * temp + ctemp * vt[upper];
            }
        };
        if forward {
            (0..c.len()).for_each(|j| rotate(self.vt, j));
        } else {
            (0..c.len()).rev().for_each(|j| rotate(self.vt, j));
        }
    }

    /// `DLASR('R', 'V', direction)` on the columns of `u` from `first`.
    fn rotate_columns(&mut self, first: usize, c: &[f64], s: &[f64], forward: bool) {
        let rotate = |u: &mut [f64], j: usize| {
            let (ctemp, stemp) = (c[j], s[j]);
            if ctemp == 1.0 && stemp == 0.0 {
                return;
            }
            for row in 0..self.n {
                let left = row + self.ldu * (first + j);
                let temp = u[left + self.ldu];
                u[left + self.ldu] = ctemp * temp - stemp * u[left];
                u[left] = stemp * temp + ctemp * u[left];
            }
        };
        if forward {
            (0..c.len()).for_each(|j| rotate(self.u, j));
        } else {
            (0..c.len()).rev().for_each(|j| rotate(self.u, j));
        }
    }

    /// `DROT` on the rows `row` and `row + 1` of `vt`.
    fn rotate_row_pair(&mut self, row: usize, c: f64, s: f64) {
        for column in 0..self.n {
            let upper = row + self.ldvt * column;
            (self.vt[upper], self.vt[upper + 1]) = drot(self.vt[upper], self.vt[upper + 1], c, s);
        }
    }

    /// `DROT` on the columns `column` and `column + 1` of `u`.
    fn rotate_column_pair(&mut self, column: usize, c: f64, s: f64) {
        for row in 0..self.n {
            let left = row + self.ldu * column;
            (self.u[left], self.u[left + self.ldu]) =
                drot(self.u[left], self.u[left + self.ldu], c, s);
        }
    }

    /// `DSCAL` by -1 of a row of `vt`.
    fn negate_row(&mut self, row: usize) {
        for column in 0..self.n {
            self.vt[row + self.ldvt * column] *= -1.0;
        }
    }

    /// `DSWAP` of two rows of `vt` and of the same two columns of `u`.
    fn swap(&mut self, first: usize, second: usize) {
        for index in 0..self.n {
            self.vt
                .swap(first + self.ldvt * index, second + self.ldvt * index);
            self.u
                .swap(index + self.ldu * first, index + self.ldu * second);
        }
    }
}

/// `DBDSQR('U')` with all singular vectors: the singular values of the upper bidiagonal
/// matrix `(d, e)` by the implicit QR iteration, applying its rotations to `vt` (from the
/// left) and to `u` (from the right). The values end in `d`, largest first.
///
/// `d` and `e` are indexed from 1 like in the Fortran (`d[0]` and `e[0]` are unused), so
/// that every statement reads like its original.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one routine of LAPACK
fn dbdsqr(
    n: usize,
    d: &mut [f64],
    e: &mut [f64],
    vectors: &mut Vectors,
) -> Result<(), NotConverged> {
    const MAXITR: usize = 6;
    if n > 1 {
        #[allow(clippy::cast_precision_loss)]
        let size = n as f64;
        let eps = EPSILON;
        let unfl = SAFE_MINIMUM;
        // The four sets of rotations of one sweep: WORK(1), WORK(N), WORK(NM12+1) and
        // WORK(NM13+1) of the Fortran, each indexed from 1.
        let mut work = [vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]];
        let tolmul = larger(10.0, smaller(100.0, pow(eps, -0.125)));
        let tol = tolmul * eps;
        let mut smax = 0.0;
        for i in 1..=n {
            smax = larger(smax, d[i].abs());
        }
        for i in 1..n {
            smax = larger(smax, e[i].abs());
        }
        let mut sminoa = d[1].abs();
        if sminoa != 0.0 {
            let mut mu = sminoa;
            for i in 2..=n {
                mu = d[i].abs() * (mu / (mu + e[i - 1].abs()));
                sminoa = smaller(sminoa, mu);
                if sminoa == 0.0 {
                    break;
                }
            }
        }
        sminoa /= size.sqrt();
        #[allow(clippy::cast_precision_loss)]
        let thresh = larger(tol * sminoa, MAXITR as f64 * (size * (size * unfl)));
        let maxitdivn = MAXITR * n;
        let mut iterdivn = 0;
        // ITER starts at -1 and is only compared with N: one more than the Fortran here.
        let mut iter = 0;
        let mut oldll = 0;
        let mut oldm = 0;
        let mut first_block = true;
        let mut idir = 0;
        let mut m = n;
        'main: while m > 1 {
            if iter > n {
                iter -= n;
                iterdivn += 1;
                if iterdivn >= maxitdivn {
                    return Err(NotConverged);
                }
            }
            // Find the diagonal block (LL, M) of the matrix to work on.
            smax = d[m].abs();
            let mut split = None;
            for ll in (1..m).rev() {
                let abss = d[ll].abs();
                let abse = e[ll].abs();
                if abse <= thresh {
                    split = Some(ll);
                    break;
                }
                smax = larger(larger(smax, abss), abse);
            }
            let ll = match split {
                None => 1,
                Some(ll) => {
                    e[ll] = 0.0;
                    if ll == m - 1 {
                        m -= 1;
                        continue;
                    }
                    ll + 1
                }
            };
            if ll == m - 1 {
                // A block of two: handle it separately.
                let block = dlasv2(d[m - 1], e[m - 1], d[m]);
                d[m - 1] = block.ssmax;
                e[m - 1] = 0.0;
                d[m] = block.ssmin;
                vectors.rotate_row_pair(m - 2, block.csr, block.snr);
                vectors.rotate_column_pair(m - 2, block.csl, block.snl);
                m -= 2;
                continue;
            }
            // A new block chooses the direction of the chase: towards the smaller end.
            if first_block || ll > oldm || m < oldll {
                idir = if d[ll].abs() >= d[m].abs() { 1 } else { 2 };
            }
            // Convergence tests.
            let mut smin;
            if idir == 1 {
                if e[m - 1].abs() <= tol.abs() * d[m].abs() {
                    e[m - 1] = 0.0;
                    continue;
                }
                let mut mu = d[ll].abs();
                smin = mu;
                for lll in ll..m {
                    if e[lll].abs() <= tol * mu {
                        e[lll] = 0.0;
                        continue 'main;
                    }
                    mu = d[lll + 1].abs() * (mu / (mu + e[lll].abs()));
                    smin = smaller(smin, mu);
                }
            } else {
                if e[ll].abs() <= tol.abs() * d[ll].abs() {
                    e[ll] = 0.0;
                    continue;
                }
                let mut mu = d[m].abs();
                smin = mu;
                for lll in (ll..m).rev() {
                    if e[lll].abs() <= tol * mu {
                        e[lll] = 0.0;
                        continue 'main;
                    }
                    mu = d[lll].abs() * (mu / (mu + e[lll].abs()));
                    smin = smaller(smin, mu);
                }
            }
            oldll = ll;
            oldm = m;
            first_block = false;
            // The shift: zero if it would ruin the relative accuracy.
            let mut shift;
            if size * tol * (smin / smax) <= larger(eps, 0.01 * tol) {
                shift = 0.0;
            } else {
                let sll;
                if idir == 1 {
                    sll = d[ll].abs();
                    shift = dlas2(d[m - 1], e[m - 1], d[m]).0;
                } else {
                    sll = d[m].abs();
                    shift = dlas2(d[ll], e[ll], d[ll + 1]).0;
                }
                if sll > 0.0 {
                    let ratio = shift / sll;
                    if ratio * ratio < eps {
                        shift = 0.0;
                    }
                }
            }
            iter += m - ll;
            let count = m - ll;
            let [work1, work2, work3, work4] = &mut work;
            if shift == 0.0 {
                if idir == 1 {
                    // Chase the bulge from the top to the bottom.
                    let mut cs = 1.0;
                    let mut oldcs = 1.0;
                    let mut oldsn = 0.0;
                    for i in ll..m {
                        let (sn, r);
                        (cs, sn, r) = dlartg(d[i] * cs, e[i]);
                        if i > ll {
                            e[i - 1] = oldsn * r;
                        }
                        (oldcs, oldsn, d[i]) = dlartg(oldcs * r, d[i + 1] * sn);
                        work1[i - ll] = cs;
                        work2[i - ll] = sn;
                        work3[i - ll] = oldcs;
                        work4[i - ll] = oldsn;
                    }
                    let h = d[m] * cs;
                    d[m] = h * oldcs;
                    e[m - 1] = h * oldsn;
                    vectors.rotate_rows(ll - 1, &work1[..count], &work2[..count], true);
                    vectors.rotate_columns(ll - 1, &work3[..count], &work4[..count], true);
                    if e[m - 1].abs() <= thresh {
                        e[m - 1] = 0.0;
                    }
                } else {
                    // Chase the bulge from the bottom to the top.
                    let mut cs = 1.0;
                    let mut oldcs = 1.0;
                    let mut oldsn = 0.0;
                    for i in (ll + 1..=m).rev() {
                        let (sn, r);
                        (cs, sn, r) = dlartg(d[i] * cs, e[i - 1]);
                        if i < m {
                            e[i] = oldsn * r;
                        }
                        (oldcs, oldsn, d[i]) = dlartg(oldcs * r, d[i - 1] * sn);
                        work1[i - ll - 1] = cs;
                        work2[i - ll - 1] = -sn;
                        work3[i - ll - 1] = oldcs;
                        work4[i - ll - 1] = -oldsn;
                    }
                    let h = d[ll] * cs;
                    d[ll] = h * oldcs;
                    e[ll] = h * oldsn;
                    vectors.rotate_rows(ll - 1, &work3[..count], &work4[..count], false);
                    vectors.rotate_columns(ll - 1, &work1[..count], &work2[..count], false);
                    if e[ll].abs() <= thresh {
                        e[ll] = 0.0;
                    }
                }
            } else if idir == 1 {
                // Chase the bulge from the top to the bottom, with the shift.
                let mut f = (d[ll].abs() - shift) * (sign(1.0, d[ll]) + shift / d[ll]);
                let mut g = e[ll];
                for i in ll..m {
                    let (cosr, sinr, r) = dlartg(f, g);
                    if i > ll {
                        e[i - 1] = r;
                    }
                    f = cosr * d[i] + sinr * e[i];
                    e[i] = cosr * e[i] - sinr * d[i];
                    g = sinr * d[i + 1];
                    d[i + 1] *= cosr;
                    let (cosl, sinl, r) = dlartg(f, g);
                    d[i] = r;
                    f = cosl * e[i] + sinl * d[i + 1];
                    d[i + 1] = cosl * d[i + 1] - sinl * e[i];
                    if i < m - 1 {
                        g = sinl * e[i + 1];
                        e[i + 1] *= cosl;
                    }
                    work1[i - ll] = cosr;
                    work2[i - ll] = sinr;
                    work3[i - ll] = cosl;
                    work4[i - ll] = sinl;
                }
                e[m - 1] = f;
                vectors.rotate_rows(ll - 1, &work1[..count], &work2[..count], true);
                vectors.rotate_columns(ll - 1, &work3[..count], &work4[..count], true);
                if e[m - 1].abs() <= thresh {
                    e[m - 1] = 0.0;
                }
            } else {
                // Chase the bulge from the bottom to the top, with the shift.
                let mut f = (d[m].abs() - shift) * (sign(1.0, d[m]) + shift / d[m]);
                let mut g = e[m - 1];
                for i in (ll + 1..=m).rev() {
                    let (cosr, sinr, r) = dlartg(f, g);
                    if i < m {
                        e[i] = r;
                    }
                    f = cosr * d[i] + sinr * e[i - 1];
                    e[i - 1] = cosr * e[i - 1] - sinr * d[i];
                    g = sinr * d[i - 1];
                    d[i - 1] *= cosr;
                    let (cosl, sinl, r) = dlartg(f, g);
                    d[i] = r;
                    f = cosl * e[i - 1] + sinl * d[i - 1];
                    d[i - 1] = cosl * d[i - 1] - sinl * e[i - 1];
                    if i > ll + 1 {
                        g = sinl * e[i - 2];
                        e[i - 2] *= cosl;
                    }
                    work1[i - ll - 1] = cosr;
                    work2[i - ll - 1] = -sinr;
                    work3[i - ll - 1] = cosl;
                    work4[i - ll - 1] = -sinl;
                }
                e[ll] = f;
                if e[ll].abs() <= thresh {
                    e[ll] = 0.0;
                }
                vectors.rotate_rows(ll - 1, &work3[..count], &work4[..count], false);
                vectors.rotate_columns(ll - 1, &work1[..count], &work2[..count], false);
            }
        }
    }
    // All singular values converged: make them positive and sort them, largest first.
    for i in 1..=n {
        if d[i] < 0.0 {
            d[i] = -d[i];
            vectors.negate_row(i - 1);
        }
    }
    for i in 1..n {
        let last = n + 1 - i;
        let mut isub = 1;
        let mut smin = d[1];
        for j in 2..=last {
            if d[j] <= smin {
                isub = j;
                smin = d[j];
            }
        }
        if isub != last {
            d[isub] = d[last];
            d[last] = smin;
            vectors.swap(isub - 1, last - 1);
        }
    }
    Ok(())
}

/// `DBDSDC('U', 'I')` for at most [`MAX_COLUMNS`] columns: the singular value
/// decomposition of the upper bidiagonal matrix `(d, e)`. Stores the singular vectors in
/// the first `n` rows and columns of `u` and in `vt`, the values in `d`.
fn dbdsdc(
    n: usize,
    d: &mut [f64],
    e: &[f64],
    u: &mut [f64],
    ldu: usize,
    vt: &mut [f64],
    ldvt: usize,
) -> Result<(), NotConverged> {
    if n == 1 {
        u[0] = sign(1.0, d[0]);
        vt[0] = 1.0;
        d[0] = d[0].abs();
        return Ok(());
    }
    // DLASET: the identity in both matrices.
    for column in 0..n {
        for row in 0..n {
            let value = if row == column { 1.0 } else { 0.0 };
            u[row + ldu * column] = value;
            vt[row + ldvt * column] = value;
        }
    }
    // DLASDQ of a square upper bidiagonal matrix: DBDSQR, then a sort of its own.
    let mut values = vec![0.0; n + 1];
    values[1..].copy_from_slice(&d[..n]);
    let mut offdiagonal = vec![0.0; n];
    offdiagonal[1..].copy_from_slice(&e[..n - 1]);
    let mut vectors = Vectors {
        n,
        vt,
        ldvt,
        u,
        ldu,
    };
    dbdsqr(n, &mut values, &mut offdiagonal, &mut vectors)?;
    d[..n].copy_from_slice(&values[1..]);
    // DLASDQ sorts the values DBDSQR left in decreasing order into increasing order, and
    // DBDSDC sorts them back. For values that differ that restores the order; equal
    // values (zeros of a matrix without full rank) end with their vectors exchanged.
    for i in 0..n {
        let mut isub = i;
        let mut smin = d[i];
        for (j, &value) in d.iter().enumerate().take(n).skip(i + 1) {
            if value < smin {
                isub = j;
                smin = value;
            }
        }
        if isub != i {
            d[isub] = d[i];
            d[i] = smin;
            vectors.swap(isub, i);
        }
    }
    // The selection sort of DBDSDC into decreasing order.
    for i in 0..n - 1 {
        let mut kk = i;
        let mut p = d[i];
        for (j, &value) in d.iter().enumerate().take(n).skip(i + 1) {
            if value > p {
                kk = j;
                p = value;
            }
        }
        if kk != i {
            d[kk] = d[i];
            d[i] = p;
            vectors.swap(i, kk);
        }
    }
    Ok(())
}

/// `DLASCL('G')`: multiplies `values` by `cto / cfrom` without overflow or underflow.
fn dlascl(cfrom: f64, cto: f64, values: &mut [f64]) {
    let smlnum = SAFE_MINIMUM;
    let bignum = 1.0 / smlnum;
    let mut cfromc = cfrom;
    let mut ctoc = cto;
    loop {
        let cfrom1 = cfromc * smlnum;
        let (mul, done);
        if cfrom1 == cfromc {
            // CFROMC is an infinity: multiply by a correctly signed zero.
            mul = ctoc / cfromc;
            done = true;
        } else {
            let cto1 = ctoc / bignum;
            if cto1 == ctoc {
                // CTOC is zero or an infinity: it is the multiplication factor.
                mul = ctoc;
                done = true;
                cfromc = 1.0;
            } else if cfrom1.abs() > ctoc.abs() && ctoc != 0.0 {
                mul = smlnum;
                done = false;
                cfromc = cfrom1;
            } else if cto1.abs() > cfromc.abs() {
                mul = bignum;
                done = false;
                ctoc = cto1;
            } else {
                mul = ctoc / cfromc;
                done = true;
                if mul == 1.0 {
                    return;
                }
            }
        }
        for value in values.iter_mut() {
            *value *= mul;
        }
        if done {
            return;
        }
    }
}

/// `DGESDD` with `jobz = "S"` for an `m x n` matrix in column-major order with `m >= n`:
/// the singular value decomposition with `n` left singular vectors. Overwrites `a`.
///
/// A matrix with clearly more rows than columns (`m >= int(11 n / 6)`) is first reduced
/// to its triangle `R` (path 3 of the Fortran), any other is bidiagonalized as it is
/// (path 5).
///
/// # Panics
///
/// If `m < n`, if `n` is zero or above [`MAX_COLUMNS`], or if `a` is too short.
pub(crate) fn dgesdd(m: usize, n: usize, a: &mut [f64]) -> Result<Factors, NotConverged> {
    assert!(
        (1..=MAX_COLUMNS).contains(&n) && m >= n,
        "the singular value decomposition of {m} rows and {n} columns is not ported"
    );
    let lda = m;
    let a = &mut a[..m * n];
    let eps = f64::EPSILON;
    let smlnum = SAFE_MINIMUM.sqrt() / eps;
    let bignum = 1.0 / smlnum;
    // DLANGE('M'): the largest magnitude.
    let anrm = a.iter().fold(0.0, |norm, value| larger(norm, value.abs()));
    let scaled_to = if anrm > 0.0 && anrm < smlnum {
        Some(smlnum)
    } else if anrm > bignum {
        Some(bignum)
    } else {
        None
    };
    if let Some(target) = scaled_to {
        dlascl(anrm, target, a);
    }
    let mut u = vec![0.0; m * n];
    let mut vt = vec![0.0; n * n];
    let mut s;
    if m >= n * 11 / 6 {
        // Path 3: A = Q * R, then the decomposition of R.
        let tau = dgeqr2(m, n, a, lda);
        let mut r = vec![0.0; n * n];
        for column in 0..n {
            for row in 0..=column {
                r[row + n * column] = a[row + lda * column];
            }
        }
        dorg2r(m, n, a, lda, &tau);
        let bidiagonal = dgebd2(n, n, &mut r, n);
        s = bidiagonal.d;
        dbdsdc(n, &mut s, &bidiagonal.e, &mut u, m, &mut vt, n)?;
        apply_q(n, n, &r, n, &bidiagonal.tauq, &mut u, m);
        apply_pt(n, &r, n, &bidiagonal.taup, &mut vt, n);
        // U = Q * (the left singular vectors of R).
        for column in 0..n {
            r[n * column..n * column + n].copy_from_slice(&u[m * column..m * column + n]);
        }
        dgemm_block(m, n, n, 1.0, a, lda, &r, n, 0.0, &mut u, m);
    } else {
        // Path 5: bidiagonalize A itself.
        let bidiagonal = dgebd2(m, n, a, lda);
        s = bidiagonal.d;
        dbdsdc(n, &mut s, &bidiagonal.e, &mut u, m, &mut vt, n)?;
        apply_q(m, n, a, lda, &bidiagonal.tauq, &mut u, m);
        apply_pt(n, a, lda, &bidiagonal.taup, &mut vt, n);
    }
    if let Some(target) = scaled_to {
        dlascl(target, anrm, &mut s);
    }
    Ok(Factors { u, s, vt })
}
