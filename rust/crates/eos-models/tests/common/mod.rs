//! Readers of recorded device parameters and helpers to compare failures, shared by the
//! golden tests of this crate and of `eos-kernel`.

#![allow(
    dead_code,
    reason = "each test binary uses another part of this module"
)]

use eos_models::Error as ModelError;
use eos_models::appliance::ApplianceParams;
use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_models::thermal::{ThermalArrays, ThermalParams, ThermalParamsArgs};
use eos_numeric::NdArray;
use eos_parity::{Array, Call, Error, Exception, Mismatch, Value};

/// Returns a recorded number that Python uses as a float: a float or an int.
pub fn number(value: &Value) -> Result<f64, Error> {
    match value {
        #[allow(clippy::cast_precision_loss)]
        Value::Int(int) => Ok(*int as f64),
        other => other.as_f64(),
    }
}

/// Returns `2**power + more` for a recorded power: an int a golden value, with its ints
/// of 64 bits and a sign, cannot hold. The recorder passes such an int by its power too.
///
/// # Panics
///
/// If the int does not fit 64 bits without a sign: the types of the port have no place
/// for it.
pub fn two_to(power: &Value, more: i64) -> Result<usize, Error> {
    let power = u32::try_from(power.as_usize()?).expect("a power up to 64");
    let value = (1_i128 << power) + i128::from(more);
    Ok(usize::try_from(value).expect("an int of 64 bits without a sign"))
}

/// Returns the floats of a recorded tuple of numbers.
pub fn floats(value: &Value) -> Result<Vec<f64>, Error> {
    value.as_list()?.iter().map(number).collect()
}

/// Returns the floats of a recorded tuple of numbers, `None` for `None`.
pub fn optional_floats(value: &Value) -> Result<Option<Vec<f64>>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        floats(value).map(Some)
    }
}

/// Returns the curve of a recorded tuple of points.
pub fn points(value: &Value) -> Result<Vec<(f64, f64)>, Error> {
    let mut points = Vec::new();
    for point in value.as_list()? {
        let point = point.as_list()?;
        points.push((number(&point[0])?, number(&point[1])?));
    }
    Ok(points)
}

/// Returns the curve of a recorded dataclass field: a tuple of points or `None`.
pub fn curve(value: &Value) -> Result<Option<Vec<(f64, f64)>>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        points(value).map(Some)
    }
}

/// Returns the bools of a recorded tuple of bools, `None` for `None`.
pub fn optional_bools(value: &Value) -> Result<Option<Vec<bool>>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_list()?
        .iter()
        .map(Value::as_bool)
        .collect::<Result<_, _>>()
        .map(Some)
}

/// Returns the parameters of a recorded `StorageParams`.
pub fn storage_params(value: &Value) -> Result<StorageParams, Error> {
    let float = |name: &str| value.get(name)?.as_f64();
    Ok(StorageParams {
        capacity_wh: float("capacity_wh")?,
        initial_soc_pct: float("initial_soc_pct")?,
        min_soc_pct: float("min_soc_pct")?,
        max_soc_pct: float("max_soc_pct")?,
        charging_efficiency: float("charging_efficiency")?,
        discharging_efficiency: float("discharging_efficiency")?,
        max_charge_power_w: float("max_charge_power_w")?,
        max_discharge_power_w: float("max_discharge_power_w")?,
        lcos_per_kwh: float("lcos_per_kwh")?,
        charge_rates: floats(value.get("charge_rates")?)?,
        peak_shaving: value.get("peak_shaving")?.as_bool()?,
        charge_power_step_w: value.get("charge_power_step_w")?.as_optional_f64()?,
        charge_power_limit_w_by_soc: optional_floats(value.get("charge_power_limit_w_by_soc")?)?,
        discharge_power_limit_w_by_soc: optional_floats(
            value.get("discharge_power_limit_w_by_soc")?,
        )?,
        charging_efficiency_curve: curve(value.get("charging_efficiency_curve")?)?,
        discharging_efficiency_curve: curve(value.get("discharging_efficiency_curve")?)?,
        is_vehicle: value.get("is_vehicle")?.as_bool()?,
        available: optional_bools(value.get("available")?)?,
        discharge_floor_pct: optional_floats(value.get("discharge_floor_pct")?)?,
        full_charge_hold_slots: value.get("full_charge_hold_slots")?.as_i64()?,
    })
}

