//! Forecast providers of `prediction/prediction.py` and `prediction/predictionabc.py`.
//! The caller owns the registry and passes its current services to each update.

mod fixed;
mod import;
mod prediction;
mod predictionabc;
mod registry;

pub use fixed::fixed_schedule;
pub use import::supports_import;
pub use prediction::{Inputs, Prediction, Update};
pub use predictionabc::{Window, cache_request, request_config_context};
pub use registry::{ProviderIds, historic_hours_min, prediction_provider_ids};
pub use registry::{provider_name, uses_price_history};
