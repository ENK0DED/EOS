//! Chandrupatla's minimizer of scipy, `scipy/optimize/_chandrupatla.py`, as
//! `scipy.optimize.elementwise.find_minimum` runs it on each element of its arrays
//! (`scipy/_lib/_elementwise_iterative_method.py`).
//!
//! scipy iterates all elements together and drops an element once it has stopped. No
//! term of an element depends on another one, so one element is minimized at a time here.

use eos_numeric::py;

use crate::npmath::sign;

/// How the minimization of one element ended, the `status` of scipy's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// 0: the bracket is as small as the tolerances ask for.
    Converged,
    /// -1: the middle point of the bracket is not the lowest one.
    SignError,
    /// -2: the limit of iterations was reached.
    NotConverged,
    /// -3: a point or a function value is not finite.
    ValueError,
}

impl Status {
    /// Returns the number scipy reports.
    #[must_use]
    pub fn code(self) -> i64 {
        match self {
            Self::Converged => 0,
            Self::SignError => -1,
            Self::NotConverged => -2,
            Self::ValueError => -3,
        }
    }
}

/// The result of [`find_minimum`] for one element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Minimum {
    /// The minimizer, NaN after a sign or value error.
    pub x: f64,
    /// The function value at `x`, NaN after a sign or value error.
    pub f_x: f64,
    /// Number of iterations.
    pub nit: u32,
    /// Number of function evaluations.
    pub nfev: u32,
    /// How the minimization ended.
    pub status: Status,
}

/// The three points of the bracket with their function values, and the terms that are
/// carried from one iteration to the next.
struct Work {
    x1: f64,
    f1: f64,
    x2: f64,
    f2: f64,
    x3: f64,
    f3: f64,
    q0: f64,
    xtol: f64,
}

/// The tolerances scipy takes when none are given.
const XATOL: f64 = f64::MIN_POSITIVE;
/// `math.sqrt(finfo.eps)`.
const XRTOL: f64 = 1.490_116_119_384_765_6e-8;
const FATOL: f64 = f64::MIN_POSITIVE;
const FRTOL: f64 = f64::MIN_POSITIVE;

/// `check_termination` of `_chandrupatla_minimize`: returns the status if the element
/// stops, and orders the bracket for the next step.
fn check_termination(work: &mut Work) -> Option<Status> {
    let mut status = None;

    // Bracket is invalid; stop and don't return minimizer/minimum
    if work.f2 > work.f1 || work.f2 > work.f3 {
        work.x2 = f64::NAN;
        work.f2 = f64::NAN;
        status = Some(Status::SignError);
    }

    // Non-finite values; stop and don't return minimizer/minimum
    let finite = (work.x1 + work.x2 + work.x3 + work.f1 + work.f2 + work.f3).is_finite();
    if !(finite || status.is_some()) {
        work.x2 = f64::NAN;
        work.f2 = f64::NAN;
        status = Some(Status::ValueError);
    }

    // [1] Section 3 "Points 1 and 3 are interchanged if necessary to make
    // the (x2, x3) the larger interval."
    if (work.x3 - work.x2).abs() < (work.x2 - work.x1).abs() {
        std::mem::swap(&mut work.x1, &mut work.x3);
        std::mem::swap(&mut work.f1, &mut work.f3);
    }

    // [1] Section 3 (bottom of page 212)
    // "We set a tolerance value xtol..."
    work.xtol = work.x2.abs() * XRTOL + XATOL; // [1] (8)
    // "The convergence based on interval is achieved when..."
    let mut converged = (work.x3 - work.x2).abs() <= 2.0 * work.xtol; // [1] (9)

    // "We define ftol using..."
    let ftol = work.f2.abs() * FRTOL + FATOL; // [1] (10)
    // "The convergence based on function values is achieved when..."
    converged |= (work.f1 - 2.0 * work.f2 + work.f3) <= 2.0 * ftol; // [1] (11)
    if converged && status.is_none() {
        status = Some(Status::Converged);
    }
    status
}

