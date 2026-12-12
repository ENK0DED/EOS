//! The arguments of the thermal function targets (`parity/targets/thermal*.py`) as the Rust
//! functions take them, and their results in the golden form.

#![allow(dead_code)] // each test file uses some of them

use eos_parity::{Call, Case, Error, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_thermal::quality::{MeasurementSample, measurement_sample, sample_quality};
use eos_thermal::thermaldistribution::{
    Distribution, FlowOrFan, air_distribution_settings, direct_distribution_settings,
    water_distribution_settings,
};
use eos_thermal::thermalmodels::{
    RoomModel, thermal_building_rc2_parameters, thermal_rc2_parameters,
};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::timedelta::TimeDelta;
use eos_time::tz;

use crate::common::{self, Registry, decode, decode_zone};

/// A failure to set up a call: the golden form does not hold what the target writes.
pub fn setup(what: impl std::fmt::Display) -> Error {
    Error::Value(format!("setup: {what}"))
}

/// The calls of a case that a replay skips, by label, because the typed Rust arguments
/// cannot hold their inputs (a bool or a float where the port takes an int, a float where
/// it takes an int count), with the reason.
///
/// Every label must be recorded, a pinned call must not decode, and every other call must
/// decode: an input the adapter does not expect fails the replay instead of being skipped.
pub struct Skips<'a> {
    /// The labels of the calls.
    pub labels: &'a [&'a str],
    /// Why the port cannot take their inputs.
    pub reason: &'a str,
}

impl Skips<'_> {
    /// No call is skipped.
    pub const NONE: Skips<'static> = Skips {
        labels: &[],
        reason: "",
    };

    /// Fails unless `case` records every label.
    ///
    /// # Errors
    ///
    /// A label that `case` does not record.
    pub fn check(&self, case: &Case) -> Result<(), Error> {
        for label in self.labels {
            if !case.calls.iter().any(|call| call.label == *label) {
                return Err(setup(format!(
                    "{} records no call {label:?} to skip",
                    case.name
                )));
            }
        }
        Ok(())
    }

    /// Skips `call`, whose inputs did not decode, if its label is pinned.
    ///
    /// # Errors
    ///
    /// A call that is not pinned.
    pub fn skip(&self, call: &Call) -> Result<(), Error> {
        if self.labels.contains(&call.label.as_str()) {
            call.skip(self.reason);
            Ok(())
        } else {
            Err(setup(format!("unexpected input in call {:?}", call.label)))
        }
    }

    /// Fails if `call`, whose inputs decoded, is pinned as a skip.
    ///
    /// # Errors
    ///
    /// A pinned call.
    pub fn decoded(&self, call: &Call) -> Result<(), Error> {
        if self.labels.contains(&call.label.as_str()) {
            Err(setup(format!("the skipped call {:?} decodes", call.label)))
        } else {
            Ok(())
        }
    }
}

/// The pydantic value of an encoded argument, without model classes.
pub fn value(golden: &Golden) -> Value {
    decode(golden, &Registry::default())
}

/// The pydantic value of a plain argument (JSON values, lists as Python lists).
pub fn plain(golden: &Golden) -> Result<Value, Error> {
    Ok(match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(n) => Value::from(*n),
        Golden::Float(x) => Value::Float(*x),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::List(items) => Value::List(items.iter().map(plain).collect::<Result<_, _>>()?),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter()
                .map(|(key, item)| Ok((key.clone(), plain(item)?)))
                .collect::<Result<_, Error>>()?,
        )),
        other => return Err(setup(format!("no plain value for {}", other.describe()))),
    })
}

/// `cls.model_validate(data)` of a recorded dict, for an argument the target validates.
fn validated(
    class: &std::sync::Arc<eos_pydantic::schema::ModelClass>,
    golden: &Golden,
) -> Result<Value, Error> {
    model::model_validate(class, &plain(golden)?, None).map_err(|e| setup(format!("{e:?}")))
}

/// `class.model_validate(data)` of a Python value.
fn instance(
    class: &std::sync::Arc<eos_pydantic::schema::ModelClass>,
    data: Value,
) -> Result<Value, Error> {
    model::model_validate(class, &data, None).map_err(|e| setup(format!("{e:?}")))
}

/// The distribution of `_distribution(data)`: the settings class chosen by `kind`.
pub fn distribution(golden: &Golden) -> Result<Distribution, Error> {
    let class = match golden.get("kind")?.as_str()? {
        "direct" => direct_distribution_settings(),
        "air" => air_distribution_settings(),
        "water" => water_distribution_settings(),
        other => return Err(setup(format!("kind {other}"))),
    };
    Distribution::from_instance(&validated(class, golden)?).map_err(setup)
}

