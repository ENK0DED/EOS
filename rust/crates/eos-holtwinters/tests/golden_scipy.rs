//! Replays the golden cases of the scipy parts (`holtwinters/scipy/*`): the
//! finite-difference gradient, the L-BFGS-B minimizer on test functions, and the solver
//! driven call by call with chosen answers.

use std::collections::BTreeMap;

use eos_holtwinters::lbfgsb::{Lbfgsb, Task};
use eos_holtwinters::minimize::{self, Options};
use eos_holtwinters::numdiff;
use eos_parity::{Array, Call, Case, Error, Exception, Report, Value};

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
            "constant" => 1.0,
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
        report.add(call.compare_outcome(gradient));
    }
    report.finish();
    Ok(())
}

#[test]
fn minimize_lbfgsb() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/minimize_lbfgsb")?.calls {
        let function = TestFunction::of(call)?;
        let mut options = Options {
            maxfun: call.arg("maxfun")?.as_usize()?,
            maxiter: call.arg("maxiter")?.as_usize()?,
            ..Options::default()
        };
        let further = call.arg("options")?;
        if !further.is_null() {
            for (key, value) in further.as_map()? {
                match key.as_str() {
                    "maxls" => {
                        options.maxls = i32::try_from(value.as_i64()?).expect("32 bits");
                    }
                    "maxcor" => options.maxcor = value.as_usize()?,
                    "ftol" => options.ftol = value.as_f64()?,
                    "gtol" => options.gtol = value.as_f64()?,
                    "eps" => options.eps = value.as_f64()?,
                    other => panic!("{}: unknown option {other}", call.place()),
                }
            }
        }
        let x0 = call.arg("x0")?.to_f64s()?;
        let mut objectives = Vec::new();
        let mut iterates = Vec::new();
        let result = minimize::minimize_lbfgsb(
            |x: &[f64]| function.value(x),
            &x0,
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
            &options,
            |x: &[f64], objective: f64| {
                objectives.push(objective);
                iterates.extend_from_slice(x);
            },
        );
        let iterations = objectives.len();
        let outcome = result.map(|result| {
            // The fields in the order of the recorder. A result for variables that are all
            // fixed has no `jac`, `nit` and `status`.
            let mut fields = vec![
                ("x", Value::from(result.x)),
                ("fun", Value::from(result.fun)),
            ];
            if let Some(jac) = result.jac {
                fields.push(("jac", Value::from(jac)));
            }
            if let Some(nit) = result.nit {
                fields.push(("nit", Value::from(int(nit))));
            }
            fields.push(("nfev", Value::from(int(result.nfev))));
            if let Some(status) = result.status {
                fields.push(("status", Value::from(i64::from(status))));
            }
            fields.extend([
                ("success", Value::from(result.success)),
                ("message", Value::from(result.message.as_str())),
                ("iteration_objectives", Value::from(objectives)),
                (
                    "iterates",
                    Value::from(Array::from_f64(&[iterations, x0.len()], &iterates)),
                ),
            ]);
            Value::map(fields)
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// Converts a count to the int64 of a golden value.
fn int(count: usize) -> i64 {
    i64::try_from(count).expect("small")
}

/// The evaluations of `x * x` (summed) until `minimize` returns or raises, counted by the
/// function itself: the first evaluations of scipy come before some of its checks.
#[test]
fn minimize_evaluations() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/minimize_evaluations")?.calls {
        let mut options = Options::default();
        for (key, value) in call.arg("options")?.as_map()? {
            match key.as_str() {
                "maxls" => options.maxls = i32::try_from(value.as_i64()?).expect("32 bits"),
                other => panic!("{}: unknown option {other}", call.place()),
            }
        }
        let x0 = call.arg("x0")?.to_f64s()?;
        let mut evaluations = 0;
        let mut points = Vec::new();
        let result = minimize::minimize_lbfgsb(
            |x: &[f64]| {
                evaluations += 1;
                points.extend_from_slice(x);
                x.iter().fold(0.0, |total, value| total + value * value)
            },
            &x0,
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
            &options,
            |_: &[f64], _: f64| {},
        );
        let outcome = match result {
            Ok(result) => result.message,
            Err(error) => format!("{}: {error}", error.name()),
        };
        report.add(call.compare_result(Value::map([
            ("evaluations", Value::from(int(evaluations))),
            (
                "points",
                Value::from(Array::from_f64(&[evaluations, x0.len()], &points)),
            ),
            ("outcome", Value::from(outcome.as_str())),
        ])));
    }
    report.finish();
    Ok(())
}

