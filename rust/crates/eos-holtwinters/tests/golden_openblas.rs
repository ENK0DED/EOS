//! Replays the golden cases of the OpenBLAS routines (`holtwinters/openblas/*`).

use eos_holtwinters::openblas;
use eos_numeric::NdArray;
use eos_parity::{Array, Call, Case, Error, Layout, Report, Value};

/// Returns the consecutive pieces of `values` with the recorded lengths.
fn segments<'a>(values: &'a [f64], call: &Call) -> Result<Vec<&'a [f64]>, Error> {
    let mut start = 0;
    let mut pieces = Vec::new();
    for length in call.arg("lengths")?.to_i64s()? {
        let length = usize::try_from(length).expect("lengths are not negative");
        pieces.push(&values[start..start + length]);
        start += length;
    }
    Ok(pieces)
}

/// Returns a numpy matrix (C order) in the column-major order of LAPACK, with its rows
/// and columns.
fn column_major(matrix: &NdArray<f64>) -> (Vec<f64>, usize, usize) {
    let [rows, columns] = *matrix.shape() else {
        panic!("expected a matrix, found shape {:?}", matrix.shape());
    };
    let mut values = vec![0.0; rows * columns];
    for row in 0..rows {
        for column in 0..columns {
            values[row + rows * column] = matrix[[row, column]];
        }
    }
    (values, rows, columns)
}

/// Returns a column-major matrix of the port as the array LAPACK hands back through
/// scipy: the elements in the order of the indices, in Fortran order. One row or one
/// column is both C and Fortran order in numpy, and C order in a case.
fn fortran_matrix(values: &[f64], rows: usize, columns: usize) -> Array {
    let mut in_index_order = Vec::with_capacity(rows * columns);
    for row in 0..rows {
        for column in 0..columns {
            in_index_order.push(values[row + rows * column]);
        }
    }
    let matrix = Array::from_f64(&[rows, columns], &in_index_order);
    if rows > 1 && columns > 1 {
        matrix.with_layout(Layout::Fortran)
    } else {
        matrix
    }
}

/// Replays a case of dot products with the given function.
fn replay_dot(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let x = call.arg("x")?.to_f64s()?;
        let y = call.arg("y")?.to_f64s()?;
        let products: Vec<f64> = segments(&x, call)?
            .into_iter()
            .zip(segments(&y, call)?)
            .map(|(left, right)| openblas::ddot(left, right))
            .collect();
        report.add(call.compare_result(products));
    }
    report.finish();
    Ok(())
}

#[test]
fn ddot() -> Result<(), Error> {
    replay_dot("holtwinters/openblas/ddot")
}

#[test]
fn numpy_dot() -> Result<(), Error> {
    replay_dot("holtwinters/openblas/numpy_dot")
}

#[test]
fn dscal() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/dscal")?.calls {
        let factors = call.arg("a")?.to_f64s()?;
        let x = call.arg("x")?.to_f64s()?;
        let mut scaled = Vec::new();
        for (&factor, piece) in factors.iter().zip(segments(&x, call)?) {
            let mut piece = piece.to_vec();
            openblas::dscal(factor, &mut piece);
            scaled.extend(piece);
        }
        report.add(call.compare_result(scaled));
    }
    report.finish();
    Ok(())
}

/// The same `y + alpha * A^T x` whatever the stride of `y` the reference was given: the
/// port has no strides, the case shows that OpenBLAS computes the same with one.
#[test]
fn dgemv() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/dgemv")?.calls {
        let a = call.arg("a")?.to_f64s()?;
        let x = call.arg("x")?.to_f64s()?;
        let y = call.arg("y")?.to_f64s()?;
        let shapes = call.arg("shapes")?.to_i64s()?;
        let alphas = call.arg("alphas")?.to_f64s()?;
        let (mut a_end, mut x_end, mut y_end) = (0, 0, 0);
        let mut products = Vec::new();
        for (shape, &alpha) in shapes.as_chunks::<2>().0.iter().zip(&alphas) {
            let rows = usize::try_from(shape[0]).expect("rows");
            let columns = usize::try_from(shape[1]).expect("columns");
            #[allow(clippy::float_cmp)]
            let sign = if alpha == 1.0 {
                openblas::Sign::Plus
            } else {
                assert!(alpha == -1.0, "{}: alpha {alpha} is no sign", call.place());
                openblas::Sign::Minus
            };
            let mut product = y[y_end..y_end + columns].to_vec();
            openblas::dgemv_transposed(
                rows,
                columns,
                sign,
                &a[a_end..a_end + rows * columns],
                rows,
                &x[x_end..x_end + rows],
                &mut product,
            );
            products.extend(product);
            a_end += rows * columns;
            x_end += rows;
            y_end += columns;
        }
        report.add(call.compare_result(products));
    }
    report.finish();
    Ok(())
}

#[test]
fn daxpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/daxpy")?.calls {
        let factors = call.arg("a")?.to_f64s()?;
        let x = call.arg("x")?.to_f64s()?;
        let mut y = call.arg("y")?.to_f64s()?;
        let mut start = 0;
        for (factor, piece) in factors.iter().zip(segments(&x, call)?) {
            openblas::daxpy(*factor, piece, &mut y[start..start + piece.len()]);
            start += piece.len();
        }
        report.add(call.compare_result(y));
    }
    report.finish();
    Ok(())
}

#[test]
fn dnrm2() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/dnrm2")?.calls {
        let x = call.arg("x")?.to_f64s()?;
        let norms: Vec<f64> = segments(&x, call)?
            .into_iter()
            .map(openblas::dnrm2)
            .collect();
        report.add(call.compare_result(norms));
    }
    report.finish();
    Ok(())
}

#[test]
fn dpotrf() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/dpotrf")?.calls {
        let (mut a, rows, columns) = column_major(&call.arg("a")?.to_ndarray_f64()?);
        let info = openblas::dpotrf_upper(rows, &mut a, rows);
        let info = i64::try_from(info).expect("info is small");
        report.add(call.compare_result(Value::list([
            Value::from(fortran_matrix(&a, rows, columns)),
            Value::from(info),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn dtrtrs() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/dtrtrs")?.calls {
        let (a, rows, _) = column_major(&call.arg("a")?.to_ndarray_f64()?);
        let transposed = call.arg("trans")?.as_i64()? == 1;
        let right = call.arg("b")?.to_ndarray_f64()?;
        let (solution, info) = if let [_, sides] = *right.shape() {
            let (mut b, _, _) = column_major(&right);
            let info = if sides == 1 {
                openblas::dtrtrs_upper(transposed, rows, &a, rows, &mut b)
            } else {
                assert!(
                    transposed,
                    "{}: only the transposed system is ported",
                    call.place()
                );
                openblas::dtrtrs_upper_transposed(rows, sides, &a, rows, &mut b, rows)
            };
            (Value::from(fortran_matrix(&b, rows, sides)), info)
        } else {
            let mut b = right.into_vec();
            let info = openblas::dtrtrs_upper(transposed, rows, &a, rows, &mut b);
            (Value::from(b), info)
        };
        let info = i64::try_from(info).expect("info is small");
        report.add(call.compare_result(Value::list([solution, Value::from(info)])));
    }
    report.finish();
    Ok(())
}
