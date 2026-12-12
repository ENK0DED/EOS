//! The linear program solver behind the heat plan.
//!
//! `optimization/search/heatplan.py:plan_heat` plans a heat pump with
//! `scipy.optimize.linprog(method="highs")` on matrices built with `scipy.sparse`. This
//! crate is that call and everything below it:
//!
//! - [`sparse`]: `scipy.sparse.csr_matrix((data, (row, column)), shape=...)`, and the
//!   conversions scipy applies before it calls HiGHS,
//! - [`linprog`](mod@linprog): `scipy.optimize.linprog` for these programs, from the check
//!   of the arguments to the `OptimizeResult`,
//! - the HiGHS of the reference itself: version 1.12.0 at commit `4f96ee8` of scipy's fork,
//!   the source inside scipy 1.17.1, compiled by `build.rs` from `vendor/highs` and called
//!   through the C++ shim `shim/eos_highs.cpp`.
//!
//! A linear program has many optimal solutions when it is degenerate, and which one a
//! simplex returns depends on every pivot it takes. The results of the reference are only
//! reproduced by running the same solver code on the same numbers in the same order, so
//! the solver is not ported but bound. `vendor/README.md` says where the source comes from
//! and how the build follows the build of the scipy wheel.
//!
//! All solves of a process run on one thread that never ends, as in the reference
//! (`heatplan.py:_SOLVER_THREAD`); [`linprog()`] may be called from any thread.

mod highs;
pub mod linprog;
pub mod sparse;
mod worker;

pub use highs::{ExceptionKind, FloatEnvironment};
pub use linprog::{
    BroadcastError, HighsInput, InvalidInput, LinprogError, OptimizeResult, Options, Problem,
    Sensitivity, check_result, effective_options, highs_input, highs_version, linprog,
    status_message,
};
pub use sparse::{CsrMatrix, Entry, SparseError};
