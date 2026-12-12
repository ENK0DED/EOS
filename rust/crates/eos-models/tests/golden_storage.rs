//! Replays the golden cases of `akkudoktoreos.devices.models.storage`.

mod common;

use common::{compare_outcome, pair, points, storage_params, storages, two_to};
use eos_models::Error as ModelError;
use eos_models::storage::{self, StorageParams};
use eos_numeric::NdArray;
use eos_parity::{Array, Call, Case, Error, Report, Value};

/// Returns the float argument of a call.
fn float(call: &Call, name: &str) -> Result<f64, Error> {
    call.arg(name)?.as_f64()
}

/// Returns the array argument of a call.
fn array(call: &Call, name: &str) -> Result<NdArray<f64>, Error> {
    call.arg(name)?.to_ndarray_f64()
}

/// Returns a list of floats as the recorded tuple of floats.
fn tuple(values: Vec<f64>) -> Value {
    Value::list(values)
}

/// Returns rows of five floats as the recorded array.
fn rows(values: &[[f64; 5]]) -> Value {
    let flat: Vec<f64> = values.iter().flatten().copied().collect();
    Value::from(Array::from_f64(&[values.len(), 5], &flat))
}

#[test]
fn the_defaults_are_those_of_the_python_dataclass() -> Result<(), Error> {
    // The storage of this call sets only the capacity and one limit table.
    let case = Case::load("models/storage/pack_storages")?;
    let call = case
        .calls
        .iter()
        .find(|call| call.label == "a charge limit table of two values")
        .expect("the call");
    let recorded = storage_params(&call.arg("storages")?.as_list()?[0])?;
    let mut expected = StorageParams::new(1000.0);
    expected.charge_power_limit_w_by_soc = Some(vec![1.0, 2.0]);
    assert_eq!(recorded, expected);
    assert_eq!(recorded.available, expected.available);
    assert_eq!(recorded.discharge_floor_pct, expected.discharge_floor_pct);
    Ok(())
}

#[test]
fn storages_compare_like_the_python_dataclass() {
    let storage = StorageParams::new(5000.0);
    let mut other = storage.clone();
    other.available = Some(vec![true, false]);
    other.discharge_floor_pct = Some(vec![10.0]);
    assert_eq!(storage, other, "the two fields do not count");
    other.full_charge_hold_slots = 1;
    assert_ne!(storage, other);
}

#[test]
#[allow(clippy::eq_op, reason = "the test is that a value differs from itself")]
fn a_storage_with_a_nan_is_not_equal_to_itself() {
    // The Python dataclass compares tuples, which take the same float object for equal.
    // Rust has no such identity: PORTING.md lists it under what the port does differently.
    let mut field = StorageParams::new(5000.0);
    field.lcos_per_kwh = f64::NAN;
    assert!(field != field);
    assert_ne!(field, field.clone());
    let mut rate = StorageParams::new(5000.0);
    rate.charge_rates = vec![0.5, f64::NAN];
    assert_ne!(rate, rate.clone());
}

#[test]
fn pack_storages() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/pack_storages")?.calls {
        let actual = storage::pack_storages(
            &storages(call.arg("storages")?)?,
            float(call, "slot_duration_h")?,
            call.arg("slots")?.as_usize()?,
        )
        .map(|packed| {
            Value::list([
                &packed.fields,
                &packed.tables,
                &packed.rates,
                &packed.available,
            ])
        });
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

/// Returns the number of slots `2**power - less` of a call.
fn slots(call: &Call) -> Result<usize, Error> {
    two_to(call.arg("power")?, -call.arg("less")?.as_i64()?)
}

#[test]
fn pack_storages_slots() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/pack_storages_slots")?.calls {
        let actual = storage::pack_storages(
            &storages(call.arg("storages")?)?,
            float(call, "slot_duration_h")?,
            slots(call)?,
        )
        .map(|packed| {
            Value::list([
                &packed.fields,
                &packed.tables,
                &packed.rates,
                &packed.available,
            ])
        });
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn pack_discharge_floors_slots() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/pack_discharge_floors_slots")?.calls {
        let actual =
            storage::pack_discharge_floors(&storages(call.arg("storages")?)?, slots(call)?);
        report.add(compare_outcome(
            call,
            actual.map(|floors| Value::from(&floors)),
        ));
    }
    report.finish();
    Ok(())
}

