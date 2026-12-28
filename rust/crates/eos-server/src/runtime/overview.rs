//! What the energy management, the adaptive PV forecast and the presence forecast add to
//! `GET /v1/prediction/overview`. Reading it stores and creates nothing.

use std::collections::HashMap;

use eos_commonsettings::runtime;
use eos_config::{base::attr, config::ConfigEos};
use eos_data::{DataError, Result};
use eos_ems::EnergyManagement;
use eos_livepv::Archive;
use eos_optimization::solution::{Column, Frame, OptimizationSolution};
use eos_predictionrest::overview::{
    ADAPTIVE_PV_PROVIDER, Extras, HeatInterval, HeatPlan, PRESENCE_PROVIDER, Plan, Slots, stamp,
};
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::DateTime;

pub(super) fn extras(
    ems: &EnergyManagement,
    archive: &Archive,
    config: &ConfigEos,
    now: &DateTime,
) -> Extras {
    let selected = |section: &str, provider: &str| {
        config
            .section(section)
            .and_then(|section| attr(section, "provider"))
            .and_then(Value::as_str_like)
            == Some(provider)
    };
    // A part that cannot be read is left out of the answer; the log says why.
    fn shown<T>(config: &ConfigEos, what: &str, part: Result<Option<T>>) -> Option<T> {
        part.unwrap_or_else(|error| {
            let log = config.scoped(|| runtime::current().log.clone());
            log.log(
                "WARNING",
                &format!(
                    "Prediction overview: {what} not readable ({})",
                    error.py_str()
                ),
            );
            None
        })
    }
    let mut extras = Extras {
        plan: ems
            .optimization_solution()
            .and_then(|solution| shown(config, "the plan is", plan(ems, solution).map(Some))),
        ..Extras::default()
    };
    if selected("pvforecast", ADAPTIVE_PV_PROVIDER) {
        let status = archive.stored_status(config).and_then(|status| {
            status
                .map(|status| eos_coremodel::pyjson::loads(&status.to_string()))
                .transpose()
                .map_err(DataError::from_core)
        });
        extras.learning = shown(config, "adaptive PV status is", status);
    }
    if selected("presence", PRESENCE_PROVIDER) {
        let summary = eos_presencerest::absence_summary(config, &ems.presence, now);
        extras.absences = shown(config, "stored absences are", summary.map(Some));
    }
    extras
}

fn slots(frame: &Frame) -> Result<Slots> {
    let columns = frame.columns.iter().map(|(name, column)| {
        let values = match column {
            Column::Floats(values) => values.clone(),
            Column::Optional(values) => values.iter().map(|v| v.unwrap_or(f64::NAN)).collect(),
        };
        (name.clone(), values)
    });
    Ok(Slots {
        index: frame.index.iter().map(stamp).collect::<Result<_>>()?,
        columns: columns.collect::<HashMap<_, _>>(),
    })
}

fn plan(ems: &EnergyManagement, solution: &OptimizationSolution) -> Result<Plan> {
    let warnings = ems
        .ohmrakel42_solution()
        .and_then(|solution| attr(solution, "warnings"));
    let text = |value: &Value, name: &str| attr(value, name).map(Value::str).unwrap_or_default();
    Ok(Plan {
        generated_at: stamp(&solution.generated_at)?,
        total_costs: solution.total_costs_amt,
        solution: slots(&solution.solution)?,
        prediction: slots(&solution.prediction)?,
        warnings: items(warnings)
            .iter()
            .map(|warning| (text(warning, "code"), text(warning, "message")))
            .collect(),
        heat: ems
            .thermal_plans()
            .iter()
            .map(|plan| {
                Ok(HeatPlan {
                    zone_id: text(plan, "zone_id"),
                    plan_id: text(plan, "plan_id"),
                    intervals: items(attr(plan, "intervals"))
                        .iter()
                        .map(interval)
                        .collect::<Result<_>>()?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

fn items(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::List(items) | Value::Tuple(items)) => items,
        _ => &[],
    }
}

fn interval(value: &Value) -> Result<HeatInterval> {
    let number = |name| match attr(value, name) {
        Some(Value::Float(number)) => Some(*number),
        Some(Value::Int(number)) => number.to_f64(),
        _ => None,
    };
    let missing = || DataError::value("incomplete heat plan");
    Ok(HeatInterval {
        start: attr(value, "start_datetime")
            .and_then(as_datetime)
            .map(stamp)
            .ok_or_else(missing)??,
        target_c: number("target_temperature_c").ok_or_else(missing)?,
        defrost_probability: number("defrost_probability"),
        defrost_extra_w: number("defrost_extra_electric_w"),
    })
}
