//! Replays the golden cases of the search itself (`parity/targets/searchsearch.py`).

mod support;

use eos_kernel::{Plan, PlanningProblem};
use eos_objective::objective::Objective;
use eos_parity::{Call, Error, Report, Value};
use eos_search::search::{
    STOP_CONVERGED, STOP_MAX_PASSES, STOP_TIME, StepClock, Tally, cheapest, device_order,
    first_changed_slot, pair_moves,
};
// The exports of the package (`__init__.__all__`), each used here so that it exists.
use eos_search::{
    ApplianceSchedule, DeviceRef, DeviceSearch, SearchResult, SearchSettings, SearchSpace,
    SearchStats, Violation, check_plan, empty_plan, repair_plan, shift_plan,
};
use support::{
    Search, common, compare_outcome, int, objective, plan, plan_value, replay, settings_value,
    space, space_value, violation_value,
};

/// The names of [the exports](eos_search), as `__all__` lists them.
const EXPORTS: [&str; 12] = [
    "ApplianceSchedule",
    "DeviceRef",
    "DeviceSearch",
    "SearchResult",
    "SearchSettings",
    "SearchSpace",
    "SearchStats",
    "Violation",
    "check_plan",
    "empty_plan",
    "repair_plan",
    "shift_plan",
];

/// Uses every export once (a compile-time check that the names exist).
#[allow(dead_code, reason = "only compiled")]
fn exports_exist(schedule: ApplianceSchedule, space: SearchSpace, result: SearchResult) {
    let _: (DeviceRef, SearchSettings, SearchStats, Option<Violation>) = (
        DeviceRef::new("battery", 0),
        SearchSettings::default(),
        result.stats,
        result.violations.into_iter().next(),
    );
    let _ = (schedule, space);
    let _ = (check_plan, empty_plan, repair_plan, shift_plan);
    let _ = DeviceSearch::solve;
}

fn count(value: u64) -> Value {
    Value::from(i64::try_from(value).expect("a count of 64 bits"))
}

fn counts(table: &Tally<u64>) -> Value {
    Value::list(
        table
            .entries
            .iter()
            .map(|(key, value)| Value::list([Value::from(key.as_str()), count(*value)])),
    )
}

fn floats(table: &Tally<f64>, values: bool) -> Value {
    Value::list(table.entries.iter().map(|(key, value)| {
        let value = if values {
            Value::from(*value)
        } else {
            Value::Null
        };
        Value::list([Value::from(key.as_str()), value])
    }))
}

/// Returns the statistics as the target records them (`_stats`).
fn stats_value(stats: &SearchStats, seconds: bool) -> Value {
    Value::map([
        ("passes", count(stats.passes)),
        ("accepted", counts(&stats.accepted)),
        ("rejected", counts(&stats.rejected)),
        ("unchanged", counts(&stats.unchanged)),
        ("pruned", counts(&stats.pruned)),
        ("excess_eur", floats(&stats.excess_eur, true)),
        ("excess_max_eur", floats(&stats.excess_max_eur, true)),
        ("clipped_slots", count(stats.clipped_slots)),
        ("seconds", floats(&stats.seconds, seconds)),
        ("full_simulations", count(stats.full_simulations)),
        ("partial_simulations", count(stats.partial_simulations)),
        ("stop", Value::from(stats.stop.as_str())),
        ("starts", count(stats.starts)),
        ("winner", Value::from(stats.winner.as_str())),
        (
            "failed_heat_sources",
            Value::list(stats.failed_heat_sources.iter().map(|&source| int(source))),
        ),
    ])
}

fn device_value(device: &DeviceRef) -> Value {
    Value::list([Value::from(device.kind.as_str()), int(device.index)])
}

/// Returns the devices a call names in `affected`, `[kind, index]` each.
fn devices(value: &Value) -> Result<Vec<DeviceRef>, Error> {
    value
        .as_list()?
        .iter()
        .map(|device| {
            let pair = device.as_list()?;
            let index = usize::try_from(pair[1].as_i64()?).expect("an index of a device");
            Ok(DeviceRef::new(pair[0].as_str()?, index))
        })
        .collect()
}

