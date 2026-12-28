//! Replays the golden cases of `parity/targets/profileruntime.py`: curves, the battery
//! profile runtime and the inverter profile runtime.

mod common;

use common::forms::{battery_form, curve_form, floats, inverter_form, maps_form, optional};

use eos_parity::{Array, Call, Case, Error as CaseError, Map, Report, Value as Golden};
use eos_profile::Error;
use eos_profile::batteryprofile::{BatteryDocument, EfficiencyCurveDocument};
use eos_profile::batteryprofileruntime::{
    self as rt, LimitGrid, PrecomputedChargeDischargeLimitMap, PrecomputedEfficiencyCurve,
};
use eos_profile::inverterprofile as inv;
use eos_profile::profilecurve::{
    CurveInterpolation, OutOfRangeBehavior, PrecomputedCurve, reference_curve_lookup,
    validate_curve_points,
};
use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::Value;

// --------------------------------------------------------------------------------------
// Arguments
// --------------------------------------------------------------------------------------

/// A Python float or int argument as a float (`float(value)`).
fn number(value: &Golden) -> Result<f64, CaseError> {
    match value {
        #[allow(clippy::cast_precision_loss)]
        Golden::Int(int) => Ok(*int as f64),
        other => other.as_f64(),
    }
}

/// A list of Python numbers.
fn numbers(value: &Golden) -> Result<Vec<f64>, CaseError> {
    value.as_list()?.iter().map(number).collect()
}

fn arg_number(call: &Call, name: &str) -> Result<f64, CaseError> {
    number(call.arg(name)?)
}

fn arg_str<'a>(call: &'a Call, name: &str) -> Result<&'a str, CaseError> {
    call.arg(name)?.as_str()
}

fn arg_array(call: &Call, name: &str) -> Result<Vec<f64>, CaseError> {
    call.arg(name)?.to_f64s()
}

fn interpolation(call: &Call) -> Result<CurveInterpolation, CaseError> {
    let text = arg_str(call, "interpolation")?;
    Ok(CurveInterpolation::from_value(text).expect("a recorded interpolation"))
}

fn out_of_range(call: &Call) -> Result<OutOfRangeBehavior, CaseError> {
    let text = arg_str(call, "out_of_range")?;
    Ok(OutOfRangeBehavior::from_value(text).expect("a recorded behavior"))
}

/// `Model.model_validate_json(text)`.
fn validated(class: &std::sync::Arc<ModelClass>, text: &str) -> Result<Value, Error> {
    Ok(model::model_validate_json(class, text, None)?)
}

fn battery(call: &Call) -> Result<Result<BatteryDocument, Error>, CaseError> {
    let text = arg_str(call, "document")?;
    Ok(validated(
        eos_profile::batteryprofile::battery_profile_settings(),
        text,
    )
    .and_then(|document| BatteryDocument::from_value(&document)))
}

fn efficiency_curve(call: &Call) -> Result<Result<EfficiencyCurveDocument, Error>, CaseError> {
    let text = arg_str(call, "curve")?;
    Ok(
        validated(eos_profile::batteryprofile::efficiency_curve(), text)
            .and_then(|curve| EfficiencyCurveDocument::from_value(&curve)),
    )
}

fn inverter(call: &Call) -> Result<Result<Value, Error>, CaseError> {
    let text = arg_str(call, "document")?;
    Ok(validated(
        eos_profile::inverterprofile::inverter_profile_settings(),
        text,
    ))
}

// --------------------------------------------------------------------------------------
// Forms of the results (`form` of the target)
// --------------------------------------------------------------------------------------

/// `_sweep_result`: `value` (NaN for `None`) and `none`.
fn sweep_result(values: &[Option<f64>]) -> Map {
    let numbers: Vec<f64> = values.iter().map(|v| v.unwrap_or(f64::NAN)).collect();
    let none: Vec<bool> = values.iter().map(Option::is_none).collect();
    let mut map = Map::new();
    map.insert(
        "value",
        Golden::Array(Array::from_f64(&[numbers.len()], &numbers)),
    );
    map.insert(
        "none",
        Golden::Array(Array::from_bool(&[none.len()], &none)),
    );
    map
}

fn each(
    count: usize,
    lookup: impl Fn(usize) -> Result<Option<f64>, Error>,
) -> Result<Golden, Error> {
    let values: Result<Vec<Option<f64>>, Error> = (0..count).map(lookup).collect();
    Ok(Golden::Map(sweep_result(&values?)))
}

