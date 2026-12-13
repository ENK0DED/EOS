//! `akkudoktoreos/prediction/elecfee.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{CommonTexts, common_settings_head, common_settings_tail, nested_field};
use crate::seams::{PredictionProviderIds, ProviderKind};

/// `elecfee.py:ElecFeeCommonSettings`, with `elecfee_provider_ids()`
/// (`prediction_provider_ids(ElecFeeProvider)`) from `provider_ids`.
#[must_use]
pub fn elec_fee_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    elecfeefixed: &Arc<ModelClass>,
    elecfeeimport: &Arc<ModelClass>,
) -> Arc<ModelClass> {
    let texts = CommonTexts {
        name: "ElecFeeCommonSettings",
        module: "akkudoktoreos.prediction.elecfee",
        doc: "Electricity Price Prediction Configuration.",
        provider: (
            "Electricity fee provider id of provider to be used.",
            &["ElecFeeFixed"],
        ),
        providers_doc: "Available electricity fee provider ids.",
        what: "electricity fees",
    };
    let builder = common_settings_head(&texts);
    let builder = nested_field(
        builder,
        "elecfeefixed",
        elecfeefixed,
        "Fixed electricity fees provider settings.",
    );
    let builder = nested_field(
        builder,
        "elecfeeimport",
        elecfeeimport,
        "Electricity fees import provider settings.",
    );
    common_settings_tail(builder, &texts, provider_ids, ProviderKind::ElecFee)
}
