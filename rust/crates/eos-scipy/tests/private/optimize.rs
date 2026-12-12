//! Replays the golden cases of the helpers of `scipy.optimize._lsq` against the private
//! functions of `src/optimize.rs`, bit for bit.
//!
//! This file is a module of the crate itself (`optimize.rs` includes it for its unit
//! tests), because the helpers are not public. The cases hold what the fits of
//! `golden_least_squares.rs` do not reach: comparisons that hold with equality, where a
//! `<` in place of a `<=` gives another result.

use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Report, Value};

use super::{
    LeastSquaresError, Model, Rho, check_termination, find_active_constraints,
    intersect_trust_region, make_strictly_feasible, minimize_quadratic_1d,
    scale_for_robust_loss_function, select_step, solve_lsq_trust_region, update_tr_radius,
};

/// The error of a residual function that is never called.
#[derive(Debug)]
enum Never {}

impl std::fmt::Display for Never {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {}
    }
}

impl eos_parity::PyException for Never {
    fn class_name(&self) -> &'static str {
        match *self {}
    }
}

/// One argument of a call whose arguments are lists with one entry per element.
struct Elements<'a> {
    call: &'a Call,
    count: usize,
}

impl<'a> Elements<'a> {
    /// Reads the number of elements: that of the sweep, or the length of the lists of a
    /// labelled call.
    fn new(call: &'a Call, first: &str) -> Result<Self, Error> {
        // The recorder passes one array in several places (the same bounds for many
        // elements). None of the functions writes to an argument.
        let _ = call.aliases();
        let count = if call.sweep().is_some() {
            call.sweep_count()?
        } else {
            call.arg(first)?.as_list()?.len()
        };
        Ok(Self { call, count })
    }

    fn value(&self, name: &str, index: usize) -> Result<&'a Value, Error> {
        Ok(&self.call.arg(name)?.as_list()?[index])
    }

    fn float(&self, name: &str, index: usize) -> Result<f64, Error> {
        self.value(name, index)?.as_f64()
    }

    fn vector(&self, name: &str, index: usize) -> Result<Vec<f64>, Error> {
        Ok(self.value(name, index)?.to_ndarray_f64()?.into_vec())
    }

    fn matrix(&self, name: &str, index: usize) -> Result<NdArray<f64>, Error> {
        self.value(name, index)?.to_ndarray_f64()
    }
}

/// Returns a vector as the array the recorder returns.
fn array(values: &[f64]) -> Value {
    Value::from(&NdArray::from_vec(&[values.len()], values.to_vec()).expect("one dimension"))
}

/// Replays every call of a case with `replay`, which returns the result of one call.
fn replay_case(
    name: &str,
    replay: impl Fn(&Call) -> Result<Result<Value, LeastSquaresError<Never>>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(call.compare_outcome(replay(call)?));
    }
    report.finish();
    Ok(())
}

#[test]
fn minimize_quadratic_1d_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/minimize_quadratic_1d", |call| {
        let elements = Elements::new(call, "a")?;
        let (mut t, mut y) = (Vec::new(), Vec::new());
        for index in 0..elements.count {
            let float = |name: &str| elements.float(name, index);
            let (one_t, one_y) = minimize_quadratic_1d(
                float("a")?,
                float("b")?,
                float("lb")?,
                float("ub")?,
                float("c")?,
            );
            t.push(one_t);
            y.push(one_y);
        }
        Ok(Ok(Value::map([
            ("t", Value::list(t)),
            ("y", Value::list(y)),
        ])))
    })
}

#[test]
fn update_tr_radius_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/update_tr_radius", |call| {
        let elements = Elements::new(call, "delta")?;
        let (mut delta, mut ratio) = (Vec::new(), Vec::new());
        for index in 0..elements.count {
            let float = |name: &str| elements.float(name, index);
            let (one_delta, one_ratio) = update_tr_radius(
                float("delta")?,
                float("actual_reduction")?,
                float("predicted_reduction")?,
                float("step_norm")?,
                elements.value("bound_hit", index)?.as_bool()?,
            );
            delta.push(one_delta);
            ratio.push(one_ratio);
        }
        Ok(Ok(Value::map([
            ("delta", Value::list(delta)),
            ("ratio", Value::list(ratio)),
        ])))
    })
}

#[test]
fn check_termination_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/check_termination", |call| {
        let elements = Elements::new(call, "d_f")?;
        let mut states = Vec::new();
        for index in 0..elements.count {
            let float = |name: &str| elements.float(name, index);
            let state = check_termination(
                float("d_f")?,
                float("f")?,
                float("dx_norm")?,
                float("x_norm")?,
                float("ratio")?,
                float("ftol")?,
                float("xtol")?,
            );
            states.push(state.map_or(Value::Null, |state| Value::from(i64::from(state))));
        }
        Ok(Ok(Value::list(states)))
    })
}

