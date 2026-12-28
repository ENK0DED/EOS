//! Replays the golden cases of the moves of the search (`parity/targets/searchmoves.py`).

mod support;

use eos_kernel::{Plan, PlanningProblem, SimulationResult, simulate};
use eos_parity::{Call, Error, Value};
use eos_search::moves::MoveContext;
use eos_search::settings::SearchSettings;
use support::{
    Search, compare_outcome, number, optional_plan_value, plan, plan_value, replay, table_value,
};

/// The problem, objective and settings a call names.
struct Setup {
    problem: &'static PlanningProblem,
    objective: &'static eos_objective::objective::Objective<'static>,
    settings: SearchSettings,
}

impl Setup {
    fn of(search: &mut Search, call: &Call, settings: Option<&str>) -> Result<Self, Error> {
        let problem = search.problem_of(call)?;
        let objective = search.objective(
            call.arg("problem")?.as_str()?,
            call.arg("objective")?.as_str()?,
        )?;
        let settings = match settings {
            Some(name) => search.settings(name)?,
            None => search.settings(call.arg("settings")?.as_str()?)?,
        };
        Ok(Self {
            problem,
            objective,
            settings,
        })
    }

    fn context(&self) -> MoveContext<'_> {
        MoveContext::new(self.problem, self.objective, &self.settings).expect("the kernel arrays")
    }

    fn simulate(&self, plan: &Plan) -> SimulationResult {
        simulate(self.problem, plan, 0, None, None, None).expect("the simulation of a plan")
    }
}

/// Returns a recorded storage or device index.
fn index(call: &Call, name: &str) -> Result<usize, Error> {
    call.arg(name)?.as_usize()
}

#[test]
fn move_context_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/move_context", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let ctx = setup.context();
        report.add(call.compare_result(Value::map([
            ("available", Value::from(ctx.available)),
            ("batteries", Value::from(ctx.batteries as i64)),
            (
                "import_penalty_per_wh",
                Value::from(ctx.import_penalty_per_wh),
            ),
            ("clipped_slots", Value::from(ctx.clipped_slots as i64)),
        ])));
        Ok(())
    })
}

#[test]
fn storage_helpers_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/storage_range", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let actual = setup
            .context()
            .storage_range(index(call, "storage")?, &sim)
            .map(|range| {
                range.map_or(Value::Null, |(low, high)| {
                    Value::List(vec![Value::from(low), Value::from(high)])
                })
            });
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/target_penalty", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let actual = setup.context().target_penalty(index(call, "storage")?).map(
            |(deadline, target, per_wh)| {
                Value::List(vec![
                    Value::from(i64::try_from(deadline).expect("an int of 64 bits")),
                    Value::from(target),
                    Value::from(per_wh),
                ])
            },
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/full_wh", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let actual = setup
            .context()
            .full_wh(index(call, "storage")?)
            .map(Value::from);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/reserve", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let actual = setup
            .context()
            .reserve(index(call, "storage")?)
            .map(|(wh, per_wh)| Value::List(vec![Value::from(wh), Value::from(per_wh)]));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/vehicle_value", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let actual = setup
            .context()
            .vehicle_value(index(call, "storage")?)
            .map(|value| Value::from(&value));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/actions", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let chosen = plan(call.arg("plan")?)?;
        let actual = setup
            .context()
            .actions(
                &chosen,
                index(call, "storage")?,
                call.arg("thinned")?.as_bool()?,
            )
            .map(|table| table_value(&table));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn terminal_energy_and_load_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/terminal_energy", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let final_soc = call.arg("final_soc_wh")?.to_f64s()?;
        let states = call
            .arg("states")?
            .as_list()?
            .iter()
            .map(|pair| {
                let pair = pair.as_list()?;
                Ok((pair[0].as_usize()?, number(&pair[1])?))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let actual = setup.context().terminal_energy(&final_soc, &states);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/load", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let without = call.arg("without_thermal")?.as_optional_usize()?;
        report.add(compare_outcome(call, setup.context().load(&sim, without)));
        Ok(())
    })?;
    replay("search/moves/load_from", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let chosen = plan(call.arg("plan")?)?;
        let initial = call
            .arg("initial_soc_wh")?
            .as_list()?
            .iter()
            .map(number)
            .collect::<Result<Vec<_>, Error>>()?;
        let sim = simulate(
            setup.problem,
            &chosen,
            index(call, "start_slot")?,
            Some(&initial),
            None,
            None,
        )
        .expect("the simulation of a plan");
        let without = call.arg("without_thermal")?.as_optional_usize()?;
        report.add(compare_outcome(call, setup.context().load(&sim, without)));
        Ok(())
    })?;
    replay("search/moves/add_end_value", |call, report| {
        let setup = Setup::of(&mut search, call, Some("default"))?;
        let mut curve = call.arg("curve")?.to_ndarray_f64()?;
        let final_soc = call.arg("final_soc")?.to_ndarray_f64()?;
        let outcome = setup.context().add_end_value(&mut curve, &final_soc);
        report.add(compare_outcome(call, outcome.map(|()| Value::Null)));
        report.add(call.compare_after("curve", &curve));
        Ok(())
    })
}

#[test]
fn plan_single_and_pair_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/plan_single", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let actual = setup
            .context()
            .plan_single(&chosen, &sim, index(call, "storage")?)
            .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("search/moves/plan_pair", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let actual = setup
            .context()
            .plan_pair(&chosen, &sim, index(call, "first")?, index(call, "second")?)
            .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn soc_grids_beyond_numpy_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/plan_single_settings", |call, report| {
        let mut setup = Setup::of(&mut search, call, None)?;
        setup.settings =
            search.settings_with(call.arg("settings")?.as_str()?, call.arg("changes")?)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let actual = setup
            .context()
            .plan_single(&chosen, &sim, index(call, "storage")?)
            .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn pair_corridors_beyond_numpy_match_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/plan_pair_settings", |call, report| {
        let mut setup = Setup::of(&mut search, call, None)?;
        setup.settings =
            search.settings_with(call.arg("settings")?.as_str()?, call.arg("changes")?)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let actual = setup
            .context()
            .plan_pair(&chosen, &sim, index(call, "first")?, index(call, "second")?)
            .map(|found| optional_plan_value(found.as_ref()));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn plan_thermal_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/moves/plan_thermal", |call, report| {
        let setup = Setup::of(&mut search, call, None)?;
        let chosen = plan(call.arg("plan")?)?;
        let sim = setup.simulate(&chosen);
        let time_limit_s = match call.arg("time_limit_s")? {
            Value::Null => None,
            value => Some(number(value)?),
        };
        let mut ctx = setup.context();
        let actual = ctx
            .plan_thermal(&chosen, &sim, index(call, "device")?, time_limit_s)
            .map(|found| {
                Value::map([
                    ("plan", found.as_ref().map_or(Value::Null, plan_value)),
                    ("clipped_slots", Value::from(ctx.clipped_slots as i64)),
                ])
            });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}
