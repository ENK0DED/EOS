//! PV forecasts computed locally from weather and measured production.
//!
//! Times are UTC microseconds. The location zone determines the calendar days.
//! Model selection, solar geometry and plane physics live in `eos-pvlib`.

pub mod calibration;
pub mod local;
pub mod pvlib;
mod settings;
pub mod snow;
pub mod weather;

use eos_data::{DataError, Result, sequence::DataSequence, timestamp::datetime_utc};
use eos_pvfeed::{AC, DC};
use eos_pvlib::times::{DatetimeIndex, Unit};
use eos_pydantic::value::Value;
pub use settings::{Settings, local_plane, pvlib_plane};

const HOUR: i64 = 3_600_000_000;
const MINUTE: i64 = 60_000_000;
const MAX_ROWS: usize = 16_384;
const MAX_CELLS: usize = 1_048_576;
/// Module of the messages of the local backend, below `akkudoktoreos`.
const MODULE: &str = "prediction.pvforecastakkudoktorlocal";
const NO_PLANES: &str = "Requested PV forecast, but no planes configured.";

fn bounds(rows: usize, planes: usize) -> Result<()> {
    if rows > MAX_ROWS || planes > 256 || rows.saturating_mul(planes) > MAX_CELLS {
        return Err(DataError::not_supported(
            "PV forecast exceeds the row or plane limit",
        ));
    }
    Ok(())
}

fn index(times: &[i64]) -> Result<DatetimeIndex> {
    bounds(times.len(), 1)?;
    let ns = times
        .iter()
        .map(|t| {
            t.checked_mul(1000)
                .ok_or_else(|| DataError::value("Timestamp outside pvlib range"))
        })
        .collect::<Result<_>>()?;
    DatetimeIndex::new(ns, Unit::Microsecond).map_err(|e| DataError::value(e.to_string()))
}

fn write(sequence: &mut DataSequence, time: i64, dc: f64, ac: f64) -> Result<()> {
    sequence.update_value(
        &datetime_utc(time)?,
        vec![(DC.into(), Value::Float(dc)), (AC.into(), Value::Float(ac))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forecast_dimensions_are_checked_before_allocation() {
        assert!(bounds(108 * 96, 10).is_ok());
        assert!(bounds(MAX_ROWS + 1, 1).is_err());
        assert!(bounds(1, 257).is_err());
        assert!(bounds(MAX_ROWS, 65).is_err());
    }
}
