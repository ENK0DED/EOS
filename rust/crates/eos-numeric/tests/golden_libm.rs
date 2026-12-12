//! The libm check: do the math functions of Rust give the bits of the Python reference?
//!
//! Each case holds the results of one function for the same inputs, computed in the three
//! ways EOS code reaches the math library: numba compiled code (`njit`), CPython (`math`)
//! and numpy. Rust's `f64` methods call the math library of the platform for everything
//! but `sqrt`, so these tests can fail on another C library or processor than the cases
//! were recorded with (see `reference.platform` of the case files and `rust/PORTING.md`).

use std::collections::BTreeMap;

use eos_numeric::math::{self, MathError};
use eos_parity::{Call, Case, Error, PyException, Report, Value};

/// A math function of one or two arguments, as Rust has it and as `eos_numeric::math`
/// has it with the exceptions of CPython.
enum Function {
    Unary(fn(f64) -> f64, fn(f64) -> Result<f64, MathError>),
    Binary(fn(f64, f64) -> f64, fn(f64, f64) -> Result<f64, MathError>),
}

/// The code of `math_error` for an outcome of a function of `math`.
fn error_code(outcome: Result<f64, MathError>) -> i8 {
    match outcome {
        Ok(_) => 0,
        Err(MathError::Domain) => 1,
        Err(MathError::Range) => 2,
    }
}

/// What Rust computes for the inputs of a call.
struct Computed {
    /// The plain function of Rust.
    plain: Vec<f64>,
    /// The function with the exceptions of CPython: its result, NaN where it raises.
    checked: Vec<f64>,
    /// 0 where the function with the exceptions of CPython returns, else the exception.
    errors: Vec<i8>,
    /// The class and the message of the exceptions that were raised, by their code: what
    /// the `PyException` of the errors says, as the case holds it from CPython.
    raised: Value,
}

/// Returns the class and the message of each exception of the outcomes, by its code.
fn raised(outcomes: &[(f64, Result<f64, MathError>)]) -> Value {
    let mut by_code: BTreeMap<i8, Value> = BTreeMap::new();
    for (_, checked) in outcomes {
        if let Err(error) = checked {
            by_code.entry(error_code(*checked)).or_insert_with(|| {
                Value::map([
                    ("type", Value::from(error.class_name())),
                    ("message", Value::from(error.to_string())),
                ])
            });
        }
    }
    Value::map(
        by_code
            .into_iter()
            .map(|(code, exception)| (code.to_string(), exception)),
    )
}

fn compute(call: &Call, function: &Function) -> Result<Computed, Error> {
    let x = call.arg("x")?.to_f64s()?;
    let count = call.sweep_count()?;
    let outcomes: Vec<(f64, Result<f64, MathError>)> = match function {
        Function::Unary(plain, checked) => {
            (0..count).map(|i| (plain(x[i]), checked(x[i]))).collect()
        }
        Function::Binary(plain, checked) => {
            let y = call.arg("y")?.to_f64s()?;
            (0..count)
                .map(|i| (plain(x[i], y[i]), checked(x[i], y[i])))
                .collect()
        }
    };
    Ok(Computed {
        plain: outcomes.iter().map(|(plain, _)| *plain).collect(),
        checked: outcomes
            .iter()
            .map(|(_, checked)| checked.unwrap_or(f64::NAN))
            .collect(),
        errors: outcomes
            .iter()
            .map(|(_, checked)| error_code(*checked))
            .collect(),
        raised: raised(&outcomes),
    })
}

/// Replays a case: compiled code and numpy are the plain function, `math` is the function
/// with the exceptions of CPython.
fn replay(name: &str, function: &Function) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let computed = compute(call, function)?;
        report.add(call.compare_result_entry("njit", computed.plain.clone()));
        report.add(call.compare_result_entry("math", computed.checked));
        let errors = eos_parity::Array::from_i8(&[computed.errors.len()], &computed.errors);
        report.add(call.compare_result_entry("math_error", errors));
        report.add(call.compare_result_entry("math_raised", computed.raised));
        report.add(call.compare_result_entry("numpy", computed.plain));
    }
    report.finish();
    Ok(())
}

#[test]
fn exp_is_that_of_the_reference() -> Result<(), Error> {
    replay("libm/exp", &Function::Unary(f64::exp, math::exp))
}

#[test]
fn log_is_that_of_the_reference() -> Result<(), Error> {
    replay("libm/log", &Function::Unary(f64::ln, math::log))
}

#[test]
fn sqrt_is_that_of_the_reference() -> Result<(), Error> {
    replay("libm/sqrt", &Function::Unary(f64::sqrt, math::sqrt))
}

#[test]
fn sin_is_that_of_the_reference() -> Result<(), Error> {
    replay("libm/sin", &Function::Unary(f64::sin, math::sin))
}

#[test]
fn cos_is_that_of_the_reference() -> Result<(), Error> {
    replay("libm/cos", &Function::Unary(f64::cos, math::cos))
}

#[test]
fn pow_is_that_of_the_reference() -> Result<(), Error> {
    // `py::pow` is `powf` with an exponent the optimizer cannot see.
    replay(
        "libm/pow",
        &Function::Binary(eos_numeric::py::pow, math::pow),
    )
}

/// Returns how many floats lie between two finite floats of one sign, plus one.
fn ulps_apart(a: f64, b: f64) -> u64 {
    assert_eq!(a.is_sign_negative(), b.is_sign_negative(), "{a} {b}");
    a.to_bits().abs_diff(b.to_bits())
}

#[test]
fn tanh_is_that_of_the_reference_except_for_numpy_arrays() -> Result<(), Error> {
    let function = Function::Unary(f64::tanh, math::tanh);
    let mut report = Report::new();
    let case = Case::load("libm/tanh")?;
    assert_eq!(case.calls.len(), 1);
    let call = &case.calls[0];
    let computed = compute(call, &function)?;
    report.add(call.compare_result_entry("njit", computed.plain.clone()));
    report.add(call.compare_result_entry("math", computed.checked));
    let errors = eos_parity::Array::from_i8(&[computed.errors.len()], &computed.errors);
    report.add(call.compare_result_entry("math_error", errors));
    report.add(call.compare_result_entry("math_raised", computed.raised));

    // numpy 2.4 computes tanh of a float64 array with its own vector code, not with the
    // math library: a port of `np.tanh` of an array cannot use `f64::tanh`. What follows
    // compares no port: it describes the recorded data, how far numpy's results are from
    // those of the math library, element by element, so that a port of `np.tanh` knows
    // what it has to reproduce.
    call.skip_result_entry(
        "numpy",
        "np.tanh of an array is not f64::tanh: the differences are counted below",
    );
    let numpy = call.result().expect("returns").get("numpy")?.to_f64s()?;
    assert_eq!(numpy.len(), call.sweep_count()?);
    let mut apart = [0_usize; 3];
    for (index, (&numpy, &rust)) in numpy.iter().zip(&computed.plain).enumerate() {
        if numpy.is_nan() || rust.is_nan() {
            assert!(numpy.is_nan() && rust.is_nan(), "element {index}");
            apart[0] += 1;
            continue;
        }
        let ulps = usize::try_from(ulps_apart(numpy, rust)).expect("a small distance");
        assert!(
            ulps <= 2,
            "element {index}: {numpy:?} and {rust:?} are {ulps} ulp apart"
        );
        apart[ulps] += 1;
    }
    assert_eq!(
        apart,
        [1652, 388, 8],
        "elements 0, 1 and 2 ulp apart of {}",
        numpy.len()
    );
    report.finish();
    Ok(())
}
