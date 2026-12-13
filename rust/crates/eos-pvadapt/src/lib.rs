#![recursion_limit = "256"]
//! Adaptive PV forecasting and learning from independently timed production measurements.

pub mod diagnostics;
pub mod error;
pub mod learning;
pub mod model;
mod numeric;
pub mod provider;
pub mod quality;
pub mod response;
pub mod series;
pub mod settings;
pub mod store;
pub mod time;
pub mod trend;
pub mod weather;
