//! Replays the golden cases of the start plans of the search
//! (`parity/targets/searchwarm.py`).

mod support;

use eos_parity::{Call, Error, Value};
use eos_search::settings::{SearchSettings, SearchSpace};
use eos_search::warmstart::{
    empty_plan, secure_full_charge, shift_plan, thermal_rule_heat, trim_heat_window,
    vehicle_rule_plan,
};
use support::{
    Search, common, compare_outcome, number, optional_plan_value, plan, plan_value, replay, space,
};

/// Returns the space and the settings a call names.
fn space_and_settings(
    search: &Search,
    call: &Call,
) -> Result<(Option<SearchSpace>, Option<SearchSettings>), Error> {
    Ok((
        space(call.arg("schedules")?)?,
        search.optional_settings(call.arg("settings")?)?,
    ))
}

/// Returns a recorded optional integer.
fn optional_int(call: &Call, name: &str) -> Result<Option<i64>, Error> {
    match call.arg(name)? {
        Value::Null => Ok(None),
        value => Ok(Some(value.as_i64()?)),
    }
}

#[test]
fn empty_and_shifted_plans_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/warmstart/empty_plan", |call, report| {
        let problem = search.problem_of(call)?;
        let (own, settings) = space_and_settings(&search, call)?;
        let actual =
            empty_plan(problem, own.as_ref(), settings.as_ref()).map(|found| plan_value(&found));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/warmstart/shift_plan", |call, report| {
        let problem = search.problem_of(call)?;
        let previous = plan(call.arg("previous")?)?;
        let (own, settings) = space_and_settings(&search, call)?;
        let actual = shift_plan(
            problem,
            &previous,
            call.arg("shift")?.as_i64()?,
            own.as_ref(),
            settings.as_ref(),
        )
        .map(|found| plan_value(&found));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn rule_plans_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/warmstart/vehicle_rule_plan", |call, report| {
        let problem = search.problem_of(call)?;
        let objective = search.objective(
            call.arg("problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let (own, settings) = space_and_settings(&search, call)?;
        let seed = u64::try_from(call.arg("seed")?.as_i64()?).expect("a seed of numpy");
        let actual = vehicle_rule_plan(
            problem,
            objective,
            own.as_ref(),
            settings.as_ref(),
            number(call.arg("noise")?)?,
            seed,
        )
        .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/warmstart/secure_full_charge", |call, report| {
        let problem = search.problem_of(call)?;
        let objective = search.objective(
            call.arg("problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let start = plan(call.arg("plan")?)?;
        let (own, settings) = space_and_settings(&search, call)?;
        let actual = secure_full_charge(
            problem,
            objective,
            &start,
            own.as_ref(),
            settings.as_ref(),
            optional_int(call, "candidate_slots")?,
            optional_int(call, "rounds")?,
        )
        .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn heat_seed_matches_python() -> Result<(), Error> {
    replay("search/warmstart/thermal_rule_heat", |call, report| {
        let unit = common::thermal_params(call.arg("unit")?)?;
        // The search passes a column of the temperatures (a strided view); no reduction
        // of the seed runs over the room, so its order of memory does not show.
        let room = Value::Array(call.arg("unheated_room_c")?.as_array()?.in_c_order()).to_f64s()?;
        let budget = call.arg("electric_budget_wh")?.to_f64s()?;
        let actual = thermal_rule_heat(&unit, &room, &budget).map(Value::from);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/warmstart/trim_heat_window", |call, report| {
        let unit = common::thermal_params(call.arg("unit")?)?;
        let first = call.arg("first")?.as_usize()?;
        let heat = call.arg("heat")?.to_f64s()?;
        let actual = trim_heat_window(
            &unit,
            first,
            &call.arg("unheated_room_c")?.to_f64s()?,
            &call.arg("target")?.to_f64s()?,
            heat,
            &call.arg("added_temperature")?.to_f64s()?,
        );
        match actual {
            Ok(trimmed) => {
                report.add(call.compare_result(trimmed.clone()));
                report.add(call.compare_after("heat", trimmed));
            }
            Err(error) => report.add(support::compare_error(call, &error)),
        }
        Ok(())
    })
}