/// Returns the parameters of a recorded tuple of `StorageParams`.
pub fn storages(value: &Value) -> Result<Vec<StorageParams>, Error> {
    value.as_list()?.iter().map(storage_params).collect()
}

/// Returns the parameters of a recorded `InverterParams`.
pub fn inverter_params(value: &Value) -> Result<InverterParams, Error> {
    Ok(InverterParams {
        max_power_w: value.get("max_power_w")?.as_f64()?,
        battery_index: value.get("battery_index")?.as_optional_usize()?,
        dc_to_ac_efficiency: value.get("dc_to_ac_efficiency")?.as_f64()?,
        ac_to_dc_efficiency: value.get("ac_to_dc_efficiency")?.as_f64()?,
        dc_to_ac_efficiency_curve: curve(value.get("dc_to_ac_efficiency_curve")?)?,
        ac_to_dc_efficiency_curve: curve(value.get("ac_to_dc_efficiency_curve")?)?,
        max_ac_charge_power_w: value.get("max_ac_charge_power_w")?.as_optional_f64()?,
        ac_charge_limits_total_charge: value.get("ac_charge_limits_total_charge")?.as_bool()?,
        dc_to_ac_efficiency_reference_load_fraction: value
            .get("dc_to_ac_efficiency_reference_load_fraction")?
            .as_f64()?,
        standby_power_w: value.get("standby_power_w")?.as_f64()?,
    })
}

/// Returns the parameters of a recorded `ApplianceParams`.
pub fn appliance_params(value: &Value) -> Result<ApplianceParams, Error> {
    Ok(ApplianceParams {
        run_energy_wh: floats(value.get("run_energy_wh")?)?,
        pinned_load_wh: optional_floats(value.get("pinned_load_wh")?)?,
    })
}

/// Checks a failure against the recorded exception: its class and its message.
///
/// Of a `TypingError` only the class, the one exemption from the message: the text numba
/// writes is the report of a failed compilation. For `table_entry` of a two-dimensional
/// array it starts "Failed in nopython mode pipeline (step: nopython frontend)", "No
/// implementation of function Function(<built-in function getitem>) found for
/// signature:", ">>> getitem(array(float64, 2d, C), Tuple(int64, int64,
/// Literal\[int\](0)))" and goes on with every candidate numba tried and paths of its
/// installation. The port says "tables has 2 dimensions, the compiled reference is
/// written for 3", and the recorder keeps a fixed text (`parity.case.TYPING_MESSAGE`).
/// What is compared besides the class is the moment: a call that raises it has written
/// nothing (`after` of the record) and converted no int.
///
/// # Panics
///
/// If the failure is no exception of Python ([`ModelError::Undefined`]).
pub fn compare_error(call: &Call, error: &ModelError) -> Result<(), Mismatch> {
    assert!(
        error.python_type().is_some(),
        "{}: not an exception of Python: {error}",
        call.place()
    );
    if matches!(error, ModelError::Typing(_)) {
        // The exemption: the class with the text of the record, which is the recorder's.
        let recorded = call
            .raised()
            .map_or_else(String::new, |raised| raised.message.clone());
        return call.compare_raised(&Exception::new("TypingError", recorded));
    }
    call.compare_raised(error)
}

