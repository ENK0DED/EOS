//! Replays the golden cases of the scipy parts (`holtwinters/scipy/*`): the
//! finite-difference gradient, the L-BFGS-B minimizer on test functions, and the solver
//! driven call by call with chosen answers.

use eos_holtwinters::lbfgsb::{Lbfgsb, Task};
use eos_holtwinters::minimize::{self, Options};
use eos_holtwinters::numdiff;
use eos_parity::{Array, Call, Case, Error, Report, Value};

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
                ("success", Value::from(result.success)),
                ("message", Value::from(result.message.as_str())),
                ("iteration_objectives", Value::from(objectives)),
            ])
        });
        if let (Err(error), Some(raised)) = (&outcome, call.raised()) {
            assert_eq!(error.to_string(), raised.message, "{}", call.place());
        }
        report.add(call.compare_outcome(outcome.map_err(|error| error.name())));
    }
    report.finish();
    Ok(())
}

/// Converts a count to the int64 of a golden value.
fn int(count: usize) -> i64 {
    i64::try_from(count).expect("small")
}

#[test]
fn setulb_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/scipy/setulb_script")?.calls {
        let x0 = call.arg("x0")?.to_f64s()?;
        let n = x0.len();
        let weights = call.arg("weights")?.to_f64s()?;
        let centers = call.arg("centers")?.to_f64s()?;
        let overrides = call.arg("overrides")?.to_f64s()?;
        let evaluations = call.arg("evaluations")?.as_usize()?;
        let replaced = |evaluation: usize, component: i64| {
            overrides.as_chunks::<3>().0.iter().find_map(|row| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
                let hit = row[0] == evaluation as f64 && row[1] as i64 == component;
                hit.then_some(row[2])
            })
        };
        let mut solver = Lbfgsb::new(
            &call.arg("lower")?.to_f64s()?,
            &call.arg("upper")?.to_f64s()?,
            call.arg("maxcor")?.as_usize()?,
            call.arg("factr")?.as_f64()?,
            call.arg("pgtol")?.as_f64()?,
            i32::try_from(call.arg("maxls")?.as_i64()?).expect("32 bits"),
        );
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
        report.add(call.compare_outcome(Ok::<_, &str>(outcome)));
    }
    report.finish();
    Ok(())
}
