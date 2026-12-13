//! Residual-load electricity price forecasts (prediction/elecpriceresidualload*.py).
pub mod cache;
pub mod cal;
pub mod core;
pub mod data;
pub mod engine;
pub mod error;
pub mod frame;
mod npx;
pub mod provider;

pub use error::{Error, Result};
