//! Replays the golden cases of the compiled planners of the search
//! (`parity/targets/searchdp.py`).

mod support;

use eos_numeric::NdArray;
use eos_parity::{Call, Error, Value};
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

#[test]
fn solve_single_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_single", |call, report| {
        let problem = search.problem_of(call)?;
        let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
        let arrays = HouseArrays::of(call)?;
        let nodes = call.arg("nodes")?.to_f64s()?;
        let value_end = call.arg("value_end")?.to_f64s()?;
        let values = floats(call, "values")?;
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
        let value = solve_single(&kern, &arrays.house(), &single, &mut chosen);
        report.add(compare_outcome(call, value));
        report.add(call.compare_after("chosen", &chosen));
        Ok(())
    })
}

#[test]
fn solve_pair_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/solve_pair", |call, report| {
        let problem = search.problem_of(call)?;
        let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
        let arrays = HouseArrays::of(call)?;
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
        let outcome = solve_pair(&kern, &arrays.house(), &pair, &mut labels).map(|()| Value::Null);
        report.add(compare_outcome(call, outcome));
        for name in call.changed().collect::<Vec<_>>() {
            let after = match name {
                "label_cost" => Value::from(&labels.cost),
                "label_a" => Value::from(&labels.a),
                "label_b" => Value::from(&labels.b),
                "back_label" => Value::from(&labels.back_label),
                "back_action_a" => Value::from(&labels.back_action_a),
                "back_action_b" => Value::from(&labels.back_action_b),
                other => panic!("solve_pair does not change {other:?}"),
            };
            report.add(call.compare_after(name, after));
        }
        Ok(())
    })
}

#[test]
fn thermal_cost_curve_matches_python() -> Result<(), Error> {
    let mut search = Search::load()?;
    replay("search/dpkernel/thermal_cost_curve", |call, report| {
        let problem = search.problem_of(call)?;
        let kern = Kern::new(problem.kernel_arrays().expect("the arrays of a problem"));
        let arrays = HouseArrays::of(call)?;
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
        let curve = thermal_cost_curve(&kern, &arrays.house(), &heat, &mut final_soc);
        report.add(compare_outcome(
            call,
            curve.map(|curve| Value::from(&curve)),
        ));
        report.add(call.compare_after("final_soc", &final_soc));
        Ok(())
    })
}

#[test]
fn usable_matches_python() -> Result<(), Error> {
    replay("search/dpkernel/usable", |call, report| {
        let action = call.arg("action")?.to_f64s()?;
        let actual = dpkernel::usable(
            &action,
            number(call.arg("state")?)?,
            number(call.arg("low_wh")?)?,
            number(call.arg("high_wh")?)?,
            call.arg("is_vehicle")?.as_bool()?,
        );
        report.add(call.compare_result(actual));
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
