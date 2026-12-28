//! How long the values of a forecast are valid (`validity_seconds` of
//! `optimization/forecast.py`), and the import that uses it to remove the stored values it
//! covers (`PredictionImportProvider._drop_covered_values` of
//! `prediction/predictionabc.py`).
//!
//! The timestamps are float seconds since the epoch, as in the reference.

use std::collections::BTreeSet;

use crate::error::Result;
use crate::resample::pairwise_sum;
use crate::sequence::{DataSequence, is_na};
use crate::timestamp::{Bound, DbTimestamp, instant_us, now};

use eos_numeric::py;
use eos_pydantic::value::Value;

/// `MAX_VALIDITY_SECONDS`: a stored value is valid for one hour at most.
pub const MAX_VALIDITY_SECONDS: f64 = 3600.0;
/// `GRID_CHANGE_DISTANCES`: the number of following distances that must be at least as long
/// before a longer distance counts as a new time grid instead of a gap.
pub const GRID_CHANGE_DISTANCES: usize = 4;
/// Covers the float rounding of timestamps with a fraction of a second.
const TOLERANCE: f64 = 1e-3;

/// `validity_seconds(stamps, record_stamps)`: how long each stored value is valid, at most
/// until the next one. Both are ascending unique timestamps in seconds: those of the
/// values, and those of all records, also those without a value.
///
/// The distance to the next value counts if it is not longer than the validity before, or
/// if the following distances confirm it as the new time grid. Any other longer distance is
/// a gap, and the value keeps the validity before.
#[must_use]
pub fn validity_seconds(stamps: &[f64], record_stamps: &[f64]) -> Vec<f64> {
    let Some(&first) = stamps.first() else {
        return Vec::new();
    };
    let distances: Vec<f64> = stamps.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let shortest = |distances: &[f64]| distances.iter().copied().fold(f64::INFINITY, py::min);
    let mut current = py::min(
        MAX_VALIDITY_SECONDS,
        shortest(&distances[..distances.len().min(GRID_CHANGE_DISTANCES)]),
    );
    if let Some(next) = record_stamps.get(record_stamps.partition_point(|s| *s <= first)) {
        current = py::min(current, next - first);
    }
    let mut validity = Vec::with_capacity(stamps.len());
    for (position, &distance) in distances.iter().enumerate() {
        let confirmed = distances
            .get(position..position + GRID_CHANGE_DISTANCES)
            .map_or(0.0, shortest);
        if distance <= py::max(current, confirmed) + TOLERANCE {
            current = distance;
        }
        validity.push(py::min(current, MAX_VALIDITY_SECONDS));
    }
    validity.push(py::min(current, MAX_VALIDITY_SECONDS));
    validity
}

/// A stored value, by its instant and the imported value before it.
struct Stored {
    instant: i64,
    stamp: f64,
    position: Option<usize>,
    /// The end of the value if nothing is removed, relative to that imported value.
    end_offset: f64,
    inside: bool,
}

/// `pd.DatetimeIndex.asi8 / 1e9` of an instant in microseconds.
#[allow(clippy::cast_precision_loss)]
fn seconds(instant: i64) -> f64 {
    instant.saturating_mul(1000) as f64 / 1e9
}

/// `np.union1d` of ascending values.
fn union(a: impl Iterator<Item = f64>, b: &[f64]) -> Vec<f64> {
    let mut all: Vec<f64> = a.chain(b.iter().copied()).collect();
    all.sort_unstable_by(f64::total_cmp);
    all.dedup();
    all
}

/// `np.searchsorted(stamps, stamp)`.
fn position_of(stamps: &[f64], stamp: f64) -> usize {
    stamps.partition_point(|s| *s < stamp)
}

/// The validity of each value, cut at the next value.
fn bounded_validity(stamps: &[f64], record_stamps: &[f64]) -> Vec<f64> {
    let mut validity = validity_seconds(stamps, record_stamps);
    for (validity, pair) in validity.iter_mut().zip(stamps.windows(2)) {
        *validity = py::min(*validity, pair[1] - pair[0]);
    }
    validity
}