/// `pre_func_eval` of `_chandrupatla_minimize`: returns the next point to evaluate.
fn pre_func_eval(work: &mut Work, phi: f64) -> f64 {
    // `_check_termination` is called first -> `x3 - x2 > x2 - x1`
    let x21 = work.x2 - work.x1;
    let x32 = work.x3 - work.x2;

    // [1] Section 3. "The quadratic minimum point Q1 is calculated using
    // the relations developed in the previous section." [1] Section 2 (5/6)
    let a = x21 * (work.f3 - work.f2);
    let b = x32 * (work.f1 - work.f2);
    let c = a / (a + b);
    let q1 = 0.5 * (c * (work.x1 - work.x3) + work.x2 + work.x3);

    // "If Q1 and Q0 are sufficiently close... Q1 is accepted if it is
    // sufficiently away from the inside point x2"
    let accepted = (q1 - work.q0).abs() < 0.5 * x21.abs(); // [1] (7)
    let x = if accepted {
        // "If the point Q1 is in a +/- xtol neighborhood of x2, the new point is
        // chosen in the larger interval at a distance tol away from x2."
        if (q1 - work.x2).abs() <= work.xtol {
            work.x2 + sign(x32) * work.xtol
        } else {
            q1
        }
    } else {
        // "If condition (7) is not satisfied, golden sectioning of the larger
        // interval is carried out to introduce the new point."
        work.x2 + (2.0 - phi) * x32
    };

    // "We define Q0 as the value of Q1 at the previous iteration."
    work.q0 = q1;
    x
}

/// `post_func_eval` of `_chandrupatla_minimize`: takes the new point into the bracket.
fn post_func_eval(x: f64, f: f64, work: &mut Work) {
    // Standard logic for updating a three-point bracket based on a new
    // point. In QBASIC code, see "IF SGN(X-X2) = SGN(X3-X2) THEN...".
    // A NaN sign equals nothing, as in numpy.
    #[expect(
        clippy::float_cmp,
        reason = "signs are -1, 0, 1 or NaN, compared as numpy does"
    )]
    let same_side = sign(x - work.x2) == sign(work.x3 - work.x2);
    if same_side {
        if f > work.f2 {
            work.x3 = x;
            work.f3 = f;
        } else {
            work.x1 = work.x2;
            work.f1 = work.f2;
            work.x2 = x;
            work.f2 = f;
        }
    } else if f > work.f2 {
        work.x1 = x;
        work.f1 = f;
    } else {
        work.x3 = work.x2;
        work.f3 = work.f2;
        work.x2 = x;
        work.f2 = f;
    }
}

/// Returns `scipy.optimize.elementwise.find_minimum` for one element with the default
/// tolerances: the minimum of `func` inside the bracket `init`.
///
/// `init` holds three points in any order; the function value of the middle one has to be
/// the lowest. pvlib calls it with `maxiter` 100, the default of scipy.
pub fn find_minimum(
    mut func: impl FnMut(f64) -> f64,
    init: (f64, f64, f64),
    maxiter: u32,
) -> Minimum {
    // scipy/_lib/_elementwise_iterative_method.py:_initialize
    let mut points = [init.0, init.1, init.2].map(|x| (x, func(x)));
    // golden ratio; Python computes 5**0.5 with pow of the C library
    let phi = 0.5 + 0.5 * py::pow(5.0, 0.5);

    // Ensure that x1 < x2 < x3 initially: numpy's argsort of three values, NaN last.
    // Points that compare equal have equal function values, so their order is free.
    for end in 1..points.len() {
        let mut position = end;
        while position > 0 && precedes(points[position].0, points[position - 1].0) {
            points.swap(position, position - 1);
            position -= 1;
        }
    }
    let [(x1, f1), (x2, f2), (x3, f3)] = points;
    // "At the start, q0 is set at x3..." ([1] after (7))
    let mut work = Work {
        x1,
        f1,
        x2,
        f2,
        x3,
        f3,
        q0: x3,
        xtol: 0.0,
    };

    // scipy/_lib/_elementwise_iterative_method.py:_loop
    let mut nit = 0;
    let mut status = check_termination(&mut work);
    while status.is_none() && nit < maxiter {
        let x = pre_func_eval(&mut work, phi);
        let f = func(x);
        post_func_eval(x, f, &mut work);
        nit += 1;
        status = check_termination(&mut work);
    }
    Minimum {
        x: work.x2,
        f_x: work.f2,
        nit,
        nfev: 3 + nit,
        status: status.unwrap_or(Status::NotConverged),
    }
}

/// Returns whether `a` sorts before `b` in numpy: by value, NaN after everything else.
fn precedes(a: f64, b: f64) -> bool {
    a < b || (b.is_nan() && !a.is_nan())
}
