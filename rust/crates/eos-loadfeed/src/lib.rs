//! Load forecasts (prediction/load.py and loadabc.py). Settings and the provider
//! registry are supplied by eos-providersettings.
pub mod interpolator;
pub mod legacyload;
pub mod loadakkudoktor;
pub mod loadvrm;
pub mod support;

use eos_data::record::RecordClass;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{ModelInstance, Value};

/// LoadDataRecord power key.
pub const POWER: &str = "loadforecast_power_w";
/// LoadProvider.enabled.
pub fn enabled(settings: &ModelInstance, id: &str) -> bool {
    settings.get("provider").and_then(Value::as_str_like) == Some(id)
}
/// LoadDataRecord or its load-profile subclass.
pub fn record_class(profile: bool) -> RecordClass {
    RecordClass::new(
        if profile {
            "LoadAkkudoktorDataRecord"
        } else {
            "LoadDataRecord"
        },
        None,
        &[],
        |mut b| {
            b = b.module(if profile {
                "akkudoktoreos.prediction.loadakkudoktor"
            } else {
                "akkudoktoreos.prediction.loadabc"
            });
            for (key, description) in [
                (POWER, "Predicted load mean value (W)."),
                (loadakkudoktor::MEAN, "Predicted load mean value (W)."),
                (
                    loadakkudoktor::STD,
                    "Predicted load standard deviation (W).",
                ),
            ] {
                b = b.field(
                    key,
                    Type::optional(Type::Float),
                    Field::default(Value::None).description(description),
                );
                if !profile {
                    break;
                }
            }
            b
        },
    )
}
