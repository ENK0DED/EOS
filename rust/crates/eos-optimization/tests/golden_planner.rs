//! Replays the golden cases of `optimization/planner.py` and `optimization/solution.py`
//! (`parity/targets/optimizationplanner.py`).
//!
//! The tasks name a setup of the search cases; [`support::Search`] (the readers of the
//! search crate's tests) builds its problem, objective settings and search settings from
//! the recorded cases.

mod dates;
#[path = "../../eos-search/tests/support/mod.rs"]
mod support;

use dates::{context, datetime, encode_datetime, py};
use eos_emplan::emplan::ids::with_counted_uuids;
use eos_kernel::PlanningProblem;
use eos_kernel::simulate::simulate;
use eos_optimization::devicesabc::BatteryOperationMode;
use eos_optimization::grid::{Forecasts, TimeGrid};
use eos_optimization::planner::{PlanningRun, WarmStart, run_planning, signature_of};
use eos_optimization::solution::{
    Column, Frame, PlanningOutcome, battery_controls, battery_import_thresholds, battery_operation,
    check_output_names, json_dump, output_names, plan_from_frames, plan_from_instructions,
    planned_import_w, reserve_limited_slots, reserve_slots, solution_frames, vehicle_level,
    vehicle_operation,
};
use eos_optimization::task::{ComfortBand, PlanningTask, PlanningWarning, ThermalDeviceInfo};
use eos_optimization::{Error as OptError, Result as OptResult};
use eos_parity::{Call, Case, Error, Map, Report, Value};
use eos_pydantic::value::Value as Py;
use eos_search::search::StepClock;
use eos_search::settings::{SearchSettings, SearchSpace};
use eos_time::context::with_context;
use support::{Search, plan, plan_value};

/// A dump of `model_dump(mode="json")` as the recorder writes it.
fn golden(value: &Py) -> Result<Value, Error> {
    Ok(match value {
        Py::None => Value::Null,
        Py::Bool(flag) => Value::Bool(*flag),
        Py::Int(int) => Value::Int(
            int.as_i64()
                .ok_or_else(|| Error::Value("an int beyond 64 bits".into()))?,
        ),
        Py::Float(number) => Value::Float(*number),
        Py::Str(text) => Value::Str(text.clone()),
        Py::List(items) | Py::Tuple(items) => {
            Value::List(items.iter().map(golden).collect::<Result<_, _>>()?)
        }
        Py::Dict(dict) => {
            let mut map = Map::new();
            for (key, item) in dict.iter() {
                let Py::Str(key) = key else {
                    return Err(Error::Value(format!("a key {}", key.repr())));
                };
                map.insert(key.clone(), golden(item)?);
            }
            Value::Map(map)
        }
        other => return Err(Error::Value(format!("no golden form of {}", other.repr()))),
    })
}

fn strings(value: &Value) -> Result<Vec<String>, Error> {
    value
        .as_list()?
        .iter()
        .map(|item| Ok(item.as_str()?.to_owned()))
        .collect()
}

fn floats(value: &Value) -> Result<Vec<f64>, Error> {
    match value {
        Value::Array(_) => value.to_f64s(),
        _ => value.as_list()?.iter().map(Value::as_f64).collect(),
    }
}

/// The grid of recorded fields.
fn grid(value: &Value) -> Result<TimeGrid, Error> {
    Ok(TimeGrid {
        interval_seconds: value.get("interval_seconds")?.as_i64()?,
        start: datetime(value.get("start")?)?,
        observation: datetime(value.get("observation")?)?,
        origin: datetime(value.get("origin")?)?,
        first: value.get("first")?.as_i64()?,
        control_slots: value.get("control_slots")?.as_i64()?,
        requested_tail_slots: value.get("requested_tail_slots")?.as_i64()?,
        prediction_hours: value.get("prediction_hours")?.as_i64()?,
        configured_tail_slots: value.get("configured_tail_slots")?.as_i64()?,
    })
}

fn joined(control: &[f64], tail: &[f64]) -> Vec<f64> {
    control.iter().chain(tail).copied().collect()
}

/// An optional entry of the setup dict.
fn optional<'v>(setup: &'v Value, key: &str) -> Result<Option<&'v Value>, Error> {
    Ok(setup.as_map()?.get(key))
}

