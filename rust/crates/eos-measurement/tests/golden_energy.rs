//! Replays the golden cases of `parity/targets/measurementenergy.py`.

mod common;

use common::{Registry, decode, encode, encode_zone};
use eos_measurement::energy::{
    self, EnergyInterval, IntegrationMethod, MeasurementChannelSettings, Quantity,
    TimestampReference, Unit,
};
use eos_numeric::py;
use eos_parity::{Alias, Array, Call, Case, Error, Report, Value as Golden};
use eos_pydantic::value::{EnumClass, EnumKind, Int, Value};
use eos_pydantic_time::objects::DateTimeObject;
use eos_thermal::quality::{SampleQuality, SampleStatus};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::timedelta::TimeDelta;
use eos_time::tz;
use eos_time::tzdb::TzSource;

const STATUSES: [SampleStatus; 4] = [
    SampleStatus::Measured,
    SampleStatus::Estimated,
    SampleStatus::Invalid,
    SampleStatus::Unavailable,
];

fn setup(what: impl std::fmt::Display) -> Error {
    Error::Value(format!("setup: {what}"))
}

/// The recorder's process: `TZ=UTC`, the bundled zones.
fn utc_process() -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0))
}

fn value(golden: &Golden) -> Value {
    decode(golden, &Registry::default())
}

fn datetime_of(value: &Value) -> Result<DateTime, Error> {
    match value {
        Value::Ext(ext) => ext
            .0
            .as_any()
            .downcast_ref::<DateTimeObject>()
            .map(|object| object.0.clone())
            .ok_or_else(|| setup("not a date-time")),
        other => Err(setup(format!("not a date-time: {other:?}"))),
    }
}

fn int_of(value: &Value) -> Result<Int, Error> {
    match value {
        Value::Int(int) => Ok(int.clone()),
        other => Err(setup(format!("not an int: {other:?}"))),
    }
}

/// `EPOCH + timedelta(microseconds=us)` in `datetime.timezone.utc`.
fn utc_datetime(us: i64) -> Result<DateTime, Error> {
    let naive = Naive::date(1970, 1, 1)
        .add(&TimeDelta::from_microseconds(i128::from(us)).map_err(|e| setup(e.message))?)
        .map_err(|e| setup(e.message))?;
    Ok(DateTime::new(
        naive,
        0,
        Some(tz::std_utc()),
        DtClass::Stdlib,
    ))
}

/// POSIX microseconds of an aware date-time: `(value - EPOCH) // timedelta(microseconds=1)`.
fn posix_us(value: &DateTime) -> Result<i64, Error> {
    let epoch = DateTime::new(
        Naive::date(1970, 1, 1),
        0,
        Some(tz::std_utc()),
        DtClass::Stdlib,
    );
    let delta = value.sub_dt(&epoch).map_err(|e| setup(e.message))?;
    i64::try_from(delta.total_microseconds()).map_err(setup)
}

fn class_name(class: DtClass) -> &'static str {
    match class {
        DtClass::Stdlib => "stdlib",
        DtClass::Pendulum => "pendulum",
        DtClass::Pydantic => "pydantic",
    }
}

// --------------------------------------------------------------------------------------
// valid_reading
// --------------------------------------------------------------------------------------

fn quality_of(golden: &Golden) -> Result<Option<SampleQuality>, Error> {
    if golden.is_null() {
        return Ok(None);
    }
    let map = golden.as_map()?;
    let mut quality = SampleQuality::default();
    for (key, item) in map {
        match key.as_str() {
            "status" => {
                quality.status = match item.as_str()? {
                    "measured" => SampleStatus::Measured,
                    "estimated" => SampleStatus::Estimated,
                    "invalid" => SampleStatus::Invalid,
                    "unavailable" => SampleStatus::Unavailable,
                    other => return Err(setup(format!("status {other}"))),
                }
            }
            "reset" => quality.reset = item.as_bool()?,
            "generation" => quality.generation = Some(item.as_str()?.to_owned()),
            other => return Err(setup(format!("quality field {other}"))),
        }
    }
    Ok(Some(quality))
}

fn optional_float(value: Option<f64>) -> Golden {
    value.map_or(Golden::Null, Golden::Float)
}

