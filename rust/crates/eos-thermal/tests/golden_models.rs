//! Replays the golden cases of `parity/targets/thermalmodels.py`: validation, errors,
//! dumps and field descriptions of the thermal models, the sample quality, the absence
//! models, the presence models, the tracking models and the thermal settings.

mod common;
// `describe` of `parity/targets/pydanticmodels.py`, as eos-pydantic replays it.
#[path = "../../eos-pydantic/tests/common/describe.rs"]
mod describe;

use std::sync::{Arc, OnceLock};

use common::{Registry, encode};
use eos_parity::{Case, Error, Report};
use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass};
use eos_thermal::{quality, thermaldistribution as td, thermalmodels as tm};

/// `DistributionField` of the target: the discriminated union as a field.
fn distribution_field() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("DistributionField")
            .config(Config {
                extra: Extra::Forbid,
                allow_inf_nan: false,
                frozen: true,
                ..Config::default()
            })
            .field(
                "distribution",
                td::thermal_distribution_settings(),
                Field::required().discriminator("kind"),
            )
            .build()
    })
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            tm::thermal_model(),
            tm::thermal_rc2_parameters(),
            tm::thermal_building_rc2_parameters(),
            tm::thermal_observation(),
            tm::thermal_state(),
            tm::thermal_comfort_band(),
            tm::temperature_interval(),
            tm::thermal_plan(),
            quality::sample_quality(),
            quality::measurement_sample(),
            td::distribution_temperature_bounds_model(),
            td::direct_distribution_settings(),
            td::air_fan_level(),
            td::air_distribution_settings(),
            td::water_buffer_settings(),
            td::water_distribution_settings(),
            distribution_field(),
            td::distribution_step_result(),
            eos_thermal::thermallearning::thermal_fit_result(),
            eos_thermal::thermaldistributionlearning::thermal_emitter_estimate(),
            eos_thermal::thermalabsences::absence_input(),
            eos_thermal::thermalabsences::absence_record(),
            eos_thermal::presence::presence_absence(),
            eos_thermal::presence::presence_correction(),
            eos_thermal::presence::presence_estimate(),
            eos_thermal::thermaltracking::thermal_tracking_settings(),
            eos_thermal::thermaltracking::thermal_tracking_operator(),
            eos_thermal::thermaltracking::thermal_tracking_presence(),
            eos_thermal::thermaltracking::thermal_tracking_source(),
            eos_thermal::thermaltracking::thermal_tracking_request(),
            eos_thermal::thermaltracking::thermal_tracking_proposal(),
            eos_thermal::thermalsettings::thermal_distribution_measurement_bindings(),
            eos_thermal::thermalsettings::thermal_distribution_observer_settings(),
            eos_thermal::thermalsettings::thermal_zone_settings(),
            eos_thermal::thermalsettings::thermal_common_settings(),
        ]);
        registry
    })
}

#[test]
fn validation_of_thermal_models() -> Result<(), Error> {
    common::replay_validate("thermalmodels/validate", registry())
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalmodels/describe")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        report.add(call.compare_result(describe::description(class)));
    }
    report.finish();
    Ok(())
}