#[test]
fn table_entry_storage() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/table_entry_storage")?.calls {
        let actual = storage::table_entry(
            &array(call, "tables")?,
            two_to(call.arg("power")?, 0)?,
            call.arg("table")?.as_usize()?,
            call.arg("index")?.as_i64()?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn levels_with_steps() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/levels_with_steps")?.calls {
        let actual = storage::levels_with_steps(&storage_params(call.arg("storage")?)?).map(tuple);
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

/// Returns whether a result is the error for what the reference does not define, with a
/// text that names the input.
fn undefined<T>(result: Result<T, ModelError>, input: &str) -> bool {
    matches!(result, Err(ModelError::Undefined(text)) if text.contains(input))
}

/// A storage and 2^57 slots are valid dimensions of numpy, and a MemoryError on the
/// machine of the golden cases ("Unable to allocate 1.00 EiB"): what Python does depends
/// on its machine, so the port names the array instead. The sizes numpy itself refuses are
/// the cases `pack_storages_slots` and `pack_discharge_floors_slots`.
#[test]
fn arrays_of_more_memory_than_the_bound_are_undefined() {
    let one = [StorageParams::new(1.0)];
    assert!(undefined(
        storage::pack_storages(&one, 1.0, 1 << 57),
        "an array of shape (1, 144115188075855872) takes 1152921504606846976 bytes"
    ));
    assert!(undefined(
        storage::pack_discharge_floors(&one, 1 << 57),
        "an array of shape (1, 144115188075855872) takes 1152921504606846976 bytes"
    ));
    // One float more than the bound of 2^35 bytes.
    assert!(undefined(
        storage::pack_discharge_floors(&one, (1 << 32) + 1),
        "an array of shape (1, 4294967297) takes 34359738376 bytes"
    ));
}

#[test]
fn levels_that_python_does_not_define_are_errors() {
    let mut storage = StorageParams::new(5000.0);
    // The order of a Python set with a NaN follows from the address of the NaN.
    storage.charge_rates = vec![0.0, f64::NAN, 1.0];
    assert!(undefined(
        storage::levels_with_steps(&storage),
        "charge_rates has 3 rates and one is NaN"
    ));
    assert!(undefined(
        storage::pack_storages(std::slice::from_ref(&storage), 1.0, 2),
        "charge_rates has 3 rates and one is NaN"
    ));
    storage.charge_rates = vec![f64::NAN, f64::NAN];
    assert!(undefined(
        storage::levels_with_steps(&storage),
        "charge_rates has 2 rates and one is NaN"
    ));
    // 2500 ... 5000 W in steps of 1e-9 W: 2.5e12 multiples. The reference holds them and
    // their distances to the two levels in 1e14 bytes, more than the bound of 2^35.
    storage.charge_rates = vec![0.0, 0.5, 1.0];
    storage.charge_power_step_w = Some(1e-9);
    assert!(undefined(
        storage::levels_with_steps(&storage),
        "charge_power_step_w 1e-09 W has 2500000000001 multiples"
    ));
    // The bound itself: 2^32 / 5 multiples (rounded down) for two positive levels are
    // within it, one more is not.
    storage.max_charge_power_w = 1.0;
    storage.charge_power_step_w = Some(1.0);
    storage.charge_rates = vec![1.0, 858_993_460.0];
    assert!(undefined(
        storage::levels_with_steps(&storage),
        "has 858993460 multiples"
    ));
}

#[test]
fn levels_at_the_memory_bound_are_computed() {
    // 2^32 / 5 multiples (rounded down) for two positive levels: the arrays of the
    // reference would take 8 bytes less than the bound of 2^35. All multiples are within
    // 1e-9 of the lower level, so the result is the two levels, and it takes no memory
    // here. (The reference machine cannot record this case.)
    let mut storage = StorageParams::new(1.0);
    storage.max_charge_power_w = 1.0;
    let step = f64::from_bits(0x3c10_0000_0000_0000); // 2^-62
    storage.charge_power_step_w = Some(step);
    storage.charge_rates = vec![step, 858_993_459.0 * step];
    assert_eq!(
        storage::levels_with_steps(&storage).expect("within the bound"),
        [step, 858_993_459.0 * step]
    );
}

#[test]
fn dense_curve() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/dense_curve")?.calls {
        let actual = storage::dense_curve(&points(call.arg("curve")?)?)
            .map(|values| Value::from(Array::from_f64(&[values.len()], &values)));
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn pack_discharge_floors() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/pack_discharge_floors")?.calls {
        let actual = storage::pack_discharge_floors(
            &storages(call.arg("storages")?)?,
            call.arg("slots")?.as_usize()?,
        );
        report.add(compare_outcome(
            call,
            actual.map(|floors| Value::from(&floors)),
        ));
    }
    report.finish();
    Ok(())
}

#[test]
fn table_entry_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/table_entry_each")?.calls {
        let tables = array(call, "tables")?;
        let actual: Vec<f64> = call
            .arg("index")?
            .to_i64s()?
            .into_iter()
            .map(|index| {
                storage::table_entry(
                    &tables,
                    call.arg("storage")?.as_usize()?,
                    call.arg("table")?.as_usize()?,
                    index,
                )
                .expect("the inputs of the *_each cases are valid")
                .pipe(Ok)
            })
            .collect::<Result<_, Error>>()?;
        report.add(call.compare_result(Value::from(Array::from_f64(&[actual.len()], &actual))));
    }
    report.finish();
    Ok(())
}

