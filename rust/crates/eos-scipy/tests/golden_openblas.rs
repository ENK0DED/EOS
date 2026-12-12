//! Replays the golden cases of the OpenBLAS routines (`parity/targets/scipypieces.py`), bit
//! for bit.

mod common;

use common::{arrays, column_major, dimensions, floats, from_column_major, list_of};
use eos_numeric::NdArray;
use eos_parity::{AliasKind, Array, Case, Error, Report, Value};
use eos_scipy::openblas::{
    ddot, dgemm, dgemv_n, dgemv_t, dger, dgetrf, dgetrs_transposed, dnrm2, drot, matrix_dot_vector,
    transposed_dot_vector,
};

#[test]
fn dgemm_is_the_haswell_kernel() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dgemm")?.calls {
        let alpha = floats(call, "alpha")?;
        let a = arrays(call, "a")?;
        let b = arrays(call, "b")?;
        let beta = floats(call, "beta")?;
        let c = arrays(call, "c")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (m, k) = dimensions(&a[index]);
            let (_, n) = dimensions(&b[index]);
            let mut target = column_major(&c[index]);
            dgemm(
                m,
                n,
                k,
                alpha[index],
                &column_major(&a[index]),
                m,
                &column_major(&b[index]),
                k,
                beta[index],
                &mut target,
                m,
            )
            .expect("at most 32 columns");
            results.push(from_column_major(&target, m, n));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn matmul_of_numpy_is_dgemm_of_the_transposed_matrices() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/matmul")?.calls {
        // `x @ x` was recorded with one list for both arguments.
        let squares = call
            .aliases()
            .before
            .iter()
            .any(|alias| alias.kind() == AliasKind::Same);
        assert_eq!(squares, call.label == "x @ x", "{}", call.label);
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (m, k) = dimensions(&x[index]);
            let (_, n) = dimensions(&y[index]);
            // The C ordered data of a matrix is its transpose in column-major order, and
            // (x y)^T = y^T x^T.
            let mut target = vec![f64::NAN; m * n];
            dgemm(
                n,
                m,
                k,
                1.0,
                y[index].as_slice(),
                n,
                x[index].as_slice(),
                k,
                0.0,
                &mut target,
                n,
            )
            .expect("at most 32 columns");
            results.push(NdArray::from_vec(&[m, n], target).expect("m x n elements"));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `dgemv("N")`, with `x` next to each other or with an increment.
fn replay_dgemv(name: &str, strided: bool) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let alpha = floats(call, "alpha")?;
        let a = arrays(call, "a")?;
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (m, n) = dimensions(&a[index]);
            let mut target = y[index].as_slice().to_vec();
            dgemv_n(
                m,
                n,
                alpha[index],
                &column_major(&a[index]),
                m,
                x[index].as_slice(),
                strided,
                &mut target,
            );
            results.push(NdArray::from_vec(&[m], target).expect("m elements"));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn dgemv_is_the_haswell_kernel() -> Result<(), Error> {
    replay_dgemv("scipy/openblas/dgemv", false)
}

#[test]
fn dgemv_with_a_strided_vector_takes_single_columns() -> Result<(), Error> {
    replay_dgemv("scipy/openblas/dgemv_strided", true)
}

