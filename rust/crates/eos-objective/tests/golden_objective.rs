//! Replays the golden cases of `objective.py`.
//!
//! The cases of `Objective` name their setup (problem and settings) and their plans; see
//! [`support::Setups`].

mod support;

use std::collections::BTreeMap;

use eos_kernel::core::BatchPlanArrays;
use eos_kernel::simulate::{
    initial_state, kernel_arguments, plan_arrays, shared_thermal_load, simulate, simulate_thermal,
};
use eos_kernel::{Plan, PlanningProblem, SimulationResult};
use eos_numeric::{NdArray, View2};
use eos_objective::objective::{
    FullChargeTarget, N_PARTS, Objective, ObjectiveBatch, ObjectiveBreakdown, ObjectiveSettings,
    PartsInputs, RunTotals, TerminalValueSettings, ThermalObjectiveSettings, VehicleTarget,
    best_uncovered_prices, break_even_unit_cost, comfort_slot_cost, evaluate_plans,
    expected_electric_w, expected_slot_electric_w, heat_shortfall_eur, heat_value_per_wh,
    held_full_charge_soc, objective_parts, stored_energy_value, thermal_comfort_cost,
    value_segments,
};
use eos_objective::terminalvalue::ValueCurve;
use eos_parity::{Call, Error, Value};
use support::kernel::common::{thermal_data_value, thermal_value};
use support::{
    Setups, batch_value, breakdown_value, common, compare_error, compare_outcome, curve_fields,
    curve_value, full_charge_target_value, int, number, objective_settings,
    objective_settings_value, replay, terminal_settings_value, thermal_settings_value,
    vehicle_target, vehicle_target_value,
};

/// Returns the problem and settings a call names.
fn setup(call: &Call) -> Result<(String, String), Error> {
    Ok((
        call.arg("problem")?.as_str()?.to_owned(),
        call.arg("settings")?.as_str()?.to_owned(),
    ))
}

/// Returns an optional argument of a call, the default where it was not passed.
fn optional<'a>(call: &'a Call, name: &str) -> Option<&'a Value> {
    call.args().get(name)
}

/// Returns the recorded form of the problem fields of the reference that the port shows
/// in its own form.
fn problem_value(problem: &PlanningProblem) -> Value {
    let floats = |values: &Vec<f64>| Value::from(values.as_slice());
    let optional = |limit: Option<f64>| limit.map_or(Value::Null, Value::from);
    Value::map([
        ("slot_duration_h", Value::from(problem.slot_duration_h)),
        ("pv_wh", floats(&problem.pv_wh)),
        ("load_wh", floats(&problem.load_wh)),
        ("import_price_per_wh", floats(&problem.import_price_per_wh)),
        (
            "feed_in_tariff_per_wh",
            floats(&problem.feed_in_tariff_per_wh),
        ),
        (
            "appliance_cycles",
            Value::list(problem.appliance_cycles.iter().map(|&cycles| int(cycles))),
        ),
        (
            "grid",
            Value::map([
                ("import_limit_w", optional(problem.grid.import_limit_w)),
                ("export_limit_w", optional(problem.grid.export_limit_w)),
            ]),
        ),
        (
            "first_slot_fraction",
            Value::from(problem.first_slot_fraction),
        ),
        ("direct_marketing", Value::from(problem.direct_marketing)),
        ("tail_pv_wh", floats(&problem.tail_pv_wh)),
        ("tail_load_wh", floats(&problem.tail_load_wh)),
        (
            "tail_import_price_per_wh",
            floats(&problem.tail_import_price_per_wh),
        ),
        (
            "tail_feed_in_tariff_per_wh",
            floats(&problem.tail_feed_in_tariff_per_wh),
        ),
        ("load_margin_wh", floats(&problem.load_margin_wh)),
    ])
}

#[test]
fn problems_with_a_tail_are_their_base_problems_with_the_tail() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/problem", |call, report| {
        let problem = setups.problem(call.arg("name")?.as_str()?)?;
        let recorded = call.result().expect("a problem is built");
        for (field, value) in problem_value(problem).as_map()? {
            report.add(call.compare_result_entry(field, value.clone()));
        }
        let devices = problem.thermal.iter().map(|unit| {
            let mut actual = thermal_value(unit);
            // The recorded device has its cache of arrays filled.
            if let Value::Map(fields) = &mut actual {
                fields.insert("_arrays".to_owned(), thermal_data_value(&unit.arrays()));
            }
            actual
        });
        report.add(call.compare_result_entry("thermal", Value::list(devices)));
        for devices in ["batteries", "vehicles", "inverters", "appliances"] {
            call.skip_result_entry(
                devices,
                "the devices of the base problem, read by the readers of eos-models and \
                 replayed in kernel/problem/scenario; the number of devices is checked below",
            );
            let count = match devices {
                "batteries" => problem.batteries.len(),
                "vehicles" => problem.vehicles.len(),
                "inverters" => problem.inverters.len(),
                _ => problem.appliances.len(),
            };
            assert_eq!(
                recorded.get(devices)?.as_list()?.len(),
                count,
                "{}",
                call.place()
            );
        }
        Ok(())
    })
}

