//! `akkudoktoreos/prediction/elecprice.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{CommonTexts, common_settings_head, common_settings_tail, nested_field};
use crate::seams::{PredictionProviderIds, ProviderKind};

/// The classes of the nested settings of [`elec_price_common_settings`].
pub struct Nested<'a> {
    /// `ElecPriceAkkudoktorCommonSettings`.
    pub akkudoktor: &'a Arc<ModelClass>,
    /// `ElecPriceFixedCommonSettings`.
    pub elecpricefixed: &'a Arc<ModelClass>,
    /// `ElecPriceImportCommonSettings`.
    pub elecpriceimport: &'a Arc<ModelClass>,
    /// `ElecPriceEnergyChartsCommonSettings`.
    pub energycharts: &'a Arc<ModelClass>,
    /// `ElecPriceSMARDCommonSettings`.
    pub smard: &'a Arc<ModelClass>,
    /// `ElecPriceTibberCommonSettings`.
    pub tibber: &'a Arc<ModelClass>,
}

/// `elecprice.py:ElecPriceCommonSettings`, with `elecprice_provider_ids()`
/// (`prediction_provider_ids(ElecPriceProvider)`) from `provider_ids`.
#[must_use]
pub fn elec_price_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    nested: &Nested<'_>,
) -> Arc<ModelClass> {
    let texts = CommonTexts {
        name: "ElecPriceCommonSettings",
        module: "akkudoktoreos.prediction.elecprice",
        doc: "Electricity Price Prediction Configuration.",
        provider: (
            "Electricity price provider id of provider to be used.",
            &["ElecPriceAkkudoktor"],
        ),
        providers_doc: "Available electricity price provider ids.",
        what: "electricity price",
    };
    let mut builder = common_settings_head(&texts);
    for (name, class, description) in [
        (
            "akkudoktor",
            nested.akkudoktor,
            "Akkudoktor electricity price provider settings.",
        ),
        (
            "elecpricefixed",
            nested.elecpricefixed,
            "Fixed electricity price provider settings.",
        ),
        (
            "elecpriceimport",
            nested.elecpriceimport,
            "Electricity price import provider settings.",
        ),
        (
            "energycharts",
            nested.energycharts,
            "Energy Charts provider settings.",
        ),
        (
            "smard",
            nested.smard,
            "SMARD electricity price provider settings.",
        ),
        (
            "tibber",
            nested.tibber,
            "Tibber electricity price provider settings.",
        ),
    ] {
        builder = nested_field(builder, name, class, description);
    }
    common_settings_tail(builder, &texts, provider_ids, ProviderKind::ElecPrice)
}
