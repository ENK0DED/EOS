//! Objective of the optimizer: the cost parts of a simulated plan and the value of the
//! energy left at the end of the horizon.
//!
//! Port of the Python modules of `akkudoktoreos.optimization`, one module per Python
//! module, with the same names, parameters and arithmetic, so that every function gives
//! the same bits as its original. Each function is replayed against golden cases of the
//! reference in `tests/`.
//!
//! - [`objective`]: [`Objective`](objective::Objective), prepared once per planning
//!   problem and evaluated per plan, and its compiled parts
//!   ([`objective_parts`](objective::objective_parts), ...)
//! - [`terminalvalue`]: the concave value curve of stored energy from the trailing window,
//!   and several batteries combined into one
//! - [`tailvalue`]: the curve refined by a lookahead over the tail of the forecasts
//! - [`solutionmodel`]: the records of the tail (`TailPlanSlot`, `TailDiagnostics`)
//! - [`reserve`]: the reserve for unplanned consumption of one run and its time windows
//! - [`fullcharge`]: the deadline and the hold start of the periodic full charge
//!
//! The failures are [`Error`]: the exceptions of the reference, with the message of the
//! Python exception as `Display`; the functions on date-times and time windows return the
//! errors of `eos-time` and `eos-timewindow` instead. Functions that are compiled code in the reference
//! (`@njit`) index their arrays without a check, as `eos-kernel` describes.

mod datetimes;
pub mod error;
pub mod fullcharge;
pub mod objective;
pub mod reserve;
pub mod solutionmodel;
pub mod tailvalue;
pub mod terminalvalue;

pub use error::Error;