#[test]
fn settings_are_read_as_recorded() -> Result<(), Error> {
    replay("objective/objective/settings", |call, report| {
        let recorded = call.result().expect("settings are recorded");
        let actual = objective_settings(recorded)?
            .map_or(Value::Null, |settings| objective_settings_value(&settings));
        report.add(call.compare_result(actual));
        Ok(())
    })
}

/// Returns what the constructor prepared, as the target records it.
fn state_value(objective: &Objective<'_>) -> Value {
    Value::map([
        ("battery_columns", Value::from(objective.battery_columns())),
        ("has_full_charge", Value::from(objective.has_full_charge())),
        ("reserve_pct", Value::from(objective.reserve_pct())),
        ("vehicle_columns", Value::from(objective.vehicle_columns())),
        (
            "vehicle_segments",
            Value::list(objective.vehicle_segments().iter().map(Value::from)),
        ),
        ("vehicle_values", Value::from(objective.vehicle_values())),
        ("curve", curve_fields(objective.curve())),
        (
            "heat_value",
            Value::list(objective.heat_values().iter().copied()),
        ),
        ("break_even_best", Value::from(objective.break_even_best())),
    ])
}

#[test]
fn objective_state_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/objective_state", |call, report| {
        let (problem, settings) = setup(call)?;
        let actual = setups.build(&problem, &settings)?;
        report.add(compare_outcome(
            call,
            actual.map(|objective| state_value(&objective)),
        ));
        Ok(())
    })
}

#[test]
fn objective_curve_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/curve", |call, report| {
        report.add(call.compare_result(curve_fields(setups.of(call)?.curve())));
        Ok(())
    })
}

/// Returns a simulation result with a state of charge of another shape, as `_reshaped` of
/// the target.
fn reshaped(result: &SimulationResult, reshape: &str) -> Result<SimulationResult, Error> {
    let mut changed = result.clone();
    let reshape_to = |array: &NdArray<f64>, shape: &[usize]| {
        NdArray::from_vec(shape, array.as_slice().to_vec()).expect("the same elements")
    };
    let vehicles = &result.vehicle_soc_pct;
    let [count, slots] = [vehicles.shape()[0], vehicles.shape()[1]];
    match reshape {
        "" => {}
        "soc of one value" => changed.soc_pct = NdArray::filled(&[1], 0.0),
        "soc of no dimension" => changed.soc_pct = NdArray::filled(&[], 0.0),
        "soc with a leading axis" => {
            changed.soc_pct = reshape_to(
                &result.soc_pct,
                &[[1].as_slice(), result.soc_pct.shape()].concat(),
            );
        }
        "vehicle soc of one dimension" => {
            changed.vehicle_soc_pct = if count > 0 {
                NdArray::from_vec(&[slots], vehicles.as_slice()[..slots].to_vec()).expect("one row")
            } else {
                NdArray::filled(&[slots], 50.0)
            };
        }
        "vehicle soc of no dimension" => changed.vehicle_soc_pct = NdArray::filled(&[], 40.0),
        "vehicle soc with a leading axis of 2" => {
            changed.vehicle_soc_pct = NdArray::from_vec(
                &[2, count, slots],
                [vehicles.as_slice(), vehicles.as_slice()].concat(),
            )
            .expect("two copies");
        }
        other => return Err(Error::Value(format!("an unknown reshape {other}"))),
    }
    Ok(changed)
}

