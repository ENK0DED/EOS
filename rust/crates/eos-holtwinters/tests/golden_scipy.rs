//! Replays the golden cases of the scipy parts (`holtwinters/scipy/*`): the
//! finite-difference gradient and the L-BFGS-B minimizer on test functions.

use eos_holtwinters::minimize::{self, Options};
use eos_holtwinters::numdiff;
use eos_parity::{Call, Case, Error, Report, Value};

/// A test function of `parity/targets/holtwinters.py:_test_function`, with the same
/// operations in the same order.
struct TestFunction {
    kind: String,
    weights: Vec<f64>,
    centers: Vec<f64>,
    coupling: f64,
}

impl TestFunction {
    fn of(call: &Call) -> Result<Self, Error> {
        Ok(Self {
            kind: call.arg("function")?.as_str()?.to_owned(),
            weights: call.arg("weights")?.to_f64s()?,
            centers: call.arg("centers")?.to_f64s()?,
            coupling: call.arg("coupling")?.as_f64()?,
        })
    }

    fn quadratic(&self, x: &[f64]) -> f64 {
        let mut total = 0.0;
        for i in 0..x.len() {
            let d = x[i] - self.centers[i];
            total += self.weights[i] * d * d;
            if i + 1 < x.len() {
                total += self.coupling * d * (x[i + 1] - self.centers[i + 1]);
            }
        }
        total
    }

    fn value(&self, x: &[f64]) -> f64 {
        match self.kind.as_str() {
            "quadratic" => self.quadratic(x),
            "rosenbrock" => {
                let mut total = 0.0;
                for i in 0..x.len() - 1 {
                    let t = x[i + 1] - x[i] * x[i];
                    let u = 1.0 - x[i];
                    total += 100.0 * t * t + u * u;
                }
                total
            }
            "nan" => self.quadratic(x) + f64::NAN,
            "inf wall" => self.quadratic(x) + if x[0] > 1.0 { f64::INFINITY } else { 0.0 },
            "nan wall" => self.quadratic(x) + if x[0] > 1.0 { f64::NAN } else { 0.0 },
            other => panic!("unknown test function {other}"),
        }
    }
}

#[test]
fn gradient() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/gradient")?.calls {
        let function = TestFunction::of(call)?;
        let x0 = call.arg("x0")?.to_f64s()?;
        let f0 = function.value(&x0);
        let gradient = numdiff::approx_derivative(
            &mut |x: &[f64]| function.value(x),
            &x0,
            f0,
            1e-8,
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
        );
        report.add(call.compare_outcome(gradient.map_err(|_| "ValueError")));
    }
    report.finish();
    Ok(())
}

#[test]
fn minimize_lbfgsb() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/minimize_lbfgsb")?.calls {
        let function = TestFunction::of(call)?;
        let options = Options {
            maxfun: call.arg("maxfun")?.as_usize()?,
            maxiter: call.arg("maxiter")?.as_usize()?,
            ..Options::default()
        };
        let mut objectives = Vec::new();
        let result = minimize::minimize_lbfgsb(
            |x: &[f64]| function.value(x),
            &call.arg("x0")?.to_f64s()?,
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
            &options,
            |_: &[f64], objective: f64| objectives.push(objective),
        );
        let outcome = result.map(|result| {
            Value::map([
                ("x", Value::from(result.x)),
                ("fun", Value::from(result.fun)),
                ("jac", Value::from(result.jac)),
                (
                    "nit",
                    Value::from(i64::try_from(result.nit).expect("small")),
                ),
                (
                    "nfev",
                    Value::from(i64::try_from(result.nfev).expect("small")),
                ),
                ("status", Value::from(i64::from(result.status))),
                ("message", Value::from(result.message.as_str())),
                ("iteration_objectives", Value::from(objectives)),
            ])
        });
        if let (Err(error), Some(raised)) = (&outcome, call.raised()) {
            assert_eq!(error.to_string(), raised.message, "{}", call.place());
        }
        report.add(call.compare_outcome(outcome.map_err(|_| "ValueError")));
    }
    report.finish();
    Ok(())
}
