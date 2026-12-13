//! Request models and wire aliases from `server/rest/optimizecompatmodels.py`.

use eos_coremodel::pydantic::{pydantic_base_config, pydantic_base_model};
use eos_devsettings::common::{before, field, model_after, value_error};
use eos_pydantic::schema::{Config, Extra, Field, Meta, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::{objects::from_datetime, pendulum_datetime, value::to_input};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use std::sync::{Arc, OnceLock};

pub(crate) const FORECASTS: [(&str, &str); 5] = [
    ("pv_forecast_wh", "pv_prognose_wh"),
    ("electricity_price_per_wh", "strompreis_euro_pro_wh"),
    ("feed_in_tariff_per_wh", "einspeiseverguetung_euro_pro_wh"),
    ("price_per_wh_battery", "preis_euro_pro_wh_akku"),
    ("total_load", "gesamtlast"),
];
pub(crate) const DEVICES: [(&str, &str); 2] = [("pv_battery", "pv_akku"), ("ev", "eauto")];
pub(crate) const CONTROLS: [(&str, &str); 2] = [
    ("ev_charge_hours_float", "eautocharge_hours_float"),
    ("ev_obj", "eauto_obj"),
];
pub(crate) const RESULTS: [(&str, &str); 14] = [
    ("load_wh_per_hour", "Last_Wh_pro_Stunde"),
    ("ev_soc_per_hour", "EAuto_SoC_pro_Stunde"),
    ("revenue_per_hour", "Einnahmen_Euro_pro_Stunde"),
    ("total_losses", "Gesamt_Verluste"),
    ("total_balance", "Gesamtbilanz_Euro"),
    ("total_revenue", "Gesamteinnahmen_Euro"),
    ("total_costs", "Gesamtkosten_Euro"),
    ("home_appliance_wh_per_hour", "Home_appliance_wh_per_hour"),
    ("costs_per_hour", "Kosten_Euro_pro_Stunde"),
    ("grid_consumption_wh_per_hour", "Netzbezug_Wh_pro_Stunde"),
    ("grid_feed_in_wh_per_hour", "Netzeinspeisung_Wh_pro_Stunde"),
    ("losses_per_hour", "Verluste_Pro_Stunde"),
    ("battery_soc_per_hour", "akku_soc_pro_stunde"),
    ("electricity_price", "Electricity_price"),
];

pub(crate) fn aliases(dict: &mut Dict, names: &[(&str, &str)]) {
    for &(name, alias) in names {
        if let Some(value) = dict.get_str(name) {
            dict.insert(alias.into(), value.clone())
        }
    }
}

fn model(name: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .module("akkudoktoreos.server.rest.optimizecompatmodels")
        .config(Config {
            extra: if name == "HourlyForecast" {
                Extra::Ignore
            } else {
                Extra::Forbid
            },
            populate_by_name: matches!(name, "HourlyForecast" | "HourlyOptimizationRequest"),
            ..pydantic_base_config()
        })
}
fn null() -> Field {
    Field::default(Value::None)
}
fn device(name: &str) -> ModelBuilder {
    model(name)
        .field("device_id", Type::Str, Field::required())
        .field("hours", Type::optional(Type::Int), null().gt(0))
}
fn storage(vehicle: bool) -> Arc<ModelClass> {
    let mut m = device(if vehicle {
        "HourlyVehicle"
    } else {
        "HourlyBattery"
    })
    .field("capacity_wh", Type::Int, Field::required().gt(0))
    .field(
        "charging_efficiency",
        Type::Float,
        Field::default(0.88).gt(0).le(1),
    )
    .field(
        "discharging_efficiency",
        Type::Float,
        Field::default(if vehicle { 1.0 } else { 0.88 }).gt(0).le(1),
    )
    .field(
        "max_charge_power_w",
        Type::optional(Type::Float),
        Field::default(5000).ge(0),
    );
    for (name, default) in [
        ("initial_soc_percentage", 0),
        ("min_soc_percentage", 0),
        ("max_soc_percentage", 100),
    ] {
        m = m.field(name, Type::Int, Field::default(default).ge(0).le(100));
    }
    m.field(
        "charge_rates",
        Type::optional(Type::list(Type::Float)),
        null(),
    )
    .field(
        "max_discharge_power_w",
        Type::optional(Type::Float),
        null().ge(0),
    )
    .build()
}
fn inverter() -> Arc<ModelClass> {
    device("HourlyInverter")
        .field("max_power_wh", Type::Float, Field::required().gt(0))
        .field("battery_id", Type::optional(Type::Str), null())
        .field(
            "ac_to_dc_efficiency",
            Type::Float,
            Field::default(1.0).ge(0).le(1),
        )
        .field(
            "dc_to_ac_efficiency",
            Type::Float,
            Field::default(1.0).gt(0).le(1),
        )
        .field(
            "max_ac_charge_power_w",
            Type::optional(Type::Float),
            null().ge(0),
        )
        .build()
}
fn appliance() -> Arc<ModelClass> {
    device("HourlyAppliance")
        .field("consumption_wh", Type::Int, Field::required().gt(0))
        .field("duration_h", Type::Int, Field::required().gt(0))
        .field(
            "time_windows",
            Type::optional(Type::Model(
                eos_timewindow_model::models().time_window_sequence.clone(),
            )),
            null(),
        )
        .build()
}
fn temperatures() -> Type {
    Type::optional(Type::list(Type::optional(Type::Float)))
}
fn forecasts(hourly: bool) -> Arc<ModelClass> {
    let mut m = model(if hourly {
        "HourlyForecast"
    } else {
        "RuntimeForecasts"
    });
    for (key, alias) in FORECASTS {
        let list = Type::list(Type::Float);
        if hourly {
            let ty = match key {
                "feed_in_tariff_per_wh" => Type::Union(vec![list, Type::Float]),
                "price_per_wh_battery" => Type::Float,
                _ => list,
            };
            m = m.field(key, ty, Field::required().validation_alias(&[key, alias]));
        } else if key != "price_per_wh_battery" {
            m = m.field(
                key,
                Type::optional(list),
                null().validation_alias(&[key, alias]),
            );
        }
    }
    if !hourly {
        return m
            .field("temperature_forecast", temperatures(), null())
            .build();
    }
    m.model_validator(
        "validate_list_length",
        model_after(|m| {
            let mut lengths = FORECASTS
                .iter()
                .filter_map(|(name, _)| match field(m, name) {
                    Value::List(items) => Some(items.len()),
                    _ => None,
                });
            if let Some(n) = lengths.next()
                && lengths.any(|other| other != n)
            {
                return Err(value_error("Input lists have different lengths"));
            }
            Ok(())
        }),
    )
    .build()
}

/// Body schema of POST /optimize. The three nullable device keys are required.
pub fn hourly_request() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        model("HourlyOptimizationRequest")
            .field("ems", Type::Model(forecasts(true)), Field::required())
            .field(
                "pv_battery",
                Type::optional(Type::Model(storage(false))),
                Field::required().validation_alias(&["pv_battery", "pv_akku"]),
            )
            .field(
                "inverter",
                Type::optional(Type::Model(inverter())),
                Field::required(),
            )
            .field(
                "ev",
                Type::optional(Type::Model(storage(true))),
                Field::required().validation_alias(&["ev", "eauto"]),
            )
            .field(
                "dishwasher",
                Type::optional(Type::Model(appliance())),
                null(),
            )
            .field("temperature_forecast", temperatures(), null())
            .field(
                "start_solution",
                Type::optional(Type::list(Type::Float)),
                null(),
            )
            .build()
    })
}