/// Simulates a plan from slot 0, or from a later slot with the state a run from slot 0
/// reached there, and evaluates the result, as `objective.evaluate` of the target does.
fn evaluate_call(
    setups: &mut Setups,
    call: &Call,
) -> Result<Result<ObjectiveBreakdown, eos_objective::Error>, Error> {
    let (problem_name, settings) = setup(call)?;
    let objective = setups.objective(&problem_name, &settings)?;
    let problem = setups.problem(&problem_name)?;
    let plan = setups.plan(&problem_name, call.arg("plan")?)?;
    let start_slot = optional(call, "start_slot").map_or(Ok(0), Value::as_usize)?;
    let history = optional(call, "history").map_or(Ok(true), Value::as_bool)?;
    let full = simulate(problem, &plan, 0, None, None, None).expect("a plan of a valid problem");
    if start_slot == 0 {
        let Some(reshape) = optional(call, "reshape").map(Value::as_str).transpose()? else {
            return Ok(objective.evaluate(&plan, &full, None));
        };
        return Ok(objective.evaluate(&plan, &reshaped(&full, reshape)?, None));
    }
    let storages = full.soc_wh.shape()[0];
    let soc: Vec<f64> = if start_slot == problem.slots() {
        full.final_soc_wh.clone()
    } else {
        (0..storages)
            .map(|storage| full.soc_wh[[storage, start_slot]])
            .collect()
    };
    let thermal = full
        .thermal
        .as_ref()
        .map(|thermal| thermal.state_at(start_slot).expect("a simulated slot"));
    let result = simulate(
        problem,
        &plan,
        start_slot,
        Some(&soc),
        thermal.as_ref(),
        None,
    )
    .expect("a partial run of a valid problem");
    let rows = full.soc_pct.shape()[0];
    let width = full.soc_pct.shape()[1];
    let earlier: Vec<f64> = (0..rows)
        .flat_map(|row| full.soc_pct.as_slice()[row * width..row * width + start_slot].to_vec())
        .collect();
    let earlier = NdArray::from_vec(&[rows, start_slot], earlier).expect("rows of the slots");
    Ok(objective.evaluate(&plan, &result, history.then_some(&earlier)))
}

#[test]
fn evaluate_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/evaluate", |call, report| {
        let actual = evaluate_call(&mut setups, call)?;
        report.add(compare_outcome(
            call,
            actual.map(|parts| breakdown_value(&parts)),
        ));
        Ok(())
    })
}

/// Returns the plans of a batch call.
fn batch_plans(setups: &mut Setups, call: &Call, shared_heat: bool) -> Result<Vec<Plan>, Error> {
    let problem = call.arg("problem")?.as_str()?.to_owned();
    let shared_heat =
        shared_heat || optional(call, "shared_heat").map_or(Ok(false), Value::as_bool)?;
    setups.plans(&problem, call, shared_heat)
}

#[test]
fn evaluate_batch_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/evaluate_batch", |call, report| {
        let plans = batch_plans(&mut setups, call, false)?;
        let objective = setups.of(call)?;
        let actual = objective.evaluate_batch(&plans);
        report.add(compare_outcome(
            call,
            actual.map(|batch| batch_value(&batch)),
        ));
        Ok(())
    })
}

#[test]
fn evaluate_each_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/evaluate_each", |call, report| {
        let plans = batch_plans(&mut setups, call, false)?;
        let objective = setups.of(call)?;
        let actual = objective.evaluate_each(&plans);
        report.add(compare_outcome(
            call,
            actual.map(|batch| batch_value(&batch)),
        ));
        Ok(())
    })
}