impl DataSequence {
    /// `PredictionImportProvider._drop_covered_values(key, start_datetimes, interval)`:
    /// removes the stored values that imported values at `starts` (ascending, in
    /// microseconds) cover when the forecast is read. Stored values that are valid beyond
    /// that stay, otherwise the forecast had a gap. All stored values within the imported
    /// intervals are removed if the gaps do not add up to more time then.
    ///
    /// # Errors
    ///
    /// `KeyError` for a key that is not writable; an error of the store.
    pub(crate) fn drop_covered_values(
        &mut self,
        key: &str,
        starts: &[i64],
        interval: f64,
    ) -> Result<()> {
        let (Some(&first), Some(&last)) = (starts.first(), starts.last()) else {
            return Ok(());
        };
        let mut record_stamps = Vec::new();
        let mut stored = Vec::new();
        let starts: Vec<f64> = starts.iter().map(|us| seconds(*us)).collect();
        self.visit_key(key, None, None, false, |dt, value| {
            let instant = instant_us(dt)?;
            let stamp = seconds(instant);
            record_stamps.push(stamp);
            // Like the reader, but also text such as the type of precipitation.
            if is_na(&value) || matches!(value, Value::Float(f) if f.is_infinite()) {
                return Ok(());
            }
            let position = starts.partition_point(|s| *s <= stamp).checked_sub(1);
            let offset = position.map_or(f64::INFINITY, |p| stamp - starts[p]);
            stored.push(Stored {
                instant,
                stamp,
                position,
                end_offset: offset,
                inside: offset > 0.0 && offset < interval,
            });
            Ok(())
        })?;
        if !stored.iter().any(|value| value.inside) {
            return Ok(());
        }
        let record_stamps = union(record_stamps.into_iter(), &starts);

        let stamps = union(stored.iter().map(|value| value.stamp), &starts);
        let validity = validity_seconds(&stamps, &record_stamps);
        for value in &mut stored {
            let position = position_of(&stamps, value.stamp);
            let mut end = stamps[position] + validity[position];
            if let Some(next) = stamps.get(position + 1) {
                end = py::min(end, *next);
            }
            value.end_offset = value.end_offset + end - value.stamp;
        }
        let remaining = |dropped: &[bool]| {
            let kept = stored
                .iter()
                .zip(dropped)
                .filter_map(|(value, dropped)| (!dropped).then_some(value.stamp));
            union(kept, &starts)
        };
        let inside: Vec<bool> = stored.iter().map(|value| value.inside).collect();
        let mut dropped = inside.clone();
        while dropped.contains(&true) {
            let stamps = remaining(&dropped);
            let validity = validity_seconds(&stamps, &record_stamps);
            // A value that stays shortens the validity of the imported one before it.
            let covered: Vec<bool> = stored
                .iter()
                .zip(&dropped)
                .map(|(value, dropped)| {
                    *dropped
                        && value.position.is_some_and(|p| {
                            let imported = validity[position_of(&stamps, starts[p])];
                            value.end_offset <= imported + TOLERANCE
                        })
                })
                .collect();
            if covered == dropped {
                break;
            }
            dropped = covered;
        }

        // A gap between now and the first imported value is in the forecast, too. What is
        // before the current hour does not count: fewer gaps there do not make up for one
        // ahead. The hour, because the optimization starts at the beginning of a slot of up
        // to an hour. Stored values are valid for up to an hour, so removing them can leave a
        // gap that long after the import.
        let hour = seconds(instant_us(&now()?.start_of("hour")?)?);
        let counted_from = if hour < seconds(last) + interval + MAX_VALIDITY_SECONDS {
            hour
        } else {
            seconds(first)
        };
        let covered_seconds = |removed: &[bool]| {
            let stamps = remaining(removed);
            let covered: Vec<f64> = bounded_validity(&stamps, &record_stamps)
                .into_iter()
                .zip(&stamps)
                .map(|(validity, stamp)| {
                    py::min(py::max(stamp + validity - counted_from, 0.0), validity)
                })
                .collect();
            pairwise_sum(&covered)
        };
        // The imported values win a tie.
        if covered_seconds(&inside) >= covered_seconds(&dropped) - TOLERANCE {
            dropped = inside;
        }
        let drop: BTreeSet<DbTimestamp> = stored
            .iter()
            .zip(&dropped)
            .filter(|(_, dropped)| **dropped)
            .map(|(value, _)| DbTimestamp::from_instant(value.instant))
            .collect();
        let (Some(from), Some(to)) = (drop.first(), drop.last()) else {
            return Ok(());
        };
        let (from, to) = (Bound::At(*from), Bound::At(to.after()));
        self.prepare_delete_where(key, from, to, |ts| drop.contains(&ts))?();
        Ok(())
    }
}
