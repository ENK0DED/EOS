//! Replays the golden cases of `akkudoktoreos.optimization.kernel.core`.

mod support;

use eos_kernel::core::{self, BatchPlanArrays, KernelInputs, PlanArrays};
use eos_kernel::simulate::kernel_arguments;
use eos_numeric::{NdArray, View2};
use eos_parity::{Call, Error, Value};
use support::common::{compare_outcome, pair, two_to};
use support::{Scenarios, replay};

/// Returns the float argument of a call.
fn float(call: &Call, name: &str) -> Result<f64, Error> {
    call.arg(name)?.as_f64()
}

/// Returns the float array argument of a call as it was before the call.
fn array(call: &Call, name: &str) -> Result<NdArray<f64>, Error> {
    call.arg(name)?.to_ndarray_f64()
}

/// Returns the one-dimensional float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns the index argument of a call.
fn index(call: &Call, name: &str) -> Result<usize, Error> {
    call.arg(name)?.as_usize()
}

/// Returns the array of indices of a call.
fn indices(call: &Call, name: &str) -> Result<Vec<usize>, Error> {
    Ok(call
        .arg(name)?
        .to_i64s()?
        .into_iter()
        .map(|value| usize::try_from(value).expect("an index"))
        .collect())
}

/// The packed storages and inverters of a call.
struct Packed {
    s_fields: NdArray<f64>,
    s_tables: NdArray<f64>,
    i_fields: NdArray<f64>,
    curve_x: NdArray<f64>,
    curve_y: NdArray<f64>,
}

/// Returns the packed storages and inverters of a call.
fn packed(call: &Call) -> Result<Packed, Error> {
    Ok(Packed {
        s_fields: array(call, "s_fields")?,
        s_tables: array(call, "s_tables")?,
        i_fields: array(call, "i_fields")?,
        curve_x: array(call, "curve_x")?,
        curve_y: array(call, "curve_y")?,
    })
}

