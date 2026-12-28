//! Replays the golden cases of `tailvalue.py` and of its records in `solutionmodel.py`.
//!
//! The cases of the curve name a build of `parity/targets/objectivetail.py`; its arguments
//! are the case `objective/tailvalue/build_arguments`, which [`Builds`] reads.

mod support;

use std::collections::BTreeMap;

use eos_kernel::selfconsumption::load_table;
use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_numeric::{NdArray, py};
use eos_objective::solutionmodel::{TailDiagnostics, TailPlanSlot};
use eos_objective::tailvalue::{
    TailCurveArgs, TailInputs, action_name, build_tail_value_curve, replay_tail, solve_tail,
    tail_actions, tail_diagnostics, tail_plan,
};
use eos_objective::terminalvalue::ValueCurve;
use eos_parity::{Call, Case, Error, Value};
use support::{
    common, compare_outcome, curve_fields, curve_value, inverter_value, number, points, replay,
    storage_value, value_curve,
};

/// The arguments of `build_tail_value_curve` of one build; the optional ones as the build
/// gives them (`None`: left at the default).
#[derive(Clone)]
struct Build {
    battery: StorageParams,
    inverter: InverterParams,
    slot_duration_h: f64,
    prices_per_wh: Vec<f64>,
    load_wh: Vec<f64>,
    pv_wh: Vec<f64>,
    feed_in_per_wh: Vec<f64>,
    continuation: ValueCurve,
    charge_rates: Vec<f64>,
    export_rates: Vec<f64>,
    direct_marketing: bool,
    grid_points: Option<i64>,
    pv_charge_switchable: Option<bool>,
    grid_export_limit_w: Option<Option<f64>>,
    export_capacity_by_rate_wh: Option<Option<Vec<(f64, f64)>>>,
    discharge_limit: Option<f64>,
    grid_import_limit_w: Option<f64>,
    import_excess_eur_per_wh: Option<f64>,
    highest_wh: Option<Option<f64>>,
    pv_inverters: Option<Vec<InverterParams>>,
}

impl Build {
    /// Returns the recorded arguments of a build.
    fn read(value: &Value) -> Result<Self, Error> {
        let floats = |name: &str| value.get(name)?.to_f64s();
        let entries = value.as_map()?;
        Ok(Self {
            battery: common::storage_params(value.get("battery")?)?,
            inverter: common::inverter_params(value.get("inverter")?)?,
            slot_duration_h: number(value.get("slot_duration_h")?)?,
            prices_per_wh: floats("prices_per_wh")?,
            load_wh: floats("load_wh")?,
            pv_wh: floats("pv_wh")?,
            feed_in_per_wh: floats("feed_in_per_wh")?,
            continuation: value_curve(value.get("continuation")?)?,
            charge_rates: common::floats(value.get("charge_rates")?)?,
            export_rates: common::floats(value.get("export_rates")?)?,
            direct_marketing: value.get("direct_marketing")?.as_bool()?,
            grid_points: entries.get("grid_points").map(Value::as_i64).transpose()?,
            pv_charge_switchable: entries
                .get("pv_charge_switchable")
                .map(Value::as_bool)
                .transpose()?,
            grid_export_limit_w: entries
                .get("grid_export_limit_w")
                .map(Value::as_optional_f64)
                .transpose()?,
            export_capacity_by_rate_wh: entries
                .get("export_capacity_by_rate_wh")
                .map(|capacities| {
                    if capacities.is_null() {
                        Ok(None)
                    } else {
                        points(capacities).map(Some)
                    }
                })
                .transpose()?,
            discharge_limit: entries.get("discharge_limit").map(number).transpose()?,
            grid_import_limit_w: entries.get("grid_import_limit_w").map(number).transpose()?,
            import_excess_eur_per_wh: entries
                .get("import_excess_eur_per_wh")
                .map(number)
                .transpose()?,
            highest_wh: entries
                .get("highest_wh")
                .map(Value::as_optional_f64)
                .transpose()?,
            pv_inverters: entries
                .get("pv_inverters")
                .map(|units| {
                    units
                        .as_list()?
                        .iter()
                        .map(common::inverter_params)
                        .collect::<Result<Vec<_>, Error>>()
                })
                .transpose()?,
        })
    }

