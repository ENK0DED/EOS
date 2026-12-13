//! Replays the golden cases of the compiled planners of the search
//! (`parity/targets/searchdp.py`).

mod support;

use eos_kernel::PlanningProblem;
use eos_numeric::NdArray;
use eos_numeric::unchecked::Unchecked;
use eos_parity::{Call, Case, Error, Report, Value};
use eos_search::dpkernel::{
    self, HeatLevels, House, Kern, Labels, OneSlot, Pair, Single, solve_pair, solve_single,
    thermal_cost_curve,
};
use support::{Search, common, compare_outcome, number, replay};

/// Returns a recorded float array.
fn floats(call: &Call, name: &str) -> Result<NdArray<f64>, Error> {
    call.arg(name)?.to_ndarray_f64()
}

/// Returns a recorded uint8 array.
fn bytes(call: &Call, name: &str) -> Result<NdArray<u8>, Error> {
    call.arg(name)?.as_array()?.to_ndarray_u8()
}

/// The arrays of the house a call passes.
struct HouseArrays {
    batteries: usize,
    pv: Vec<f64>,
    load: Vec<f64>,
    price: Vec<f64>,
    tariff: Vec<f64>,
    available: NdArray<f64>,
    soc_path: NdArray<f64>,
    plan: [NdArray<f64>; 5],
}

impl HouseArrays {
    fn of(call: &Call) -> Result<Self, Error> {
        Ok(Self {
            batteries: call.arg("batteries")?.as_usize()?,
            pv: call.arg("pv")?.to_f64s()?,
            load: call.arg("load")?.to_f64s()?,
            price: call.arg("price")?.to_f64s()?,
            tariff: call.arg("tariff")?.to_f64s()?,
            available: floats(call, "available")?,
            soc_path: floats(call, "soc_path")?,
            plan: [
                floats(call, "plan_grid")?,
                floats(call, "plan_discharge")?,
                floats(call, "plan_pv")?,
                floats(call, "plan_export")?,
                floats(call, "plan_vehicle")?,
            ],
        })
    }

    fn house(&self) -> House<'_> {
        House {
            batteries: self.batteries,
            pv: &self.pv,
            load: &self.load,
            price: &self.price,
            tariff: &self.tariff,
            available: &self.available,
            soc_path: &self.soc_path,
            plan_grid: &self.plan[0],
            plan_discharge: &self.plan[1],
            plan_pv: &self.plan[2],
            plan_export: &self.plan[3],
            plan_vehicle: &self.plan[4],
        }
    }
}

/// The outcome of a planner and the output array it writes.
type Run<T, O> = (Result<T, eos_search::Error>, O);

/// Runs `solve_single` with the arguments of a call, the house and the action table changed
/// by `vary`.
fn run_single(
    kern: &Kern<'_>,
    call: &Call,
    vary: impl FnOnce(&mut HouseArrays, &mut NdArray<f64>),
) -> Result<Run<f64, NdArray<f64>>, Error> {
    {
        let mut arrays = HouseArrays::of(call)?;
        let nodes = call.arg("nodes")?.to_f64s()?;
        let value_end = call.arg("value_end")?.to_f64s()?;
        let mut values = floats(call, "values")?;
        vary(&mut arrays, &mut values);
        let valid = bytes(call, "valid")?;
        let extra = floats(call, "extra")?;
        let vehicle_value = floats(call, "vehicle_value")?;
        let reserve_wh = call.arg("reserve_wh")?.to_f64s()?;
        let single = Single {
            storage: call.arg("storage")?.as_usize()?,
            nodes: &nodes,
            value_end: &value_end,
            values: &values,
            valid: &valid,
            extra: &extra,
            low_wh: number(call.arg("low_wh")?)?,
            high_wh: number(call.arg("high_wh")?)?,
            deadline: call.arg("deadline")?.as_i64()?,
            penalty_target_wh: number(call.arg("penalty_target_wh")?)?,
            penalty_per_wh: number(call.arg("penalty_per_wh")?)?,
            vehicle_value: &vehicle_value,
            import_penalty_per_wh: number(call.arg("import_penalty_per_wh")?)?,
            soc_start: number(call.arg("soc_start")?)?,
            flag_target_wh: number(call.arg("flag_target_wh")?)?,
            flag_last: call.arg("flag_last")?.as_i64()?,
            reserve_wh: &reserve_wh,
            reserve_per_wh: number(call.arg("reserve_per_wh")?)?,
        };
        let mut chosen = floats(call, "chosen")?;
        let value = solve_single(kern, &arrays.house(), &single, &mut chosen);
        Ok((value, chosen))
    }
}

