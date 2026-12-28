//! Replays the golden cases of the settings, action sets, appliance starts and plan checks
//! of the search (`parity/targets/searchbasics.py`).

mod support;

use eos_kernel::simulate;
use eos_parity::{Array, Call, Error, Value};
use eos_search::actions::{self, ActionTable};
use eos_search::appliances;
use eos_search::checks::{self, Violation};
use eos_search::search::Clock;
use eos_search::settings::{ApplianceSchedule, SearchSettings, SearchSpace};
use support::{
    Search, common, compare_outcome, first_gap, float_tuple, int, number, objective,
    optional_plan_value, plan, plan_value, replay, schedule_of, schedule_value, search_settings,
    settings_value, slot_lists, slots_value, space, space_value, table_value, thermal_value,
    violation_value,
};

/// Returns a recorded index.
fn index(call: &Call, name: &str) -> Result<usize, Error> {
    call.arg(name)?.as_usize()
}

/// Returns a recorded optional index.
fn optional_index(call: &Call, name: &str) -> Result<Option<usize>, Error> {
    call.arg(name)?.as_optional_usize()
}

/// Returns a recorded optional int.
fn optional_int(call: &Call, name: &str) -> Result<Option<i64>, Error> {
    let value = call.arg(name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value.as_i64().map(Some)
    }
}

/// Returns a recorded float or array as an operand of one dimension: a float as one
/// value, which numpy broadcasts like the float.
fn operand(value: &Value) -> Result<Vec<f64>, Error> {
    match value {
        Value::Float(_) | Value::Int(_) => Ok(vec![number(value)?]),
        other => other.to_f64s(),
    }
}

/// Returns a list of floats as the numpy array the reference returns.
fn array(values: Vec<f64>) -> Value {
    common::shaped(&[values.len()], &values)
}

#[test]
fn variants_are_read_as_recorded() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/variant", |call, report| {
        let problem = search.problem(&call.label)?;
        let changed = call.result().expect("a variant").as_map()?;
        let series = |values: &Vec<f64>| Value::from(values.as_slice());
        let mut fields = Vec::new();
        for name in changed.keys() {
            let value = match name.as_str() {
                "pv_wh" => series(&problem.pv_wh),
                "load_wh" => series(&problem.load_wh),
                "import_price_per_wh" => series(&problem.import_price_per_wh),
                "feed_in_tariff_per_wh" => series(&problem.feed_in_tariff_per_wh),
                "appliances" => {
                    call.skip_result_entry(
                        "appliances",
                        "read by the readers of eos-models, whose values show in the kernel \
                         arrays (search/search/solve depends on them); the count is checked",
                    );
                    assert_eq!(
                        changed["appliances"].as_list()?.len(),
                        problem.appliances.len(),
                        "{}",
                        call.place()
                    );
                    continue;
                }
                "batteries" => Value::list(problem.batteries.iter().map(objective::storage_value)),
                "vehicles" => Value::list(problem.vehicles.iter().map(objective::storage_value)),
                "inverters" => Value::list(problem.inverters.iter().map(objective::inverter_value)),
                "grid" => Value::map([
                    (
                        "import_limit_w",
                        problem.grid.import_limit_w.map_or(Value::Null, Value::from),
                    ),
                    (
                        "export_limit_w",
                        problem.grid.export_limit_w.map_or(Value::Null, Value::from),
                    ),
                ]),
                "direct_marketing" => Value::from(problem.direct_marketing),
                "first_slot_fraction" => Value::from(problem.first_slot_fraction),
                "thermal" => Value::list(problem.thermal.iter().map(thermal_value)),
                other => panic!("no field {other:?} of a variant"),
            };
            fields.push((name.clone(), value));
        }
        for (name, value) in fields {
            report.add(call.compare_result_entry(&name, value));
        }
        Ok(())
    })
}

