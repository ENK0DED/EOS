//! `akkudoktoreos/prediction/load.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;

use crate::base::{CommonTexts, common_settings_head, common_settings_tail, nested_field};
use crate::seams::{PredictionProviderIds, ProviderKind};

/// The classes of the nested settings of [`load_common_settings`].
pub struct Nested<'a> {
    /// `LoadAkkudoktorCommonSettings`.
    pub loadakkudoktor: &'a Arc<ModelClass>,
    /// `LoadImportCommonSettings`.
    pub loadimport: &'a Arc<ModelClass>,
    /// `LoadVrmCommonSettings`.
    pub vrm: &'a Arc<ModelClass>,
}

/// `load.py:LoadCommonSettings`, with `load_providers()`
/// (`prediction_provider_ids(LoadProvider)`) from `provider_ids`.
#[must_use]
pub fn load_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    nested: &Nested<'_>,
) -> Arc<ModelClass> {
    let texts = CommonTexts {
        name: "LoadCommonSettings",
        module: "akkudoktoreos.prediction.load",
        doc: "Load Prediction Configuration.",
        provider: (
            "Load provider id of provider to be used.",
            &["LoadAkkudoktor"],
        ),
        providers_doc: "Available load provider ids.",
        what: "load",
    };
    let mut builder = common_settings_head(&texts);
    for (name, class, description) in [
        (
            "loadakkudoktor",
            nested.loadakkudoktor,
            "LoadAkkudoktor provider settings.",
        ),
        (
            "loadimport",
            nested.loadimport,
            "LoadImport provider settings.",
        ),
        (
            "vrm",
            nested.vrm,
            "Victron Remote Management (VRM) provider settings.",
        ),
    ] {
        builder = nested_field(builder, name, class, description);
    }
    common_settings_tail(builder, &texts, provider_ids, ProviderKind::Load)
}