/// Replays a call of `solve_single`.
fn replay_single(search: &mut Search, call: &Call, report: &mut Report) -> Result<(), Error> {
    let problem = search.problem_of(call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    let (value, chosen) = run_single(&kern, call, |_, _| {})?;
    report.add(compare_outcome(call, value));
    report.add(call.compare_after("chosen", &chosen));
    Ok(())
}

#[test]
fn solve_single_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_single", |call, report| {
        replay_single(&mut search, call, report)
    })
}

#[test]
fn solve_single_of_other_shapes_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_single_shapes", |call, report| {
        replay_single(&mut search, call, report)
    })
}

/// Runs `solve_pair` with the arguments of a call, the house changed by `vary`.
fn run_pair(
    kern: &Kern<'_>,
    call: &Call,
    vary: impl FnOnce(&mut HouseArrays),
) -> Result<Run<(), Labels>, Error> {
    {
        let mut arrays = HouseArrays::of(call)?;
        vary(&mut arrays);
        let soc_final = call.arg("soc_final")?.to_f64s()?;
        let tables = [
            (
                floats(call, "values_a")?,
                bytes(call, "valid_a")?,
                floats(call, "extra_a")?,
            ),
            (
                floats(call, "values_b")?,
                bytes(call, "valid_b")?,
                floats(call, "extra_b")?,
            ),
        ];
        let geometry = floats(call, "geometry")?;
        let deadlines = call.arg("deadlines")?.to_i64s()?;
        let vehicle_values = floats(call, "vehicle_values")?;
        let reserve_wh = floats(call, "reserve_wh")?;
        let reserve_per_wh = call.arg("reserve_per_wh")?.to_f64s()?;
        let pair = Pair {
            storage_a: call.arg("storage_a")?.as_usize()?,
            storage_b: call.arg("storage_b")?.as_usize()?,
            soc_final: &soc_final,
            values_a: &tables[0].0,
            valid_a: &tables[0].1,
            extra_a: &tables[0].2,
            values_b: &tables[1].0,
            valid_b: &tables[1].1,
            extra_b: &tables[1].2,
            geometry: &geometry,
            corridor: call.arg("corridor")?.as_i64()?,
            deadlines: &deadlines,
            vehicle_values: &vehicle_values,
            import_penalty_per_wh: number(call.arg("import_penalty_per_wh")?)?,
            reserve_wh: &reserve_wh,
            reserve_per_wh: &reserve_per_wh,
        };
        let ints = |name: &str| call.arg(name)?.to_ndarray_i64();
        let mut labels = Labels {
            cost: floats(call, "label_cost")?,
            a: floats(call, "label_a")?,
            b: floats(call, "label_b")?,
            back_label: ints("back_label")?,
            back_action_a: ints("back_action_a")?,
            back_action_b: ints("back_action_b")?,
        };
        let outcome = solve_pair(kern, &arrays.house(), &pair, &mut labels);
        Ok((outcome, labels))
    }
}

/// Replays a call of `solve_pair`.
fn replay_pair(search: &mut Search, call: &Call, report: &mut Report) -> Result<(), Error> {
    let problem = search.problem_of(call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    let (outcome, labels) = run_pair(&kern, call, |_| {})?;
    report.add(compare_outcome(call, outcome.map(|()| Value::Null)));
    // Every buffer, also one Python leaves as it was.
    let after = [
        ("label_cost", Value::from(&labels.cost)),
        ("label_a", Value::from(&labels.a)),
        ("label_b", Value::from(&labels.b)),
        ("back_label", Value::from(&labels.back_label)),
        ("back_action_a", Value::from(&labels.back_action_a)),
        ("back_action_b", Value::from(&labels.back_action_b)),
    ];
    for (name, value) in after {
        report.add(call.compare_after(name, value));
    }
    Ok(())
}

#[test]
fn solve_pair_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_pair", |call, report| {
        replay_pair(&mut search, call, report)
    })
}