/// Body schema of POST /v1/optimize. Historical genomes are validated but never planned.
pub fn configured_request() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let empty = || Field::factory("dict", || Value::Dict(Dict::new()));
        let soc = Type::annotated(Type::Float, vec![Meta::Ge(0.into()), Meta::Le(100.into())]);
        model("ConfigOptimizationRequest")
            .field("soc", Type::dict(Type::Str, soc), empty())
            .field(
                "forecasts",
                Type::Model(forecasts(false)),
                empty().validate_default(true),
            )
            .field(
                "start_solution",
                Type::optional(Type::list(Type::Float)),
                null(),
            )
            .field(
                "start_solution_datetime",
                Type::optional(pendulum_datetime()),
                null(),
            )
            .field_validator(
                &["start_solution_datetime"],
                "parse_start_solution_datetime",
                before(|v| {
                    if matches!(v, Value::None) {
                        return Ok(Value::None);
                    }
                    let input = to_input(v).ok_or_else(|| value_error("Invalid datetime"))?;
                    match to_datetime(&input, &Input::None, &Input::None, false, false)
                        .map_err(|e| value_error(e.to_string()))?
                    {
                        Formatted::Value(dt) => Ok(from_datetime(dt)),
                        Formatted::Text(_) => Err(value_error("Invalid datetime")),
                    }
                }),
            )
            .build()
    })
}
