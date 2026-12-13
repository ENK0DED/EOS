//! Residual-load electricity price forecasts (prediction/elecpriceresidualload*.py).
pub mod cal;
pub mod core;
pub mod error;
pub mod frame;
mod npx;
pub use error::{Error, Result};