/// Returns `np.stack` of one array of every plan: `(plans, rows, slots)`.
fn stack(views: &[View2<'_, f64>], rows: usize, slots: usize) -> NdArray<f64> {
    let mut values = Vec::with_capacity(views.len() * rows * slots);
    for view in views {
        for row in 0..rows {
            values.extend_from_slice(view.row(row));
        }
    }
    NdArray::from_vec(&[views.len(), rows, slots], values).expect("plans of one shape")
}

#[test]
fn evaluate_plans_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/evaluate_plans", |call, report| {
        let plans = batch_plans(&mut setups, call, true)?;
        let objective = setups.of(call)?;
        let problem = objective.problem();
        let arrays: Vec<_> = plans
            .iter()
            .map(|plan| plan_arrays(problem, plan).expect("a valid plan"))
            .collect();
        let count = plans.len();
        let slots = problem.slots();
        let batteries = problem.batteries.len();
        let cycles = arrays
            .iter()
            .map(|plan| plan.plan_starts.columns())
            .max()
            .unwrap_or(1);
        let appliances = problem.appliances.len();
        let mut starts = NdArray::filled(&[count, appliances, cycles.max(1)], -1_i64);
        for (position, plan) in arrays.iter().enumerate() {
            for appliance in 0..appliances {
                for (cycle, &start) in plan.plan_starts.row(appliance).iter().enumerate() {
                    starts[[position, appliance, cycle]] = start;
                }
            }
        }
        macro_rules! stacked {
            ($field:ident, $rows:expr) => {
                stack(
                    &arrays.iter().map(|plan| plan.$field).collect::<Vec<_>>(),
                    $rows,
                    slots,
                )
            };
        }
        let grid_charge = stacked!(plan_grid_charge, batteries);
        let discharge_limit = stacked!(plan_discharge_limit, batteries);
        let pv_charge = stacked!(plan_pv_charge, batteries);
        let export = stacked!(plan_export, batteries);
        let vehicle_charge = stacked!(plan_vehicle_charge, problem.vehicles.len());
        let load = shared_thermal_load(problem, &plans)
            .expect("plans of a valid problem")
            .expect("one shared heat plan");
        let mut inputs = kernel_arguments(problem, Some(&load)).expect("a valid problem");
        let flat = NdArray::filled(&[1], 0.0);
        let scalar = NdArray::filled(&[], 0.0);
        let mut pv_charge = pv_charge;
        let mut parts_shape = vec![count, N_PARTS];
        match optional(call, "variant").map(Value::as_str).transpose()? {
            None | Some("plain") => {}
            Some("flat s_tables") => inputs.s_tables = &flat,
            Some("scalar s_fields") => inputs.s_fields = &scalar,
            Some("pv trailing") => {
                let shape = [pv_charge.shape(), &[1]].concat();
                pv_charge = NdArray::from_vec(&shape, pv_charge.as_slice().to_vec())
                    .expect("the same elements");
            }
            Some("pv of two dimensions") => pv_charge = NdArray::filled(&[1, 1], 0.0),
            Some("parts width 2") => parts_shape.push(2),
            Some("parts width 0") => parts_shape.push(0),
            Some(other) => return Err(Error::Value(format!("an unknown variant {other}"))),
        }
        let batch = BatchPlanArrays {
            plans_grid_charge: &grid_charge,
            plans_discharge_limit: &discharge_limit,
            plans_pv_charge: &pv_charge,
            plans_export: &export,
            plans_vehicle_charge: &vehicle_charge,
            plans_starts: &starts,
        };
        let mut parts = NdArray::filled(&parts_shape, 0.25);
        let actual = evaluate_plans(
            &initial_state(problem).expect("a valid problem"),
            &inputs,
            &batch,
            &objective.parts_inputs(),
            &mut parts,
        );
        report.add(compare_outcome(call, actual.map(|()| &parts)));
        Ok(())
    })
}

#[test]
fn terminal_energy_and_credit_match_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/terminal_energy_wh", |call, report| {
        let final_soc = call.arg("final_soc_wh")?.to_f64s()?;
        report.add(compare_outcome(
            call,
            setups.of(call)?.terminal_energy_wh(&final_soc),
        ));
        Ok(())
    })?;
    replay("objective/objective/terminal_credit", |call, report| {
        let final_soc = call.arg("final_soc_wh")?.to_f64s()?;
        report.add(compare_outcome(
            call,
            setups.of(call)?.terminal_credit(&final_soc),
        ));
        Ok(())
    })?;
    replay(
        "objective/objective/terminal_credit_many",
        |call, report| {
            let final_soc = call.arg("final_soc_wh")?.to_ndarray_f64()?;
            let actual = setups.of(call)?.terminal_credit_many(&final_soc);
            report.add(compare_outcome(
                call,
                actual.as_ref().map(Value::from).map_err(Clone::clone),
            ));
            Ok(())
        },
    )
}