#[test]
fn solve_lsq_trust_region_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/solve_lsq_trust_region", |call| {
        let elements = Elements::new(call, "m")?;
        let (mut steps, mut alphas) = (Vec::new(), Vec::new());
        for index in 0..elements.count {
            let s = elements.vector("s", index)?;
            // V in C order is the memory of the factor `vt` of LAPACK by columns.
            let (step, alpha) = solve_lsq_trust_region(
                s.len(),
                elements.value("m", index)?.as_usize()?,
                &elements.vector("uf", index)?,
                &s,
                elements.matrix("v", index)?.as_slice(),
                elements.float("delta", index)?,
                elements.float("initial_alpha", index)?,
            );
            steps.push(array(&step));
            alphas.push(alpha);
        }
        Ok(Ok(Value::map([
            ("p", Value::list(steps)),
            ("alpha", Value::list(alphas)),
        ])))
    })
}

#[test]
fn intersect_trust_region_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/intersect_trust_region", |call| {
        let elements = Elements::new(call, "x")?;
        let mut roots = Vec::new();
        for index in 0..elements.count {
            match intersect_trust_region(
                &elements.vector("x", index)?,
                &elements.vector("s", index)?,
                elements.float("delta", index)?,
            ) {
                Ok(root) => roots.push(root),
                Err(error) => return Ok(Err(error.into())),
            }
        }
        Ok(Ok(Value::list(roots)))
    })
}

#[test]
fn select_step_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/select_step", |call| {
        let elements = Elements::new(call, "x")?;
        let (mut steps, mut steps_h, mut reductions) = (Vec::new(), Vec::new(), Vec::new());
        for index in 0..elements.count {
            let vector = |name: &str| elements.vector(name, index);
            let j_h = elements.matrix("j_h", index)?;
            let (diag_h, g_h) = (vector("diag_h")?, vector("g_h")?);
            let (p_h, d) = (vector("p_h")?, vector("d")?);
            let p: Vec<f64> = d.iter().zip(&p_h).map(|(d, p_h)| d * p_h).collect();
            let model = Model {
                j_h: j_h.as_slice(),
                m: j_h.shape()[0],
                n: j_h.shape()[1],
                diag_h: &diag_h,
                g_h: &g_h,
            };
            let selected = select_step(
                &vector("x")?,
                &model,
                p,
                p_h,
                &d,
                elements.float("delta", index)?,
                &vector("lb")?,
                &vector("ub")?,
                elements.float("theta", index)?,
            );
            match selected {
                Ok((step, step_h, reduction)) => {
                    steps.push(array(&step));
                    steps_h.push(array(&step_h));
                    reductions.push(reduction);
                }
                Err(error) => return Ok(Err(error.into())),
            }
        }
        Ok(Ok(Value::map([
            ("step", Value::list(steps)),
            ("step_h", Value::list(steps_h)),
            ("predicted_reduction", Value::list(reductions)),
        ])))
    })
}

#[test]
fn scale_for_robust_loss_function_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/scale_for_robust_loss_function", |call| {
        let elements = Elements::new(call, "jac")?;
        let (mut jacobians, mut residuals) = (Vec::new(), Vec::new());
        for index in 0..elements.count {
            let jacobian = elements.matrix("jac", index)?;
            let (m, n) = (jacobian.shape()[0], jacobian.shape()[1]);
            let rho = elements.matrix("rho", index)?;
            let row = |row: usize| rho.as_slice()[row * m..(row + 1) * m].to_vec();
            let rho = Rho {
                value: row(0),
                first: row(1),
                second: row(2),
            };
            // The port keeps the Jacobian by columns.
            let mut by_columns = vec![0.0; m * n];
            for column in 0..n {
                for row in 0..m {
                    by_columns[column * m + row] = jacobian[[row, column]];
                }
            }
            let mut f = elements.vector("f", index)?;
            scale_for_robust_loss_function(&mut by_columns, &mut f, &rho);
            let mut scaled = NdArray::filled(&[m, n], 0.0);
            for column in 0..n {
                for row in 0..m {
                    scaled[[row, column]] = by_columns[column * m + row];
                }
            }
            jacobians.push(Value::from(&scaled));
            residuals.push(array(&f));
        }
        Ok(Ok(Value::map([
            ("jac", Value::list(jacobians)),
            ("f", Value::list(residuals)),
        ])))
    })
}

#[test]
fn find_active_constraints_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/find_active_constraints", |call| {
        let elements = Elements::new(call, "x")?;
        let mut masks = Vec::new();
        for index in 0..elements.count {
            let vector = |name: &str| elements.vector(name, index);
            let mask = find_active_constraints(
                &vector("x")?,
                &vector("lb")?,
                &vector("ub")?,
                elements.float("rtol", index)?,
            );
            masks.push(Value::list(mask.into_iter().map(i64::from)));
        }
        Ok(Ok(Value::list(masks)))
    })
}

#[test]
fn make_strictly_feasible_like_scipy() -> Result<(), Error> {
    replay_case("scipy/optimize/make_strictly_feasible", |call| {
        let elements = Elements::new(call, "x")?;
        let mut moved = Vec::new();
        for index in 0..elements.count {
            let vector = |name: &str| elements.vector(name, index);
            moved.push(array(&make_strictly_feasible(
                &vector("x")?,
                &vector("lb")?,
                &vector("ub")?,
                elements.float("rstep", index)?,
            )));
        }
        Ok(Ok(Value::list(moved)))
    })
}
