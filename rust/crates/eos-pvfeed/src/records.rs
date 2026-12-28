//! Replacing a stored forecast (`prediction/pvforecastabc.py` and
//! `PVForecastAkkudoktorLocal._replace_forecast`).

use crate::{AC, DC, akkudoktor::MEASURED};
use eos_data::{
    Result,
    sequence::DataSequence,
    series::Series,
    timestamp::{datetime_utc, instant_us},
};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use std::collections::BTreeSet;

const SECOND: i64 = 1_000_000;

/// `_measured_key`: the key of measurements stored along with the forecast, if any.
fn measured_key(seq: &DataSequence) -> Option<&'static str> {
    seq.record_class().has_key(MEASURED).then_some(MEASURED)
}

/// `PVForecastProvider.key_to_raw_series(key, dropna=False)`. Records that hold a
/// measured value but no forecast are no forecast slots.
///
/// # Errors
/// As [`DataSequence::key_to_raw_series`].
pub fn forecast_slots(
    seq: &mut DataSequence,
    key: &str,
    start: Option<&DateTime>,
    end: Option<&DateTime>,
) -> Result<Series> {
    let series = seq.key_to_raw_series(key, start, end, false)?;
    let Some(measured) = measured_key(seq).filter(|_| matches!(key, AC | DC)) else {
        return Ok(series);
    };
    let measured: BTreeSet<_> = seq
        .key_to_raw_series(measured, start, end, true)?
        .index
        .into_iter()
        .collect();
    let keep: Vec<_> = series
        .index
        .iter()
        .zip(series.values.as_floats())
        .enumerate()
        .filter(|(_, (time, value))| !value.is_nan() || !measured.contains(time))
        .map(|(row, _)| row)
        .collect();
    Ok(Series::new(
        series.name,
        keep.iter().map(|&row| series.index[row]).collect(),
        series.values.take(&keep),
    ))
}

/// `_drop_off_grid_records`: remove stored forecast values between the slots of a new
/// forecast with another time grid. Measured values stay.
///
/// # Errors
/// Errors of the store.
pub fn drop_off_grid_records(seq: &mut DataSequence, times: &[i64]) -> Result<()> {
    let new: BTreeSet<_> = times.iter().map(|us| us / SECOND).collect();
    let Some(&first) = new.first().filter(|_| new.len() >= 2) else {
        return Ok(());
    };
    let old: BTreeSet<_> = forecast_slots(seq, AC, None, None)?
        .index
        .into_iter()
        .map(|us| us / SECOND)
        .collect();
    let gap = |stamps: &BTreeSet<i64>| {
        stamps
            .iter()
            .zip(stamps.iter().skip(1))
            .map(|(a, b)| b - a)
            .min()
    };
    let slot = gap(&new).unwrap_or(3600).min(3600);
    if gap(&old.union(&new).copied().collect()).is_none_or(|gap| gap >= slot) {
        return Ok(());
    }
    let measured_key = measured_key(seq);
    let measured: BTreeSet<_> = match measured_key {
        Some(key) => seq
            .key_to_raw_series(key, None, None, true)?
            .index
            .into_iter()
            .map(|us| us / SECOND)
            .collect(),
        None => BTreeSet::new(),
    };
    let keys: Vec<_> = seq
        .record_keys_writable()
        .into_iter()
        .filter(|key| key != "date_time" && Some(key.as_str()) != measured_key)
        .collect();
    for &stamp in old.difference(&new) {
        if (stamp - first) % slot == 0 {
            continue;
        }
        let start = datetime_utc(stamp * SECOND)?;
        let end = datetime_utc((stamp + 1) * SECOND)?;
        if measured.contains(&stamp) {
            for key in &keys {
                seq.key_delete_by_datetime(key, Some(&start), Some(&end))?;
            }
        } else {
            seq.delete_by_datetime(Some(&start), Some(&end))?;
        }
    }
    Ok(())
}

/// Date-time and record values of one forecast slot.
pub type Slot = (DateTime, Vec<(String, Value)>);

/// `_replace_forecast`: replace the stored forecast within the period of a new one.
/// All slots have the same keys, oldest first.
///
/// # Errors
/// Errors of the store and of the record fields.
pub fn replace_forecast(seq: &mut DataSequence, slots: Vec<Slot>) -> Result<()> {
    let times = slots
        .iter()
        .map(|(date, _)| instant_us(date))
        .collect::<Result<Vec<_>>>()?;
    let (Some(&last), Some((start, values))) = (times.last(), slots.first()) else {
        return Ok(());
    };
    let slot = match times.as_slice() {
        [.., previous, _] => last - previous,
        _ => 3600 * SECOND,
    };
    drop_off_grid_records(seq, &times)?;
    let end = datetime_utc(last + slot)?;
    for (key, _) in values {
        seq.key_delete_by_datetime(key, Some(start), Some(&end))?;
    }
    for (date, values) in slots {
        seq.update_value(&date, values)?;
    }
    Ok(())
}