/// The model of `_building(data)` and of the room models: the class named in `class`.
pub fn room_model(golden: &Golden) -> Result<RoomModel, Error> {
    let class = match golden.get("class")?.as_str()? {
        "ThermalBuildingRC2Parameters" => thermal_building_rc2_parameters(),
        "ThermalRC2Parameters" => thermal_rc2_parameters(),
        other => return Err(setup(format!("class {other}"))),
    };
    let mut fields = eos_parity::Map::new();
    for (key, item) in golden.as_map()?.iter().filter(|(key, _)| *key != "class") {
        fields.insert(key.clone(), item.clone());
    }
    RoomModel::from_instance(&validated(class, &Golden::Map(fields))?).map_err(setup)
}

/// `flow_or_fan` of `options`, `None` where it is left out.
pub fn flow_or_fan(options: &Golden) -> Result<FlowOrFan, Error> {
    Ok(match options.as_map()?.get("flow_or_fan") {
        None | Some(Golden::Null) => FlowOrFan::None,
        Some(Golden::Str(text)) => FlowOrFan::Text(text.clone()),
        Some(Golden::Float(x)) => FlowOrFan::Float(*x),
        Some(Golden::Int(n)) => FlowOrFan::Int(*n),
        Some(Golden::Bool(b)) => FlowOrFan::Bool(*b),
        Some(other) => return Err(setup(format!("flow_or_fan {}", other.describe()))),
    })
}

/// A recorded number as the `f64` the Rust function takes: a float, or an int Python
/// converts with `float(value)`. `None` for a bool or text, which a typed caller cannot pass.
pub fn number(golden: &Golden) -> Option<f64> {
    match golden {
        Golden::Float(x) => Some(*x),
        #[allow(clippy::cast_precision_loss, reason = "small ints of the cases")]
        Golden::Int(n) => Some(*n as f64),
        _ => None,
    }
}

/// A Python int or float of a case: a float, an int, a bool, or an int beyond 64 bits that
/// the target passes as its decimal digits.
pub fn py_number(golden: &Golden) -> Option<eos_thermal::Number> {
    use eos_pydantic::value::Int;
    match golden {
        Golden::Float(x) => Some(eos_thermal::Number::Float(*x)),
        Golden::Int(n) => Some(eos_thermal::Number::Int(Int::Small(*n))),
        Golden::Bool(b) => Some(eos_thermal::Number::Int(Int::Small(i64::from(*b)))),
        Golden::Str(digits) => digits
            .parse::<num_bigint::BigInt>()
            .ok()
            .map(|big| eos_thermal::Number::Int(Int::from_big(big))),
        _ => None,
    }
}

/// A Python int of a case: an int, or an int beyond 64 bits as its decimal digits.
pub fn py_int(golden: &Golden) -> Result<eos_pydantic::value::Int, Error> {
    use eos_pydantic::value::Int;
    match golden {
        Golden::Int(n) => Ok(Int::Small(*n)),
        Golden::Str(digits) => digits
            .parse::<num_bigint::BigInt>()
            .map(Int::from_big)
            .map_err(|_| setup(format!("{digits:?} is not an int"))),
        _ => Err(setup("not an int")),
    }
}

/// A Python int of a case as the 64-bit int the port takes for a lease or a count,
/// saturated (`eos_thermal::saturating_i64`).
pub fn lease(golden: &Golden) -> Result<i64, Error> {
    py_int(golden).map(|int| eos_thermal::saturating_i64(&int))
}

/// A list of strs (a tuple of the reference).
pub fn strs<S: AsRef<str>>(items: &[S]) -> Golden {
    Golden::List(
        items
            .iter()
            .map(|item| Golden::Str(item.as_ref().to_owned()))
            .collect(),
    )
}

/// An optional float.
pub fn optional(value: Option<f64>) -> Golden {
    value.map_or(Golden::Null, Golden::Float)
}

/// `[type(error).__name__, str(error)]` of a sweep element.
pub fn error_element(error: &eos_thermal::Error) -> Golden {
    use eos_numeric::PyException;
    Golden::List(vec![
        Golden::Str(error.class_name().to_owned()),
        Golden::Str(error.to_string()),
    ])
}

