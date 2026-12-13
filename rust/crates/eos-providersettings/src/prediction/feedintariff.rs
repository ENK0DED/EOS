//! `akkudoktoreos/prediction/feedintariff.py`: the settings model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::base::{
    CommonTexts, nested_field, providers_computed, schema_extra, settings_base_model,
    validate_provider,
};
use crate::seams::{PredictionProviderIds, ProviderKind};

/// The classes of the nested settings of [`feed_in_tariff_common_settings`]. The
/// Akkudoktor and Tibber feed-in settings are not among them: the reference declares no
/// field for them.
pub struct Nested<'a> {
    /// `FeedInTariffFixedCommonSettings`.
    pub feedintarifffixed: &'a Arc<ModelClass>,
    /// `FeedInTariffImportCommonSettings`.
    pub feedintariffimport: &'a Arc<ModelClass>,
    /// `FeedInTariffDvhubOnlineCommonSettings`.
    pub dvhubonline: &'a Arc<ModelClass>,
    /// `FeedInTariffEnergyChartsCommonSettings`.
    pub energycharts: &'a Arc<ModelClass>,
    /// `FeedInTariffSMARDCommonSettings`.
    pub smard: &'a Arc<ModelClass>,
}

/// `feedintariff.py:FeedInTariffCommonSettings`, with `feedintariff_provider_ids()`
/// (`prediction_provider_ids(FeedInTariffProvider)`) from `provider_ids`. Its first field
/// comes before `provider`.
#[must_use]
pub fn feed_in_tariff_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    nested: &Nested<'_>,
) -> Arc<ModelClass> {
    let texts = CommonTexts {
        name: "FeedInTariffCommonSettings",
        module: "akkudoktoreos.prediction.feedintariff",
        doc: "Feed In Tariff Prediction Configuration.",
        provider: (
            "Feed in tariff provider id of provider to be used.",
            &["FeedInTariffFixed", "FeedInTarifImport"],
        ),
        providers_doc: "Available feed in tariff provider ids.",
        what: "feed in tariff",
    };
    let mut builder = settings_base_model(texts.name, texts.module, texts.doc)
        .field(
            "direct_marketing_enabled",
            Type::Bool,
            Field::default(false).description(
                "Enable export-aware OHMRAKEL42 optimization. Sale revenues remain those of the \
                 configured feed-in provider or explicit forecast; purchase prices never \
                 replace them.",
            ),
        )
        .field(
            "provider",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(schema_extra(
                texts.provider.0,
                Some(texts.provider.1.iter().map(|e| Value::from(*e)).collect()),
            )),
        );
    for (name, class, description) in [
        (
            "feedintarifffixed",
            nested.feedintarifffixed,
            "Fixed feed in tariff provider settings.",
        ),
        (
            "feedintariffimport",
            nested.feedintariffimport,
            "Feed in tarif import provider settings.",
        ),
        (
            "dvhubonline",
            nested.dvhubonline,
            "DvhubOnline feed in tariff provider settings.",
        ),
        (
            "energycharts",
            nested.energycharts,
            "EnergyCharts feed in tariff provider settings.",
        ),
        (
            "smard",
            nested.smard,
            "SMARD feed in tariff provider settings.",
        ),
    ] {
        builder = nested_field(builder, name, class, description);
    }
    providers_computed(
        builder,
        provider_ids,
        ProviderKind::FeedInTariff,
        texts.providers_doc,
    )
    .field_validator(
        &["provider"],
        "validate_provider",
        validate_provider(provider_ids, ProviderKind::FeedInTariff, texts.what),
    )
    .build()
}
