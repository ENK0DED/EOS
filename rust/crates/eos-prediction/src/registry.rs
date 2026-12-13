//! Provider classes and ordering of `prediction.py:prediction_providers`.

use eos_config::{base::attr, config::ConfigEos};
use eos_data::{DataError, Result, record::RecordClass};
use eos_providersettings::seams::{PredictionProviderIds, ProviderKind};
use eos_pydantic::value::Value;
use eos_thermal::presencehistory::PresenceSettings;

pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    (
        "weather",
        &[
            eos_weather::weatherbrightsky::PROVIDER_ID,
            eos_weather::weatherclearoutside::PROVIDER_ID,
            "WeatherImport",
            eos_weather::weatheropenmeteo::PROVIDER_ID,
        ],
    ),
    ("elecfee", &["ElecFeeFixed", "ElecFeeImport"]),
    (
        "elecprice",
        &[
            "ElecPriceAkkudoktor",
            "ElecPriceEnergyCharts",
            "ElecPriceFixed",
            "ElecPriceImport",
            "ElecPriceResidualLoad",
            "ElecPriceSMARD",
            "ElecPriceTibber",
        ],
    ),
    (
        "feedintariff",
        &[
            "FeedInTariffAkkudoktor",
            "FeedInTariffDvhubOnline",
            "FeedInTariffEnergyCharts",
            "FeedInTariffFixed",
            "FeedInTariffImport",
            "FeedInTariffSMARD",
            "FeedInTariffTibber",
        ],
    ),
    (
        "load",
        &[
            "LoadAkkudoktor",
            "LoadAkkudoktorAdjusted",
            "LoadImport",
            "LoadVrm",
        ],
    ),
    (
        "pvforecast",
        &[
            "PVForecastAkkudoktor",
            "PVForecastAdaptiveAkkudoktor",
            "PVForecastForecastSolar",
            "PVForecastHomeAssistant",
            "PVForecastImport",
            "PVForecastPVLib",
            "PVForecastPVNode",
            "PVForecastSolcast",
            "PVForecastVrm",
        ],
    ),
    ("presence", &["PresenceHistory"]),
];

/// Settings validator input, available before constructing a prediction.
pub struct ProviderIds;
impl PredictionProviderIds for ProviderIds {
    fn prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String> {
        prediction_provider_ids(kind)
    }
}

/// `prediction.py:prediction_provider_ids`, in union order within a provider kind.
pub fn prediction_provider_ids(kind: ProviderKind) -> Vec<String> {
    let name = match kind {
        ProviderKind::ElecPrice => "elecprice",
        ProviderKind::ElecFee => "elecfee",
        ProviderKind::FeedInTariff => "feedintariff",
        ProviderKind::Load => "load",
        ProviderKind::Weather => "weather",
        ProviderKind::PVForecast => "pvforecast",
    };
    GROUPS
        .iter()
        .filter(|(s, _)| *s == name)
        .flat_map(|(_, ids)| ids.iter().map(|id| (*id).into()))
        .collect()
}

/// Provider-specific minimum history, including inherited SMARD and residual-load settings.
pub fn historic_hours_min(id: &str) -> i64 {
    match id {
        "ElecPriceEnergyCharts"
        | "ElecPriceSMARD"
        | "ElecPriceResidualLoad"
        | "ElecPriceTibber"
        | "FeedInTariffAkkudoktor"
        | "FeedInTariffEnergyCharts"
        | "FeedInTariffSMARD"
        | "FeedInTariffTibber" => 24 * 35,
        "FeedInTariffDvhubOnline" => 48,
        _ => 0,
    }
}

pub(crate) fn selected<'a>(config: &'a ConfigEos, section: &str) -> Option<&'a str> {
    attr(config.section(section)?, "provider")?.as_str_like()
}

pub(crate) fn presence_class(config: &ConfigEos) -> Result<RecordClass> {
    let value = config.section("presence").unwrap_or(&Value::None);
    let keys = if matches!(attr(value,"zones"), Some(Value::Dict(z)) if !z.is_empty()) {
        let json = config
            .value_json_data(value)
            .map_err(DataError::from_model)?;
        PresenceSettings::validate(&json)
            .map_err(|e| DataError::value(e.to_string()))?
            .configured_data_keys()
    } else {
        Vec::new()
    };
    Ok(RecordClass::new(
        "PresenceDataRecord",
        Some(keys),
        &[],
        |b| b,
    ))
}

pub(crate) fn class(config: &ConfigEos, section: &str, id: &str) -> Result<RecordClass> {
    Ok(match section {
        "weather" => eos_weather::weatherabc::record_class(),
        "elecfee" => eos_tarifffeed::records::elec_fee_record(),
        "elecprice" => eos_pricefeed::elecpriceabc::record_class(),
        "feedintariff" => eos_tarifffeed::records::feed_in_tariff_record(),
        "load" => {
            eos_loadfeed::record_class(matches!(id, "LoadAkkudoktor" | "LoadAkkudoktorAdjusted"))
        }
        "pvforecast" if id == "PVForecastAdaptiveAkkudoktor" => {
            eos_pvadapt::provider::record_class()
        }
        "pvforecast" => eos_pvfeed::record_class(id == "PVForecastAkkudoktor"),
        "presence" => presence_class(config)?,
        _ => {
            return Err(DataError::value(format!(
                "Unknown prediction section '{section}'"
            )));
        }
    })
}