#[test]
fn dgetrf_is_getf2_of_openblas() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dgetrf")?.calls {
        let a = arrays(call, "a")?;
        let (mut lu, mut piv, mut info) = (Vec::new(), Vec::new(), Vec::new());
        for matrix in &a[..call.sweep_count()?] {
            let (n, _) = dimensions(matrix);
            let mut factors = column_major(matrix);
            let mut ipiv = vec![0; n];
            let singular = dgetrf(n, &mut factors, n, &mut ipiv).expect("at most 32 columns");
            lu.push(from_column_major(&factors, n, n));
            // scipy returns the rows from 0.
            let rows: Vec<i64> = ipiv.iter().map(|&row| row as i64 - 1).collect();
            piv.push(Value::from(Array::from_i64(&[n], &rows)));
            info.push(Value::from(singular as i64));
        }
        report.add(call.compare_result(Value::map([
            ("lu", list_of(&lu)),
            ("piv", Value::list(piv)),
            ("info", Value::list(info)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn dgetrs_is_the_haswell_kernel_in_one_thread() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dgetrs")?.calls {
        let lu = arrays(call, "lu")?;
        let piv = call.arg("piv")?.as_list()?;
        let b = arrays(call, "b")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (n, nrhs) = dimensions(&b[index]);
            let ipiv: Vec<usize> = piv[index]
                .to_i64s()?
                .iter()
                .map(|&row| usize::try_from(row).expect("a row") + 1)
                .collect();
            let mut solution = column_major(&b[index]);
            dgetrs_transposed(
                n,
                nrhs,
                &column_major(&lu[index]),
                n,
                &ipiv,
                &mut solution,
                n,
            )
            .expect("at most 32 rows and two right hand sides or more");
            results.push(from_column_major(&solution, n, nrhs));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn ddot_is_the_haswell_kernel() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/ddot")?.calls {
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let results: Vec<Value> = (0..call.sweep_count()?)
            .map(|index| Value::from(ddot(x[index].as_slice(), y[index].as_slice())))
            .collect();
        report.add(call.compare_result(Value::list(results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn dnrm2_is_the_x87_kernel() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dnrm2")?.calls {
        let vectors = arrays(call, "x")?;
        let norms = vectors[..call.sweep_count()?]
            .iter()
            .map(|x| Value::from(dnrm2(x.as_slice())));
        report.add(call.compare_result(Value::list(norms)));
    }
    report.finish();
    Ok(())
}

#[test]
fn dgemv_t_is_the_haswell_kernel() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dgemv_t")?.calls {
        let alpha = floats(call, "alpha")?;
        let a = arrays(call, "a")?;
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (m, n) = dimensions(&a[index]);
            let mut target = y[index].as_slice().to_vec();
            dgemv_t(
                m,
                n,
                alpha[index],
                &column_major(&a[index]),
                m,
                x[index].as_slice(),
                &mut target,
            );
            results.push(NdArray::from_vec(&[n], target).expect("one dimension"));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn dger_is_the_daxpy_kernel() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dger")?.calls {
        let alpha = floats(call, "alpha")?;
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let a = arrays(call, "a")?;
        let mut results = Vec::new();
        for index in 0..call.sweep_count()? {
            let (m, n) = dimensions(&a[index]);
            let mut target = column_major(&a[index]);
            dger(
                m,
                n,
                alpha[index],
                x[index].as_slice(),
                y[index].as_slice(),
                &mut target,
                m,
            );
            results.push(from_column_major(&target, m, n));
        }
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn drot_is_fused() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/drot")?.calls {
        let x = arrays(call, "x")?;
        let y = arrays(call, "y")?;
        let c = floats(call, "c")?;
        let s = floats(call, "s")?;
        let (mut rotated_x, mut rotated_y) = (Vec::new(), Vec::new());
        for index in 0..call.sweep_count()? {
            let pairs = x[index]
                .as_slice()
                .iter()
                .zip(y[index].as_slice())
                .map(|(&x, &y)| drot(x, y, c[index], s[index]));
            let (new_x, new_y): (Vec<f64>, Vec<f64>) = pairs.unzip();
            let length = new_x.len();
            rotated_x.push(NdArray::from_vec(&[length], new_x).expect("one dimension"));
            rotated_y.push(NdArray::from_vec(&[length], new_y).expect("one dimension"));
        }
        report.add(call.compare_result(Value::map([
            ("x", list_of(&rotated_x)),
            ("y", list_of(&rotated_y)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn dot_of_numpy_with_a_matrix_is_dgemv_or_ddot() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/openblas/dot_matrix_vector")?.calls {
        let a = arrays(call, "a")?;
        let x = arrays(call, "x")?;
        let (mut products, mut transposed) = (Vec::new(), Vec::new());
        for index in 0..call.sweep_count()? {
            let (rows, columns) = dimensions(&a[index]);
            let (x_part, y_part) = x[index].as_slice().split_at(columns);
            let product = matrix_dot_vector(a[index].as_slice(), rows, columns, x_part);
            products.push(NdArray::from_vec(&[rows], product).expect("one dimension"));
            let product = transposed_dot_vector(a[index].as_slice(), rows, columns, y_part);
            transposed.push(NdArray::from_vec(&[columns], product).expect("one dimension"));
        }
        report.add(call.compare_result(Value::map([
            ("a.dot(x)", list_of(&products)),
            ("a.T.dot(y)", list_of(&transposed)),
        ])));
    }
    report.finish();
    Ok(())
}