#[test]
fn valid_reading() -> Result<(), Error> {
    let mut report = Report::new();
    let level = EnumClass::new("Level", EnumKind::IntEnum, vec![("HIGH", Value::from(7))]);
    for call in &Case::load("measurement/energy/valid_reading")?.calls {
        let raw = call.arg("value")?;
        let reading = if *raw == Golden::list(["enum", "Level", "HIGH"]) {
            level.member("HIGH")
        } else {
            value(raw)
        };
        let quality = quality_of(call.arg("quality")?)?;
        let actual = energy::valid_reading(&reading, quality.as_ref()).map(optional_float);
        report.add(call.compare_outcome(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn valid_reading_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("measurement/energy/valid_reading_each")?.calls {
        let values = call.arg("values")?.to_f64s()?;
        let statuses = call.arg("statuses")?.to_i64s()?;
        let count = call.sweep_count()?;
        let mut result = vec![0.0; count];
        let mut none = vec![false; count];
        for i in 0..count {
            let quality = usize::try_from(statuses[i]).ok().map(|s| SampleQuality {
                status: STATUSES[s],
                ..SampleQuality::default()
            });
            match energy::valid_reading(&Value::Float(values[i]), quality.as_ref()) {
                Ok(Some(reading)) => result[i] = reading,
                Ok(None) => none[i] = true,
                Err(error) => return Err(setup(error)),
            }
        }
        report.add(call.compare_result(Golden::map([
            ("value", Golden::from(result)),
            ("none", Golden::Array(Array::from_bool(&[count], &none))),
        ])));
    }
    report.finish();
    Ok(())
}

// --------------------------------------------------------------------------------------
// hourly_energy_to_meter_readings
// --------------------------------------------------------------------------------------

#[test]
fn hourly_energy_to_meter_readings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("measurement/energy/hourly_energy_to_meter_readings")?.calls {
        let Value::List(pairs) = value(call.arg("hours")?) else {
            return Err(setup("hours"));
        };
        let hours = pairs
            .iter()
            .map(|pair| match pair {
                Value::Tuple(items) => match items.as_slice() {
                    [date, Value::Float(energy)] => Ok((datetime_of(date)?, *energy)),
                    _ => Err(setup("an hour")),
                },
                _ => Err(setup("an hour")),
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let actual = with_context(utc_process(), || {
            energy::hourly_energy_to_meter_readings(&hours)
        })
        .map(|(dates, values)| {
            encode(&Value::Tuple(vec![
                Value::List(
                    dates
                        .into_iter()
                        .map(eos_pydantic_time::objects::from_datetime)
                        .collect(),
                ),
                Value::List(values.into_iter().map(Value::Float).collect()),
            ]))
        });
        report.add(call.compare_outcome(actual));
    }
    report.finish();
    Ok(())
}

// --------------------------------------------------------------------------------------
// energy_intervals
// --------------------------------------------------------------------------------------

fn samples_of(golden: &Golden) -> Result<Vec<(DateTime, Value)>, Error> {
    if let Golden::Map(table) = golden {
        let us = table["us"].to_i64s()?;
        let values = table["value"].to_f64s()?;
        let none = table["none"].as_array()?.to_bool()?;
        return us
            .iter()
            .zip(values)
            .zip(none)
            .map(|((&us, value), none)| {
                Ok((
                    utc_datetime(us)?,
                    if none {
                        Value::None
                    } else {
                        Value::Float(value)
                    },
                ))
            })
            .collect();
    }
    let Value::List(pairs) = value(golden) else {
        return Err(setup("samples"));
    };
    pairs
        .into_iter()
        .map(|pair| match pair {
            Value::Tuple(mut items) if items.len() == 2 => {
                let reading = items.pop().unwrap_or(Value::None);
                Ok((datetime_of(&items[0])?, reading))
            }
            _ => Err(setup("a sample")),
        })
        .collect()
}

fn quality_table(golden: &Golden) -> Result<Option<Vec<(f64, SampleQuality)>>, Error> {
    if golden.is_null() {
        return Ok(None);
    }
    let table = golden.as_map()?;
    let us = table["us"].to_i64s()?;
    let status = table["status"].to_i64s()?;
    let reset = table["reset"].as_array()?.to_bool()?;
    let generation = table["generation"].as_list()?;
    let mut entries = Vec::with_capacity(us.len());
    for i in 0..us.len() {
        let key = py::true_div_int(us[i], 1_000_000).map_err(setup)?;
        let status = STATUSES[usize::try_from(status[i]).map_err(setup)?];
        let generation = match &generation[i] {
            Golden::Null => None,
            text => Some(text.as_str()?.to_owned()),
        };
        entries.push((
            key,
            SampleQuality {
                status,
                reset: reset[i],
                generation,
            },
        ));
    }
    Ok(Some(entries))
}

fn channel_of(golden: &Golden) -> Result<MeasurementChannelSettings, Error> {
    let fields = golden.as_map()?;
    let text = |key: &str| -> Result<Option<&str>, Error> {
        match fields.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(item) => Ok(Some(item.as_str()?)),
        }
    };
    let int = |key: &str| -> Result<Option<Int>, Error> {
        match fields.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(item) => Ok(Some(int_of(&value(item))?)),
        }
    };
    Ok(MeasurementChannelSettings {
        quantity: match text("quantity")? {
            Some("power") => Quantity::Power,
            Some("cumulative_energy") => Quantity::CumulativeEnergy,
            Some("interval_energy") => Quantity::IntervalEnergy,
            Some("temperature") => Quantity::Temperature,
            Some("presence") => Quantity::Presence,
            other => return Err(setup(format!("quantity {other:?}"))),
        },
        unit: match text("unit")? {
            Some("W") => Unit::W,
            Some("kW") => Unit::KW,
            Some("Wh") => Unit::Wh,
            Some("kWh") => Unit::KWh,
            Some("degC") => Unit::DegC,
            Some("1") => Unit::One,
            other => return Err(setup(format!("unit {other:?}"))),
        },
        integration_method: match text("integration_method")? {
            None => None,
            Some("hold") => Some(IntegrationMethod::Hold),
            Some("linear") => Some(IntegrationMethod::Linear),
            Some(other) => return Err(setup(other)),
        },
        max_gap_seconds: int("max_gap_seconds")?,
        interval_seconds: int("interval_seconds")?,
        timestamp_reference: match text("timestamp_reference")? {
            None => None,
            Some("start") => Some(TimestampReference::Start),
            Some("end") => Some(TimestampReference::End),
            Some(other) => return Err(setup(other)),
        },
    })
}

/// The columns of `_columns` in the target.
fn columns(intervals: &[EnergyInterval]) -> Result<Golden, Error> {
    let mut forms: Vec<Golden> = Vec::new();
    let mut us = |value: &DateTime| -> Result<i64, Error> {
        let form = Golden::List(vec![
            Golden::Str(class_name(value.class).to_owned()),
            encode_zone(value.tz.as_ref()),
        ]);
        if !forms.contains(&form) {
            forms.push(form);
        }
        posix_us(value)
    };
    let n = intervals.len();
    let mut start_us = Vec::with_capacity(n);
    let mut end_us = Vec::with_capacity(n);
    let mut ranges = Vec::with_capacity(n);
    for interval in intervals {
        start_us.push(us(&interval.start)?);
        end_us.push(us(&interval.end)?);
    }
    for interval in intervals {
        let mut flat = Vec::new();
        for (a, b) in &interval.coverage_ranges {
            flat.push(Golden::Int(us(a)?));
            flat.push(Golden::Int(us(b)?));
        }
        ranges.push(Golden::List(flat));
    }
    let number = |v: Option<f64>| v.unwrap_or(0.0);
    let bools = |values: Vec<bool>| Golden::Array(Array::from_bool(&[n], &values));
    Ok(Golden::map([
        ("start_us", Golden::from(start_us)),
        ("end_us", Golden::from(end_us)),
        (
            "energy_wh",
            Golden::from(
                intervals
                    .iter()
                    .map(|i| number(i.energy_wh))
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "energy_none",
            bools(intervals.iter().map(|i| i.energy_wh.is_none()).collect()),
        ),
        (
            "observed_energy_wh",
            Golden::from(
                intervals
                    .iter()
                    .map(|i| number(i.observed_energy_wh))
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "observed_none",
            bools(
                intervals
                    .iter()
                    .map(|i| i.observed_energy_wh.is_none())
                    .collect(),
            ),
        ),
        (
            "coverage_seconds",
            Golden::from(
                intervals
                    .iter()
                    .map(|i| i.coverage_seconds)
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "status",
            Golden::list(intervals.iter().map(|i| i.coverage_status.as_str())),
        ),
        (
            "methods",
            Golden::list(intervals.iter().map(|i| i.methods.join(","))),
        ),
        (
            "flags",
            Golden::list(intervals.iter().map(|i| i.flags.join(","))),
        ),
        ("ranges", Golden::List(ranges)),
        ("forms", Golden::List(forms)),
    ]))
}

fn floats(list: &Golden) -> Result<Vec<f64>, Error> {
    list.as_list()?.iter().map(Golden::as_f64).collect()
}

fn energy_call(call: &Call) -> Result<Result<Golden, eos_measurement::Error>, Error> {
    let samples = samples_of(call.arg("samples")?)?;
    let channel = channel_of(call.arg("channel")?)?;
    let start = datetime_of(&value(call.arg("start")?))?;
    let end = datetime_of(&value(call.arg("end")?))?;
    let interval = int_of(&value(call.arg("interval_seconds")?))?;
    let quality = quality_table(call.arg("quality")?)?;
    let overlapping = floats(call.arg("overlapping")?)?;
    // `start` and `end` may be one object; the reference only reads them.
    let one_window = call.aliases().all().any(|alias| match alias {
        Alias::Same { paths } => {
            paths.iter().any(|p| p.argument() == Some("start"))
                && paths.iter().any(|p| p.argument() == Some("end"))
        }
        Alias::Overlap { .. } => false,
    });
    let outcome = with_context(utc_process(), || {
        energy::energy_intervals(
            &samples,
            &channel,
            &start,
            if one_window { &start } else { &end },
            &interval,
            quality.as_deref(),
            &overlapping,
        )
    });
    Ok(match outcome {
        Ok(intervals) => Ok(columns(&intervals)?),
        Err(error) => Err(error),
    })
}

#[test]
fn overlapping_readings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("measurement/energy/overlapping_readings")?.calls {
        let actual = energy::overlapping_readings(
            &floats(call.arg("timestamps")?)?,
            &channel_of(call.arg("channel")?)?,
        );
        report.add(call.compare_result(Golden::list(actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn energy_intervals() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("measurement/energy/energy_intervals")?.calls {
        report.add(call.compare_outcome(energy_call(call)?));
    }
    report.finish();
    Ok(())
}