#[test]
fn rated_export_energy_ac_wh() -> Result<(), Error> {
    replay("kernel/core/rated_export_energy_ac_wh", |call, report| {
        let given = packed(call)?;
        let actual = core::rated_export_energy_ac_wh(
            &given.s_fields,
            &given.s_tables,
            &given.i_fields,
            &given.curve_x,
            &given.curve_y,
            index(call, "inverter")?,
            index(call, "battery")?,
            float(call, "export_factor")?,
            float(call, "slot_h")?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn rated_export_energy_ac_wh_each() -> Result<(), Error> {
    replay(
        "kernel/core/rated_export_energy_ac_wh_each",
        |call, report| {
            let given = packed(call)?;
            let inverter = indices(call, "inverter")?;
            let battery = indices(call, "battery")?;
            let export_factor = floats(call, "export_factor")?;
            let scale = floats(call, "scale")?;
            let slot_h = float(call, "slot_h")?;
            let actual: Vec<f64> = (0..inverter.len())
                .map(|row| {
                    core::rated_export_energy_ac_wh(
                        &given.s_fields,
                        &given.s_tables,
                        &given.i_fields,
                        &given.curve_x,
                        &given.curve_y,
                        inverter[row],
                        battery[row],
                        export_factor[row],
                        slot_h,
                        scale[row],
                    )
                    .expect("no division by zero in a sweep")
                })
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}

#[test]
fn discharge_to_ac() -> Result<(), Error> {
    replay("kernel/core/discharge_to_ac", |call, report| {
        let given = packed(call)?;
        let mut soc = floats(call, "soc")?;
        let mut discharged_raw = floats(call, "discharged_raw")?;
        let mut discharged_dc = floats(call, "discharged_dc")?;
        let actual = core::discharge_to_ac(
            &given.s_fields,
            &given.s_tables,
            &mut soc,
            &mut discharged_raw,
            &mut discharged_dc,
            &given.i_fields,
            &given.curve_x,
            &given.curve_y,
            index(call, "inverter")?,
            index(call, "battery")?,
            float(call, "requested_ac_wh")?,
            float(call, "limit_factor")?,
            float(call, "slot_h")?,
            float(call, "scale")?,
            float(call, "floor_wh")?,
        );
        report.add(compare_outcome(call, actual.map(pair)));
        report.add(call.compare_after("soc", soc));
        report.add(call.compare_after("discharged_raw", discharged_raw));
        report.add(call.compare_after("discharged_dc", discharged_dc));
        Ok(())
    })
}

#[test]
fn discharge_to_ac_each() -> Result<(), Error> {
    replay("kernel/core/discharge_to_ac_each", |call, report| {
        let given = packed(call)?;
        let storages = given.s_fields.shape()[0];
        let battery = index(call, "battery")?;
        let mut soc = vec![0.0; storages];
        soc[battery] = float(call, "soc_wh")?;
        let mut discharged_raw = vec![0.0; storages];
        let mut discharged_dc = vec![0.0; storages];
        let requested = floats(call, "requested_ac_wh")?;
        let limit_factor = floats(call, "limit_factor")?;
        let floor_wh = floats(call, "floor_wh")?;
        let mut rows = Vec::with_capacity(requested.len() * 5);
        for row in 0..requested.len() {
            let (delivered, losses) = core::discharge_to_ac(
                &given.s_fields,
                &given.s_tables,
                &mut soc,
                &mut discharged_raw,
                &mut discharged_dc,
                &given.i_fields,
                &given.curve_x,
                &given.curve_y,
                index(call, "inverter")?,
                battery,
                requested[row],
                limit_factor[row],
                float(call, "slot_h")?,
                float(call, "scale")?,
                floor_wh[row],
            )
            .expect("no division by zero in a sweep");
            rows.extend([
                delivered,
                losses,
                soc[battery],
                discharged_raw[battery],
                discharged_dc[battery],
            ]);
        }
        report.add(call.compare_result(support::common::shaped(&[requested.len(), 5], &rows)));
        Ok(())
    })
}

#[test]
fn idle_standby_wh() -> Result<(), Error> {
    replay("kernel/core/idle_standby_wh", |call, report| {
        let actual = core::idle_standby_wh(
            &array(call, "i_fields")?,
            &floats(call, "grid_factor")?,
            &floats(call, "discharged_raw")?,
            float(call, "slot_h")?,
            float(call, "scale")?,
            call.arg("left_out")?.as_i64()?,
        );
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn idle_standby_wh_each() -> Result<(), Error> {
    replay("kernel/core/idle_standby_wh_each", |call, report| {
        let i_fields = array(call, "i_fields")?;
        let grid_factor = array(call, "grid_factor")?;
        let discharged_raw = array(call, "discharged_raw")?;
        let scale = floats(call, "scale")?;
        let left_out = call.arg("left_out")?.to_i64s()?;
        let actual: Vec<f64> = (0..scale.len())
            .map(|row| {
                core::idle_standby_wh(
                    &i_fields,
                    View2::of(&grid_factor).row(row),
                    View2::of(&discharged_raw).row(row),
                    float(call, "slot_h")?,
                    scale[row],
                    left_out[row],
                )
                .map_err(|error| panic!("a sweep does not fail: {error}"))
            })
            .collect::<Result<_, Error>>()?;
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn shave_peak() -> Result<(), Error> {
    replay("kernel/core/shave_peak", |call, report| {
        let given = packed(call)?;
        let mut soc = floats(call, "soc")?;
        let mut discharged_raw = floats(call, "discharged_raw")?;
        let mut discharged_dc = floats(call, "discharged_dc")?;
        let mut discharged_ac = floats(call, "discharged_ac")?;
        let mut spare = floats(call, "spare")?;
        let limits = array(call, "plan_discharge_limit")?;
        let actual = core::shave_peak(
            &given.s_fields,
            &given.s_tables,
            &mut soc,
            &mut discharged_raw,
            &mut discharged_dc,
            &mut discharged_ac,
            &given.i_fields,
            &given.curve_x,
            &given.curve_y,
            View2::of(&limits),
            &floats(call, "grid_factor")?,
            &mut spare,
            index(call, "slot")?,
            float(call, "import_wh")?,
            float(call, "import_cap")?,
            call.arg("count_standby")?.as_bool()?,
            float(call, "slot_h")?,
            float(call, "scale")?,
            &floats(call, "floor_wh")?,
        );
        report.add(compare_outcome(call, actual.map(pair)));
        report.add(call.compare_after("soc", soc));
        report.add(call.compare_after("discharged_raw", discharged_raw));
        report.add(call.compare_after("discharged_dc", discharged_dc));
        report.add(call.compare_after("discharged_ac", discharged_ac));
        report.add(call.compare_after("spare", spare));
        Ok(())
    })
}

#[test]
fn shave_peak_each() -> Result<(), Error> {
    replay("kernel/core/shave_peak_each", |call, report| {
        let given = packed(call)?;
        let storages = given.s_fields.shape()[0];
        let soc = floats(call, "soc")?;
        let spare = floats(call, "spare")?;
        let limits = array(call, "plan_discharge_limit")?;
        let floor_wh = floats(call, "floor_wh")?;
        let imports = floats(call, "import_wh")?;
        let width = 2 + 2 * storages;
        let mut rows = Vec::with_capacity(imports.len() * width);
        for &import_wh in &imports {
            let mut state = soc.clone();
            let mut discharged_ac = vec![0.0; storages];
            let (left, losses) = core::shave_peak(
                &given.s_fields,
                &given.s_tables,
                &mut state,
                &mut vec![0.0; storages],
                &mut vec![0.0; storages],
                &mut discharged_ac,
                &given.i_fields,
                &given.curve_x,
                &given.curve_y,
                View2::of(&limits),
                &floats(call, "grid_factor")?,
                &mut spare.clone(),
                index(call, "slot")?,
                import_wh,
                float(call, "import_cap")?,
                call.arg("count_standby")?.as_bool()?,
                float(call, "slot_h")?,
                float(call, "scale")?,
                &floor_wh,
            )
            .expect("no division by zero in a sweep");
            rows.extend([left, losses]);
            rows.extend(state);
            rows.extend(discharged_ac);
        }
        report.add(call.compare_result(support::common::shaped(&[imports.len(), width], &rows)));
        Ok(())
    })
}

/// Returns the optional array argument of a call.
fn optional_array(call: &Call, name: &str) -> Result<Option<NdArray<f64>>, Error> {
    let value = call.arg(name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value.to_ndarray_f64().map(Some)
    }
}

#[test]
fn run_plan() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/core/run_plan", |call, report| {
        let problem = scenarios.of(call)?;
        let given = kernel_arguments(problem, None).expect("the arrays of a recorded problem");
        let constants = match call.arg("constants")? {
            Value::Null => given.constants.to_vec(),
            other => other.to_f64s()?,
        };
        let inputs = KernelInputs {
            constants: &constants,
            ..given
        };
        let grid_charge = array(call, "plan_grid_charge")?;
        let discharge_limit = array(call, "plan_discharge_limit")?;
        let pv_charge = array(call, "plan_pv_charge")?;
        let export = array(call, "plan_export")?;
        let vehicle_charge = array(call, "plan_vehicle_charge")?;
        let starts = call.arg("plan_starts")?.to_ndarray_i64()?;
        let plan = PlanArrays {
            plan_grid_charge: View2::of(&grid_charge),
            plan_discharge_limit: View2::of(&discharge_limit),
            plan_pv_charge: View2::of(&pv_charge),
            plan_export: View2::of(&export),
            plan_vehicle_charge: View2::of(&vehicle_charge),
            plan_starts: View2::of(&starts),
        };
        let mut soc = floats(call, "soc")?;
        let mut series = array(call, "series")?;
        let mut device = array(call, "device")?;
        let mut totals = floats(call, "totals")?;
        let slot_soc_wh = optional_array(call, "slot_soc_wh")?;
        let actual = core::run_plan(
            index(call, "start_slot")?,
            &mut soc,
            &inputs,
            &plan,
            &mut series,
            &mut device,
            &mut totals,
            slot_soc_wh.as_ref(),
            float(call, "rated_export_limit_wh")?,
        );
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("soc", soc));
        report.add(call.compare_after("series", &series));
        report.add(call.compare_after("device", &device));
        report.add(call.compare_after("totals", totals));
        Ok(())
    })
}

/// The arrays a call gives in place of those of its problem: the argument `given`, a dict
/// by the name of the parameter of `core.run_plan`.
struct Given {
    s_fields: Option<NdArray<f64>>,
    s_tables: Option<NdArray<f64>>,
    s_available: Option<NdArray<f64>>,
}

impl Given {
    /// Returns the arrays of a call.
    ///
    /// # Panics
    ///
    /// If the call gives an array this test has no place for.
    fn of(call: &Call) -> Result<Self, Error> {
        let given = call.arg("given")?.as_map()?;
        for name in given.keys() {
            assert!(
                matches!(name.as_str(), "s_fields" | "s_tables" | "s_available"),
                "{}: the test does not replace {name}",
                call.place()
            );
        }
        let array = |name: &str| given.get(name).map(Value::to_ndarray_f64).transpose();
        Ok(Self {
            s_fields: array("s_fields")?,
            s_tables: array("s_tables")?,
            s_available: array("s_available")?,
        })
    }

    /// Returns what is given from a problem, with the arrays of the call in their places.
    fn inputs<'a>(&'a self, inputs: KernelInputs<'a>) -> KernelInputs<'a> {
        KernelInputs {
            s_fields: self.s_fields.as_ref().unwrap_or(inputs.s_fields),
            s_tables: self.s_tables.as_ref().unwrap_or(inputs.s_tables),
            s_available: self.s_available.as_ref().unwrap_or(inputs.s_available),
            ..inputs
        }
    }
}

#[test]
fn run_plan_given() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/core/run_plan_given", |call, report| {
        let problem = scenarios.of(call)?;
        let given = Given::of(call)?;
        let inputs = given
            .inputs(kernel_arguments(problem, None).expect("the arrays of a recorded problem"));
        let grid_charge = array(call, "plan_grid_charge")?;
        let discharge_limit = array(call, "plan_discharge_limit")?;
        let pv_charge = array(call, "plan_pv_charge")?;
        let export = array(call, "plan_export")?;
        let vehicle_charge = array(call, "plan_vehicle_charge")?;
        let starts = call.arg("plan_starts")?.to_ndarray_i64()?;
        let plan = PlanArrays {
            plan_grid_charge: View2::of(&grid_charge),
            plan_discharge_limit: View2::of(&discharge_limit),
            plan_pv_charge: View2::of(&pv_charge),
            plan_export: View2::of(&export),
            plan_vehicle_charge: View2::of(&vehicle_charge),
            plan_starts: View2::of(&starts),
        };
        let start_slot = match call.arg("start_power")? {
            Value::Null => 0,
            power => two_to(power, 0)?,
        };
        let mut soc = floats(call, "soc")?;
        let mut series = array(call, "series")?;
        let mut device = array(call, "device")?;
        let mut totals = floats(call, "totals")?;
        let actual = core::run_plan(
            start_slot,
            &mut soc,
            &inputs,
            &plan,
            &mut series,
            &mut device,
            &mut totals,
            None,
            f64::INFINITY,
        );
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("soc", soc));
        report.add(call.compare_after("series", &series));
        report.add(call.compare_after("device", &device));
        report.add(call.compare_after("totals", totals));
        Ok(())
    })
}

#[test]
fn run_batch_given() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/core/run_batch_given", |call, report| {
        let problem = scenarios.of(call)?;
        let given = Given::of(call)?;
        let inputs = given
            .inputs(kernel_arguments(problem, None).expect("the arrays of a recorded problem"));
        let grid_charge = array(call, "plans_grid_charge")?;
        let discharge_limit = array(call, "plans_discharge_limit")?;
        let pv_charge = array(call, "plans_pv_charge")?;
        let export = array(call, "plans_export")?;
        let vehicle_charge = array(call, "plans_vehicle_charge")?;
        let starts = call.arg("plans_starts")?.to_ndarray_i64()?;
        let plans = BatchPlanArrays {
            plans_grid_charge: &grid_charge,
            plans_discharge_limit: &discharge_limit,
            plans_pv_charge: &pv_charge,
            plans_export: &export,
            plans_vehicle_charge: &vehicle_charge,
            plans_starts: &starts,
        };
        let soc_start = floats(call, "soc_start")?;
        let mut totals = array(call, "totals")?;
        let actual = core::run_batch(&soc_start, &inputs, &plans, &mut totals);
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("soc_start", soc_start));
        report.add(call.compare_after("totals", &totals));
        Ok(())
    })
}

#[test]
fn run_batch() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/core/run_batch", |call, report| {
        let problem = scenarios.of(call)?;
        let inputs = kernel_arguments(problem, None).expect("the arrays of a recorded problem");
        let grid_charge = array(call, "plans_grid_charge")?;
        let discharge_limit = array(call, "plans_discharge_limit")?;
        let pv_charge = array(call, "plans_pv_charge")?;
        let export = array(call, "plans_export")?;
        let vehicle_charge = array(call, "plans_vehicle_charge")?;
        let starts = call.arg("plans_starts")?.to_ndarray_i64()?;
        let plans = BatchPlanArrays {
            plans_grid_charge: &grid_charge,
            plans_discharge_limit: &discharge_limit,
            plans_pv_charge: &pv_charge,
            plans_export: &export,
            plans_vehicle_charge: &vehicle_charge,
            plans_starts: &starts,
        };
        let soc_start = floats(call, "soc_start")?;
        let mut totals = array(call, "totals")?;
        let actual = core::run_batch(&soc_start, &inputs, &plans, &mut totals);
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("soc_start", soc_start));
        report.add(call.compare_after("totals", &totals));
        Ok(())
    })
}