#[test]
fn thermal_accessors_match_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay(
        "objective/objective/heat_value_per_wh_of_device",
        |call, report| {
            let device = call.arg("device")?.as_usize()?;
            report.add(compare_outcome(
                call,
                setups.of(call)?.heat_value_per_wh(device),
            ));
            Ok(())
        },
    )?;
    replay(
        "objective/objective/thermal_terminal_eur",
        |call, report| {
            let device = call.arg("device")?.as_usize()?;
            let temperatures = call.arg("final_temperature_c")?.to_f64s()?;
            let actual = setups.of(call)?.thermal_terminal_eur(device, &temperatures);
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )?;
    replay("objective/objective/thermal_prices", |call, report| {
        report.add(call.compare_result(common::pair(setups.of(call)?.thermal_prices())));
        Ok(())
    })?;
    replay("objective/objective/thermal_penalties", |call, report| {
        let (problem_name, _) = setup(call)?;
        let plan = setups.plan(&problem_name, call.arg("plan")?)?;
        let objective = setups.of(call)?;
        let thermal = simulate_thermal(objective.problem(), &plan, 0, None)
            .expect("a plan of a valid problem");
        let actual = objective
            .thermal_penalties(&thermal)
            .map(|(comfort, protection, terminal)| Value::list([comfort, protection, terminal]));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn battery_accessors_match_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay(
        "objective/objective/break_even_cost_per_level",
        |call, report| {
            let battery = call.arg("battery")?.as_usize()?;
            let actual = setups.of(call)?.break_even_cost_per_level(battery);
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )?;
    replay("objective/objective/full_charge_target", |call, report| {
        let battery = call.arg("battery")?.as_usize()?;
        let actual = setups.of(call)?.full_charge_target(battery).map(|target| {
            target.map_or(Value::Null, |(pct, deadline)| {
                Value::list([Value::from(pct), int_value(deadline)])
            })
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("objective/objective/has_reserve", |call, report| {
        report.add(call.compare_result(setups.of(call)?.has_reserve()));
        Ok(())
    })?;
    replay("objective/objective/reserve_wh", |call, report| {
        let battery = call.arg("battery")?.as_usize()?;
        report.add(compare_outcome(call, setups.of(call)?.reserve_wh(battery)));
        Ok(())
    })?;
    replay("objective/objective/reserve_miss_per_wh", |call, report| {
        let battery = call.arg("battery")?.as_usize()?;
        report.add(compare_outcome(
            call,
            setups.of(call)?.reserve_miss_per_wh(battery),
        ));
        Ok(())
    })?;
    replay("objective/objective/full_charge_window", |call, report| {
        let battery = call.arg("battery")?.as_usize()?;
        report.add(compare_outcome(
            call,
            setups.of(call)?.full_charge_window(battery).map(int_value),
        ));
        Ok(())
    })
}

/// Returns an int of an accessor as the codec writes it: the int of 64 bits it is in every
/// setup.
fn int_value(value: i128) -> Value {
    Value::from(i64::try_from(value).expect("an int of 64 bits"))
}

#[test]
fn settings_compare_as_python() -> Result<(), Error> {
    // A tuple of floats, recorded as a list.
    let rates = |value: &Value| -> Result<Vec<f64>, Error> {
        value.as_list()?.iter().map(Value::as_f64).collect()
    };
    replay("objective/objective/settings_equal", |call, report| {
        let mut changed = TerminalValueSettings::default();
        for (name, value) in call.arg("changes")?.as_map()? {
            match name.as_str() {
                "appliance_estimate_tail_wh" => {
                    changed.appliance_estimate_tail_wh = Some(value.to_f64s()?);
                }
                "appliance_estimate_window_wh" => {
                    changed.appliance_estimate_window_wh = Some(value.to_f64s()?);
                }
                "window_slots" => changed.window_slots = value.as_i64()?,
                "mode" => value.as_str()?.clone_into(&mut changed.mode),
                "fixed_price_per_wh" => changed.fixed_price_per_wh = value.as_f64()?,
                "lookahead" => changed.lookahead = value.as_bool()?,
                "tail_charge_rates" => changed.tail_charge_rates = rates(value)?,
                "tail_export_rates" => changed.tail_export_rates = rates(value)?,
                "tail_pv_charge_switchable" => {
                    changed.tail_pv_charge_switchable = value.as_bool()?;
                }
                other => return Err(Error::Value(format!("an unknown field {other}"))),
            }
        }
        let actual = if call.arg("in_objective")?.as_bool()? {
            ObjectiveSettings::default()
                == ObjectiveSettings {
                    terminal_value: changed,
                    ..ObjectiveSettings::default()
                }
        } else {
            TerminalValueSettings::default() == changed
        };
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn accessors_take_large_indices_as_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/large_index", |call, report| {
        let objective = setups.of(call)?;
        let index: usize = call
            .arg("index")?
            .as_str()?
            .parse()
            .map_err(|_| Error::Value("an index of 64 bits".to_owned()))?;
        let actual = match call.arg("accessor")?.as_str()? {
            "vehicle_value" => objective.vehicle_value(index).map(Value::from),
            "heat_value_per_wh" => objective.heat_value_per_wh(index).map(Value::from),
            "thermal_terminal_eur" => objective
                .thermal_terminal_eur(index, &[20.0, 20.0])
                .map(Value::from),
            "reserve_wh" => objective.reserve_wh(index).map(Value::from),
            "reserve_miss_per_wh" => objective.reserve_miss_per_wh(index).map(Value::from),
            other => return Err(Error::Value(format!("an unknown accessor {other}"))),
        };
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn accessors_read_large_deadlines_as_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/large_deadlines", |call, report| {
        let problem = setups.problem(call.arg("problem")?.as_str()?)?;
        let deadline = call.arg("deadline")?.as_i64()?;
        let settings = ObjectiveSettings {
            full_charge_targets: vec![
                Some(FullChargeTarget {
                    target_soc_pct: 100.0,
                    deadline_slot: deadline,
                    hold_slots: deadline,
                });
                problem.batteries.len()
            ],
            vehicle_targets: vec![
                Some(VehicleTarget {
                    deadline_slot: Some(deadline),
                    ..VehicleTarget::new(110.0)
                });
                problem.vehicles.len()
            ],
            ..ObjectiveSettings::default()
        };
        let text = |value: Option<i128>| value.map_or(Value::Null, |v| Value::from(v.to_string()));
        let actual = Objective::new(problem, Some(settings)).and_then(|objective| {
            let pair = |found: Option<(f64, Option<i128>)>| {
                found.map_or(Value::Null, |(pct, deadline)| {
                    Value::list([Value::from(pct), text(deadline)])
                })
            };
            Ok(Value::map([
                (
                    "full_charge_target",
                    pair(
                        objective
                            .full_charge_target(0)?
                            .map(|(pct, d)| (pct, Some(d))),
                    ),
                ),
                (
                    "full_charge_window",
                    text(Some(objective.full_charge_window(0)?)),
                ),
                ("vehicle_target", pair(objective.vehicle_target(0)?)),
                ("vehicle_deadline", text(objective.vehicle_deadline(0)?)),
            ]))
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn vehicle_accessors_match_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    let deadline_value = |deadline: Option<i128>| deadline.map_or(Value::Null, int_value);
    replay("objective/objective/vehicle_target", |call, report| {
        let vehicle = call.arg("vehicle")?.as_usize()?;
        let actual = setups.of(call)?.vehicle_target(vehicle).map(|target| {
            target.map_or(Value::Null, |(pct, deadline)| {
                Value::list([Value::from(pct), deadline_value(deadline)])
            })
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("objective/objective/vehicle_value", |call, report| {
        let vehicle = call.arg("vehicle")?.as_usize()?;
        let actual = setups.of(call)?.vehicle_value(vehicle).map(Value::from);
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    replay("objective/objective/vehicle_deadline", |call, report| {
        let vehicle = call.arg("vehicle")?.as_usize()?;
        let actual = setups
            .of(call)?
            .vehicle_deadline(vehicle)
            .map(deadline_value);
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn dataclasses_have_the_defaults_of_python() -> Result<(), Error> {
    replay("objective/objective/defaults", |call, report| {
        let args = call.arg("args")?.as_list()?;
        let floats = |position: usize| args[position].to_f64s();
        let actual = match call.arg("name")?.as_str()? {
            "TerminalValueSettings" => terminal_settings_value(&TerminalValueSettings::default()),
            "ThermalObjectiveSettings" => {
                thermal_settings_value(&ThermalObjectiveSettings::default())
            }
            "VehicleTarget" => vehicle_target_value(&VehicleTarget::new(number(&args[0])?)),
            "FullChargeTarget" => full_charge_target_value(&FullChargeTarget::new(
                number(&args[0])?,
                args[1].as_i64()?,
            )),
            "ObjectiveSettings" => objective_settings_value(&ObjectiveSettings::default()),
            "ObjectiveBreakdown" => {
                let mut parts = [0.0; 7];
                for (part, arg) in parts.iter_mut().zip(args) {
                    *part = number(arg)?;
                }
                breakdown_value(&ObjectiveBreakdown::new(parts))
            }
            "ObjectiveBatch" => batch_value(&ObjectiveBatch::new([
                floats(0)?,
                floats(1)?,
                floats(2)?,
                floats(3)?,
                floats(4)?,
                floats(5)?,
                floats(6)?,
            ])),
            "ValueCurve" => curve_value(&ValueCurve::default()),
            other => panic!("no dataclass {other:?}"),
        };
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn stored_energy_value_matches_python() -> Result<(), Error> {
    replay(
        "objective/objective/stored_energy_value_each",
        |call, report| {
            let segments = call.arg("segments")?.to_ndarray_f64()?;
            let energies = call.arg("energy_wh")?.to_f64s()?;
            assert_eq!(energies.len(), call.sweep_count()?, "{}", call.place());
            let actual: Vec<f64> = energies
                .iter()
                .map(|&energy| stored_energy_value(&segments, energy).expect("valid segments"))
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}

#[test]
fn value_segments_match_python() -> Result<(), Error> {
    replay("objective/objective/value_segments", |call, report| {
        let target = call.arg("target")?;
        let target = if target.is_null() {
            None
        } else {
            Some(vehicle_target(target)?)
        };
        let vehicle = common::storage_params(call.arg("vehicle")?)?;
        report.add(call.compare_result(&value_segments(target.as_ref(), &vehicle)));
        Ok(())
    })
}

#[test]
fn comfort_slot_cost_matches_python() -> Result<(), Error> {
    replay(
        "objective/objective/comfort_slot_cost_each",
        |call, report| {
            let names = [
                "room",
                "low",
                "high",
                "protection",
                "hours",
                "comfort_price",
                "protection_price",
            ];
            let columns = names
                .iter()
                .map(|name| call.arg(name)?.to_f64s())
                .collect::<Result<Vec<_>, _>>()?;
            let count = call.sweep_count()?;
            let actual: Vec<f64> = (0..count)
                .map(|i| {
                    let c = |column: usize| columns[column][i];
                    comfort_slot_cost(c(0), c(1), c(2), c(3), c(4), c(5), c(6))
                })
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}

#[test]
fn thermal_comfort_cost_matches_python() -> Result<(), Error> {
    replay(
        "objective/objective/thermal_comfort_cost",
        |call, report| {
            let floats = |name: &str| call.arg(name)?.to_f64s();
            let actual = thermal_comfort_cost(
                &call.arg("temperatures")?.to_ndarray_f64()?,
                call.arg("start_slot")?.as_usize()?,
                &floats("comfort_min")?,
                &floats("comfort_max")?,
                &floats("protection_min")?,
                &floats("hours")?,
                number(call.arg("comfort_price")?)?,
                number(call.arg("protection_price")?)?,
            );
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn heat_shortfall_matches_python() -> Result<(), Error> {
    replay("objective/objective/heat_shortfall_eur", |call, report| {
        let floats = |name: &str| call.arg(name)?.to_f64s();
        let actual = heat_shortfall_eur(
            &floats("temperature")?,
            &floats("reference")?,
            &floats("capacity_wh_per_k")?,
            number(call.arg("value_per_wh")?)?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn heat_value_per_wh_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/heat_value_per_wh", |call, report| {
        let name = call.arg("problem")?.as_str()?;
        let device = call.arg("device")?.as_usize()?;
        let changed;
        let problem = match optional(call, "slot_duration_h").filter(|value| !value.is_null()) {
            None => setups.problem(name)?,
            Some(duration) => {
                let mut args = setups.args(name)?;
                args.slot_duration_h = number(duration)?;
                changed = PlanningProblem::new(args).expect("a valid problem");
                &changed
            }
        };
        let actual = heat_value_per_wh(
            &problem.thermal[device],
            problem,
            number(call.arg("scale")?)?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn expected_slot_electric_w_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay(
        "objective/objective/expected_slot_electric_w",
        |call, report| {
            let problem = setups.problem(call.arg("problem")?.as_str()?)?;
            let unit = &problem.thermal[call.arg("device")?.as_usize()?];
            let given = call.arg("heat_w")?;
            // Without heat the target takes what the constructor of `Objective` takes.
            let heat_w = if given.is_null() {
                unit.expected_slot_heat_w().map_or_else(
                    || vec![unit.expected_heat_w(); unit.slots()],
                    <[f64]>::to_vec,
                )
            } else {
                given.to_f64s()?
            };
            let actual = expected_slot_electric_w(unit, &heat_w);
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn expected_electric_w_matches_python() -> Result<(), Error> {
    let mut setups = Setups::load()?;
    replay("objective/objective/expected_electric_w", |call, report| {
        let problem = setups.problem(call.arg("problem")?.as_str()?)?;
        let unit = &problem.thermal[call.arg("device")?.as_usize()?];
        report.add(compare_outcome(call, expected_electric_w(unit)));
        Ok(())
    })
}

#[test]
fn expected_electric_w_of_barred_devices_matches_python() -> Result<(), Error> {
    let mut devices = BTreeMap::new();
    replay("objective/objective/barred_device", |call, report| {
        let recorded = call.result().expect("a device is built");
        let unit = common::thermal_params(recorded)?;
        let mut actual = thermal_value(&unit);
        // The recorded device has its cache of arrays empty: nothing read them yet.
        if let (Value::Map(fields), Some(cache)) = (&mut actual, recorded.as_map()?.get("_arrays"))
        {
            fields.insert("_arrays".to_owned(), cache.clone());
        }
        report.add(call.compare_result(actual));
        devices.insert(call.arg("first")?.as_i64()?, unit);
        Ok(())
    })?;
    replay(
        "objective/objective/expected_electric_w_barred",
        |call, report| {
            let unit = &devices[&call.arg("first")?.as_i64()?];
            report.add(compare_outcome(call, expected_electric_w(unit)));
            Ok(())
        },
    )
}

#[test]
fn best_uncovered_prices_match_python() -> Result<(), Error> {
    replay(
        "objective/objective/best_uncovered_prices",
        |call, report| {
            let actual = best_uncovered_prices(
                &call.arg("prices")?.to_f64s()?,
                &call.arg("loads")?.to_f64s()?,
                number(call.arg("free_ac_wh")?)?,
            );
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn break_even_unit_cost_matches_python() -> Result<(), Error> {
    replay(
        "objective/objective/break_even_unit_cost_each",
        |call, report| {
            let columns = call.arg("battery_columns")?.to_ndarray_f64()?;
            let batteries = call.arg("battery")?.to_i64s()?;
            let prices = call.arg("charge_price")?.to_f64s()?;
            let best = call.arg("best_uncovered")?.to_f64s()?;
            let hours = call.arg("slot_hours")?.to_f64s()?;
            let factor = number(call.arg("break_even_factor")?)?;
            let actual: Vec<f64> = (0..call.sweep_count()?)
                .map(|i| {
                    let battery = usize::try_from(batteries[i]).expect("a battery");
                    break_even_unit_cost(&columns, battery, prices[i], best[i], hours[i], factor)
                        .expect("the sweep raises nothing")
                })
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )?;
    replay(
        "objective/objective/break_even_unit_cost",
        |call, report| {
            let actual = break_even_unit_cost(
                &call.arg("battery_columns")?.to_ndarray_f64()?,
                call.arg("battery")?.as_usize()?,
                number(call.arg("charge_price")?)?,
                number(call.arg("best_uncovered")?)?,
                number(call.arg("slot_hours")?)?,
                number(call.arg("break_even_factor")?)?,
            );
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn held_full_charge_soc_matches_python() -> Result<(), Error> {
    replay(
        "objective/objective/held_full_charge_soc",
        |call, report| {
            let actual = held_full_charge_soc(
                &call.arg("earlier")?.to_f64s()?,
                &call.arg("current")?.to_f64s()?,
                call.arg("last")?.as_i64()?,
                number(call.arg("final_pct")?)?,
                call.arg("window")?.as_i64()?,
            );
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

#[test]
fn objective_parts_match_python() -> Result<(), Error> {
    replay("objective/objective/objective_parts", |call, report| {
        let float = |name: &str| number(call.arg(name)?);
        let array = |name: &str| call.arg(name)?.to_ndarray_f64();
        let floats = |name: &str| call.arg(name)?.to_f64s();
        let run = RunTotals {
            start_slot: call.arg("start_slot")?.as_usize()?,
            slots: call.arg("slots")?.as_usize()?,
            slot_h: float("slot_h")?,
            first_slot_fraction: float("first_slot_fraction")?,
            balance: float("balance")?,
            import_excess_wh: float("import_excess_wh")?,
        };
        let battery_columns = array("battery_columns")?;
        let vehicle_columns = array("vehicle_columns")?;
        let best_prices = floats("best_prices")?;
        let curve_x = floats("curve_x")?;
        let curve_y = floats("curve_y")?;
        let vehicle_values = array("vehicle_values")?;
        let reserve_pct = array("reserve_pct")?;
        let inputs = PartsInputs {
            battery_columns: &battery_columns,
            vehicle_columns: &vehicle_columns,
            best_prices: &best_prices,
            curve_x: &curve_x,
            curve_y: &curve_y,
            curve_clamp: call.arg("curve_clamp")?.as_bool()?,
            fixed_price_per_wh: float("fixed_price_per_wh")?,
            break_even_factor: float("break_even_factor")?,
            vehicle_miss: float("vehicle_miss")?,
            full_charge_miss: float("full_charge_miss")?,
            import_limit_eur_per_kwh: float("import_limit_eur_per_kwh")?,
            vehicle_values: &vehicle_values,
            reserve_pct: &reserve_pct,
            reserve_miss: float("reserve_miss")?,
        };
        let mut parts = floats("parts")?;
        let actual = objective_parts(
            &run,
            &array("soc_pct")?,
            &array("earlier_soc_pct")?,
            &floats("final_soc_wh")?,
            &array("plan_grid_charge")?,
            call.arg("batteries")?.as_usize()?,
            &floats("prices")?,
            &inputs,
            &mut parts,
        );
        match actual {
            Ok(()) => report.add(call.compare_result(Value::Null)),
            Err(error) => report.add(compare_error(call, &error)),
        }
        report.add(call.compare_after("parts", parts));
        Ok(())
    })
}