/// Reads the aliases of a call and checks that the port may leave them out.
///
/// The reference shares arrays where the port has values of their own: a result that is
/// an argument or a view of one (a `ThermalParams` keeps the arrays it was given, a point
/// of a wide efficiency curve is a view of the curve), and a device whose fields are also
/// in its cache of arrays. The port returns owned values and takes shared references
/// (`rust/PORTING.md`, "What the port does differently"), so it cannot replay that
/// structure. It makes no difference to a result while no function writes to a shared
/// array: this helper fails for a group before the call that holds an array argument the
/// call changed (an output array that is also another argument).
///
/// # Panics
///
/// If an array the call wrote to was shared with another value before the call.
pub fn owned_values(call: &Call) {
    let aliases = call.aliases();
    let written: Vec<&str> = call
        .changed()
        .filter(|name| matches!(call.arg(name), Ok(Value::Array(_))))
        .collect();
    for alias in &aliases.before {
        for path in alias.paths() {
            let shared = path.argument().is_some_and(|name| written.contains(&name));
            assert!(
                !shared,
                "{}: {path} is written by the call and shared with another value",
                call.place()
            );
        }
    }
}

/// Returns a value of the port with the memory layout and the read-only mark that the
/// arrays of the record have at the same places.
///
/// The results of the port are owned arrays in C order. Where the reference hands out a
/// view of a larger array (the rows per device of a simulation result are views of one
/// array of all devices), the elements at the same indices are compared, and what a
/// caller of the reference could do with the view (write through it into the other
/// rows' array, reduce it in memory order) has no counterpart: `rust/PORTING.md`, "What
/// the port does differently".
pub fn layouts_as_recorded(actual: Value, recorded: &Value) -> Value {
    match (actual, recorded) {
        (Value::Array(array), Value::Array(recorded)) => Value::Array(array.as_recorded(recorded)),
        (Value::List(items), Value::List(recorded)) if items.len() == recorded.len() => {
            Value::List(
                items
                    .into_iter()
                    .zip(recorded)
                    .map(|(item, recorded)| layouts_as_recorded(item, recorded))
                    .collect(),
            )
        }
        (Value::Map(entries), Value::Map(recorded)) => Value::map(
            entries
                .iter()
                .map(|(key, value)| {
                    let value = value.clone();
                    let value = match recorded.get(key) {
                        Some(recorded) => layouts_as_recorded(value, recorded),
                        None => value,
                    };
                    (key.clone(), value)
                })
                .collect::<Vec<_>>(),
        ),
        (actual, _) => actual,
    }
}

/// Compares the outcome of a function whose failures are exceptions of Python.
pub fn compare_outcome<V: Into<Value>>(
    call: &Call,
    actual: Result<V, ModelError>,
) -> Result<(), Mismatch> {
    match actual {
        Ok(value) => call.compare_result(value),
        Err(error) => compare_error(call, &error),
    }
}

/// Returns the results of a function that must not fail for the inputs of an `*_each` case.
///
/// # Panics
///
/// If one call fails: the inputs of these cases are valid.
pub fn each<T>(results: impl Iterator<Item = Result<T, ModelError>>) -> Vec<T> {
    results
        .map(|result| result.expect("the inputs of the *_each cases are valid"))
        .collect()
}

/// Returns the two floats of a returned pair as a recorded tuple.
pub fn pair((first, second): (f64, f64)) -> Value {
    Value::list([first, second])
}

/// Returns the entry of a recorded dict, `None` if it is missing or `None`.
fn entry<'a>(value: &'a Value, name: &str) -> Result<Option<&'a Value>, Error> {
    Ok(value.as_map()?.get(name).filter(|entry| !entry.is_null()))
}