/// Replays every call of a case with `replay`.
fn replay(name: &str, replay: impl Fn(&Call) -> Result<Result<Golden, Error>, CaseError>) {
    let case = Case::load(name).expect("the case loads");
    let mut report = Report::new();
    for call in &case.calls {
        let outcome = replay(call).expect("the arguments of the case");
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
}

// --------------------------------------------------------------------------------------
// Curves
// --------------------------------------------------------------------------------------

#[test]
fn validate_curve_points_checks_order_and_lengths() {
    replay("profile/runtime/validate_curve_points", |call| {
        let x = numbers(call.arg("x")?)?;
        let y = numbers(call.arg("y")?)?;
        Ok(
            validate_curve_points(&x, &y, arg_str(call, "x_name")?, arg_str(call, "y_name")?)
                .map(|()| Golden::Null),
        )
    });
}

#[test]
fn reference_curve_lookup_each_reads_curves() {
    replay("profile/runtime/reference_curve_lookup_each", |call| {
        let x = numbers(call.arg("x")?)?;
        let y = numbers(call.arg("y")?)?;
        let (mode, behavior) = (interpolation(call)?, out_of_range(call)?);
        let queries = arg_array(call, "queries")?;
        Ok(each(queries.len(), |i| {
            reference_curve_lookup(&x, &y, mode, behavior, queries[i])
        }))
    });
}

fn curve_of(call: &Call) -> Result<Result<PrecomputedCurve, Error>, CaseError> {
    let x = numbers(call.arg("x")?)?;
    let y = numbers(call.arg("y")?)?;
    Ok(PrecomputedCurve::from_points(
        &x,
        &y,
        interpolation(call)?,
        out_of_range(call)?,
    ))
}

#[test]
fn from_points_precomputes_curves() {
    replay("profile/runtime/from_points", |call| {
        Ok(curve_of(call)?.map(|curve| curve_form(&curve)))
    });
}

#[test]
fn lookup_each_reads_precomputed_curves() {
    replay("profile/runtime/lookup_each", |call| {
        let queries = arg_array(call, "queries")?;
        Ok(curve_of(call)?.and_then(|curve| each(queries.len(), |i| curve.lookup(queries[i]))))
    });
}

#[test]
fn lookup_of_single_queries() {
    replay("profile/runtime/lookup", |call| {
        let query = arg_number(call, "query")?;
        Ok(curve_of(call)?
            .and_then(|curve| curve.lookup(query))
            .map(optional))
    });
}

#[test]
fn with_efficiency_at_scales_the_losses() {
    replay("profile/runtime/with_efficiency_at", |call| {
        let (reference, efficiency) = (
            arg_number(call, "reference")?,
            arg_number(call, "efficiency")?,
        );
        Ok(curve_of(call)?
            .and_then(|curve| curve.with_efficiency_at(reference, efficiency))
            .map(|curve| curve_form(&curve)))
    });
}

#[test]
fn curve_value_needs_a_value() {
    replay("profile/runtime/curve_value", |call| {
        let query = arg_number(call, "query")?;
        Ok(curve_of(call)?
            .and_then(|curve| inv::curve_value(&curve, query))
            .map(Golden::Float))
    });
}

// --------------------------------------------------------------------------------------
// Efficiency curves
// --------------------------------------------------------------------------------------

#[test]
fn from_curve_precomputes_efficiency_curves() {
    replay("profile/runtime/from_curve", |call| {
        Ok(efficiency_curve(call)?
            .and_then(|curve| PrecomputedEfficiencyCurve::from_curve(&curve))
            .map(|compiled| {
                Golden::map([
                    ("curve", curve_form(&compiled.0)),
                    ("c_rate", floats(compiled.c_rate())),
                    ("efficiency", floats(compiled.efficiency())),
                ])
            }))
    });
}

#[test]
fn reference_efficiency_lookup_each_reads_documents() {
    replay("profile/runtime/reference_efficiency_lookup_each", |call| {
        let c_rates = arg_array(call, "c_rates")?;
        Ok(efficiency_curve(call)?.and_then(|curve| {
            each(c_rates.len(), |i| {
                rt::reference_efficiency_lookup(&curve, c_rates[i])
            })
        }))
    });
}

#[test]
fn lookup_efficiency_each_is_the_document_method() {
    replay("profile/runtime/lookup_efficiency_each", |call| {
        let c_rates = arg_array(call, "c_rates")?;
        Ok(efficiency_curve(call)?
            .and_then(|curve| each(c_rates.len(), |i| curve.lookup(c_rates[i]))))
    });
}

// --------------------------------------------------------------------------------------
// Limit maps of documents
// --------------------------------------------------------------------------------------

#[test]
fn bracket_each_finds_segments() {
    replay("profile/runtime/bracket_each", |call| {
        let axis = numbers(call.arg("axis")?)?;
        let xs = arg_array(call, "xs")?;
        let results: Result<Vec<(usize, usize, f64)>, Error> =
            xs.iter().map(|&x| rt::bracket(&axis, x)).collect();
        Ok(results.map(|results| {
            let index = |i: usize| i64::try_from(i).expect("a small index");
            let low: Vec<i64> = results.iter().map(|r| index(r.0)).collect();
            let high: Vec<i64> = results.iter().map(|r| index(r.1)).collect();
            let fraction: Vec<f64> = results.iter().map(|r| r.2).collect();
            Golden::map([
                ("low", Golden::from(low)),
                ("high", Golden::from(high)),
                ("fraction", Golden::from(fraction)),
            ])
        }))
    });
}

fn points(call: &Call) -> Result<(Vec<f64>, Vec<f64>), CaseError> {
    Ok((arg_array(call, "temperatures")?, arg_array(call, "socs")?))
}

#[test]
fn reference_limit_lookup_each_interpolates_grids() {
    replay("profile/runtime/reference_limit_lookup_each", |call| {
        let (temperatures, socs) = points(call)?;
        let grid = arg_str(call, "grid")?.to_owned();
        Ok(battery(call)?.and_then(|document| {
            let values = if grid == "charge_limit_crate" {
                &document.charge_limit_crate
            } else {
                &document.discharge_limit_crate
            };
            each(temperatures.len(), |i| {
                rt::reference_limit_lookup(&document, values, temperatures[i], socs[i])
            })
        }))
    });
}

/// The empty axes of `reference_limit_lookup_axes` cannot come from a validation
/// (`Axes` requires two points): the axes of the validated document are replaced, as
/// the target replaces them in the instance dict.
#[test]
fn reference_limit_lookup_touches_the_axes_in_python_order() {
    replay("profile/runtime/reference_limit_lookup_axes", |call| {
        let temperature_axis = numbers(call.arg("temperature_axis")?)?;
        let soc_axis = numbers(call.arg("soc_axis")?)?;
        let temperature = arg_number(call, "temperature")?;
        let soc = arg_number(call, "soc")?;
        Ok(battery(call)?.and_then(|mut document| {
            document.temperature_deg_c = temperature_axis;
            document.soc_percent = soc_axis;
            rt::reference_limit_lookup(&document, &document.charge_limit_crate, temperature, soc)
                .map(optional)
        }))
    });
}

type PointLookup = fn(&BatteryDocument, f64, f64) -> Result<Option<f64>, Error>;

fn replay_points(name: &str, lookup: PointLookup) {
    replay(name, |call| {
        let (temperatures, socs) = points(call)?;
        Ok(battery(call)?.and_then(|document| {
            each(temperatures.len(), |i| {
                lookup(&document, temperatures[i], socs[i])
            })
        }))
    });
}

#[test]
fn reference_max_crates_apply_the_cutoffs() {
    replay_points(
        "profile/runtime/reference_max_charge_crate_each",
        rt::reference_max_charge_crate,
    );
    replay_points(
        "profile/runtime/reference_max_discharge_crate_each",
        rt::reference_max_discharge_crate,
    );
}

#[test]
fn max_crate_delegates_of_the_document() {
    replay_points(
        "profile/runtime/max_charge_crate_document_each",
        BatteryDocument::max_charge_crate,
    );
    replay_points(
        "profile/runtime/max_discharge_crate_document_each",
        BatteryDocument::max_discharge_crate,
    );
}

// --------------------------------------------------------------------------------------
// Compilation
// --------------------------------------------------------------------------------------

fn steps(call: &Call) -> Result<(f64, f64), CaseError> {
    Ok((arg_number(call, "t_step")?, arg_number(call, "s_step")?))
}

#[test]
fn precompute_limit_maps_resamples_grids() {
    for name in [
        "profile/runtime/precompute_limit_maps",
        "profile/runtime/precompute_charge_discharge_limit_map",
    ] {
        replay(name, |call| {
            let (t_step, s_step) = steps(call)?;
            let apply = call.arg("apply_cutoffs")?.as_bool()?;
            Ok(battery(call)?
                .and_then(|document| {
                    document.precompute_charge_discharge_limit_map(t_step, s_step, apply)
                })
                .map(maps_form))
        });
    }
}

#[test]
fn compile_battery_profile_and_its_delegates() {
    replay("profile/runtime/compile_battery_profile", |call| {
        let (t_step, s_step) = steps(call)?;
        Ok(battery(call)?
            .and_then(|document| rt::compile_battery_profile(&document, t_step, s_step))
            .map(|profile| battery_form(&profile)))
    });
    replay("profile/runtime/to_limits", |call| {
        let (t_step, s_step) = steps(call)?;
        Ok(battery(call)?
            .and_then(|document| document.to_limits(t_step, s_step))
            .map(|profile| battery_form(&profile)))
    });
    replay("profile/runtime/compile_profile_battery", |call| {
        let (mut t_step, mut s_step, mut unknown) = (1.0, 1.0, Vec::new());
        for (name, value) in call.arg("options")?.as_map()? {
            match name.as_str() {
                "t_step" => t_step = number(value)?,
                "s_step" => s_step = number(value)?,
                _ => unknown.push(name.clone()),
            }
        }
        Ok(battery(call)?
            .and_then(|document| document.compile_profile(t_step, s_step, &unknown))
            .map(|profile| battery_form(&profile)))
    });
}

#[test]
fn compile_inverter_profile_and_its_curves() {
    replay("profile/runtime/compile_inverter_profile", |call| {
        Ok(inverter(call)?
            .and_then(|document| inv::compile_inverter_profile(&document))
            .map(|profile| inverter_form(&profile)))
    });
    replay("profile/runtime/compile_profile_inverter", |call| {
        let names: Vec<String> = call.arg("options")?.as_map()?.keys().cloned().collect();
        Ok(inverter(call)?
            .and_then(|document| inv::compile_profile(&document, &names))
            .map(|profile| inverter_form(&profile)))
    });
    replay("profile/runtime/to_curve", |call| {
        let model = arg_str(call, "model")?;
        let text = arg_str(call, "curve")?;
        Ok(if model == "InverterEfficiencyCurve" {
            validated(inv::inverter_efficiency_curve(), text)
                .and_then(|curve| inv::efficiency_to_curve(&curve))
        } else {
            validated(inv::power_derating_curve(), text)
                .and_then(|curve| inv::derating_to_curve(&curve))
        }
        .map(|curve| curve_form(&curve)))
    });
}

// --------------------------------------------------------------------------------------
// Maps built from their fields and the compiled profiles
// --------------------------------------------------------------------------------------

fn limit_map(call: &Call) -> Result<PrecomputedChargeDischargeLimitMap, CaseError> {
    let fields = call.arg("map_fields")?;
    let field = |name: &str| fields.get(name);
    let grid = field("grid")?.as_array()?;
    Ok(PrecomputedChargeDischargeLimitMap {
        // `grid[:3, :4]` of a larger grid is a strided view; the lookups only index it,
        // so its layout does not change a result. The read-only mark is the recorded one.
        grid: LimitGrid::new(grid.in_c_order().to_ndarray_f64()?, grid.is_read_only()),
        t_min: number(field("t_min")?)?,
        t_step: number(field("t_step")?)?,
        s_min: number(field("s_min")?)?,
        s_step: number(field("s_step")?)?,
        n_temp: field("n_temp")?.as_i64()?,
        n_soc: field("n_soc")?.as_i64()?,
        fill: field("fill")?.as_optional_f64()?,
        allowed_min_deg_c: field("allowed_min_degC")?.as_optional_f64()?,
        allowed_max_deg_c: field("allowed_max_degC")?.as_optional_f64()?,
        clamp: field("clamp")?.as_bool()?,
        points: match field("points")? {
            Golden::Null => None,
            items => Some(
                items
                    .as_list()?
                    .iter()
                    .map(|item| {
                        let item = item.as_list()?;
                        let key = numbers(&item[0])?;
                        Ok(((key[0], key[1]), number(&item[1])?))
                    })
                    .collect::<Result<_, CaseError>>()?,
            ),
        },
    })
}

#[test]
fn assignments_to_grids() {
    replay("profile/runtime/lookup_limit_grid_write", |call| {
        let mut map = limit_map(call)?;
        let (row, column) = (call.arg("row")?.as_i64()?, call.arg("column")?.as_i64()?);
        let value = arg_number(call, "value")?;
        let (t, s) = (arg_number(call, "temperature")?, arg_number(call, "soc")?);
        Ok(map
            .grid
            .set(row, column, value)
            .and_then(|()| map.lookup(t, s))
            .map(optional))
    });
    replay("profile/runtime/precompute_limit_maps_grid_write", |call| {
        let (row, column) = (call.arg("row")?.as_i64()?, call.arg("column")?.as_i64()?);
        let value = arg_number(call, "value")?;
        Ok(battery(call)?.and_then(|document| {
            let (mut charge, _) = rt::precompute_limit_maps(&document, 1.0, 1.0, true)?;
            charge.grid.set(row, column, value)?;
            Ok(common::forms::map_form(&charge))
        }))
    });
}

#[test]
fn lookup_limit_of_maps_from_fields() {
    replay("profile/runtime/lookup_limit", |call| {
        let map = limit_map(call)?;
        let (t, s) = (arg_number(call, "temperature")?, arg_number(call, "soc")?);
        Ok(map.lookup(t, s).map(optional))
    });
    replay("profile/runtime/lookup_limit_each", |call| {
        let map = limit_map(call)?;
        let (temperatures, socs) = points(call)?;
        Ok(each(temperatures.len(), |i| {
            map.lookup(temperatures[i], socs[i])
        }))
    });
}

#[test]
fn lookup_many_of_maps_from_fields() {
    replay("profile/runtime/lookup_many", |call| {
        let map = limit_map(call)?;
        let (temperatures, socs) = points(call)?;
        Ok(map.lookup_many(&temperatures, &socs).map(Golden::from))
    });
}

#[test]
fn battery_profile_lookups() {
    replay("profile/runtime/battery_profile_each", |call| {
        let (t_step, s_step) = steps(call)?;
        let (temperatures, socs) = points(call)?;
        let c_rates = arg_array(call, "c_rates")?;
        Ok(battery(call)?
            .and_then(|document| document.to_limits(t_step, s_step))
            .and_then(|profile| {
                let parts: [(&str, Vec<Option<f64>>); 4] = [
                    (
                        "max_charge_crate",
                        (0..temperatures.len())
                            .map(|i| profile.max_charge_crate(temperatures[i], socs[i]))
                            .collect::<Result<_, _>>()?,
                    ),
                    (
                        "max_discharge_crate",
                        (0..temperatures.len())
                            .map(|i| profile.max_discharge_crate(temperatures[i], socs[i]))
                            .collect::<Result<_, _>>()?,
                    ),
                    (
                        "charge_efficiency_at",
                        c_rates
                            .iter()
                            .map(|&c| profile.charge_efficiency_at(c))
                            .collect::<Result<_, _>>()?,
                    ),
                    (
                        "discharge_efficiency_at",
                        c_rates
                            .iter()
                            .map(|&c| profile.discharge_efficiency_at(c))
                            .collect::<Result<_, _>>()?,
                    ),
                ];
                let mut result = Map::new();
                for (name, values) in parts {
                    for (key, array) in sweep_result(&values).iter() {
                        result.insert(format!("{name}_{key}"), array.clone());
                    }
                }
                Ok(Golden::Map(result))
            }))
    });
}

#[test]
fn inverter_profile_lookups() {
    replay("profile/runtime/inverter_profile_each", |call| {
        let fractions = arg_array(call, "load_fractions")?;
        let temperatures = arg_array(call, "temperatures")?;
        Ok(inverter(call)?
            .and_then(|document| inv::compile_inverter_profile(&document))
            .and_then(|profile| {
                let dc: Vec<f64> = fractions
                    .iter()
                    .map(|&f| profile.dc_to_ac_efficiency_at(f))
                    .collect::<Result<_, _>>()?;
                let ac: Vec<f64> = fractions
                    .iter()
                    .map(|&f| profile.ac_to_dc_efficiency_at(f))
                    .collect::<Result<_, _>>()?;
                let power: Vec<f64> = temperatures
                    .iter()
                    .map(|&t| profile.power_fraction_at(t))
                    .collect::<Result<_, _>>()?;
                Ok(Golden::map([
                    ("dc_to_ac_efficiency_at", Golden::from(dc)),
                    ("ac_to_dc_efficiency_at", Golden::from(ac)),
                    ("power_fraction_at", Golden::from(power)),
                ]))
            }))
    });
}