#[test]
fn defaults_match_python() -> Result<(), Error> {
    replay("search/search/defaults", |call, report| {
        let actual = Value::map([
            ("stats", stats_value(&SearchStats::default(), true)),
            (
                "stops",
                Value::list([STOP_CONVERGED, STOP_MAX_PASSES, STOP_TIME].map(Value::from)),
            ),
            (
                "device_ref",
                Value::map([("kind", Value::from("battery")), ("index", int(0))]),
            ),
            ("exports", Value::list(EXPORTS.map(Value::from))),
        ]);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn device_search_is_built_like_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/search/device_search", |call, report| {
        let mut problem = search.problem_of(call)?;
        if call.arg("copy")?.as_bool()? {
            problem = Box::leak(Box::new(problem.clone()));
        }
        let objective = search.objective(
            call.arg("objective_problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let own = space(call.arg("schedules")?)?;
        let settings = search.optional_settings(call.arg("settings")?)?;
        let actual =
            DeviceSearch::new(problem, objective, own.as_ref(), settings.as_ref()).map(|built| {
                Value::map([
                    ("space", space_value(built.space())),
                    ("settings", settings_value(built.settings())),
                ])
            });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn first_changed_slots_match_python() -> Result<(), Error> {
    replay("search/search/first_changed_slot", |call, report| {
        let (old, new) = (plan(call.arg("old")?)?, plan(call.arg("new")?)?);
        let actual = first_changed_slot(&old, &new).map(|slot| slot.map_or(Value::Null, int));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn cheapest_candidates_match_python() -> Result<(), Error> {
    replay("search/search/cheapest_valid", replay_cheapest)
}

/// Two ascending runs whose merge in CPython's sort gallops.
#[test]
fn cheapest_candidates_of_galloping_runs_match_python() -> Result<(), Error> {
    replay("search/search/cheapest_valid_runs", replay_cheapest)
}

/// Replays a call of `DeviceSearch._cheapest_valid`.
fn replay_cheapest(call: &Call, report: &mut Report) -> Result<(), Error> {
    let totals = common::floats(call.arg("totals")?)?;
    let valid: Vec<bool> = call
        .arg("valid")?
        .as_list()?
        .iter()
        .map(Value::as_bool)
        .collect::<Result<_, _>>()?;
    let mut checked = Vec::new();
    let actual = cheapest(&totals, |position| {
        checked.push(position);
        Ok(valid[position])
    })
    .map(|(chosen, flag)| {
        Value::map([
            (
                "checked",
                Value::list(checked.iter().map(|&position| int(position))),
            ),
            ("chosen", int(chosen)),
            ("valid", Value::from(flag)),
        ])
    });
    report.add(compare_outcome(call, actual));
    Ok(())
}

#[test]
fn orders_and_pairs_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    let settings_of = |search: &Search, call: &Call| {
        search.settings_with(call.arg("settings")?.as_str()?, call.arg("changes")?)
    };
    replay("search/search/order", |call, report| {
        let problem = search.problem_of(call)?;
        let settings = settings_of(&search, call)?;
        let batteries_first = call.arg("name")?.as_str()? == "batteries_first";
        let actual = device_order(problem, &settings, batteries_first)
            .map(|order| Value::list(order.iter().map(device_value)));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/search/pairs", |call, report| {
        let problem = search.problem_of(call)?;
        let settings = settings_of(&search, call)?;
        let pairs = pair_moves(problem, &settings.pair_moves);
        let actual = Value::list(pairs.iter().map(|(kind, first, second)| {
            Value::list([
                Value::from(kind.as_str()),
                device_value(first),
                device_value(second),
            ])
        }));
        report.add(call.compare_result(actual));
        Ok(())
    })
}

/// Returns the clock argument after a call: `[start, step]`, and the number of readings
/// once the search ran, which the recorder appends also where the search raised.
fn clock_after(clock: &StepClock, ran: bool) -> Value {
    let mut items = vec![Value::from(clock.start), Value::from(clock.step)];
    if ran {
        items.push(count(clock.calls));
    }
    Value::list(items)
}

/// Returns the result of a search as the target records it (`solve`).
fn result_value(result: &SearchResult, clock: Option<&StepClock>) -> Value {
    Value::map([
        ("plan", plan_value(&result.plan)),
        ("objective", objective::breakdown_value(&result.objective)),
        (
            "start_objective",
            objective::breakdown_value(&result.start_objective),
        ),
        ("stats", stats_value(&result.stats, clock.is_some())),
        (
            "trace",
            Value::list(result.trace.iter().copied().map(Value::from)),
        ),
        (
            "violations",
            Value::list(result.violations.iter().map(violation_value)),
        ),
        (
            "clock_calls",
            clock.map_or(Value::Null, |clock| count(clock.calls)),
        ),
    ])
}

/// Replays the calls of `DeviceSearch.solve` of a golden case.
fn replay_searches(case: &str) -> Result<(), Error> {
    let mut search = Search::load()?;
    replay(case, |call, report| {
        let problem = search.problem_of(call)?;
        let objective = search.objective(
            call.arg("problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let settings = match call.arg("settings")? {
            Value::Null => None,
            name => Some(search.settings_with(name.as_str()?, call.arg("changes")?)?),
        };
        let start: Option<Plan> = match call.arg("start")? {
            Value::Null => None,
            value => Some(plan(value)?),
        };
        let affected = devices(call.arg("affected")?)?;
        let mut clock = match call.arg("clock")? {
            Value::Null => None,
            value => {
                let reading = common::floats(value)?;
                Some(StepClock::new(reading[0], reading[1]))
            }
        };
        let built = DeviceSearch::new(problem, objective, None, settings.as_ref());
        let ran = built.is_ok();
        let actual = built.and_then(|device_search| match clock.as_mut() {
            Some(clock) => device_search.solve_with_clock(start.as_ref(), &affected, clock),
            None => device_search.solve(start.as_ref(), &affected),
        });
        let actual = actual.map(|result| result_value(&result, clock.as_ref()));
        report.add(compare_outcome(call, actual));
        if let Some(clock) = &clock {
            report.add(call.compare_after("clock", clock_after(clock, ran)));
        }
        Ok(())
    })
}

/// Replays searches with an event device of an index from 2^63 on (`2**63 + excess`).
#[test]
fn searches_of_event_indices_beyond_63_bits_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/search/solve_large_event", |call, report| {
        let problem = search.problem_of(call)?;
        let objective = search.objective(
            call.arg("problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let settings = search.settings("default")?;
        let index = (1_usize << 63) + call.arg("excess")?.as_usize()?;
        let affected = [DeviceRef::new(call.arg("kind")?.as_str()?, index)];
        let reading = common::floats(call.arg("clock")?)?;
        let mut clock = StepClock::new(reading[0], reading[1]);
        let built = DeviceSearch::new(problem, objective, None, Some(&settings));
        let ran = built.is_ok();
        let actual = built
            .and_then(|device_search| device_search.solve_with_clock(None, &affected, &mut clock))
            .map(|result| result_value(&result, Some(&clock)));
        report.add(compare_outcome(call, actual));
        report.add(call.compare_after("clock", clock_after(&clock, ran)));
        Ok(())
    })
}

/// Replays searches of problems, objective settings and settings given whole.
#[test]
fn searches_the_reviews_found_match_python() -> Result<(), Error> {
    replay("search/review/solve_given", |call, report| {
        let problem = PlanningProblem::new(support::kernel::problem_args(call.arg("problem")?)?)
            .expect("a recorded problem");
        let objective = Objective::new(
            &problem,
            support::objective::objective_settings(call.arg("objective")?)?,
        )
        .expect("recorded objective settings");
        let settings = support::search_settings(call.arg("settings")?)?
            .checked()
            .expect("recorded settings");
        let start: Option<Plan> = match call.arg("start")? {
            Value::Null => None,
            value => Some(plan(value)?),
        };
        let affected = devices(call.arg("affected")?)?;
        let reading = common::floats(call.arg("clock")?)?;
        let mut clock = StepClock::new(reading[0], reading[1]);
        let built = DeviceSearch::new(&problem, &objective, None, Some(&settings));
        let ran = built.is_ok();
        let actual = built
            .and_then(|search| search.solve_with_clock(start.as_ref(), &affected, &mut clock))
            .map(|result| result_value(&result, Some(&clock)));
        report.add(compare_outcome(call, actual));
        report.add(call.compare_after("clock", clock_after(&clock, ran)));
        Ok(())
    })
}

// One test per case, so that they run in parallel.

#[test]
fn searches_from_scratch_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve")
}

#[test]
fn searches_of_the_long_problems_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_long")
}

#[test]
fn searches_on_the_real_clock_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_real")
}

#[test]
fn searches_with_settings_of_their_own_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_settings")
}

#[test]
fn searches_from_a_given_plan_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_warm")
}

#[test]
fn searches_with_pv_charge_ceilings_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_limit")
}

#[test]
fn searches_of_events_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_events")
}

#[test]
fn searches_with_a_time_budget_match_python() -> Result<(), Error> {
    replay_searches("search/search/solve_budget")
}

/// A run without a time budget does not depend on the clock: two scripted clocks of
/// different steps give the same plan, objective and trace.
#[test]
fn a_search_without_budget_ignores_the_clock() -> Result<(), Error> {
    let mut search = Search::load()?;
    let problem = search.problem("heated")?;
    let objective = search.objective("heated", "thermal")?;
    let device_search = DeviceSearch::new(problem, objective, None, None).expect("a search");
    let mut slow = StepClock::new(0.0, 3600.0);
    let mut fast = StepClock::new(5.0, 1e-9);
    let a = device_search
        .solve_with_clock(None, &[], &mut slow)
        .expect("a search");
    let b = device_search
        .solve_with_clock(None, &[], &mut fast)
        .expect("a search");
    assert_eq!(plan_value(&a.plan), plan_value(&b.plan));
    assert_eq!(a.trace, b.trace);
    assert_eq!(slow.calls, fast.calls);
    Ok(())
}