/// Returns the constructor arguments of a recorded `ThermalParams` or of a recorded dict
/// of its keyword arguments; what the dict leaves out has the default of the dataclass.
pub fn thermal_args(value: &Value) -> Result<ThermalParamsArgs, Error> {
    let floats = |name: &str| value.get(name)?.to_f64s();
    let array = |name: &str| value.get(name)?.to_ndarray_f64();
    let optional_floats = |name: &str| entry(value, name)?.map(Value::to_f64s).transpose();
    let optional_array = |name: &str| entry(value, name)?.map(Value::to_ndarray_f64).transpose();
    let mut args = ThermalParamsArgs::new(
        floats("initial_temperature_c")?,
        array("dynamics_a")?,
        array("dynamics_b")?,
        array("dynamics_e")?,
        floats("outdoor_c")?,
        floats("slot_hours")?,
        floats("comfort_min_c")?,
        floats("comfort_max_c")?,
        array("operating_heat_w")?,
        array("operating_electric_w")?,
        value.get("operating_count")?.to_i64s()?,
        floats("capacity_wh_per_k")?,
        floats("reference_temperature_c")?,
    );
    args.protection_min_c = optional_floats("protection_min_c")?;
    args.blocked = entry(value, "blocked")?
        .map(|blocked| blocked.as_array()?.to_bool())
        .transpose()?;
    args.fixed_power_w = optional_floats("fixed_power_w")?;
    args.expected_slot_heat_w = optional_floats("expected_slot_heat_w")?;
    args.under_weight = optional_array("under_weight")?;
    args.defrost_rate_per_hour = optional_array("defrost_rate_per_hour")?;
    args.defrost_electric_w = optional_array("defrost_electric_w")?;
    if let Some(running) = entry(value, "initial_running")? {
        args.initial_running = running.as_bool()?;
    }
    for (name, field) in [
        (
            "running_auxiliary_power_w",
            &mut args.running_auxiliary_power_w,
        ),
        ("startup_energy_wh", &mut args.startup_energy_wh),
        ("startup_warmup_s", &mut args.startup_warmup_s),
        ("max_electric_power_w", &mut args.max_electric_power_w),
        ("reference_heat_w", &mut args.reference_heat_w),
        ("expected_heat_w", &mut args.expected_heat_w),
    ] {
        if let Some(number_value) = entry(value, name)? {
            *field = number(number_value)?;
        }
    }
    if let Some(name) = entry(value, "name")? {
        args.name = name.as_str()?.to_owned();
    }
    if let Some(flags) = entry(value, "defrost_flags")? {
        args.defrost_flags = flags
            .as_list()?
            .iter()
            .map(|flag| flag.as_str().map(str::to_owned))
            .collect::<Result<_, _>>()?;
    }
    Ok(args)
}

/// Returns a recorded `ThermalParams`.
///
/// # Panics
///
/// If the validation fails: a recorded device went through it in Python.
pub fn thermal_params(value: &Value) -> Result<ThermalParams, Error> {
    Ok(ThermalParams::new(thermal_args(value)?).expect("a recorded device is valid"))
}

/// Returns a device as the recorded dataclass: its fields after the validation.
pub fn thermal_value(unit: &ThermalParams) -> Value {
    let optional = |array: Option<&NdArray<f64>>| array.map_or(Value::Null, Value::from);
    Value::map([
        (
            "initial_temperature_c",
            Value::from(unit.initial_temperature_c()),
        ),
        ("dynamics_a", Value::from(unit.dynamics_a())),
        ("dynamics_b", Value::from(unit.dynamics_b())),
        ("dynamics_e", Value::from(unit.dynamics_e())),
        ("outdoor_c", Value::from(unit.outdoor_c())),
        ("slot_hours", Value::from(unit.slot_hours())),
        ("comfort_min_c", Value::from(unit.comfort_min_c())),
        ("comfort_max_c", Value::from(unit.comfort_max_c())),
        ("operating_heat_w", Value::from(unit.operating_heat_w())),
        (
            "operating_electric_w",
            Value::from(unit.operating_electric_w()),
        ),
        ("operating_count", Value::from(unit.operating_count())),
        ("capacity_wh_per_k", Value::from(unit.capacity_wh_per_k())),
        (
            "reference_temperature_c",
            Value::from(unit.reference_temperature_c()),
        ),
        ("protection_min_c", Value::from(unit.protection_min_c())),
        (
            "blocked",
            Value::from(Array::from_bool(&[unit.blocked().len()], unit.blocked())),
        ),
        ("fixed_power_w", Value::from(unit.fixed_power_w())),
        ("initial_running", Value::from(unit.initial_running())),
        (
            "running_auxiliary_power_w",
            Value::from(unit.running_auxiliary_power_w()),
        ),
        ("startup_energy_wh", Value::from(unit.startup_energy_wh())),
        ("startup_warmup_s", Value::from(unit.startup_warmup_s())),
        (
            "max_electric_power_w",
            Value::from(unit.max_electric_power_w()),
        ),
        ("reference_heat_w", Value::from(unit.reference_heat_w())),
        ("expected_heat_w", Value::from(unit.expected_heat_w())),
        (
            "expected_slot_heat_w",
            unit.expected_slot_heat_w().map_or(Value::Null, Value::from),
        ),
        ("under_weight", Value::from(unit.under_weight())),
        ("name", Value::from(unit.name())),
        (
            "defrost_rate_per_hour",
            optional(unit.defrost_rate_per_hour()),
        ),
        ("defrost_electric_w", optional(unit.defrost_electric_w())),
        (
            "defrost_flags",
            Value::list(unit.defrost_flags().iter().map(String::as_str)),
        ),
        // The cache of `arrays()`, empty in a device that was just built.
        ("_arrays", Value::Null),
    ])
}