/// `value.pipe(f)` is `f(value)`: keeps a chain readable.
trait Pipe: Sized {
    fn pipe<R>(self, function: impl FnOnce(Self) -> R) -> R {
        function(self)
    }
}

impl<T> Pipe for T {}

/// Returns the floats as the recorded one-dimensional array.
fn vector(values: &[f64]) -> Value {
    Value::from(Array::from_f64(&[values.len()], values))
}

#[test]
fn discharge_slot_cap_wh() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/discharge_slot_cap_wh")?.calls {
        let actual = storage::discharge_slot_cap_wh(
            &array(call, "fields")?,
            &array(call, "tables")?,
            float(call, "soc_wh")?,
            call.arg("storage")?.as_usize()?,
            float(call, "slot_duration_h")?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual));
    }
    for call in &Case::load("models/storage/discharge_slot_cap_wh_each")?.calls {
        let fields = array(call, "fields")?;
        let tables = array(call, "tables")?;
        let actual: Vec<f64> = call
            .arg("soc_wh")?
            .to_f64s()?
            .into_iter()
            .map(|soc_wh| {
                Ok(storage::discharge_slot_cap_wh(
                    &fields,
                    &tables,
                    soc_wh,
                    call.arg("storage")?.as_usize()?,
                    float(call, "slot_duration_h")?,
                    float(call, "scale")?,
                )
                .expect("the inputs of the *_each cases are valid"))
            })
            .collect::<Result<_, Error>>()?;
        report.add(call.compare_result(vector(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn discharging_efficiency_at() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/discharging_efficiency_at")?.calls {
        let actual = storage::discharging_efficiency_at(
            &array(call, "fields")?,
            &array(call, "tables")?,
            call.arg("storage")?.as_usize()?,
            float(call, "slot_raw_wh")?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual));
    }
    for call in &Case::load("models/storage/discharging_efficiency_at_each")?.calls {
        let fields = array(call, "fields")?;
        let tables = array(call, "tables")?;
        let storage = call.arg("storage")?.as_usize()?;
        let scale = float(call, "scale")?;
        let actual: Result<Vec<f64>, _> = call
            .arg("slot_raw_wh")?
            .to_f64s()?
            .into_iter()
            .map(|raw| storage::discharging_efficiency_at(&fields, &tables, storage, raw, scale))
            .collect();
        report.add(compare_outcome(call, actual.map(|values| vector(&values))));
    }
    report.finish();
    Ok(())
}

#[test]
fn rated_discharge_energy_dc_wh() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/rated_discharge_energy_dc_wh")?.calls {
        let actual = storage::rated_discharge_energy_dc_wh(
            &array(call, "fields")?,
            &array(call, "tables")?,
            call.arg("storage")?.as_usize()?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn remaining_discharge_energy_dc_wh() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/remaining_discharge_energy_dc_wh")?.calls {
        let actual = storage::remaining_discharge_energy_dc_wh(
            &array(call, "fields")?,
            &array(call, "tables")?,
            float(call, "soc_wh")?,
            float(call, "discharged_raw_wh")?,
            call.arg("storage")?.as_usize()?,
            float(call, "slot_duration_h")?,
            float(call, "scale")?,
            float(call, "floor_wh")?,
        );
        report.add(compare_outcome(call, actual));
    }
    for call in &Case::load("models/storage/remaining_discharge_energy_dc_wh_each")?.calls {
        let fields = array(call, "fields")?;
        let tables = array(call, "tables")?;
        let soc = call.arg("soc_wh")?.to_f64s()?;
        let raw = call.arg("discharged_raw_wh")?.to_f64s()?;
        let floor = call.arg("floor_wh")?.to_f64s()?;
        let mut actual = Vec::new();
        for ((soc_wh, raw_wh), floor_wh) in soc.into_iter().zip(raw).zip(floor) {
            actual.push(
                storage::remaining_discharge_energy_dc_wh(
                    &fields,
                    &tables,
                    soc_wh,
                    raw_wh,
                    call.arg("storage")?.as_usize()?,
                    float(call, "slot_duration_h")?,
                    float(call, "scale")?,
                    floor_wh,
                )
                .expect("no division by zero in this case"),
            );
        }
        report.add(call.compare_result(vector(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn discharge() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/discharge")?.calls {
        // The function updates three arrays: start from their content before the call.
        let mut soc = call.arg("soc")?.to_f64s()?;
        let mut discharged_raw = call.arg("discharged_raw")?.to_f64s()?;
        let mut discharged_dc = call.arg("discharged_dc")?.to_f64s()?;
        let actual = storage::discharge(
            &array(call, "fields")?,
            &array(call, "tables")?,
            &mut soc,
            &mut discharged_raw,
            &mut discharged_dc,
            call.arg("storage")?.as_usize()?,
            float(call, "request_dc_wh")?,
            float(call, "slot_duration_h")?,
            float(call, "scale")?,
            float(call, "limit_factor")?,
            float(call, "floor_wh")?,
        );
        report.add(compare_outcome(call, actual.map(pair)));
        report.add(call.compare_after("soc", vector(&soc)));
        report.add(call.compare_after("discharged_raw", vector(&discharged_raw)));
        report.add(call.compare_after("discharged_dc", vector(&discharged_dc)));
    }
    report.finish();
    Ok(())
}

#[test]
fn discharge_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/discharge_each")?.calls {
        let fields = array(call, "fields")?;
        let tables = array(call, "tables")?;
        let storage = call.arg("storage")?.as_usize()?;
        let count = fields.shape()[0];
        let mut soc = vec![0.0; count];
        soc[storage] = float(call, "soc_wh")?;
        let mut discharged_raw = vec![0.0; count];
        let mut discharged_dc = vec![0.0; count];
        let requests = call.arg("request_dc_wh")?.to_f64s()?;
        let factors = call.arg("limit_factor")?.to_f64s()?;
        let floors = call.arg("floor_wh")?.to_f64s()?;
        let mut actual = Vec::new();
        for ((request, factor), floor) in requests.into_iter().zip(factors).zip(floors) {
            let (delivered, losses) = storage::discharge(
                &fields,
                &tables,
                &mut soc,
                &mut discharged_raw,
                &mut discharged_dc,
                storage,
                request,
                float(call, "slot_duration_h")?,
                float(call, "scale")?,
                factor,
                floor,
            )
            .expect("no division by zero in this case");
            actual.push([
                delivered,
                losses,
                soc[storage],
                discharged_raw[storage],
                discharged_dc[storage],
            ]);
        }
        report.add(call.compare_result(rows(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn charge() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/charge")?.calls {
        // The function updates three arrays: start from their content before the call.
        let mut soc = call.arg("soc")?.to_f64s()?;
        let mut charged_raw = call.arg("charged_raw")?.to_f64s()?;
        let mut charged_stored = call.arg("charged_stored")?.to_f64s()?;
        let charge_cap_raw = call.arg("charge_cap_raw")?.to_f64s()?;
        let actual = storage::charge(
            &array(call, "fields")?,
            &array(call, "tables")?,
            &array(call, "rates")?,
            &mut soc,
            &mut charged_raw,
            &mut charged_stored,
            &charge_cap_raw,
            call.arg("storage")?.as_usize()?,
            float(call, "request_wh")?,
            float(call, "factor")?,
            call.arg("by_factor")?.as_bool()?,
            float(call, "slot_duration_h")?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual.map(pair)));
        report.add(call.compare_after("soc", vector(&soc)));
        report.add(call.compare_after("charged_raw", vector(&charged_raw)));
        report.add(call.compare_after("charged_stored", vector(&charged_stored)));
        report.add(call.compare_after("charge_cap_raw", vector(&charge_cap_raw)));
    }
    report.finish();
    Ok(())
}

#[test]
fn charge_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/storage/charge_each")?.calls {
        let fields = array(call, "fields")?;
        let tables = array(call, "tables")?;
        let rates = array(call, "rates")?;
        let storage = call.arg("storage")?.as_usize()?;
        let count = fields.shape()[0];
        let mut soc = vec![0.0; count];
        soc[storage] = float(call, "soc_wh")?;
        let mut charged_raw = vec![0.0; count];
        let mut charged_stored = vec![0.0; count];
        let cap = vec![float(call, "charge_cap_raw_wh")?; count];
        let requests = call.arg("request_wh")?.to_f64s()?;
        let factors = call.arg("factor")?.to_f64s()?;
        let levelled = call.arg("by_factor")?.as_array()?.to_bool()?;
        let mut actual = Vec::new();
        for ((request, factor), by_factor) in requests.into_iter().zip(factors).zip(levelled) {
            let (stored, losses) = storage::charge(
                &fields,
                &tables,
                &rates,
                &mut soc,
                &mut charged_raw,
                &mut charged_stored,
                &cap,
                storage,
                request,
                factor,
                by_factor,
                float(call, "slot_duration_h")?,
                float(call, "scale")?,
            )
            .expect("no division by zero in this case");
            actual.push([
                stored,
                losses,
                soc[storage],
                charged_raw[storage],
                charged_stored[storage],
            ]);
        }
        report.add(call.compare_result(rows(&actual)));
    }
    report.finish();
    Ok(())
}
