//! Replays the golden cases of `scipy.optimize.least_squares`
//! (`parity/targets/scipypieces.py`), bit for bit.
//!
//! A case gives the residual function as the sequence of its evaluations: the port must
//! ask for the recorded points in the recorded order, each bit for bit, and gets the
//! recorded residuals. So every point of the iteration and of the finite-difference
//! Jacobians is compared, not only the result. The port must also ask for all of them,
//! whether it returns a result or an error: a run that ends in the recorded exception
//! after fewer evaluations than the reference made fails.
//!
//! What such a trace cannot show: whether a residual function of the port computes the
//! recorded residuals, whether the data is prepared and ordered as in the reference before
//! the fit, and what the port does at points the reference never asked for. The port of
//! `fit_room_model` needs a test of the whole fit for that.

use eos_numeric::{NdArray, PyException};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_scipy::optimize::{
    LeastSquaresError, LeastSquaresResult, Loss, Options, PerParameter, XScale, least_squares,
};

/// What the recorded residual function does instead of returning residuals.
#[derive(Debug)]
enum Failure {
    /// The recorded call raised `ValueError`.
    Recorded,
    /// The port asked for another point than the recorded one, for one more, or for fewer
    /// than the reference.
    NotRecorded(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Recorded => f.write_str("the residual function failed"),
            Self::NotRecorded(detail) => f.write_str(detail),
        }
    }
}

impl PyException for Failure {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Recorded => "ValueError",
            Self::NotRecorded(_) => "RuntimeError",
        }
    }
}

/// The arguments of one call of `least_squares` of the recorder.
struct Problem {
    points: NdArray<f64>,
    /// The residuals of each call that returned: the rows of a matrix, or the arrays of a
    /// list if their number changes between the calls.
    residuals: Vec<Vec<f64>>,
    x0: Vec<f64>,
    options: Options,
}

/// Returns a float or an array of floats as the argument of the port.
fn per_parameter(value: &Value) -> Result<PerParameter, Error> {
    match value.as_f64() {
        Ok(scalar) => Ok(PerParameter::Scalar(scalar)),
        Err(_) => Ok(PerParameter::Each(value.to_ndarray_f64()?.into_vec())),
    }
}

/// Returns a tolerance, `None` for the `None` of Python.
fn tolerance(value: &Value) -> Result<Option<f64>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        value.as_f64().map(Some)
    }
}

impl Problem {
    /// Reads the arguments as the recorder passed them: the keyword arguments that are not
    /// in `options` have the defaults of scipy.
    fn read(
        points: &Value,
        residuals: &Value,
        x0: &Value,
        lower: &Value,
        upper: &Value,
        options: &Value,
    ) -> Result<Self, Error> {
        let mut read = Options {
            lower: per_parameter(lower)?,
            upper: per_parameter(upper)?,
            ..Options::default()
        };
        for (key, value) in options.as_map()?.iter() {
            match key.as_str() {
                "loss" => {
                    read.loss = match value.as_str()? {
                        "linear" => Loss::Linear,
                        "soft_l1" => Loss::SoftL1,
                        other => panic!("the loss {other} is not ported"),
                    };
                }
                "f_scale" => read.f_scale = value.as_f64()?,
                "max_nfev" => read.max_nfev = Some(value.as_i64()?),
                "ftol" => read.ftol = tolerance(value)?,
                "xtol" => read.xtol = tolerance(value)?,
                "gtol" => read.gtol = tolerance(value)?,
                "x_scale" => {
                    read.x_scale = if value.is_null() {
                        XScale::Values(PerParameter::Scalar(1.0))
                    } else if value.as_str().is_ok_and(|name| name == "jac") {
                        XScale::Jac
                    } else {
                        XScale::Values(per_parameter(value)?)
                    };
                }
                other => panic!("the option {other} is not ported"),
            }
        }
        let residuals = match residuals.as_list() {
            Ok(arrays) => arrays
                .iter()
                .map(|array| array.to_ndarray_f64().map(NdArray::into_vec))
                .collect::<Result<Vec<_>, Error>>()?,
            Err(_) => {
                let matrix = residuals.to_ndarray_f64()?;
                let (calls, count) = (matrix.shape()[0], matrix.shape()[1]);
                (0..calls)
                    .map(|call| matrix.as_slice()[call * count..(call + 1) * count].to_vec())
                    .collect()
            }
        };
        Ok(Self {
            points: points.to_ndarray_f64()?,
            residuals,
            x0: match x0.as_f64() {
                Ok(scalar) => vec![scalar],
                Err(_) => x0.to_ndarray_f64()?.into_vec(),
            },
            options: read,
        })
    }

