//! Helpers of the golden tests of this crate.
#![allow(dead_code, reason = "each test file uses some of the helpers")]

use eos_parity::{Array, Call, Error, Value};
use eos_pvlib::Numeric;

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

/// Returns the times of a call in seconds since 1970, recorded as whole seconds.
pub fn unixtime(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    #[expect(clippy::cast_precision_loss, reason = "seconds since 1970 fit a float")]
    Ok(call
        .arg(name)?
        .to_i64s()?
        .iter()
        .map(|&seconds| seconds as f64)
        .collect())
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

/// Returns the times of a dict argument in seconds since 1970, recorded as whole seconds.
pub fn entry_times(value: &Value, name: &str) -> Result<Vec<f64>, Error> {
    #[expect(clippy::cast_precision_loss, reason = "seconds since 1970 fit a float")]
    Ok(value
        .get(name)?
        .to_i64s()?
        .iter()
        .map(|&seconds| seconds as f64)
        .collect())
}

/// Returns a setting of a dict argument, `None` if the dict does not hold it or holds
/// `None`.
pub fn setting<'a>(value: &'a Value, name: &str) -> Result<Option<&'a Value>, Error> {
    Ok(value.as_map()?.get(name).filter(|entry| !entry.is_null()))
}

/// Returns a number of a dict argument, `None` if the dict does not hold it or holds
/// `None`.
pub fn optional_number(value: &Value, name: &str) -> Result<Option<f64>, Error> {
    setting(value, name)?.map(number).transpose()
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

/// Returns rising whole seconds from 2000 on, one in each interval of 26000 s:
/// `_sweep_times` of the target.
pub fn sweep_times(seed: u64, count: usize) -> Vec<f64> {
    const STEP: f64 = 26000.0;
    const Y2000: f64 = 946_684_800.0;
    stream(seed, count, 0.0, STEP)
        .iter()
        .enumerate()
        .map(|(row, offset)| {
            #[expect(clippy::cast_precision_loss, reason = "a row number is small")]
            let start = Y2000 + row as f64 * STEP;
            start + offset.floor()
        })
        .collect()
}

/// Returns the seed and the number of rows of a large sweep.
pub fn sweep(call: &Call) -> Result<(u64, usize), Error> {
    let seed = u64::try_from(call.arg("seed")?.as_i64()?).expect("a positive seed");
    Ok((seed, call.arg("count")?.as_usize()?))
}

/// Returns a result with every float array replaced by the CRC-32 of its bytes, `_crcs`
/// of the target: little-endian doubles, every NaN as the quiet NaN `0x7ff8000000000000`.
pub fn crcs(value: &Value) -> Value {
    match value {
        Value::Map(entries) => Value::map(
            entries
                .iter()
                .map(|(name, entry)| (name.clone(), crcs(entry))),
        ),
        Value::Array(_) => {
            let values = value.to_f64s().expect("a float array");
            let mut crc = 0;
            for value in values {
                let canonical = if value.is_nan() { f64::NAN } else { value };
                crc = sam::crc32(crc, &canonical.to_le_bytes());
            }
            Value::Int(i64::from(crc))
        }
        other => other.clone(),
    }
}
