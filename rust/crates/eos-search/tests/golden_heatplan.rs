//! Replays the golden cases of the heat plan of a thermal device
//! (`parity/targets/searchheat.py`).

mod support;

use std::collections::BTreeMap;

use eos_parity::{Call, Error, Value};
use eos_search::heatplan::{
    HeatOutcome, HeatPrices, heat_levels, hull_segments, lower_hull, solve_heat,
};
use support::{Search, compare_error, compare_outcome, float_lists, number, replay};

/// Returns a list of pairs as Python returns a list of float tuples.
fn pairs_value(pairs: &[(f64, f64)]) -> Value {
    Value::List(
        pairs
            .iter()
            .map(|&(first, second)| Value::List(vec![Value::from(first), Value::from(second)]))
            .collect(),
    )
}

/// Returns the record of a `plan_heat` call: the plan and what the solver returned.
fn outcome_value(outcome: &HeatOutcome) -> Value {
    let (plan, solver) = match outcome {
        HeatOutcome::NeverRuns | HeatOutcome::NotFinite => (Value::Null, Value::Null),
        HeatOutcome::SolverError { class, message } => (
            Value::Null,
            Value::map([
                ("error", Value::from(*class)),
                ("message", Value::from(message.as_str())),
            ]),
        ),
        HeatOutcome::Solved {
            status,
            message,
            plan,
        } => (
            plan.as_ref().map_or(Value::Null, |(heat, clipped)| {
                Value::List(vec![
                    Value::from(heat.clone()),
                    Value::from(*clipped as i64),
                ])
            }),
            Value::map([
                ("status", Value::from(*status)),
                ("message", Value::from(message.as_str())),
            ]),
        ),
    };
    Value::map([("plan", plan), ("solver", solver)])
}

#[test]
fn heat_levels_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/heatplan/heat_levels", |call, report| {
        let problem = search.problem(call.arg("problem")?.as_str()?)?;
        let unit = &problem.thermal[call.arg("device")?.as_usize()?];
        let actual = heat_levels(unit)
            .map(|(levels, counts)| Value::List(vec![Value::from(&levels), Value::from(counts)]));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn lower_hull_matches_python() -> Result<(), Error> {
    replay("search/heatplan/lower_hull", |call, report| {
        let x = call.arg("x")?.to_f64s()?;
        let y = call.arg("y")?.to_f64s()?;
        let actual = lower_hull(&x, &y).map(|hull| pairs_value(&hull));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn hull_segments_match_python() -> Result<(), Error> {
    replay("search/heatplan/hull_segments", |call, report| {
        let hull: Vec<(f64, f64)> = float_lists(call.arg("hull")?)?
            .iter()
            .map(|vertex| (vertex[0], vertex[1]))
            .collect();
        let actual = hull_segments(&hull).map(|segments| pairs_value(&segments));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// Solves a recorded `plan_heat` call.
fn solve(
    search: &mut Search,
    call: &Call,
) -> Result<Result<HeatOutcome, eos_search::Error>, Error> {
    let problem = search.problem(call.arg("problem")?.as_str()?)?;
    let unit = &problem.thermal[call.arg("device")?.as_usize()?];
    let levels = call.arg("levels")?.to_ndarray_f64()?;
    let counts = call.arg("counts")?.to_i64s()?;
    let curve = call.arg("curve")?.to_ndarray_f64()?;
    let prices = HeatPrices {
        comfort_price: number(call.arg("comfort_price")?)?,
        protection_price: number(call.arg("protection_price")?)?,
        heat_value_per_wh: number(call.arg("heat_value_per_wh")?)?,
    };
    let time_limit_s = match call.arg("time_limit_s")? {
        Value::Null => None,
        value => Some(number(value)?),
    };
    Ok(solve_heat(
        unit,
        &levels,
        &counts,
        &curve,
        &prices,
        time_limit_s,
    ))
}

/// The calls of the moves with a time limit that is not hit give what they give
/// without one (the recorded results are equal too, both are compared to them).
#[test]
fn plan_heat_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut outcomes: BTreeMap<String, HeatOutcome> = BTreeMap::new();
    replay("search/heatplan/plan_heat", |call, report| {
        match solve(&mut search, call)? {
            Ok(outcome) => {
                report.add(call.compare_result(outcome_value(&outcome)));
                outcomes.insert(call.label.clone(), outcome);
            }
            Err(error) => report.add(compare_error(call, &error)),
        }
        Ok(())
    })?;
    let unlimited: Vec<&String> = outcomes
        .keys()
        .filter(|label| label.ends_with(", time limit 600 s (not hit)"))
        .collect();
    assert!(
        !unlimited.is_empty(),
        "no call with a time limit that is not hit"
    );
    for label in unlimited {
        let base = label.trim_end_matches(", time limit 600 s (not hit)");
        assert_eq!(outcomes[label], outcomes[base], "{label}");
    }
    Ok(())
}
