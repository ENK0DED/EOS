//! Replays the golden cases of the heat plan of a thermal device
//! (`parity/targets/searchheat.py`).

mod support;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use eos_linprog::{OptimizeResult, Sensitivity};
use eos_parity::{Call, Error, Value};
use eos_search::heatplan::{
    HeatOutcome, HeatPrices, Solver, first_heat_w, heat_levels, hull_segments, lower_hull,
    observe_solver_options, solve_heat, solve_heat_with,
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

/// Returns the record of a `plan_heat` call: the plan, what the solver returned and the
/// time limit option it got (`limit`: the options of the solve, if one ran).
fn outcome_value(outcome: &HeatOutcome, limit: Option<Option<f64>>) -> Value {
    let given = || match limit {
        Some(Some(limit)) => Value::from(limit),
        _ => Value::Null,
    };
    let (plan, solver) = match outcome {
        HeatOutcome::NeverRuns | HeatOutcome::NotFinite => (Value::Null, Value::Null),
        HeatOutcome::SolverError { class, message } => (
            Value::Null,
            Value::map([
                ("error", Value::from(*class)),
                ("message", Value::from(message.as_str())),
                ("time_limit", given()),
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
                ("time_limit", given()),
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
fn first_heat_w_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/heatplan/first_heat_w", |call, report| {
        let problem = search.problem(call.arg("problem")?.as_str()?)?;
        let unit = &problem.thermal[call.arg("device")?.as_usize()?];
        report.add(call.compare_result(Value::from(first_heat_w(unit))));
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

/// The solver of a replay: the stand-in of [`solve_heat_with`], or `linprog` through the
/// public [`solve_heat`].
enum By<'a, 's> {
    StandIn(&'a mut Solver<'s>),
    SolveHeat,
}

/// What the port returns for a `plan_heat` call.
type Outcome = Result<HeatOutcome, eos_search::Error>;

/// Solves a recorded `plan_heat` call with `linprog` through [`solve_heat`], the path of
/// the search; returns the outcome and the time limit option of each solve that ran.
fn solve(search: &mut Search, call: &Call) -> Result<(Outcome, Vec<Option<f64>>), Error> {
    let limits = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&limits);
    let outcome = observe_solver_options(
        move |options| seen.borrow_mut().push(options.time_limit),
        || solve_by(search, call, By::SolveHeat),
    )?;
    let limits = limits.borrow().clone();
    Ok((outcome, limits))
}

/// Solves a recorded `plan_heat` call with a solver.
fn solve_by(search: &mut Search, call: &Call, by: By<'_, '_>) -> Result<Outcome, Error> {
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
    Ok(match by {
        By::StandIn(solver) => solve_heat_with(
            unit,
            &levels,
            &counts,
            &curve,
            &prices,
            time_limit_s,
            solver,
        ),
        By::SolveHeat => solve_heat(unit, &levels, &counts, &curve, &prices, time_limit_s),
    })
}

/// What HiGHS answers to a solve that reaches its time limit, as `TIMED_OUT` of the
/// recorder.
const TIMED_OUT: &str = "Time limit reached. (HiGHS Status 13: model_status is Time limit \
                         reached; primal_status is None)";

/// Returns the result of `linprog` for a solve that reached its time limit: status 1, the
/// message of HiGHS, no solution.
fn timed_out() -> OptimizeResult {
    let none = || Sensitivity {
        residual: None,
        marginals: None,
    };
    OptimizeResult {
        x: None,
        fun: None,
        slack: None,
        con: None,
        status: 1,
        success: false,
        message: TIMED_OUT.to_owned(),
        nit: 0,
        crossover_nit: None,
        ineqlin: none(),
        eqlin: none(),
        lower: none(),
        upper: none(),
        warnings: Vec::new(),
    }
}

/// A time limit of 1 ms and below, with a stand-in for `linprog` that reaches it: the
/// limit is clamped to 1 ms, the status 1 gives no plan.
#[test]
fn plan_heat_that_reaches_its_time_limit_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/heatplan/plan_heat_timed_out", |call, report| {
        let mut limit = None;
        let mut stand_in = |_: &eos_linprog::Problem<'_>, options: &eos_linprog::Options| {
            limit = Some(options.time_limit);
            Ok(timed_out())
        };
        let outcome = solve_by(&mut search, call, By::StandIn(&mut stand_in))?;
        let actual = outcome.map(|outcome| {
            let plan = match &outcome {
                HeatOutcome::Solved {
                    status: 1,
                    message,
                    plan: None,
                } if message == TIMED_OUT => Value::Null,
                other => panic!("{}: not the time limit: {other:?}", call.place()),
            };
            let given = limit.flatten().map_or(Value::Null, Value::from);
            Value::map([("plan", plan), ("time_limit", given)])
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// Returns the result of `linprog` with a status, a message and a solution.
fn answered(status: i64, message: &str, x: Option<Vec<f64>>) -> OptimizeResult {
    OptimizeResult {
        x,
        status,
        success: status == 0,
        message: message.to_owned(),
        ..timed_out()
    }
}

/// A stand-in for `linprog` that answers the recorded status, message and solution:
/// solutions of other lengths than the slots, which `np.clip` broadcasts with the heat
/// limits or refuses.
#[test]
fn plan_heat_of_given_answers_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/heatplan/plan_heat_answered", |call, report| {
        let status = call.arg("status")?.as_i64()?;
        let message = call.arg("message")?.as_str()?.to_owned();
        let x = match call.arg("x")? {
            Value::Null => None,
            value => Some(value.to_f64s()?),
        };
        let mut stand_in = |_: &eos_linprog::Problem<'_>, _: &eos_linprog::Options| {
            Ok(answered(status, &message, x.clone()))
        };
        let outcome = solve_by(&mut search, call, By::StandIn(&mut stand_in))?;
        let actual = outcome.map(|outcome| match outcome {
            HeatOutcome::Solved { plan, .. } => plan.map_or(Value::Null, |(heat, clipped)| {
                Value::List(vec![Value::from(heat), Value::from(clipped as i64)])
            }),
            other => panic!("{}: the solver was not called: {other:?}", call.place()),
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// The calls of the moves with a time limit that is not hit give what they give
/// without one (the recorded results are equal too, both are compared to them).
#[test]
fn plan_heat_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut outcomes: BTreeMap<String, HeatOutcome> = BTreeMap::new();
    replay("search/heatplan/plan_heat", |call, report| {
        let (outcome, limits) = solve(&mut search, call)?;
        assert!(limits.len() <= 1, "{}: more than one solve", call.place());
        match outcome {
            Ok(outcome) => {
                let limit = limits.first().copied();
                report.add(call.compare_result(outcome_value(&outcome, limit)));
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
