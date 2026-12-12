//! Replay of golden cases of the Python reference.
//!
//! A golden case is a file below `parity/golden` with the exact inputs and outputs of the
//! calls of one Python function (format: `parity/README.md`). A test loads a case, calls
//! the Rust port with the inputs of each call and compares the outcome:
//!
//! ```no_run
//! use eos_parity::{Case, Report};
//!
//! # fn half(x: f64) -> f64 { x / 2.0 }
//! # fn main() -> Result<(), eos_parity::Error> {
//! let case = Case::load("mypackage/half")?;
//! let mut report = Report::new();
//! for call in &case.calls {
//!     let x = call.arg("x")?.as_f64()?;
//!     report.add(call.compare_result(half(x)));
//! }
//! report.finish();
//! # Ok(())
//! # }
//! ```
//!
//! [`Call::compare_result`] compares bit for bit (a NaN equals any NaN). The four parts of
//! EOS that only match within a tolerance ([`Exempt`]) use
//! [`Call::compare_result_close`] with their [`Tolerance`].
//!
//! [`Report::finish`] fails if a comparison differs, and if a call of a loaded case was
//! not compared in full: a replay cannot skip calls, sweep elements or changed arguments
//! unseen. An exception is compared by class and message ([`PyException`]).

mod case;
mod compare;
mod error;
mod json;
mod replay;
mod value;

pub use case::{
    Alias, AliasKind, Call, Case, Exception, Platform, Raised, Reference, Sweep, golden_dir,
};
pub use compare::{
    Difference, Exempt, Mismatch, Report, Tolerance, compare_close, compare_identical,
};
pub use eos_numeric::PyException;
pub use error::Error;
pub use value::{Array, DType, Layout, Map, Value};
