//! `akkudoktoreos/prediction/elecpriceenergycharts.py`: the bidding zones and the settings
//! model.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{EnumClass, EnumKind, Value};

use crate::base::{schema_extra, settings_base_model};

/// `elecpriceenergycharts.py:EnergyChartsBiddingZones` (a `StrEnum`).
#[must_use]
pub fn energy_charts_bidding_zones() -> Arc<EnumClass> {
    EnumClass::new(
        "EnergyChartsBiddingZones",
        EnumKind::StrEnum,
        vec![
            ("AT", Value::from("AT")),
            ("BE", Value::from("BE")),
            ("CH", Value::from("CH")),
            ("CZ", Value::from("CZ")),
            ("DE_LU", Value::from("DE-LU")),
            ("DE_AT_LU", Value::from("DE-AT-LU")),
            ("DK1", Value::from("DK1")),
            ("DK2", Value::from("DK2")),
            ("FR", Value::from("FR")),
            ("HR", Value::from("HR")),
            ("HU", Value::from("HU")),
            ("IT_North", Value::from("IT-NORTH")),
            ("NL", Value::from("NL")),
            ("NO2", Value::from("NO2")),
            ("PL", Value::from("PL")),
            ("SE4", Value::from("SE4")),
            ("SI", Value::from("SI")),
        ],
    )
}

/// The description of the `bidding_zone` fields of the price and the feed-in settings.
pub const BIDDING_ZONE_DESCRIPTION: &str = "Bidding Zone: 'AT', 'BE', 'CH', 'CZ', 'DE-LU', \
    'DE-AT-LU', 'DK1', 'DK2', 'FR', 'HR', 'HU', 'IT-NORTH', 'NL', 'NO2', 'PL', 'SE4' or 'SI'";

/// `elecpriceenergycharts.py:ElecPriceEnergyChartsCommonSettings`.
///
/// The default is the member `DE_LU`, which stays a member (defaults are not validated,
/// so `use_enum_values` does not turn it into its value); a validated input is the value.
#[must_use]
pub fn elec_price_energy_charts_common_settings(zones: &Arc<EnumClass>) -> Arc<ModelClass> {
    settings_base_model(
        "ElecPriceEnergyChartsCommonSettings",
        "akkudoktoreos.prediction.elecpriceenergycharts",
        "Common settings for Energy Charts electricity price provider.",
    )
    .field(
        "bidding_zone",
        Type::Enum(Arc::clone(zones)),
        Field::default(zones.member("DE_LU")).json_schema_extra(schema_extra(
            BIDDING_ZONE_DESCRIPTION,
            Some(vec![Value::from("AT")]),
        )),
    )
    .build()
}