/// The arrays of the compiled thermal functions as recorded: the `data` tuple.
pub struct ThermalData {
    a: NdArray<f64>,
    b: NdArray<f64>,
    e: NdArray<f64>,
    outdoor: Vec<f64>,
    hours: Vec<f64>,
    op_heat: NdArray<f64>,
    op_electric: NdArray<f64>,
    op_count: Vec<i64>,
    fixed_w: Vec<f64>,
    scalars: [f64; 4],
}

impl ThermalData {
    /// Returns the arrays as the functions take them.
    pub fn arrays(&self) -> ThermalArrays<'_> {
        ThermalArrays {
            a: &self.a,
            b: &self.b,
            e: &self.e,
            outdoor: &self.outdoor,
            hours: &self.hours,
            op_heat: &self.op_heat,
            op_electric: &self.op_electric,
            op_count: &self.op_count,
            fixed_w: &self.fixed_w,
            scalars: self.scalars,
        }
    }
}

/// Returns the recorded `data` tuple of a thermal device.
pub fn thermal_data(value: &Value) -> Result<ThermalData, Error> {
    let data = value.as_list()?;
    assert_eq!(data.len(), 10, "the data tuple has 10 entries");
    let scalars = data[9].to_f64s()?;
    Ok(ThermalData {
        a: data[0].to_ndarray_f64()?,
        b: data[1].to_ndarray_f64()?,
        e: data[2].to_ndarray_f64()?,
        outdoor: data[3].to_f64s()?,
        hours: data[4].to_f64s()?,
        op_heat: data[5].to_ndarray_f64()?,
        op_electric: data[6].to_ndarray_f64()?,
        op_count: data[7].to_i64s()?,
        fixed_w: data[8].to_f64s()?,
        scalars: scalars.as_slice().try_into().expect("four scalars"),
    })
}

/// Returns the arrays of a device as the recorded `data` tuple.
pub fn thermal_data_value(data: &ThermalArrays<'_>) -> Value {
    Value::list([
        Value::from(data.a),
        Value::from(data.b),
        Value::from(data.e),
        Value::from(data.outdoor),
        Value::from(data.hours),
        Value::from(data.op_heat),
        Value::from(data.op_electric),
        Value::from(data.op_count),
        Value::from(data.fixed_w),
        Value::from(data.scalars.as_slice()),
    ])
}

/// Returns bools as the recorded array of the given shape.
pub fn bools(shape: &[usize], values: &[bool]) -> Value {
    Value::from(Array::from_bool(shape, values))
}

/// Returns floats as the recorded array of the given shape.
pub fn shaped(shape: &[usize], values: &[f64]) -> Value {
    Value::from(Array::from_f64(shape, values))
}
