//! Arrays and the arithmetic of the Python reference.
//!
//! The Rust re-implementation must give the same bits as the Python code. Most float
//! arithmetic translates one to one, but some operations of Python, numba and numpy differ
//! from the obvious Rust form. This crate holds those, each checked against golden cases of
//! the reference (`parity/golden/numeric`):
//!
//! - [`py`]: scalar operations of Python (`min`, `max`, `/`, `//`, `%`, `**`, `int()`,
//!   `round()`, `math.floor()`, `math.ceil()`) and the builtin `sum()`.
//! - [`njit`]: what numba compiled code computes differently: the exceptions of `/`, `//`
//!   and `%`, `round()`, `**` with an int exponent, `np.clip` and the array reductions
//!   (`sum`, `max`, `min`).
//! - [`np`]: numpy functions (`interp`, `sum`, `mean`, `linspace`, `clip`, `maximum`,
//!   `minimum`, `max`, `min`, `power`, `round`, `searchsorted`, a stable `argsort`).
//! - [`npsort`]: `np.argsort` with its default kind, whose order of equal values is
//!   numpy's (x86-simd-sort on AVX2 for int64 and float64, numpy's introsort for the
//!   others).
//! - [`math`]: the functions of Python's `math` module with their exceptions.
//! - [`NdArray`]: the dense array the ported code works on.
//! - [`View2`]: a two-dimensional window into an array, numpy's `a[i]`.
//! - [`pyfmt`]: the text of floats and shapes in messages (`repr`, `:.1f`).
//! - [`unchecked`]: array access as numba compiled code does it, without a bounds check.
//!
//! `rust/PORTING.md` lists the rules for porting and when to use what.

mod array;
pub mod math;
pub mod njit;
pub mod np;
pub mod npsort;
pub mod py;
pub mod pyfmt;
pub mod unchecked;
mod view;

pub use array::{CreateError, MAX_DIMENSIONS, MEMORY_BOUND, NdArray, ShapeError, size_to_string};
pub use view::View2;

/// An error that stands for an exception of the Python reference.
///
/// The exceptions of the reference are part of its behavior: a golden case records the
/// class and the message, and `eos_parity` compares both. `Display` is the message
/// (`str(exception)` in Python).
pub trait PyException: std::fmt::Display {
    /// Returns the name of the Python exception class, e.g. `ZeroDivisionError`.
    fn class_name(&self) -> &'static str;

    /// Returns the exception this one was raised from (`raise ... from cause`, Python's
    /// `__cause__`), `None` for one raised without a cause. The golden case records the
    /// chain, and `eos_parity` compares every level of it.
    fn cause(&self) -> Option<&dyn PyException> {
        None
    }
}
