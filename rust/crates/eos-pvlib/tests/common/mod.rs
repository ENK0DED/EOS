//! Helpers of the golden tests of this crate.
#![allow(dead_code, reason = "each test file uses some of the helpers")]

use eos_parity::{Array, Call, Error, Value};
use eos_pvlib::Numeric;
use eos_pvlib::times::{DatetimeIndex, Unit};

/// Returns a float array argument of a call.
pub fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns a float argument of a call.
pub fn float(call: &Call, name: &str) -> Result<f64, Error> {
    call.arg(name)?.as_f64()
}

/// Returns an argument that is a float or an int as a float.
pub fn number(value: &Value) -> Result<f64, Error> {
    match value {
        #[expect(clippy::cast_precision_loss, reason = "recorded ints are small")]
        Value::Int(int) => Ok(*int as f64),
        other => other.as_f64(),
    }
}

/// Returns an argument that is an int or a float with its Python type.
pub fn py_number(value: &Value) -> Result<eos_pvlib::prediction::pvforecastpvlib::PyNumber, Error> {
    use eos_pvlib::prediction::pvforecastpvlib::PyNumber;
    match value {
        Value::Int(int) => Ok(PyNumber::Int(*int)),
        other => Ok(PyNumber::Float(other.as_f64()?)),
    }
}

/// Returns the index of the unit `s` that a call recorded as whole seconds since 1970
/// (`_index` of the target).
pub fn index(call: &Call, name: &str) -> Result<DatetimeIndex, Error> {
    Ok(DatetimeIndex::from_seconds(&call.arg(name)?.to_i64s()?).expect("times of pandas"))
}

/// Returns the unit of an index as the target names it.
pub fn unit(name: &str) -> Unit {
    match name {
        "s" => Unit::Second,
        "ms" => Unit::Millisecond,
        "us" => Unit::Microsecond,
        "ns" => Unit::Nanosecond,
        other => panic!("unit {other} is not known"),
    }
}

/// Returns the index of a call: `nanoseconds` and `unit` (`_times` of the target) if the
/// call has them, else whole seconds `unix_seconds` (`_index`).
pub fn index_of(call: &Call) -> Result<DatetimeIndex, Error> {
    if call.arg("nanoseconds").is_ok() {
        times(call)
    } else {
        index(call, "unix_seconds")
    }
}

/// Returns the index that a call recorded as `nanoseconds` and `unit` (`_times` of the
/// target).
pub fn times(call: &Call) -> Result<DatetimeIndex, Error> {
    let nanoseconds = call.arg("nanoseconds")?.to_i64s()?;
    let unit = unit(call.arg("unit")?.as_str()?);
    Ok(DatetimeIndex::new(nanoseconds, unit).expect("times of pandas"))
}

/// An argument recorded as a number or as an array of floats.
pub enum Recorded {
    /// One number.
    Scalar(f64),
    /// One number per time.
    Array(Vec<f64>),
}

impl Recorded {
    /// Reads the argument.
    pub fn read(value: &Value) -> Result<Self, Error> {
        match value {
            Value::Array(_) => Ok(Self::Array(value.to_f64s()?)),
            other => Ok(Self::Scalar(number(other)?)),
        }
    }

    /// Returns the argument as the crate takes it.
    pub fn numeric(&self) -> Numeric<'_> {
        match self {
            Self::Scalar(value) => Numeric::Scalar(*value),
            Self::Array(values) => Numeric::Array(values),
        }
    }
}

/// Returns a one-dimensional float array as a result value.
pub fn array(values: &[f64]) -> Value {
    Value::Array(Array::from_f64(&[values.len()], values))
}

/// Returns a result dict of float arrays.
pub fn columns<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [f64])>) -> Value {
    Value::map(
        entries
            .into_iter()
            .map(|(name, values)| (name, array(values))),
    )
}

/// Returns a float array of a dict argument.
pub fn entry(value: &Value, name: &str) -> Result<Vec<f64>, Error> {
    value.get(name)?.to_f64s()
}

/// Returns the message of the exception a call recorded, or an empty string.
pub fn message(call: &Call) -> &str {
    call.raised().map_or("", |raised| raised.message.as_str())
}

/// Returns the twelve bytes of the turbidity file that a call recorded as `raw`.
pub fn turbidity(call: &Call) -> Result<[u8; 12], Error> {
    let raw: Vec<u8> = call
        .arg("raw")?
        .to_i64s()?
        .into_iter()
        .map(|value| u8::try_from(value).expect("a byte"))
        .collect();
    Ok(raw.try_into().expect("twelve months"))
}

/// Returns the six columns of solar positions as a result value.
pub fn solar_position_columns(positions: &eos_pvlib::solarposition::SolarPositions) -> Value {
    columns([
        ("apparent_zenith", positions.apparent_zenith.as_slice()),
        ("zenith", positions.zenith.as_slice()),
        (
            "apparent_elevation",
            positions.apparent_elevation.as_slice(),
        ),
        ("elevation", positions.elevation.as_slice()),
        ("azimuth", positions.azimuth.as_slice()),
        ("equation_of_time", positions.equation_of_time.as_slice()),
    ])
}

