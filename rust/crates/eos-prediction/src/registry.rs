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

/// The registered provider of an id of a request, e.g. to name it in the log.
pub fn provider_name(id: &str) -> Option<&'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, ids)| ids.iter().copied())
        .find(|name| *name == id)
}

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
    if uses_price_history(id) {
        24 * 35
    } else if id == "FeedInTariffDvhubOnline" {
        48
    } else {
        0
    }
}

/// Whether this provider can extrapolate prices from market history.
pub fn uses_price_history(id: &str) -> bool {
    matches!(
        id,
        "ElecPriceAkkudoktor"
            | "ElecPriceEnergyCharts"
            | "ElecPriceSMARD"
            | "ElecPriceResidualLoad"
            | "ElecPriceTibber"
            | "FeedInTariffAkkudoktor"
            | "FeedInTariffEnergyCharts"
            | "FeedInTariffSMARD"
            | "FeedInTariffTibber"
    )
}

pub(crate) fn selected<'a>(config: &'a ConfigEos, section: &str) -> Option<&'a str> {
    attr(config.section(section)?, "provider")?.as_str_like()
}

pub(crate) fn presence_class(config: &ConfigEos) -> RecordClass {
    let value = config.section("presence").unwrap_or(&Value::None);
    // The presence updater validates forecast limits. Other providers only
    // need the keys of the already validated configuration.
    let keys = if let Some(Value::Dict(zones)) = attr(value, "zones") {
        zones
            .iter()
            .filter_map(|(id, _)| id.as_str_like())
            .flat_map(PresenceSettings::keys_for_zone)
            .collect()
    } else {
        Vec::new()
    };
    RecordClass::new("PresenceDataRecord", Some(keys), &[], |b| {
        b.module("akkudoktoreos.prediction.presence")
    })
}

pub(crate) fn class(config: &ConfigEos, section: &str, id: &str) -> Result<RecordClass> {
    Ok(match section {
        "weather" => eos_weather::weatherabc::native_record_class(),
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
        "presence" => presence_class(config),
        _ => {
            return Err(DataError::value(format!(
                "Unknown prediction section '{section}'"
            )));
        }
    })
}