    /// Returns the arguments as the recorded dict of the build.
    fn value(&self) -> Value {
        let floats = |values: &Vec<f64>| Value::from(values.as_slice());
        let mut entries = vec![
            ("battery", storage_value(&self.battery)),
            ("inverter", inverter_value(&self.inverter)),
            ("slot_duration_h", Value::from(self.slot_duration_h)),
            ("prices_per_wh", floats(&self.prices_per_wh)),
            ("load_wh", floats(&self.load_wh)),
            ("pv_wh", floats(&self.pv_wh)),
            ("feed_in_per_wh", floats(&self.feed_in_per_wh)),
            ("continuation", curve_value(&self.continuation)),
            (
                "charge_rates",
                Value::list(self.charge_rates.iter().copied()),
            ),
            (
                "export_rates",
                Value::list(self.export_rates.iter().copied()),
            ),
            ("direct_marketing", Value::from(self.direct_marketing)),
        ];
        if let Some(points) = self.grid_points {
            entries.push(("grid_points", Value::from(points)));
        }
        if let Some(switchable) = self.pv_charge_switchable {
            entries.push(("pv_charge_switchable", Value::from(switchable)));
        }
        if let Some(limit) = self.grid_export_limit_w {
            entries.push((
                "grid_export_limit_w",
                limit.map_or(Value::Null, Value::from),
            ));
        }
        if let Some(capacities) = &self.export_capacity_by_rate_wh {
            entries.push((
                "export_capacity_by_rate_wh",
                capacities.as_ref().map_or(Value::Null, |capacities| {
                    Value::list(capacities.iter().copied().map(common::pair))
                }),
            ));
        }
        if let Some(limit) = self.discharge_limit {
            entries.push(("discharge_limit", Value::from(limit)));
        }
        if let Some(limit) = self.grid_import_limit_w {
            entries.push(("grid_import_limit_w", Value::from(limit)));
        }
        if let Some(price) = self.import_excess_eur_per_wh {
            entries.push(("import_excess_eur_per_wh", Value::from(price)));
        }
        if let Some(highest) = self.highest_wh {
            entries.push(("highest_wh", highest.map_or(Value::Null, Value::from)));
        }
        if let Some(units) = &self.pv_inverters {
            entries.push((
                "pv_inverters",
                Value::list(units.iter().map(inverter_value)),
            ));
        }
        Value::map(entries)
    }

    /// Replaces the arguments a recorded dict names.
    fn change(&mut self, changes: &Value) -> Result<(), Error> {
        if changes.is_null() {
            return Ok(());
        }
        for (name, value) in changes.as_map()? {
            match name.as_str() {
                "load_wh" => self.load_wh = value.to_f64s()?,
                "pv_wh" => self.pv_wh = value.to_f64s()?,
                "feed_in_per_wh" => self.feed_in_per_wh = value.to_f64s()?,
                "prices_per_wh" => self.prices_per_wh = value.to_f64s()?,
                "battery" => self.battery = common::storage_params(value)?,
                "grid_points" => self.grid_points = Some(value.as_i64()?),
                other => panic!("no change of {other:?}"),
            }
        }
        Ok(())
    }

    /// Returns the arguments as the function takes them, the defaults where the build has
    /// none.
    fn args(&self) -> TailCurveArgs<'_> {
        TailCurveArgs {
            battery: &self.battery,
            inverter: &self.inverter,
            slot_duration_h: self.slot_duration_h,
            prices_per_wh: &self.prices_per_wh,
            load_wh: &self.load_wh,
            pv_wh: &self.pv_wh,
            feed_in_per_wh: &self.feed_in_per_wh,
            continuation: &self.continuation,
            charge_rates: &self.charge_rates,
            export_rates: &self.export_rates,
            direct_marketing: self.direct_marketing,
            grid_points: self.grid_points.unwrap_or(101),
            grid_export_limit_w: self.grid_export_limit_w.flatten(),
            export_capacity_by_rate_wh: self
                .export_capacity_by_rate_wh
                .as_ref()
                .and_then(Option::as_deref),
            pv_charge_switchable: self.pv_charge_switchable.unwrap_or(true),
            discharge_limit: self.discharge_limit.unwrap_or(1.0),
            grid_import_limit_w: self.grid_import_limit_w,
            import_excess_eur_per_wh: self.import_excess_eur_per_wh.unwrap_or(0.0),
            highest_wh: self.highest_wh.flatten(),
            pv_inverters: self.pv_inverters.as_deref().unwrap_or(&[]),
        }
    }

    /// Returns the curve of the build.
    ///
    /// # Panics
    ///
    /// If the build fails: Python built every build.
    fn curve(&self) -> ValueCurve {
        build_tail_value_curve(&self.args()).expect("a build of the target")
    }
}

