//! Replays the golden cases of `reserve.py` (the parts without dates) and the constants of
//! `reserve.py` and `fullcharge.py`.

mod support;

use eos_objective::fullcharge::FULL_CHARGE_MIN_LEAD_HOURS;
use eos_objective::reserve::{
    DEFAULT_RESERVE_WINDOW_DURATION, DEFAULT_RESERVE_WINDOW_START, ReservePercent, ReserveTargets,
    reserve_import_threshold_w, reserve_targets,
};
use eos_parity::{Error, Value};
use support::{common, compare_outcome, number, replay, reserve_targets_value};

#[test]
fn constants_match_python() -> Result<(), Error> {
    replay("objective/reserve/constants", |call, report| {
        report.add(call.compare_result(Value::map([
            (
                "DEFAULT_RESERVE_WINDOW_START",
                Value::from(DEFAULT_RESERVE_WINDOW_START),
            ),
            (
                "DEFAULT_RESERVE_WINDOW_DURATION",
                Value::from(DEFAULT_RESERVE_WINDOW_DURATION),
            ),
            (
                "FULL_CHARGE_MIN_LEAD_HOURS",
                Value::from(FULL_CHARGE_MIN_LEAD_HOURS),
            ),
        ])));
        Ok(())
    })
}

#[test]
fn reserve_targets_record_their_fields() -> Result<(), Error> {
    replay("objective/reserve/ReserveTargets", |call, report| {
        let actual = ReserveTargets {
            floor_percent: common::floats(call.arg("floor_percent")?)?,
            required_percent: common::floats(call.arg("required_percent")?)?,
            relaxed_slots: call.arg("relaxed_slots")?.as_i64()?,
        };
        report.add(call.compare_result(reserve_targets_value(&actual)));
        Ok(())
    })
}

#[test]
fn reserve_targets_match_python() -> Result<(), Error> {
    replay("objective/reserve/reserve_targets", |call, report| {
        // `isinstance(reserve_percent, (int, float))`: a bool is an int, `float()` of it 1.0.
        let reserve = match call.arg("reserve_percent")? {
            Value::Bool(flag) => ReservePercent::One(if *flag { 1.0 } else { 0.0 }),
            Value::List(_) => {
                ReservePercent::PerSlot(common::floats(call.arg("reserve_percent")?)?)
            }
            other => ReservePercent::One(number(other)?),
        };
        let in_window: Vec<bool> = call
            .arg("in_window")?
            .as_list()?
            .iter()
            .map(Value::as_bool)
            .collect::<Result<_, _>>()?;
        let prices = common::optional_floats(call.arg("import_price_per_wh")?)?;
        let actual = reserve_targets(
            &reserve,
            &in_window,
            number(call.arg("start_soc_percent")?)?,
            prices.as_deref(),
            number(call.arg("round_trip_efficiency")?)?,
        );
        report.add(compare_outcome(
            call,
            actual.map(|targets| reserve_targets_value(&targets)),
        ));
        Ok(())
    })
}

#[test]
fn reserve_import_threshold_w_matches_python() -> Result<(), Error> {
    replay(
        "objective/reserve/reserve_import_threshold_w",
        |call, report| {
            let actual = reserve_import_threshold_w(number(call.arg("planned_import_w")?)?);
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn reserve_import_threshold_w_matches_python_over_random_imports() -> Result<(), Error> {
    replay(
        "objective/reserve/reserve_import_threshold_w_each",
        |call, report| {
            let imports = call.arg("planned_import_w")?.to_f64s()?;
            assert_eq!(imports.len(), call.sweep_count()?);
            let actual: Vec<f64> = imports
                .iter()
                .map(|&import| reserve_import_threshold_w(import).expect("a finite import"))
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}