    /// Runs the port on the recorded residual function. Returns the outcome and the number
    /// of calls of the function.
    ///
    /// An outcome after fewer calls than the reference made becomes an error that no case
    /// records, so that it fails the comparison whatever the port returned: the same
    /// exception after a shorter run is not the run of the reference.
    fn solve(
        &self,
    ) -> (
        Result<LeastSquaresResult, LeastSquaresError<Failure>>,
        usize,
    ) {
        let n = self.x0.len();
        let recorded_points = self.points.shape()[0];
        let recorded_residuals = self.residuals.len();
        let mut calls = 0;
        let fun = |x: &[f64]| {
            let index = calls;
            calls += 1;
            if index >= recorded_points {
                return Err(Failure::NotRecorded(format!(
                    "evaluation {index} is not the recorded one: only {recorded_points} are"
                )));
            }
            let point = &self.points.as_slice()[index * n..(index + 1) * n];
            if let Some(at) = (0..n).find(|&at| x[at].to_bits() != point[at].to_bits()) {
                return Err(Failure::NotRecorded(format!(
                    "evaluation {index} is not the recorded one: parameter {at} is {:e} \
                     ({:016x}), recorded {:e} ({:016x})",
                    x[at],
                    x[at].to_bits(),
                    point[at],
                    point[at].to_bits()
                )));
            }
            if index >= recorded_residuals {
                return Err(Failure::Recorded);
            }
            Ok(self.residuals[index].clone())
        };
        let outcome = least_squares(fun, &self.x0, &self.options);
        if calls != recorded_points {
            let ended = match &outcome {
                Ok(result) => format!("returned status {}", result.status),
                Err(error) => format!("raised {}: {error}", error.class_name()),
            };
            return (
                Err(LeastSquaresError::Residual(Failure::NotRecorded(format!(
                    "the port {ended} after {calls} evaluations, the reference made \
                     {recorded_points}"
                )))),
                calls,
            );
        }
        (outcome, calls)
    }
}

/// Returns the fields of a result as the recorder returns them.
fn fields(result: &LeastSquaresResult, evaluations: usize) -> Vec<(&'static str, Value)> {
    let vector = |values: &[f64]| {
        Value::from(&NdArray::from_vec(&[values.len()], values.to_vec()).expect("one dimension"))
    };
    let count = |value: usize| Value::from(i64::try_from(value).expect("a small count"));
    vec![
        ("x", vector(&result.x)),
        ("cost", Value::from(result.cost)),
        ("fun", vector(&result.fun)),
        ("jac", Value::from(&result.jac)),
        ("grad", vector(&result.grad)),
        ("optimality", Value::from(result.optimality)),
        (
            "active_mask",
            Value::list(result.active_mask.iter().map(|&side| i64::from(side))),
        ),
        ("nfev", count(result.nfev)),
        ("njev", count(result.njev)),
        ("status", Value::from(i64::from(result.status))),
        ("message", Value::from(result.message)),
        ("success", Value::from(result.success)),
        ("evaluations", count(evaluations)),
    ]
}

/// Replays a call of `least_squares` of the recorder: a result or an exception.
fn replay_call(call: &Call, report: &mut Report) -> Result<(), Error> {
    let problem = Problem::read(
        call.arg("points")?,
        call.arg("residuals")?,
        call.arg("x0")?,
        call.arg("lower")?,
        call.arg("upper")?,
        call.arg("options")?,
    )?;
    let (outcome, evaluations) = problem.solve();
    report
        .add(call.compare_outcome(outcome.map(|result| Value::map(fields(&result, evaluations)))));
    Ok(())
}

/// Replays a sweep of `least_squares_each` of the recorder: one result per problem.
fn replay_sweep(call: &Call, report: &mut Report) -> Result<(), Error> {
    let count = call.sweep_count()?;
    let argument = |name: &str| call.arg(name)?.as_list();
    let (points, residuals, x0) = (argument("points")?, argument("residuals")?, argument("x0")?);
    let (lower, upper, options) = (argument("lower")?, argument("upper")?, argument("options")?);
    let mut lists: Vec<(&'static str, Vec<Value>)> = Vec::new();
    for index in 0..count {
        let problem = Problem::read(
            &points[index],
            &residuals[index],
            &x0[index],
            &lower[index],
            &upper[index],
            &options[index],
        )?;
        let (outcome, evaluations) = problem.solve();
        let result = outcome.unwrap_or_else(|error| {
            panic!(
                "{} {:?}, problem {index}: {}: {error}",
                call.label,
                call.index,
                error.class_name()
            )
        });
        for (position, (key, value)) in fields(&result, evaluations).into_iter().enumerate() {
            if index == 0 {
                lists.push((key, Vec::with_capacity(count)));
            }
            lists[position].1.push(value);
        }
    }
    report.add(
        call.compare_result(Value::map(
            lists
                .into_iter()
                .map(|(key, values)| (key, Value::list(values))),
        )),
    );
    Ok(())
}

fn replay(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        if call.sweep().is_some() {
            replay_sweep(call, &mut report)?;
        } else {
            replay_call(call, &mut report)?;
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn least_squares_of_the_fits_of_the_room_model() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_each_fit_room_model")
}

#[test]
fn least_squares_ends_for_each_reason() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_termination")
}

#[test]
fn least_squares_on_and_next_to_bounds() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_bounds")
}

#[test]
fn least_squares_with_each_loss_and_scale() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_loss_and_scale")
}

#[test]
fn least_squares_of_every_shape() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_shapes")
}

#[test]
fn least_squares_with_residuals_that_are_not_finite_or_raise() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_nonfinite")
}

#[test]
fn least_squares_raises_like_scipy() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_errors")
}

#[test]
fn least_squares_of_random_problems() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_each_random")
}

#[test]
fn least_squares_with_one_residual_or_one_parameter() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_one_residual")
}

#[test]
fn least_squares_with_bounds_too_near_for_a_middle() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_tight_bounds")
}

#[test]
fn least_squares_with_an_f_scale_whose_square_overflows() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_f_scale")
}

#[test]
fn least_squares_with_a_changing_number_of_residuals() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_residual_counts")
}

#[test]
fn least_squares_with_comparisons_met_exactly() -> Result<(), Error> {
    replay("scipy/optimize/least_squares_ties")
}