#[test]
fn objective_settings_are_read_as_recorded() -> Result<(), Error> {
    replay("search/basics/objective_settings", |call, report| {
        let recorded = call.result().expect("settings");
        let read = objective::objective_settings(recorded)?;
        let written = read
            .as_ref()
            .map_or(Value::Null, objective::objective_settings_value);
        report.add(call.compare_result(written));
        Ok(())
    })
}

#[test]
fn settings_are_checked_like_python() -> Result<(), Error> {
    replay("search/basics/settings", |call, report| {
        let actual = search_settings(call.arg("fields")?)?
            .checked()
            .map(|settings| settings_value(&settings));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn dataclasses_have_the_defaults_of_python() -> Result<(), Error> {
    replay("search/basics/defaults", |call, report| {
        let args = call.arg("args")?.as_list()?;
        let actual = match call.arg("name")?.as_str()? {
            "SearchSettings" => settings_value(&SearchSettings::default()),
            "ApplianceSchedule" => schedule_value(&ApplianceSchedule::new(slot_lists(&args[0])?)),
            "SearchSpace" => space_value(&SearchSpace::default()),
            other => panic!("no dataclass {other:?}"),
        };
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn level_lists_of_the_settings_match_python() -> Result<(), Error> {
    let search = Search::load()?;
    for name in [
        "search/basics/discharge_levels_of",
        "search/basics/export_levels_of",
        "search/basics/pv_switchable_of",
        "search/basics/pv_limitable_of",
    ] {
        replay(name, |call, report| {
            let settings = search.settings(call.arg("settings")?.as_str()?)?;
            let battery = index(call, "battery")?;
            let actual = match name {
                "search/basics/discharge_levels_of" => {
                    float_tuple(&settings.discharge_levels_of(battery))
                }
                "search/basics/export_levels_of" => {
                    float_tuple(&settings.export_levels_of(battery))
                }
                "search/basics/pv_switchable_of" => Value::from(settings.pv_switchable_of(battery)),
                _ => Value::from(settings.pv_limitable_of(battery)),
            };
            report.add(call.compare_result(actual));
            Ok(())
        })?;
    }
    Ok(())
}

/// Returns the result of `runnable` as the recorded tuple.
fn runnable_value(count: usize, windows: &[Vec<i64>]) -> Value {
    Value::list([
        int(count),
        Value::list(windows.iter().map(|window| slots_value(window))),
    ])
}

#[test]
fn runnable_matches_python() -> Result<(), Error> {
    replay("search/basics/runnable", |call, report| {
        let schedule = schedule_of(call)?;
        let actual = schedule
            .runnable(index(call, "cycles")?)
            .map(|(count, windows)| runnable_value(count, &windows));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// Returns a schedule without windows with the recorded gaps `gap` and `first`.
fn gaps_of(call: &Call) -> Result<ApplianceSchedule, Error> {
    Ok(ApplianceSchedule {
        allowed_starts: Vec::new(),
        min_gap_slots: call.arg("gap")?.as_i64()?,
        first_gap_slots: first_gap(call.arg("first")?)?,
    })
}

#[test]
fn gaps_after_a_cycle_match_python() -> Result<(), Error> {
    replay("search/basics/next_start", |call, report| {
        let next = gaps_of(call)?.next_start(call.arg("start")?.as_i64()?);
        report.add(call.compare_result(Value::from(next.to_string())));
        Ok(())
    })?;
    replay("search/basics/starts_before", |call, report| {
        let allowed = call.arg("allowed")?.to_i64s()?;
        let before = gaps_of(call)?.starts_before(&allowed, call.arg("following")?.as_i64()?);
        report.add(call.compare_result(slots_value(&before)));
        Ok(())
    })
}

#[test]
fn joint_size_matches_python() -> Result<(), Error> {
    replay("search/basics/joint_size", |call, report| {
        let actual = appliances::joint_size(&schedule_of(call)?, index(call, "cycles")?)
            .map(|size| Value::from(size.to_i64().expect("a product of 64 bits")));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn joint_sizes_beyond_64_bits_match_python() -> Result<(), Error> {
    replay("search/basics/joint_size_digits", |call, report| {
        let actual = appliances::joint_size(&schedule_of(call)?, index(call, "cycles")?)
            .map(|size| Value::from(size.to_string()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn joint_rows_matches_python() -> Result<(), Error> {
    replay("search/basics/joint_rows", |call, report| {
        let actual = appliances::joint_rows(&schedule_of(call)?, index(call, "cycles")?)
            .map(|rows| Value::list(rows.iter().map(|row| slots_value(row))));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// The limit of the recursion, recorded from a script: 997 cycles give their rows, 998
/// raise `RecursionError`.
#[test]
fn joint_rows_called_from_a_script_match_python() -> Result<(), Error> {
    replay("search/basics/joint_rows_from_script", |call, report| {
        let actual = appliances::joint_rows(&schedule_of(call)?, index(call, "cycles")?)
            .map(|rows| Value::list(rows.iter().map(|row| slots_value(row))));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn cycle_rows_matches_python() -> Result<(), Error> {
    replay("search/basics/cycle_rows", |call, report| {
        let current = call.arg("current")?.to_i64s()?;
        let actual = appliances::cycle_rows(&schedule_of(call)?, &current, index(call, "cycle")?)
            .map(|rows| Value::list(rows.iter().map(|row| slots_value(row))));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn schedules_anywhere_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/anywhere", |call, report| {
        let problem = search.problem_of(call)?;
        let actual = ApplianceSchedule::anywhere(
            problem,
            index(call, "appliance")?,
            optional_int(call, "min_gap_slots")?,
        )
        .map(|schedule| schedule_value(&schedule));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/default_space", |call, report| {
        let problem = search.problem_of(call)?;
        let actual = SearchSpace::anywhere(problem).map(|space| space_value(&space));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn thin_and_positive_levels_match_python() -> Result<(), Error> {
    replay("search/basics/thin", |call, report| {
        let levels = common::floats(call.arg("levels")?)?;
        let actual = actions::thin(&levels, call.arg("count")?.as_i64()?);
        report.add(call.compare_result(float_tuple(&actual)));
        Ok(())
    })?;
    replay("search/basics/positive_levels", |call, report| {
        let rates = common::floats(call.arg("rates")?)?;
        report.add(call.compare_result(float_tuple(&actions::positive_levels(&rates))));
        Ok(())
    })
}

#[test]
fn device_questions_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/pv_limit_possible", |call, report| {
        let problem = search.problem_of(call)?;
        let settings = search.settings(call.arg("settings")?.as_str()?)?;
        let actual = actions::pv_limit_possible(problem, &settings, index(call, "battery")?)
            .map(Value::from);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    for name in [
        "search/basics/ac_charge_possible",
        "search/basics/export_possible",
        "search/basics/held_slots",
        "search/basics/held_action",
    ] {
        replay(name, |call, report| {
            let problem = search.problem_of(call)?;
            let battery = index(call, "battery")?;
            let actual = match name {
                "search/basics/ac_charge_possible" => {
                    Ok(Value::from(actions::ac_charge_possible(problem, battery)))
                }
                "search/basics/export_possible" => {
                    actions::export_possible(problem, battery).map(Value::from)
                }
                "search/basics/held_slots" => actions::held_slots(problem, battery).map(int),
                _ => actions::held_action(problem, battery).map(|action| float_tuple(&action)),
            };
            report.add(compare_outcome(call, actual));
            Ok(())
        })?;
    }
    replay("search/basics/planned_levels", |call, report| {
        let problem = search.problem_of(call)?;
        let index = index(call, "index")?;
        let unit = if call.arg("vehicle")?.as_bool()? {
            &problem.vehicles[index]
        } else {
            &problem.batteries[index]
        };
        let actual = actions::planned_levels(problem, unit).map(|levels| float_tuple(&levels));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/slot_scale", |call, report| {
        let problem = search.problem_of(call)?;
        report.add(call.compare_result(array(actions::slot_scale(problem))));
        Ok(())
    })
}

#[test]
fn fill_levels_match_python() -> Result<(), Error> {
    for name in ["search/basics/fill_level", "search/basics/fill_step"] {
        replay(name, |call, report| {
            let levels = common::floats(call.arg("levels")?)?;
            let headroom = call.arg("headroom_wh")?.to_f64s()?;
            let per_level = operand(call.arg("energy_per_level_wh")?)?;
            let max_energy = operand(call.arg("max_energy_wh")?)?;
            let actual = if name == "search/basics/fill_level" {
                actions::fill_level(&levels, &per_level, &headroom, &max_energy)
            } else {
                actions::fill_step(&levels, &per_level, &headroom, &max_energy)
            };
            report.add(compare_outcome(call, actual.map(array)));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn import_headroom_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/import_headroom", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let baseline = simulate(problem, &chosen, 0, None, None, None).expect("a simulation");
        let actual =
            actions::import_headroom(problem, &baseline, call.arg("shaves_peaks")?.as_bool()?);
        let actual = actual.map(|headroom| common::shaped(headroom.shape(), headroom.as_slice()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/import_headroom_from", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let initial = call
            .arg("initial_soc_wh")?
            .as_list()?
            .iter()
            .map(number)
            .collect::<Result<Vec<_>, Error>>()?;
        let start = index(call, "start_slot")?;
        let baseline =
            simulate(problem, &chosen, start, Some(&initial), None, None).expect("a simulation");
        let actual =
            actions::import_headroom(problem, &baseline, call.arg("shaves_peaks")?.as_bool()?);
        let actual = actual.map(|headroom| common::shaped(headroom.shape(), headroom.as_slice()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn plan_rewrites_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/drop_cut_charge", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let actual = actions::drop_cut_charge(problem, &chosen)
            .map(|result| optional_plan_value(result.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/neutral_plan", |call, report| {
        let chosen = plan(call.arg("plan")?)?;
        let actual = actions::neutral_plan(
            &chosen,
            optional_index(call, "battery")?,
            optional_index(call, "vehicle")?,
        )
        .map(|result| plan_value(&result));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    for name in [
        "search/basics/normalize_discharge",
        "search/basics/release_reserve",
    ] {
        replay(name, |call, report| {
            let problem = search.problem_of(call)?;
            let chosen = plan(call.arg("plan")?)?;
            let settings = search.settings(call.arg("settings")?.as_str()?)?;
            let reference = if call.arg("reference")?.as_bool()? {
                Some(simulate(problem, &chosen, 0, None, None, None).expect("a simulation"))
            } else {
                None
            };
            let actual = if name == "search/basics/normalize_discharge" {
                actions::normalize_discharge(problem, &chosen, &settings, reference.as_ref())
            } else {
                actions::release_reserve(problem, &chosen, &settings, reference.as_ref())
            };
            let actual = actual.map(|result| optional_plan_value(result.as_ref()));
            report.add(compare_outcome(call, actual));
            Ok(())
        })?;
    }
    Ok(())
}

/// A clock that reads 0.0, 1.0, 2.0, ... and counts its readings, as the clock of the
/// target.
struct Counter(u64);

impl Clock for Counter {
    fn perf_counter(&mut self) -> f64 {
        self.0 += 1;
        #[allow(clippy::cast_precision_loss, reason = "a count of readings")]
        let reading = (self.0 - 1) as f64;
        reading
    }
}

#[test]
fn pv_charge_ceilings_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/export_limit_ceiling", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        // One float stands for every slot.
        let limit = match call.arg("discharge_limit")? {
            value @ (Value::Float(_) | Value::Int(_)) => vec![number(value)?; problem.slots()],
            other => other.to_f64s()?,
        };
        let soc = if call.arg("given_soc")?.as_bool()? {
            Some(
                simulate(problem, &chosen, 0, None, None, None)
                    .expect("a simulation")
                    .soc_wh,
            )
        } else {
            None
        };
        let actual = actions::export_limit_ceiling(
            problem,
            &chosen,
            index(call, "battery")?,
            &limit,
            soc.as_ref(),
        )
        .map(array);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    for name in ["search/basics/end_waiting", "search/basics/feed_in_first"] {
        replay(name, |call, report| {
            let problem = search.problem_of(call)?;
            let chosen = plan(call.arg("plan")?)?;
            let settings = search.settings(call.arg("settings")?.as_str()?)?;
            let actual = if name == "search/basics/end_waiting" {
                actions::end_waiting(problem, &chosen, &settings)
            } else {
                actions::feed_in_first(problem, &chosen, &settings)
            };
            let actual = actual.map(|result| optional_plan_value(result.as_ref()));
            report.add(compare_outcome(call, actual));
            Ok(())
        })?;
    }
    replay("search/basics/release_pv_limit", |call, report| {
        let name = call.arg("problem")?.as_str()?;
        let problem = search.problem(name)?;
        let objective = search.objective(name, call.arg("objective")?.as_str()?)?;
        let settings = search.settings(call.arg("settings")?.as_str()?)?;
        let chosen = plan(call.arg("plan")?)?;
        let deadline = call.arg("deadline")?;
        let deadline = if deadline.is_null() {
            None
        } else {
            Some(number(deadline)?)
        };
        let mut clock = Counter(0);
        let actual =
            actions::release_pv_limit(problem, objective, &chosen, &settings, deadline, &mut clock)
                .map(|result| {
                    Value::map([
                        ("plan", optional_plan_value(result.as_ref())),
                        (
                            "readings",
                            Value::from(i64::try_from(clock.0).expect("few")),
                        ),
                    ])
                });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn action_tables_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/battery_actions", |call, report| {
        let name = call.arg("problem")?.as_str()?;
        let problem = search.problem(name)?;
        let objective = search.objective(name, call.arg("objective")?.as_str()?)?;
        let settings = search.settings(call.arg("settings")?.as_str()?)?;
        let chosen = plan(call.arg("plan")?)?;
        let actual = actions::battery_actions(
            problem,
            objective,
            &settings,
            &chosen,
            index(call, "battery")?,
            optional_int(call, "levels_count")?,
        )
        .map(|table: ActionTable| table_value(&table));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/vehicle_actions", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let actual = actions::vehicle_actions(
            problem,
            &chosen,
            index(call, "vehicle")?,
            optional_int(call, "levels_count")?,
        )
        .map(|table| table_value(&table));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn check_and_repair_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/basics/check_plan", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let own_space = space(call.arg("schedules")?)?;
        let settings = search.optional_settings(call.arg("settings")?)?;
        let actual = checks::check_plan(problem, &chosen, own_space.as_ref(), settings.as_ref())
            .map(|found: Vec<Violation>| Value::list(found.iter().map(violation_value)));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/basics/repair_plan", |call, report| {
        let problem = search.problem_of(call)?;
        let chosen = plan(call.arg("plan")?)?;
        let own_space = space(call.arg("schedules")?)?;
        let settings = search.optional_settings(call.arg("settings")?)?;
        let actual = checks::repair_plan(problem, &chosen, own_space.as_ref(), settings.as_ref())
            .map(|repaired| plan_value(&repaired));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn level_comparisons_match_python() -> Result<(), Error> {
    replay("search/basics/on_levels", |call, report| {
        let values = call.arg("values")?.to_f64s()?;
        let levels = call.arg("levels")?.to_f64s()?;
        let on = checks::on_levels(&values, &levels).map(|on| Array::from_bool(&[on.len()], &on));
        report.add(compare_outcome(call, on));
        Ok(())
    })?;
    replay("search/basics/snap", |call, report| {
        let values = call.arg("values")?.to_f64s()?;
        let levels = call.arg("levels")?.to_f64s()?;
        report.add(compare_outcome(
            call,
            checks::snap(&values, &levels).map(array),
        ));
        Ok(())
    })
}
