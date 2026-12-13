//! `prediction/elecprice.py`: use the settings model and provider registry of EOS.
pub use eos_providersettings::prediction::elecprice::{Nested, elec_price_common_settings};
use eos_providersettings::seams::{PredictionProviderIds, ProviderKind};

/// `elecprice_provider_ids()`, including the providers supplied by other crates.
pub fn elecprice_provider_ids(registry: &dyn PredictionProviderIds) -> Vec<String> {
    registry.prediction_provider_ids(ProviderKind::ElecPrice)
}