/// The epoch in UTC of the standard library: `datetime(1970, 1, 1, tzinfo=timezone.utc)`.
fn epoch() -> Result<DateTime, Error> {
    let naive = Naive::new(1970, 1, 1, 0, 0, 0, 0).map_err(setup)?;
    Ok(DateTime::new(
        naive,
        0,
        Some(tz::std_utc()),
        DtClass::Stdlib,
    ))
}

/// `(EPOCH + timedelta(microseconds=us)).astimezone(zone)` of the target.
pub fn datetime_at(us: i64, zone: &tz::Tz) -> Result<DateTime, Error> {
    let at = epoch()?
        .add_td(&TimeDelta::from_microseconds(i128::from(us)).map_err(setup)?)
        .map_err(setup)?;
    at.std_astimezone(zone).map_err(setup)
}

/// The zone of a sample table or time grid.
pub fn zone(golden: &Golden) -> Result<tz::Tz, Error> {
    decode_zone(golden).ok_or_else(|| setup("a table needs a zone"))
}

/// The samples of a table of the target: `key`, `us`, `values`, `present`, `status`, `zone`.
pub fn samples(table: &Golden) -> Result<Vec<MeasurementSample>, Error> {
    let key = table.get("key")?.as_str()?.to_owned();
    let us = table.get("us")?.to_i64s()?;
    let values = table.get("values")?.to_f64s()?;
    let present = table.get("present")?.as_array()?.to_bool()?;
    let status = table.get("status")?.to_i64s()?;
    let map = table.as_map()?;
    let reset = match map.get("reset") {
        Some(column) => column.as_array()?.to_bool()?,
        None => vec![false; us.len()],
    };
    let generation = match map.get("generation") {
        Some(column) => column.to_i64s()?,
        None => vec![0; us.len()],
    };
    let zone = zone(table.get("zone")?)?;
    let mut rows = Vec::with_capacity(us.len());
    for (i, at) in us.iter().enumerate() {
        let status = match status[i] {
            0 => "measured",
            1 => "estimated",
            2 => "invalid",
            3 => "unavailable",
            other => return Err(setup(format!("status {other}"))),
        };
        // `MeasurementSample(...)` of the target, read back with `from_instance`.
        let mut quality = Dict::new();
        quality.insert(Value::from("status"), Value::from(status));
        if reset[i] {
            quality.insert(Value::from("reset"), Value::Bool(true));
        }
        if generation[i] != 0 {
            quality.insert(
                Value::from("generation"),
                Value::from(format!("meter-{}", generation[i])),
            );
        }
        let quality = instance(sample_quality(), Value::Dict(quality))?;
        let mut sample = Dict::new();
        sample.insert(
            Value::from("date_time"),
            from_datetime(datetime_at(*at, &zone)?),
        );
        sample.insert(Value::from("key"), Value::from(key.as_str()));
        sample.insert(
            Value::from("value"),
            if present[i] {
                Value::Float(values[i])
            } else {
                Value::None
            },
        );
        sample.insert(Value::from("quality"), quality);
        let instance = instance(measurement_sample(), Value::Dict(sample))?;
        rows.push(
            MeasurementSample::from_instance(&instance).map_err(|e| setup(format!("{e:?}")))?,
        );
    }
    Ok(rows)
}

/// The samples of a table, or `None` for a recorded `None`.
pub fn optional_samples(table: &Golden) -> Result<Option<Vec<MeasurementSample>>, Error> {
    match table {
        Golden::Null => Ok(None),
        table => samples(table).map(Some),
    }
}

/// The date-time of an encoded argument.
pub fn datetime(golden: &Golden) -> Result<DateTime, Error> {
    let value = value(golden);
    eos_pydantic_time::objects::as_datetime(&value)
        .cloned()
        .ok_or_else(|| setup(format!("not a datetime: {}", golden.describe())))
}

/// The time grid of the target: `us` and `zone`.
pub fn times(grid: &Golden) -> Result<Vec<DateTime>, Error> {
    let zone = zone(grid.get("zone")?)?;
    grid.get("us")?
        .to_i64s()?
        .into_iter()
        .map(|us| datetime_at(us, &zone))
        .collect()
}

/// The whole samples, as the target returns them: each encoded instance.
pub fn sample_table(rows: &[MeasurementSample]) -> Result<Golden, Error> {
    rows.iter()
        .map(|row| {
            row.to_instance()
                .map(|instance| common::encode(&instance))
                .map_err(|e| setup(format!("{e:?}")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Golden::List)
}

/// The argument `name` of a call.
pub fn arg<'a>(call: &'a Call, name: &str) -> Result<&'a Golden, Error> {
    call.arg(name)
}