#[test]
fn solve_pair_of_other_shapes_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_pair_shapes", |call, report| {
        replay_pair(&mut search, call, report)
    })
}

/// Runs `thermal_cost_curve` with the arguments of a call of a problem, the house changed
/// by `vary`.
fn run_curve(
    kern: &Kern<'_>,
    problem: &PlanningProblem,
    call: &Call,
    vary: impl FnOnce(&mut HouseArrays),
) -> Result<Run<NdArray<f64>, NdArray<f64>>, Error> {
    {
        let mut arrays = HouseArrays::of(call)?;
        vary(&mut arrays);
        let unit = &problem.thermal[call.arg("device")?.as_usize()?];
        let data = unit.arrays();
        let levels = floats(call, "levels")?;
        let counts = call.arg("counts")?.to_i64s()?;
        let current_wh = call.arg("current_wh")?.to_f64s()?;
        let heat = HeatLevels {
            data: &data,
            levels: &levels,
            counts: &counts,
            import_penalty_per_wh: number(call.arg("import_penalty_per_wh")?)?,
            current_wh: &current_wh,
        };
        let mut final_soc = floats(call, "final_soc")?;
        let curve = thermal_cost_curve(kern, &arrays.house(), &heat, &mut final_soc);
        Ok((curve, final_soc))
    }
}

/// Replays a call of `thermal_cost_curve`.
fn replay_curve(search: &mut Search, call: &Call, report: &mut Report) -> Result<(), Error> {
    let problem = search.problem_of(call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    let (curve, final_soc) = run_curve(&kern, problem, call, |_| {})?;
    report.add(compare_outcome(
        call,
        curve.map(|curve| Value::from(&curve)),
    ));
    report.add(call.compare_after("final_soc", &final_soc));
    Ok(())
}

#[test]
fn thermal_cost_curve_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/thermal_cost_curve", |call, report| {
        replay_curve(&mut search, call, report)
    })
}

#[test]
fn thermal_cost_curve_of_other_shapes_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay(
        "search/dpkernel/thermal_cost_curve_shapes",
        |call, report| replay_curve(&mut search, call, report),
    )
}

/// Returns the call of a case with a label.
fn recorded(case: &str, label: &str) -> Result<Call, Error> {
    let call = Case::load(case)?
        .calls
        .into_iter()
        .find(|call| call.label == label);
    Ok(call.unwrap_or_else(|| panic!("{case} has no call {label:?}")))
}

/// Asserts that a planner returned [`eos_models::Error::Undefined`]: the reference reads
/// or writes outside the memory of an array, so no golden case can hold its outcome.
fn assert_undefined<T: std::fmt::Debug>(outcome: Result<T, eos_search::Error>) {
    match outcome {
        Err(eos_search::Error::Objective(error)) if error.python_type().is_none() => {}
        other => panic!("expected an undefined result, got {other:?}"),
    }
}

/// Removes the slots from the arrays of a house: `pv` and the rows of the other arrays
/// become empty.
fn without_slots(arrays: &mut HouseArrays) {
    for series in [
        &mut arrays.pv,
        &mut arrays.load,
        &mut arrays.price,
        &mut arrays.tariff,
    ] {
        series.clear();
    }
    for array in std::iter::once(&mut arrays.available)
        .chain([&mut arrays.soc_path])
        .chain(arrays.plan.iter_mut())
    {
        let rows = array.shape()[0];
        *array = NdArray::from_vec(&[rows, 0], Vec::new()).expect("an empty array");
    }
}

// The calls below reach memory outside an array in the reference, which the golden cases
// leave out (numba reads or writes whatever is there). The port must return an undefined
// result for them, and must not panic.

