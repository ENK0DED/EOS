//! The container operations of pandas 3.1.1 that EOS uses, with pandas' results.
//!
//! [`Series`], [`DataFrame`] and [`Index`] hold the dtypes the reference computes with:
//! `float64`, `int64`, `bool`, `object`, `str` (pandas' default text dtype, without
//! pyarrow) and `datetime64` as plain counts of a unit without a time zone. Each
//! operation follows the code that runs in pandas 3.1.1 with numpy 2.4.6 and without
//! bottleneck and numexpr (the environment of the reference): the order of a sum, the
//! interpolation of a quantile, the alignment of labels, the dtype of a result. The rules
//! and the golden cases that prove them are in `rust/PORTING.md`, section "pandas".
//!
//! Values are owned: pandas 3 is copy-on-write, so a result never shares memory with an
//! argument that a caller could see change, and neither does a result here.

#![deny(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::integer_division
)]

pub mod column;
pub mod error;
pub mod frame;
pub mod groupby;
pub mod index;
pub mod missing;
pub mod nanops;
pub mod rolling;
pub mod scalar;
pub mod series;
pub mod setops;

pub use column::{Column, Dtype, TimeUnit};
pub use error::Error;
pub use frame::DataFrame;
pub use index::Index;
pub use scalar::Scalar;
pub use series::Series;