/// The builds of the target by name.
struct Builds(BTreeMap<String, Build>);

impl Builds {
    fn load() -> Result<Self, Error> {
        let mut builds = BTreeMap::new();
        // Inspected, not loaded: `build_arguments_are_read_as_recorded` replays the case.
        for call in &Case::inspect("objective/tailvalue/build_arguments")?.calls {
            let result = call.result().expect("the arguments of a build");
            builds.insert(
                call.arg("build")?.as_str()?.to_owned(),
                Build::read(result)?,
            );
        }
        Ok(Self(builds))
    }

    fn of(&self, name: &str) -> &Build {
        self.0
            .get(name)
            .unwrap_or_else(|| panic!("no build {name:?}"))
    }
}

/// Returns a recorded action tuple.
fn action(value: &Value) -> Result<(i64, f64, f64, f64), Error> {
    let items = value.as_list()?;
    Ok((
        items[0].as_i64()?,
        number(&items[1])?,
        number(&items[2])?,
        number(&items[3])?,
    ))
}

#[test]
fn tail_actions_match_python() -> Result<(), Error> {
    replay("objective/tailvalue/tail_actions", |call, report| {
        let switchable = match call.args().get("pv_charge_switchable") {
            Some(value) => value.as_bool()?,
            None => true,
        };
        let limit = match call.args().get("discharge_limit") {
            Some(value) => number(value)?,
            None => 1.0,
        };
        let actual = tail_actions(
            &common::floats(call.arg("charge_rates")?)?,
            &common::floats(call.arg("export_rates")?)?,
            call.arg("direct_marketing")?.as_bool()?,
            switchable,
            limit,
        );
        // The reference writes the flags of the discharge as the ints 0 and 1 and the
        // ceiling of the local discharge, the second action if there is one, as the float
        // it was given.
        let ceiling = usize::from(limit > 0.0);
        let actual = Value::list(actual.into_iter().enumerate().map(
            |(position, (dc, discharge, ac, export))| {
                let discharge = if position == ceiling && position == 1 {
                    Value::from(discharge)
                } else {
                    Value::from(py::int(discharge).expect("a flag"))
                };
                Value::list([
                    Value::from(dc),
                    discharge,
                    Value::from(ac),
                    Value::from(export),
                ])
            },
        ));
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn action_name_matches_python() -> Result<(), Error> {
    replay("objective/tailvalue/action_name", |call, report| {
        report.add(call.compare_result(action_name(action(call.arg("action")?)?)));
        Ok(())
    })
}

#[test]
fn build_arguments_are_read_as_recorded() -> Result<(), Error> {
    replay("objective/tailvalue/build_arguments", |call, report| {
        let build = Build::read(call.result().expect("the arguments of a build"))?;
        report.add(call.compare_result(build.value()));
        Ok(())
    })
}

#[test]
fn build_tail_value_curve_matches_python() -> Result<(), Error> {
    let builds = Builds::load()?;
    replay(
        "objective/tailvalue/build_tail_value_curve",
        |call, report| {
            let mut build = builds.of(call.arg("build")?.as_str()?).clone();
            build.change(call.arg("changes")?)?;
            let actual = build_tail_value_curve(&build.args()).map(|curve| curve_fields(&curve));
            report.add(compare_outcome(call, actual));
            Ok(())
        },
    )
}

/// Returns the arrays of a call of `solve_tail` or `replay_tail`, with the load table of
/// the kernel (the wrappers of the target pass that table).
fn tail_inputs(owned: &TailArrays) -> TailInputs<'_> {
    let table = load_table();
    TailInputs {
        prices: &owned.series[0],
        loads: &owned.series[1],
        pvs: &owned.series[2],
        tariffs: &owned.series[3],
        actions: &owned.actions,
        constants: &owned.constants,
        load_axis: &table.axis,
        load_levels: &table.levels,
        load_values: &table.values,
        s_fields: &owned.tables[0],
        s_tables: &owned.tables[1],
        s_rates: &owned.tables[2],
        i_fields: &owned.tables[3],
        curve_x: &owned.tables[4],
        curve_y: &owned.tables[5],
    }
}

/// The recorded arrays of a call of `solve_tail` or `replay_tail`.
struct TailArrays {
    series: [Vec<f64>; 4],
    actions: NdArray<f64>,
    constants: Vec<f64>,
    tables: [NdArray<f64>; 6],
}

impl TailArrays {
    fn read(call: &Call) -> Result<Self, Error> {
        let floats = |name: &str| call.arg(name)?.to_f64s();
        let array = |name: &str| call.arg(name)?.to_ndarray_f64();
        Ok(Self {
            series: [
                floats("prices")?,
                floats("loads")?,
                floats("pvs")?,
                floats("tariffs")?,
            ],
            actions: array("actions")?,
            constants: floats("constants")?,
            tables: [
                array("s_fields")?,
                array("s_tables")?,
                array("s_rates")?,
                array("i_fields")?,
                array("curve_x")?,
                array("curve_y")?,
            ],
        })
    }
}

#[test]
fn solve_tail_matches_python() -> Result<(), Error> {
    replay("objective/tailvalue/solve_tail", |call, report| {
        let arrays = TailArrays::read(call)?;
        let inputs = tail_inputs(&arrays);
        let states = call.arg("states")?.to_f64s()?;
        let continuation = call.arg("continuation_values")?.to_f64s()?;
        let mut values = call.arg("values_out")?.to_f64s()?;
        let mut operating = call.arg("operating_out")?.to_f64s()?;
        let mut continuation_out = call.arg("continuation_out")?.to_f64s()?;
        let mut table = call.arg("value_table")?.to_ndarray_f64()?;
        let actual = solve_tail(
            &inputs,
            &states,
            &continuation,
            &mut values,
            &mut operating,
            &mut continuation_out,
            &mut table,
            number(call.arg("import_excess_eur_per_wh")?)?,
        );
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("values_out", values));
        report.add(call.compare_after("operating_out", operating));
        report.add(call.compare_after("continuation_out", continuation_out));
        report.add(call.compare_after("value_table", &table));
        Ok(())
    })
}

#[test]
fn replay_tail_matches_python() -> Result<(), Error> {
    replay("objective/tailvalue/replay_tail", |call, report| {
        let arrays = TailArrays::read(call)?;
        let inputs = tail_inputs(&arrays);
        let mut trace = call.arg("trace")?.to_ndarray_f64()?;
        let mut candidates = call.arg("candidates")?.to_ndarray_f64()?;
        let actual = replay_tail(
            &inputs,
            &call.arg("states")?.to_f64s()?,
            &call.arg("value_table")?.to_ndarray_f64()?,
            number(call.arg("start_state_wh")?)?,
            &mut trace,
            &mut candidates,
            number(call.arg("import_excess_eur_per_wh")?)?,
        );
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
        report.add(call.compare_after("trace", &trace));
        report.add(call.compare_after("candidates", &candidates));
        Ok(())
    })
}

/// Returns a tail plan as the columns of `plan_columns` in `parity/targets/objectivetail.py`.
/// `float_flags`: the two flags as floats, as the target writes them for flags beyond 64
/// bits.
fn plan_columns(plan: &[TailPlanSlot], float_flags: bool) -> Value {
    let floats =
        |field: fn(&TailPlanSlot) -> f64| Value::from(plan.iter().map(field).collect::<Vec<f64>>());
    let ints =
        |field: fn(&TailPlanSlot) -> i64| Value::from(plan.iter().map(field).collect::<Vec<i64>>());
    let flags = |field: fn(&TailPlanSlot) -> f64| {
        if float_flags {
            floats(field)
        } else {
            Value::from(
                plan.iter()
                    .map(|slot| py::int(field(slot)).expect("a flag of 64 bits"))
                    .collect::<Vec<i64>>(),
            )
        }
    };
    let strings = |field: fn(&TailPlanSlot) -> &str| Value::list(plan.iter().map(field));
    Value::map([
        ("slot", ints(|slot| slot.slot)),
        ("hour_from_start", floats(|slot| slot.hour_from_start)),
        ("action", strings(|slot| &slot.action)),
        (
            "alternative_action",
            strings(|slot| &slot.alternative_action),
        ),
        (
            "decision_margin_euro",
            floats(|slot| slot.decision_margin_euro),
        ),
        (
            "soc_start_percentage",
            floats(|slot| slot.soc_start_percentage),
        ),
        ("soc_end_percentage", floats(|slot| slot.soc_end_percentage)),
        ("pv_wh", floats(|slot| slot.pv_wh)),
        ("load_wh", floats(|slot| slot.load_wh)),
        ("grid_import_wh", floats(|slot| slot.grid_import_wh)),
        ("grid_export_wh", floats(|slot| slot.grid_export_wh)),
        ("battery_charge_wh", floats(|slot| slot.battery_charge_wh)),
        (
            "battery_discharge_wh",
            floats(|slot| slot.battery_discharge_wh),
        ),
        (
            "import_price_euro_per_kwh",
            floats(|slot| slot.import_price_euro_per_kwh),
        ),
        (
            "feed_in_tariff_euro_per_kwh",
            floats(|slot| slot.feed_in_tariff_euro_per_kwh),
        ),
        ("slot_value_euro", floats(|slot| slot.slot_value_euro)),
        (
            "remaining_value_euro",
            floats(|slot| slot.remaining_value_euro),
        ),
        ("ac_charge_factor", floats(|slot| slot.ac_charge_factor)),
        ("dc_charge_allowed", flags(|slot| slot.dc_charge_allowed)),
        ("discharge_allowed", flags(|slot| slot.discharge_allowed)),
        (
            "battery_grid_export_factor",
            floats(|slot| slot.battery_grid_export_factor),
        ),
    ])
}

/// Returns a flag of a `TailPlanSlot` as the int of the model: beyond 64 bits as its
/// decimal text, as the recorder writes such ints.
fn flag_value(flag: f64) -> Value {
    py::int(flag).map_or_else(|| Value::from(format!("{flag:.0}")), Value::from)
}

/// Returns a recorded int flag as the port holds it.
fn flag(value: &Value) -> Result<f64, Error> {
    let flag = value.as_i64()?;
    #[allow(clippy::cast_precision_loss, reason = "the recorded flags are small")]
    Ok(flag as f64)
}

/// Returns one slot as the dict of `TailPlanSlot.model_dump()`.
fn slot_value(slot: &TailPlanSlot) -> Value {
    Value::map([
        ("slot", Value::from(slot.slot)),
        ("hour_from_start", Value::from(slot.hour_from_start)),
        ("action", Value::from(slot.action.as_str())),
        (
            "alternative_action",
            Value::from(slot.alternative_action.as_str()),
        ),
        (
            "decision_margin_euro",
            Value::from(slot.decision_margin_euro),
        ),
        (
            "soc_start_percentage",
            Value::from(slot.soc_start_percentage),
        ),
        ("soc_end_percentage", Value::from(slot.soc_end_percentage)),
        ("pv_wh", Value::from(slot.pv_wh)),
        ("load_wh", Value::from(slot.load_wh)),
        ("grid_import_wh", Value::from(slot.grid_import_wh)),
        ("grid_export_wh", Value::from(slot.grid_export_wh)),
        ("battery_charge_wh", Value::from(slot.battery_charge_wh)),
        (
            "battery_discharge_wh",
            Value::from(slot.battery_discharge_wh),
        ),
        (
            "import_price_euro_per_kwh",
            Value::from(slot.import_price_euro_per_kwh),
        ),
        (
            "feed_in_tariff_euro_per_kwh",
            Value::from(slot.feed_in_tariff_euro_per_kwh),
        ),
        ("slot_value_euro", Value::from(slot.slot_value_euro)),
        (
            "remaining_value_euro",
            Value::from(slot.remaining_value_euro),
        ),
        ("ac_charge_factor", Value::from(slot.ac_charge_factor)),
        ("dc_charge_allowed", flag_value(slot.dc_charge_allowed)),
        ("discharge_allowed", flag_value(slot.discharge_allowed)),
        (
            "battery_grid_export_factor",
            Value::from(slot.battery_grid_export_factor),
        ),
    ])
}

/// Returns diagnostics as the dict of `TailDiagnostics.model_dump()`.
fn diagnostics_value(diagnostics: &TailDiagnostics) -> Value {
    Value::map([
        ("slots", Value::from(diagnostics.slots)),
        ("slot_hours", Value::from(diagnostics.slot_hours)),
        ("soc_grid_points", Value::from(diagnostics.soc_grid_points)),
        (
            "min_import_price_euro_per_kwh",
            Value::from(diagnostics.min_import_price_euro_per_kwh),
        ),
        (
            "max_import_price_euro_per_kwh",
            Value::from(diagnostics.max_import_price_euro_per_kwh),
        ),
        (
            "min_feed_in_tariff_euro_per_kwh",
            Value::from(diagnostics.min_feed_in_tariff_euro_per_kwh),
        ),
        (
            "max_feed_in_tariff_euro_per_kwh",
            Value::from(diagnostics.max_feed_in_tariff_euro_per_kwh),
        ),
        (
            "negative_import_price_slots",
            Value::from(diagnostics.negative_import_price_slots),
        ),
        (
            "positive_battery_export_slots",
            Value::from(diagnostics.positive_battery_export_slots),
        ),
    ])
}

/// Returns the curve with the trace `_changed` of the target makes for the argument
/// `change` of a call.
fn changed(mut curve: ValueCurve, call: &Call) -> Result<ValueCurve, Error> {
    let Some(change) = call.args().get("change") else {
        return Ok(curve);
    };
    let Some(trace) = curve.trace.as_mut() else {
        return Ok(curve);
    };
    let zeros = |shape: &[usize]| NdArray::filled(shape, 0.0);
    match change.as_str()? {
        "" => {}
        "no tariffs" => trace.arrays[3].clear(),
        "flags of 1e20" => {
            let rows = trace.actions.shape()[0];
            for row in 0..rows {
                trace.actions[[row, 0]] = 1e20;
            }
        }
        "actions (2, 4, 2), the last element 1" => {
            trace.actions = zeros(&[2, 4, 2]);
            trace.actions[[1, 3, 1]] = 1.0;
        }
        flags if flags.starts_with("DC flags of ") => {
            let flag: f64 = match &flags["DC flags of ".len()..] {
                "nan" => f64::NAN,
                "inf" => f64::INFINITY,
                number => number.parse().expect("a recorded flag"),
            };
            let rows = trace.actions.shape()[0];
            for row in 0..rows {
                trace.actions[[row, 0]] = flag;
            }
        }
        "no action rows" => trace.actions = zeros(&[0, 4]),
        "no actions" => trace.actions = zeros(&[0, 0]),
        "actions of no dimension" => trace.actions = zeros(&[]),
        "actions of one dimension" => trace.actions = zeros(&[4]),
        "three columns" => trace.actions = zeros(&[1, 3]),
        "actions of three dimensions" => {
            let shape = [trace.actions.shape(), &[1]].concat();
            trace.actions = NdArray::from_vec(&shape, trace.actions.as_slice().to_vec())
                .expect("the same elements");
        }
        other => return Err(Error::Value(format!("an unknown change {other}"))),
    }
    Ok(curve)
}

#[test]
fn tail_plan_matches_python() -> Result<(), Error> {
    let builds = Builds::load()?;
    let mut curves: BTreeMap<String, ValueCurve> = BTreeMap::new();
    replay("objective/tailvalue/tail_plan", |call, report| {
        let name = call.arg("build")?.as_str()?.to_owned();
        let curve = curves
            .entry(name.clone())
            .or_insert_with(|| builds.of(&name).curve());
        let curve = &changed(curve.clone(), call)?;
        let change = call.args().get("change").map(Value::as_str).transpose()?;
        let float_flags = change
            .is_some_and(|change| change == "flags of 1e20" || change.starts_with("DC flags of "));
        let actual = tail_plan(
            curve,
            number(call.arg("energy_wh")?)?,
            number(call.arg("control_horizon_hours")?)?,
        );
        report.add(compare_outcome(
            call,
            actual.map(|plan| plan_columns(&plan, float_flags)),
        ));
        Ok(())
    })
}

#[test]
fn tail_plan_of_a_curve_without_trace_is_empty() -> Result<(), Error> {
    replay("objective/tailvalue/tail_plan_of_curve", |call, report| {
        let actual = tail_plan(&ValueCurve::default(), number(call.arg("energy_wh")?)?, 0.0);
        report.add(compare_outcome(
            call,
            actual.map(|plan| plan_columns(&plan, false)),
        ));
        Ok(())
    })
}

#[test]
fn tail_diagnostics_match_python() -> Result<(), Error> {
    let builds = Builds::load()?;
    replay("objective/tailvalue/tail_diagnostics", |call, report| {
        let build = call.arg("build")?;
        let curve = if build.is_null() {
            ValueCurve::default()
        } else {
            changed(builds.of(build.as_str()?).curve(), call)?
        };
        let actual = tail_diagnostics(&curve)
            .map(|found| found.map_or(Value::Null, |found| diagnostics_value(&found)));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// A flag beyond 64 bits, as `int()` of a flag of `1e20` or a caller gives it: written as
/// its decimal text. A caller's int beyond 2^53 is already rounded in the `f64` of the
/// port: `9223372036854775807` is `9223372036854775808` (`rust/PORTING.md`).
#[test]
fn a_flag_beyond_64_bits_is_written_as_text() -> Result<(), Error> {
    #[allow(clippy::cast_precision_loss, reason = "the rounding the test shows")]
    let slot = TailPlanSlot {
        dc_charge_allowed: 9_007_199_254_740_993_i64 as f64,
        discharge_allowed: i64::MAX as f64,
        ..TailPlanSlot::default()
    };
    let value = slot_value(&slot);
    assert_eq!(
        value.get("dc_charge_allowed")?.as_i64()?,
        9_007_199_254_740_992
    );
    assert_eq!(
        value.get("discharge_allowed")?.as_str()?,
        "9223372036854775808"
    );
    Ok(())
}

#[test]
fn tail_plan_slot_has_the_defaults_of_the_model() -> Result<(), Error> {
    replay(
        "objective/tailvalue/tail_plan_slot_model",
        |call, report| {
            let fields = call.arg("fields")?;
            let float = |name: &str| fields.get(name).and_then(number);
            let actual = TailPlanSlot {
                slot: fields.get("slot")?.as_i64()?,
                hour_from_start: float("hour_from_start")?,
                action: fields.get("action")?.as_str()?.to_owned(),
                soc_start_percentage: float("soc_start_percentage")?,
                soc_end_percentage: float("soc_end_percentage")?,
                pv_wh: float("pv_wh")?,
                load_wh: float("load_wh")?,
                grid_import_wh: float("grid_import_wh")?,
                grid_export_wh: float("grid_export_wh")?,
                battery_charge_wh: float("battery_charge_wh")?,
                battery_discharge_wh: float("battery_discharge_wh")?,
                import_price_euro_per_kwh: float("import_price_euro_per_kwh")?,
                feed_in_tariff_euro_per_kwh: float("feed_in_tariff_euro_per_kwh")?,
                slot_value_euro: float("slot_value_euro")?,
                remaining_value_euro: float("remaining_value_euro")?,
                ac_charge_factor: float("ac_charge_factor")?,
                dc_charge_allowed: flag(fields.get("dc_charge_allowed")?)?,
                discharge_allowed: flag(fields.get("discharge_allowed")?)?,
                battery_grid_export_factor: float("battery_grid_export_factor")?,
                ..TailPlanSlot::default()
            };
            report.add(call.compare_result(slot_value(&actual)));
            Ok(())
        },
    )
}

#[test]
fn tail_diagnostics_have_the_defaults_of_the_model() -> Result<(), Error> {
    replay(
        "objective/tailvalue/tail_diagnostics_model",
        |call, report| {
            report.add(call.compare_result(diagnostics_value(&TailDiagnostics::default())));
            Ok(())
        },
    )
}
