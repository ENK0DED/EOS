//! Replays the golden cases of `terminalvalue.py`.

mod support;

use eos_objective::terminalvalue::{
    ContinuationArgs, ValueCurve, build_continuation_curve, combine_batteries, highest_soc_wh,
    interpolate, trailing_window,
};
use eos_parity::{Alias, Error, Value};
use support::{
    common, compare_outcome, curve_value, inverter_value, number, replay, storage_value,
};

#[test]
fn interpolate_matches_python() -> Result<(), Error> {
    replay("objective/terminalvalue/interpolate", |call, report| {
        let actual = interpolate(
            &call.arg("xp")?.to_f64s()?,
            &call.arg("fp")?.to_f64s()?,
            number(call.arg("x")?)?,
            call.arg("clamp_at_zero")?.as_bool()?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn interpolate_matches_python_over_random_values() -> Result<(), Error> {
    replay(
        "objective/terminalvalue/interpolate_each",
        |call, report| {
            let xp = call.arg("xp")?.to_f64s()?;
            let fp = call.arg("fp")?.to_f64s()?;
            let clamp = call.arg("clamp_at_zero")?.as_bool()?;
            let x = call.arg("x")?.to_f64s()?;
            assert_eq!(x.len(), call.sweep_count()?, "{}", call.place());
            let actual: Vec<f64> = common::each(x.iter().map(|&x| {
                interpolate(&xp, &fp, x, clamp).map_err(|error| match error {
                    eos_objective::Error::Model(error) => error,
                    other => panic!("{other}"),
                })
            }));
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}

#[test]
fn value_curve_value_matches_python() -> Result<(), Error> {
    replay("objective/terminalvalue/value", |call, report| {
        let curve = ValueCurve {
            energy_wh: call.arg("energy_wh")?.to_f64s()?,
            value_eur: call.arg("value_eur")?.to_f64s()?,
            clamp_at_zero: call.arg("clamp_at_zero")?.as_bool()?,
            ..ValueCurve::default()
        };
        report.add(compare_outcome(call, curve.value(number(call.arg("x")?)?)));
        Ok(())
    })
}

#[test]
fn trailing_window_matches_python() -> Result<(), Error> {
    replay("objective/terminalvalue/trailing_window", |call, report| {
        let values = common::optional_floats(call.arg("values")?).or_else(|_| {
            let value = call.arg("values")?;
            if value.is_null() {
                Ok(None)
            } else {
                value.to_f64s().map(Some)
            }
        })?;
        let actual = trailing_window(
            values.as_deref(),
            call.arg("end_slot")?.as_i64()?,
            call.arg("window_slots")?.as_i64()?,
        );
        // The result of the reference is a view of `values` where it has elements; the port
        // returns a copy of the same elements, which no caller tells apart (none writes to
        // the window or to the values).
        for alias in &call.aliases().after {
            let Alias::Overlap { members } = alias else {
                panic!("{}: a window is a view, not the same object", call.place());
            };
            let [values_member, result] = members.as_slice() else {
                panic!("{}: one view of the values", call.place());
            };
            assert_eq!(
                values_member.path.argument(),
                Some("values"),
                "{}",
                call.place()
            );
            assert!(result.path.is_result(), "{}", call.place());
            let start = (result.offset - values_member.offset) / 8;
            let values = values.as_ref().expect("a view of the values");
            let bits = |values: &[f64]| {
                values
                    .iter()
                    .map(|value| value.to_bits())
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                bits(&actual),
                bits(&values[start..start + actual.len()]),
                "{}: the window is the elements of the view",
                call.place()
            );
        }
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn build_continuation_curve_matches_python() -> Result<(), Error> {
    replay(
        "objective/terminalvalue/build_continuation_curve",
        |call, report| {
            let floats = |name: &str| call.arg(name)?.to_f64s();
            let prices = floats("prices_per_wh")?;
            let load = floats("load_wh")?;
            let pv = floats("pv_wh")?;
            let tariffs = floats("feed_in_per_wh")?;
            let args = ContinuationArgs {
                lcos_per_kwh: number(call.arg("lcos_per_kwh")?)?,
                dc_to_ac_efficiency: number(call.arg("dc_to_ac_efficiency")?)?,
                grid_export_allowed: call.arg("grid_export_allowed")?.as_bool()?,
                max_export_wh_per_slot: call.arg("max_export_wh_per_slot")?.as_optional_f64()?,
                ..ContinuationArgs::new(
                    &prices,
                    &load,
                    &pv,
                    &tariffs,
                    number(call.arg("max_energy_wh")?)?,
                )
            };
            report.add(call.compare_result(curve_value(&build_continuation_curve(&args))));
            Ok(())
        },
    )
}

#[test]
fn combine_batteries_matches_python() -> Result<(), Error> {
    replay(
        "objective/terminalvalue/combine_batteries",
        |call, report| {
            let batteries = common::storages(call.arg("batteries")?)?;
            let inverters = call
                .arg("inverters")?
                .as_list()?
                .iter()
                .map(common::inverter_params)
                .collect::<Result<Vec<_>, _>>()?;
            let actual = combine_batteries(&batteries, &inverters).map(|(battery, inverter)| {
                Value::list([storage_value(&battery), inverter_value(&inverter)])
            });
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn highest_soc_wh_matches_python() -> Result<(), Error> {
    replay("objective/terminalvalue/highest_soc_wh", |call, report| {
        let pool = common::storage_params(call.arg("pool")?)?;
        let batteries = common::storages(call.arg("batteries")?)?;
        report.add(call.compare_result(highest_soc_wh(&pool, &batteries)));
        Ok(())
    })
}