/// `_ids`: the first ids a setup names for a kind of device, else generated ones.
fn ids(setup: &Value, kind: &str, prefix: &str, count: usize) -> Result<Vec<String>, Error> {
    if !setup.is_null()
        && let Some(named) = optional(setup, "ids")?
        && let Some(names) = named.as_map()?.get(kind)
    {
        return Ok(strings(names)?.into_iter().take(count).collect());
    }
    Ok((1..=count).map(|n| format!("{prefix}{n}")).collect())
}

/// The planning task of a call (`make_task`).
fn task(
    search: &mut Search,
    call: &Call,
    schedules: &Value,
) -> Result<PlanningTask<'static>, Error> {
    let fields = call.arg("grid")?;
    make_task(
        search,
        call.arg("setup")?,
        grid(fields)?,
        call.arg("thermal")?,
        schedules,
    )
}

/// `make_task`.
fn make_task(
    search: &mut Search,
    setup: &Value,
    grid: TimeGrid,
    thermal_specs: &Value,
    schedules: &Value,
) -> Result<PlanningTask<'static>, Error> {
    let name = setup.get("problem")?.as_str()?;
    let problem: PlanningProblem = search.problem(name)?.clone();
    let objective = search
        .objective(name, setup.get("objective")?.as_str()?)?
        .settings()
        .clone();
    let settings = match setup.get("search")? {
        Value::Null => SearchSettings::default(),
        label => search.settings(label.as_str()?)?,
    };
    let space = match support::space(schedules)? {
        Some(space) => space,
        None => SearchSpace::anywhere(&problem).map_err(|e| Error::Value(e.to_string()))?,
    };
    let mut thermal = Vec::new();
    let sources = ids(setup, "heat_sources", "heatpump", problem.thermal.len())?;
    for (number, spec) in thermal_specs.as_list()?.iter().enumerate() {
        let params = problem.thermal[number].clone();
        let bands = spec
            .get("bands")?
            .as_list()?
            .iter()
            .map(|band| {
                let [low, target, high] = band.as_list()? else {
                    return Err(Error::Value("a band is three numbers".into()));
                };
                Ok(ComfortBand {
                    min_temperature_c: low.as_f64()?,
                    target_temperature_c: target.as_f64()?,
                    max_temperature_c: high.as_f64()?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let presence_probability = match spec.get("presence_probability")? {
            Value::Null => None,
            values => Some(
                values
                    .as_list()?
                    .iter()
                    .map(|v| {
                        if v.is_null() {
                            Ok(None)
                        } else {
                            v.as_f64().map(Some)
                        }
                    })
                    .collect::<Result<Vec<_>, Error>>()?,
            ),
        };
        let presence_comfort_weight = match spec.get("presence_comfort_weight")? {
            Value::Null => None,
            values => Some(floats(values)?),
        };
        thermal.push(ThermalDeviceInfo {
            source_id: sources[number].clone(),
            zone_id: format!("zone{}", number + 1),
            params,
            bands,
            comfort_eur_per_kh: 0.1,
            protection_eur_per_kh: 1.0,
            presence_probability,
            presence_comfort_weight,
        });
    }
    let forecasts = Forecasts {
        pv_wh: joined(&problem.pv_wh, &problem.tail_pv_wh),
        load_wh: joined(&problem.load_wh, &problem.tail_load_wh),
        price_per_wh: joined(
            &problem.import_price_per_wh,
            &problem.tail_import_price_per_wh,
        ),
        tariff_per_wh: joined(
            &problem.feed_in_tariff_per_wh,
            &problem.tail_feed_in_tariff_per_wh,
        ),
        control_slots: problem.slots(),
        midnight_series: None,
        tail_limited_by: match optional(setup, "tail_limited_by")? {
            Some(values) => strings(values)?,
            None => Vec::new(),
        },
        display_temperatures: None,
    };
    let pinned = match optional(setup, "pinned")? {
        Some(values) => values
            .as_list()?
            .iter()
            .map(Value::as_i64)
            .collect::<Result<_, _>>()?,
        None => vec![0; problem.appliances.len()],
    };
    let warnings = match optional(setup, "warnings")? {
        Some(values) => values
            .as_list()?
            .iter()
            .map(|w| {
                Ok(PlanningWarning::new(
                    w.get("code")?.as_str()?,
                    w.get("message")?.as_str()?,
                    strings(w.get("devices")?)?,
                ))
            })
            .collect::<Result<_, Error>>()?,
        None => Vec::new(),
    };
    Ok(PlanningTask {
        battery_ids: ids(setup, "batteries", "battery", problem.batteries.len())?,
        vehicle_ids: ids(setup, "vehicles", "ev", problem.vehicles.len())?,
        inverter_ids: ids(
            &Value::Null,
            "inverters",
            "inverter",
            problem.inverters.len(),
        )?,
        appliance_ids: ids(setup, "appliances", "dishwasher", problem.appliances.len())?,
        appliance_pinned_end_slots: pinned,
        thermal,
        appliance_inputs: Vec::new(),
        warnings,
        objective,
        search: settings,
        space,
        grid,
        forecasts,
        problem,
    })
}

/// A frame as the recorder writes it.
fn frame_value(frame: &Frame) -> Result<Value, Error> {
    let index = frame
        .index
        .iter()
        .map(|dt| Ok(Value::Str(dt.isoformat('T').map_err(py)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    let mut columns = Map::new();
    for (name, column) in &frame.columns {
        let values = match column {
            Column::Floats(values) => values.iter().map(|&v| Value::Float(v)).collect(),
            Column::Optional(values) => values
                .iter()
                .map(|v| v.map_or(Value::Null, Value::Float))
                .collect(),
        };
        columns.insert(name.clone(), Value::List(values));
    }
    Ok(Value::map([
        ("index", Value::List(index)),
        ("columns", Value::Map(columns)),
    ]))
}

fn opt_err(error: OptError) -> Error {
    Error::Value(format!("{}: {}", error.class, error.message))
}

/// `_read_back`: `"plan"` for a plan read back equal to the plan, else the plan read.
fn read_back(plan: &eos_kernel::Plan, read: &eos_kernel::Plan) -> Value {
    fn same<T: PartialEq + Copy>(
        a: &eos_numeric::NdArray<T>,
        b: &eos_numeric::NdArray<T>,
        nan: fn(T) -> bool,
    ) -> bool {
        a.shape() == b.shape()
            && a.as_slice()
                .iter()
                .zip(b.as_slice())
                .all(|(&x, &y)| x == y || (nan(x) && nan(y)))
    }
    let float =
        |a: &eos_numeric::NdArray<f64>, b: &eos_numeric::NdArray<f64>| same(a, b, f64::is_nan);
    let equal = float(&plan.battery_grid_charge, &read.battery_grid_charge)
        && float(&plan.battery_discharge_limit, &read.battery_discharge_limit)
        && float(&plan.battery_pv_charge, &read.battery_pv_charge)
        && float(&plan.battery_export, &read.battery_export)
        && float(&plan.vehicle_charge, &read.vehicle_charge)
        && same(&plan.appliance_starts, &read.appliance_starts, |_| false)
        && float(&plan.thermal_heat_w, &read.thermal_heat_w);
    if equal {
        Value::from("plan")
    } else {
        plan_value(read)
    }
}

/// The recorded form of an outcome (`_outcome`).
fn outcome_value(outcome: &PlanningOutcome<'_>) -> Result<OptResult<Value>, Error> {
    let task = &outcome.task;
    let frames = solution_frames(task, &outcome.plan, &outcome.result);
    let (solution_frame, prediction_frame) = match frames {
        Ok(frames) => frames,
        Err(error) => return Ok(Err(error)),
    };
    let optimization = &outcome.optimization_solution;
    let encode = |dt: Option<&eos_time::datetime::DateTime>| -> Result<Value, Error> {
        match dt {
            Some(dt) => encode_datetime(dt).map_err(py),
            None => Ok(Value::Null),
        }
    };
    let mut fitness = optimization.fitness_score.clone();
    fitness.sort_by(f64::total_cmp);
    let heat: Vec<(String, Vec<f64>)> = task
        .thermal
        .iter()
        .enumerate()
        .map(|(number, info)| {
            let shape = outcome.plan.thermal_heat_w.shape();
            let slots = shape.get(1).copied().unwrap_or(0);
            let data = outcome.plan.thermal_heat_w.as_slice();
            (
                info.source_id.clone(),
                data[number * slots..(number + 1) * slots].to_vec(),
            )
        })
        .collect();
    let from_frames = match plan_from_frames(task, &solution_frame, Some(&prediction_frame)) {
        Ok(plan) => plan,
        Err(error) => return Ok(Err(error)),
    };
    let from_instructions =
        match plan_from_instructions(task, &outcome.energy_management_plan, Some(&heat)) {
            Ok(plan) => plan,
            Err(error) => return Ok(Err(error)),
        };
    let thermal_plans = outcome
        .thermal_plans
        .iter()
        .map(|plan| golden(&json_dump(plan).map_err(opt_err)?))
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(Ok(Value::map([
        ("plan", plan_value(&outcome.plan)),
        (
            "solution",
            golden(&json_dump(&outcome.solution).map_err(opt_err)?)?,
        ),
        (
            "optimization_solution",
            Value::map([
                ("id", Value::from(optimization.id.as_str())),
                ("generated_at", encode(Some(&optimization.generated_at))?),
                (
                    "comment",
                    optimization
                        .comment
                        .as_deref()
                        .map_or(Value::Null, Value::from),
                ),
                ("valid_from", encode(optimization.valid_from.as_ref())?),
                ("valid_until", encode(optimization.valid_until.as_ref())?),
                (
                    "total_losses_energy_wh",
                    Value::Float(optimization.total_losses_energy_wh),
                ),
                (
                    "total_revenues_amt",
                    Value::Float(optimization.total_revenues_amt),
                ),
                (
                    "total_costs_amt",
                    Value::Float(optimization.total_costs_amt),
                ),
                (
                    "fitness_score",
                    Value::List(fitness.into_iter().map(Value::Float).collect()),
                ),
                ("prediction", frame_value(&optimization.prediction)?),
                ("solution", frame_value(&optimization.solution)?),
            ]),
        ),
        (
            "energy_management_plan",
            golden(&json_dump(&outcome.energy_management_plan).map_err(opt_err)?)?,
        ),
        ("thermal_plans", Value::List(thermal_plans)),
        ("plan_from_frames", read_back(&outcome.plan, &from_frames)),
        (
            "plan_from_instructions",
            read_back(&outcome.plan, &from_instructions),
        ),
    ])))
}

fn replay_run(search: &mut Search, call: &Call) -> Result<OptResult<Value>, Error> {
    let _ = call.aliases();
    let (ctx, _files) = context(call)?;
    let task = task(search, call, call.arg("schedules")?)?;
    let changed = strings(call.arg("changed_devices")?)?;
    let previous = match call.arg("previous")? {
        Value::Null => None,
        previous => {
            let mut signature = signature_of(&task);
            if !previous.get("same")?.as_bool()? {
                signature.interval_seconds += 1;
            }
            Some(WarmStart {
                plan: plan(previous.get("plan")?)?,
                start: datetime(previous.get("start")?)?,
                interval_seconds: previous.get("interval_seconds")?.as_i64()?,
                signature,
            })
        }
    };
    let ttl = call.arg("plan_ttl_seconds")?.as_i64()?;
    let clock = floats(call.arg("clock")?)?;
    let mut clock = StepClock::new(clock[0], clock[1]);
    with_context(ctx, || {
        with_counted_uuids(|| {
            let (outcome, messages) = eos_log::capture(eos_log::Level::Info, || {
                run_planning(
                    task,
                    PlanningRun {
                        previous: previous.as_ref(),
                        changed_devices: &changed,
                        plan_ttl_seconds: ttl,
                        clock: Some(&mut clock),
                    },
                )
            });
            // The messages of the reference are not recorded. A plan of other devices or
            // another grid is named as ignored, like there.
            let other = call.arg("previous").is_ok_and(|previous| {
                previous
                    .get("same")
                    .and_then(Value::as_bool)
                    .is_ok_and(|same| !same)
            });
            let ignored = messages.iter().any(|entry| {
                entry.module == "optimization.planner"
                    && entry.level == eos_log::Level::Info
                    && entry.message
                        == "Warm start ignored: the devices, horizon or slot duration changed."
            });
            assert_eq!(ignored, other && outcome.is_ok(), "{}", call.label);
            match outcome {
                Ok(outcome) => outcome_value(&outcome),
                Err(error) => Ok(Err(error)),
            }
        })
    })
}

#[test]
fn run_planning_cases() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/run_planning")?.calls {
        let outcome = replay_run(&mut search, call)?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn battery_operation_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/battery_operation")?.calls {
        let arg = |name: &str| call.arg(name).and_then(Value::as_f64);
        let outcome = battery_operation(
            arg("g")?,
            arg("d")?,
            arg("p")?,
            arg("e")?,
            call.arg("carries_pv_limit")?.as_bool()?,
        )
        .map(|(mode, factor): (BatteryOperationMode, f64)| {
            Value::list([Value::from(mode.as_str()), Value::Float(factor)])
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn battery_controls_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/battery_controls")?.calls {
        let outcome = battery_controls(call.arg("mode")?.as_str()?, call.arg("factor")?.as_f64()?)
            .map(|(g, d, p, e)| Value::list([g, d, p, e]));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn vehicle_operation_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/vehicle_operation")?.calls {
        let (mode, factor) = vehicle_operation(call.arg("level")?.as_f64()?);
        report.add(call.compare_result(Value::list([
            Value::from(mode.as_str()),
            Value::Float(factor),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn vehicle_level_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/vehicle_level")?.calls {
        let outcome = vehicle_level(call.arg("mode")?.as_str()?, call.arg("factor")?.as_f64()?);
        report.add(call.compare_outcome(outcome.map(Value::Float)));
    }
    report.finish();
    Ok(())
}
mod request;

/// `thermal_inputs` without presence: per thermal device the bands of the comfort range.
fn thermal_inputs(problem: &PlanningProblem) -> Value {
    Value::list(problem.thermal.iter().map(|unit| {
        let bands = unit
            .comfort_min_c()
            .iter()
            .zip(unit.comfort_max_c())
            .map(|(&low, &high)| Value::list([low, (low + high) / 2.0, high]));
        Value::map([
            ("bands", Value::list(bands)),
            ("presence_probability", Value::Null),
            ("presence_comfort_weight", Value::Null),
        ])
    }))
}

/// The task of a setup with the ids of the call (`names`).
fn named_task(search: &mut Search, call: &Call) -> Result<PlanningTask<'static>, Error> {
    let setup = call.arg("setup")?;
    let problem = search.problem(setup.get("problem")?.as_str()?)?;
    let Value::Map(mut fields) = setup.clone() else {
        return Err(Error::Value("a setup is a dict".into()));
    };
    fields.insert("ids".to_owned(), call.arg("names")?.clone());
    let thermal = thermal_inputs(problem);
    let grid = grid(call.arg("grid")?)?;
    make_task(search, &Value::Map(fields), grid, &thermal, &Value::Null)
}

#[test]
fn output_names_cases() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/output_names")?.calls {
        // The start, the observation time and the origin of the grid are one object.
        let _ = call.aliases();
        let (ctx, _files) = context(call)?;
        let task = with_context(ctx, || named_task(&mut search, call))?;
        let tables = output_names(&task).into_iter().map(|(table, names)| {
            let pairs = names
                .into_iter()
                .map(|(device, name)| Value::list([Value::from(device), Value::from(name)]));
            (table, Value::list(pairs))
        });
        report.add(call.compare_result(Value::map(tables)));
    }
    for call in &Case::load("optimization/planner/check_output_names")?.calls {
        let _ = call.aliases();
        let (ctx, _files) = context(call)?;
        let task = with_context(ctx, || named_task(&mut search, call))?;
        report.add(call.compare_outcome(check_output_names(&task).map(|()| Value::Null)));
    }
    report.finish();
    Ok(())
}

fn flags(rows: &[Vec<bool>], slots: usize) -> Value {
    let values: Vec<bool> = rows.iter().flatten().copied().collect();
    Value::Array(eos_parity::Array::from_bool(&[rows.len(), slots], &values))
}

#[test]
fn reserve_cases() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut report = Report::new();
    for call in &Case::load("optimization/planner/reserve_slots")?.calls {
        let problem = search.problem_of(call)?;
        report.add(
            call.compare_outcome(reserve_slots(problem).map(|rows| flags(&rows, problem.slots()))),
        );
    }
    for file in [
        "optimization/planner/reserve_limited_slots",
        "optimization/planner/planned_import_w",
        "optimization/planner/battery_import_thresholds",
    ] {
        for call in &Case::load(file)?.calls {
            let problem = search.problem_of(call)?;
            let chosen = plan(call.arg("plan")?)?;
            let simulation = simulate(problem, &chosen, 0, None, None, None)
                .map_err(|e| Error::Value(e.to_string()))?;
            let outcome = match file {
                "optimization/planner/reserve_limited_slots" => {
                    reserve_limited_slots(problem, &chosen, &simulation)
                        .map(|rows| flags(&rows, problem.slots()))
                }
                "optimization/planner/planned_import_w" => {
                    planned_import_w(problem, &chosen, &simulation).map(|values| {
                        Value::Array(eos_parity::Array::from_f64(&[values.len()], &values))
                    })
                }
                _ => battery_import_thresholds(problem, &chosen, &simulation).map(|rows| {
                    Value::list(rows.iter().map(|row| {
                        Value::list(row.iter().map(|v| v.map_or(Value::Null, Value::Float)))
                    }))
                }),
            };
            report.add(call.compare_outcome(outcome));
        }
    }
    report.finish();
    Ok(())
}
