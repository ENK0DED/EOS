//! The libm check: do the math functions of Rust give the bits of the Python reference?
//!
//! Each case holds the results of one function for the same inputs, computed in the three
//! ways EOS code reaches the math library: numba compiled code (`njit`), CPython (`math`)
//! and numpy. Rust's `f64` methods call the math library of the platform for everything
//! but `sqrt`, so these tests can fail on another C library or processor than the cases
//! were recorded with (see `reference.platform` of the case files and `rust/PORTING.md`).

use eos_parity::{Case, Error, Report, Value, compare_identical};

/// A math function of one or two arguments.
enum Function {
    Unary(fn(f64) -> f64),
    Binary(fn(f64, f64) -> f64),
}

const FUNCTIONS: [(&str, Function); 7] = [
    ("exp", Function::Unary(f64::exp)),
    ("log", Function::Unary(f64::ln)),
    ("sqrt", Function::Unary(f64::sqrt)),
    ("sin", Function::Unary(f64::sin)),
    ("cos", Function::Unary(f64::cos)),
    ("tanh", Function::Unary(f64::tanh)),
    // `py::pow` is `powf` with an exponent the optimizer cannot see.
    ("pow", Function::Binary(eos_numeric::py::pow)),
];

/// Returns the comparison of Rust's function with the results of one of the three ways.
fn compare(name: &str, function: &Function, way: &str) -> Result<Report, Error> {
    let mut report = Report::new();
    for call in &Case::load(&format!("libm/{name}"))?.calls {
        let x = call.arg("x")?.to_f64s()?;
        let mut actual: Vec<f64> = match function {
            Function::Unary(function) => x.iter().map(|&x| function(x)).collect(),
            Function::Binary(function) => {
                let y = call.arg("y")?.to_f64s()?;
                x.iter().zip(&y).map(|(&x, &y)| function(x, y)).collect()
            }
        };
        let result = call.result().expect("the libm functions return");
        if way == "math" {
            // CPython raises for these inputs; the case holds NaN in their place.
            for index in result.get("math_raises")?.to_i64s()? {
                actual[usize::try_from(index).expect("an index")] = f64::NAN;
            }
        }
        let what = format!("{} result.{way}", call.place());
        report.add(compare_identical(
            &what,
            result.get(way)?,
            &Value::from(actual),
        ));
    }
    Ok(report)
}

#[test]
fn rust_gives_the_bits_of_numba_compiled_code() -> Result<(), Error> {
    for (name, function) in &FUNCTIONS {
        compare(name, function, "njit")?.finish();
    }
    Ok(())
}

#[test]
fn rust_gives_the_bits_of_cpython_math() -> Result<(), Error> {
    for (name, function) in &FUNCTIONS {
        compare(name, function, "math")?.finish();
    }
    Ok(())
}

#[test]
fn rust_gives_the_bits_of_numpy_except_for_tanh() -> Result<(), Error> {
    for (name, function) in &FUNCTIONS {
        let report = compare(name, function, "numpy")?;
        if *name == "tanh" {
            // numpy 2.4 computes tanh of float64 arrays with its own vector code, which is
            // up to 1 ulp off the math library. A port of `np.tanh` cannot use `f64::tanh`.
            assert!(
                !report.mismatches().is_empty(),
                "np.tanh now equals f64::tanh"
            );
        } else {
            report.finish();
        }
    }
    Ok(())
}
