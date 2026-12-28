//! `optimization/forecast.py:validity_seconds`: how long a stored value is valid. The
//! reader of a forecast and the import that replaces stored values both need it.

use eos_numeric::py;

/// A stored value is valid for one hour at most (`MAX_VALIDITY_SECONDS`).
pub const MAX_VALIDITY_SECONDS: f64 = 3600.0;

/// Number of following distances that must be at least as long before a longer distance
/// counts as a new time grid instead of a gap (`GRID_CHANGE_DISTANCES`).
pub const GRID_CHANGE_DISTANCES: usize = 4;

/// `validity_seconds(stamps, record_stamps)`: how long each stored value is valid, at most
/// until the next one.
///
/// A longer distance to the next value counts if the following distances confirm it as the
/// new time grid. Any other longer distance is a gap, and the value keeps the validity
/// before. Both slices are ascending and unique, in seconds; `record_stamps` has all
/// records, also those without a value.
#[must_use]
pub fn validity_seconds(stamps: &[f64], record_stamps: &[f64]) -> Vec<f64> {
    let Some(&first) = stamps.first() else {
        return Vec::new();
    };
    let distances: Vec<f64> = stamps
        .iter()
        .zip(stamps.iter().skip(1))
        .map(|(a, b)| b - a)
        .collect();
    let shortest = |values: &[f64]| values.iter().copied().fold(f64::INFINITY, py::min);
    let head = &distances[..distances.len().min(GRID_CHANGE_DISTANCES)];
    let mut current = py::min(shortest(head), MAX_VALIDITY_SECONDS);
    if let Some(next) = record_stamps.get(record_stamps.partition_point(|t| *t <= first)) {
        current = py::min(current, next - first);
    }
    let mut validity = Vec::with_capacity(stamps.len());
    for (position, &distance) in distances.iter().enumerate() {
        let confirmed = distances
            .get(position..position + GRID_CHANGE_DISTANCES)
            .map_or(0.0, shortest);
        // The tolerance covers the float rounding of timestamps with a fraction of a second.
        if distance <= py::max(current, confirmed) + 1e-3 {
            current = distance;
        }
        validity.push(current);
    }
    validity.push(current);
    for value in &mut validity {
        *value = py::min(*value, MAX_VALIDITY_SECONDS);
    }
    validity
}