pub mod sam;

/// Returns the index of the unit `s` of a dict argument, recorded as whole seconds.
pub fn entry_index(value: &Value, name: &str) -> Result<DatetimeIndex, Error> {
    Ok(DatetimeIndex::from_seconds(&value.get(name)?.to_i64s()?).expect("times of pandas"))
}

/// Returns a setting of a plane: `default` (the setting of `Plane::default`) if the dict
/// does not hold it, `None` if it holds `None`.
pub fn plane_setting<T>(
    plane: &Value,
    name: &str,
    default: Option<T>,
    read: impl Fn(&Value) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    match plane.as_map()?.get(name) {
        None => Ok(default),
        Some(value) if value.is_null() => Ok(None),
        Some(value) => read(value).map(Some),
    }
}

/// Returns the six columns of solar positions of a dict argument.
pub fn solar_positions(value: &Value) -> Result<eos_pvlib::solarposition::SolarPositions, Error> {
    Ok(eos_pvlib::solarposition::SolarPositions {
        apparent_zenith: entry(value, "apparent_zenith")?,
        zenith: entry(value, "zenith")?,
        apparent_elevation: entry(value, "apparent_elevation")?,
        elevation: entry(value, "elevation")?,
        azimuth: entry(value, "azimuth")?,
        equation_of_time: entry(value, "equation_of_time")?,
    })
}

/// Returns one float array of a field of rows.
pub fn field<T>(rows: &[T], get: impl Fn(&T) -> f64) -> Value {
    let values: Vec<f64> = rows.iter().map(get).collect();
    array(&values)
}

/// Returns clear sky irradiances as the columns of the reference.
pub fn clear_sky_columns(rows: &[eos_pvlib::clearsky::ClearSky]) -> Value {
    Value::map([
        ("ghi", field(rows, |row| row.ghi)),
        ("dni", field(rows, |row| row.dni)),
        ("dhi", field(rows, |row| row.dhi)),
    ])
}

/// Returns `count` floats in `[low, high)`, `_stream` of the target: element `n` (from 1)
/// is `low + (high - low) * u` with `u` the upper 53 bits of splitmix64 of
/// `n * 0x9E3779B97F4A7C15 + seed` times 2^-53.
pub fn stream(seed: u64, count: usize, low: f64, high: f64) -> Vec<f64> {
    (1..=count as u64)
        .map(|number| {
            let mut z = number
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add(seed);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            #[expect(clippy::cast_precision_loss, reason = "53 bits fit a float")]
            let unit = (z >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0);
            low + (high - low) * unit
        })
        .collect()
}

/// Returns an index of the unit `s` of rising whole seconds from 2000 on, one in each
/// interval of 26000 s: `_sweep_times` of the target.
pub fn sweep_times(seed: u64, count: usize) -> DatetimeIndex {
    const STEP: i64 = 26000;
    const Y2000: i64 = 946_684_800;
    #[expect(clippy::cast_precision_loss, reason = "the step is small")]
    let offsets = stream(seed, count, 0.0, STEP as f64);
    let seconds: Vec<i64> = (0_i64..)
        .zip(&offsets)
        .map(|(row, offset)| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a whole number below the step"
            )]
            let offset = offset.floor() as i64;
            Y2000 + row * STEP + offset
        })
        .collect();
    DatetimeIndex::from_seconds(&seconds).expect("times of pandas")
}

/// Returns the seed and the number of rows of a large sweep.
pub fn sweep(call: &Call) -> Result<(u64, usize), Error> {
    let seed = u64::try_from(call.arg("seed")?.as_i64()?).expect("a positive seed");
    Ok((seed, call.arg("count")?.as_usize()?))
}

/// Returns a result with every float array replaced by the SHA-256 of its bytes,
/// `_digests` of the target: little-endian doubles, every NaN as the quiet NaN
/// `0x7ff8000000000000`, the digest in lowercase hex.
pub fn digests(value: &Value) -> Value {
    use sha2::{Digest, Sha256};
    match value {
        Value::Map(entries) => Value::map(
            entries
                .iter()
                .map(|(name, entry)| (name.clone(), digests(entry))),
        ),
        Value::Array(_) => {
            let mut hasher = Sha256::new();
            for value in value.to_f64s().expect("a float array") {
                let canonical = if value.is_nan() { f64::NAN } else { value };
                hasher.update(canonical.to_le_bytes());
            }
            Value::Str(sam::hex(&hasher.finalize()))
        }
        other => other.clone(),
    }
}

/// Returns the text `_long_text` of the target builds from the argument `parts`: each
/// piece repeated its count of times, so that a case file does not hold the long text.
pub fn long_text(call: &Call) -> Result<String, Error> {
    let mut text = String::new();
    for part in call.arg("parts")?.as_list()? {
        let part = part.as_list()?;
        text.push_str(&part[0].as_str()?.repeat(part[1].as_usize()?));
    }
    Ok(text)
}
