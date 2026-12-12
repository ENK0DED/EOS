//! Arrays and the arithmetic of the Python reference.
//!
//! The Rust re-implementation must give the same bits as the Python code. Most float
//! arithmetic translates one to one, but some operations of Python, numba and numpy differ
//! from the obvious Rust form. This crate holds those, each checked against golden cases of
//! the reference (`parity/golden/numeric`):
//!
//! - [`py`]: scalar operations of Python and of numba compiled code (`min`, `max`, `/`,
//!   `//`, `%`, `**`, `int()`, `round()`) and the builtin `sum()`.
//! - [`np`]: numpy functions (`interp`, `sum`, `mean`, `linspace`, `clip`, `maximum`,
//!   `minimum`, `max`, `min`, a stable `argsort`).
//! - [`njit`]: array reductions of numba compiled code (`sum`, `max`, `min`), which are
//!   not numpy's.
//! - [`NdArray`]: the dense array the ported code works on.
//!
//! `rust/PORTING.md` lists the rules for porting and when to use what.

mod array;
pub mod njit;
pub mod np;
pub mod py;

pub use array::{NdArray, ShapeError};