/// Returns a Python float or a numpy float64 scalar of a golden value.
fn float(value: &Value) -> Result<f64, Error> {
    value.as_f64().or_else(|_| value.as_np_f64())
}

/// Returns the overrides of a script by evaluation and component (-1 for the function
/// value), or the message of the `ValueError` of `setulb_script` for a key given twice.
fn script_overrides(rows: &[f64]) -> Result<BTreeMap<(usize, i64), f64>, String> {
    let mut overrides = BTreeMap::new();
    for row in rows.as_chunks::<3>().0 {
        if !(row[0] >= 0.0 && row[1] >= -1.0 && row[0].fract() == 0.0 && row[1].fract() == 0.0) {
            return Err("an override names no evaluation and component".to_owned());
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let key = (row[0] as usize, row[1] as i64);
        if overrides.insert(key, row[2]).is_some() {
            return Err(format!(
                "override of evaluation {}, component {} given twice",
                key.0, key.1
            ));
        }
    }
    Ok(overrides)
}

#[test]
fn setulb_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/setulb_script")?.calls {
        let x0 = call.arg("x0")?.to_f64s()?;
        let n = x0.len();
        let weights = call.arg("weights")?.to_f64s()?;
        let centers = call.arg("centers")?.to_f64s()?;
        let overrides = match script_overrides(&call.arg("overrides")?.to_f64s()?) {
            Ok(overrides) => overrides,
            Err(message) => {
                report.add(call.compare_raised(&Exception::new("ValueError", message)));
                continue;
            }
        };
        let evaluations = call.arg("evaluations")?.as_usize()?;
        let replaced =
            |evaluation: usize, component: i64| overrides.get(&(evaluation, component)).copied();
        let mut solver = Lbfgsb::new(
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
            call.arg("maxcor")?.as_usize()?,
            // `ftol / np.finfo(float).eps` as scipy computes it: a numpy scalar, which the C
            // code takes as a double like a Python float.
            float(call.arg("factr")?)?,
            call.arg("pgtol")?.as_f64()?,
            i32::try_from(call.arg("maxls")?.as_i64()?).expect("32 bits"),
        )
        .expect("the scripts keep at most 10 corrections");
        let mut x = x0;
        let mut f = 0.0;
        let mut g = vec![0.0; n];
        let mut tasks = Vec::new();
        let mut points = Vec::new();
        let mut values = Vec::new();
        let mut gradients = Vec::new();
        loop {
            solver.setulb(&mut x, f, &mut g);
            tasks.push(i64::from(solver.task().code()));
            tasks.push(i64::from(solver.message().code()));
            points.extend_from_slice(&x);
            if solver.task() == Task::Fg && values.len() < evaluations {
                let k = values.len();
                f = 0.0;
                for i in 0..n {
                    let d = x[i] - centers[i];
                    f += weights[i] * d * d;
                    g[i] = replaced(k, int(i)).unwrap_or(2.0 * weights[i] * d);
                }
                f = replaced(k, -1).unwrap_or(f);
                values.push(f);
                gradients.extend_from_slice(&g);
            } else if solver.task() != Task::NewX {
                break;
            }
        }
        let calls = tasks.len() / 2;
        let outcome = Value::map([
            ("tasks", Value::from(Array::from_i64(&[calls, 2], &tasks))),
            ("points", Value::from(Array::from_f64(&[calls, n], &points))),
            (
                "values",
                Value::from(Array::from_f64(&[values.len()], &values)),
            ),
            (
                "gradients",
                Value::from(Array::from_f64(&[values.len(), n], &gradients)),
            ),
            ("x", Value::from(x)),
        ]);
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}