#[test]
fn zero_slots_of_a_pair_and_a_curve_read_outside_the_states() -> Result<(), Error> {
    let mut search = Search::load()?;
    let call = recorded("search/dpkernel/solve_pair_shapes", "as the move calls it")?;
    let problem = search.problem_of(&call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    // The first label reads `soc_path[storage_a, 0]` of an empty array.
    assert_undefined(run_pair(&kern, &call, without_slots)?.0);
    let call = recorded(
        "search/dpkernel/thermal_cost_curve_shapes",
        "as the move calls it",
    )?;
    let problem = search.problem_of(&call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    // The states before slot 0 read `soc_path[storage, 0]` of an empty array.
    assert_undefined(run_curve(&kern, problem, &call, without_slots)?.0);
    Ok(())
}

#[test]
fn a_kernel_of_fewer_slots_than_the_house_reads_outside_its_floors() -> Result<(), Error> {
    let mut search = Search::load()?;
    let call = recorded(
        "search/dpkernel/solve_single_shapes",
        "as the move calls it",
    )?;
    // The floors of `moment` are `(1, 1)`; the backward pass over the six slots of `small`
    // reads `floors[0, 5]` first.
    let problem = search.problem("moment")?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    assert_eq!(kern.data.storage_floor.shape(), [1, 1]);
    assert_eq!(call.arg("pv")?.to_f64s()?.len(), 6);
    assert_undefined(run_single(&kern, &call, |_, _| {})?.0);
    Ok(())
}

#[test]
fn short_actions_read_on_into_the_next_and_end_outside_the_table() -> Result<(), Error> {
    let mut search = Search::load()?;
    let call = recorded(
        "search/dpkernel/solve_single_shapes",
        "as the move calls it",
    )?;
    let problem = search.problem_of(&call)?;
    let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
    // One control per action: the chosen action of the last slot reads three controls
    // behind the end of the table.
    let (outcome, _) = run_single(&kern, &call, |_, values| {
        let [slots, actions, _] = <[usize; 3]>::try_from(values.shape()).expect("a table");
        let first: Vec<f64> = values.as_slice().iter().step_by(4).copied().collect();
        *values = NdArray::from_vec(&[slots, actions, 1], first).expect("a table");
    })?;
    assert_undefined(outcome);
    // A battery at its low bound reads the export control of an action of one control.
    let action = [0.0];
    let usable = dpkernel::usable(Unchecked::slice("action", &action), 0.0, 0.0, 1.0, false);
    assert_undefined(usable);
    Ok(())
}

#[test]
fn usable_matches_python() -> Result<(), Error> {
    replay("search/dpkernel/usable", |call, report| {
        let action = call.arg("action")?.to_f64s()?;
        let actual = dpkernel::usable(
            Unchecked::slice("action", &action),
            number(call.arg("state")?)?,
            number(call.arg("low_wh")?)?,
            number(call.arg("high_wh")?)?,
            call.arg("is_vehicle")?.as_bool()?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn one_slot_arrays_match_python() -> Result<(), Error> {
    replay("search/dpkernel/make_one_slot_arrays", |call, report| {
        let actual = OneSlot::new(
            call.arg("storages")?.as_usize()?,
            call.arg("batteries")?.as_usize()?,
        )
        .map(|one| {
            Value::list([
                common::shaped(&[1], &one.pv),
                common::shaped(&[1], &one.load),
                common::shaped(&[1], &one.price),
                common::shaped(&[1], &one.tariff),
                Value::from(&one.available),
                Value::from(&one.run_energy),
                Value::from(&one.run_slots),
                Value::from(&one.pinned),
                Value::from(&one.grid),
                Value::from(&one.discharge),
                Value::from(&one.pv_charge),
                Value::from(&one.export),
                Value::from(&one.vehicle),
                Value::from(&one.starts),
                Value::from(&one.series),
                Value::from(&one.device),
                common::shaped(&[one.totals.len()], &one.totals),
                Value::from(&one.floor),
            ])
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}
